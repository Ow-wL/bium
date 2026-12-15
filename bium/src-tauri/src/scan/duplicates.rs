//! 중복 파일 탐색(F-DUP-1 ~ 5, v0.4). 읽기 전용이다: 파일 내용(기본 데이터 스트림)을 읽기만 하고
//! 파일이나 속성, 시각을 바꾸지 않는다.
//!
//! 단계적으로 좁힌다(F-DUP-2):
//! 1. 후보(디스크를 읽지 않음): 스캔 결과에서 크기가 같은 파일끼리 묶는다.
//! 2. 앞부분: 파일 앞 16 KiB의 해시가 같은 것끼리 다시 묶는다.
//! 3. 전체: 남은 파일의 전체 해시(`blake3`, 256비트)가 같은 것끼리가 최종 그룹이다.
//!
//! 파일을 열 때마다 "열린 파일이 스캔 때의 그 파일인지"를 열린 핸들로 확인한다(`open_checked`).
//! 경로를 먼저 검사하고 나중에 열면 그 사이에 상위 폴더가 정션으로 바뀔 수 있어서,
//! 열고 난 뒤 핸들이 가리키는 실제 경로를 비교한다(GPT 교차 검토).

use super::category::FileCategory;
use super::recommend::Caution;
use super::system_paths::{SystemDirs, is_within, same_path};
use super::{NodeId, NodeKind, ScanTree, is_cloud_not_local};
use crate::delete::BlockReason;
use crate::delete::fileinfo::FileId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// 앞부분 비교에서 읽는 크기.
pub const HEAD_BYTES: u64 = 16 * 1024;
/// 전체 해시에서 한 번에 읽는 크기. 취소도 이 단위마다 확인한다.
const CHUNK: usize = 1024 * 1024;
/// 한 페이지의 최대 항목 수.
pub const MAX_PAGE: u32 = 500;
/// 진행 상황을 보내는 최소 간격.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// 재분석 지점(심볼릭 링크, 정션, 클라우드 자리표시자, 중복 제거·압축 파일 등). 출처: "File Attribute Constants".
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

/// 이보다 작은 파일은 비교하지 않는다(F-DUP-3). 화면은 이 네 값만 보낼 수 있다.
/// 1 KB = 1024바이트(Windows 탐색기와 같은 단위, `formatBytes`와 같다).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MinSize {
    Kb100,
    Mb1,
    Mb10,
    Mb100,
}

impl MinSize {
    pub fn bytes(self) -> u64 {
        match self {
            MinSize::Kb100 => 100 * 1024,
            MinSize::Mb1 => 1024 * 1024,
            MinSize::Mb10 => 10 * 1024 * 1024,
            MinSize::Mb100 => 100 * 1024 * 1024,
        }
    }
}

/// 비교할 파일 하나. 스캔 결과에서 복사해 작업 스레드로 넘긴다(트리를 붙잡지 않는다).
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: NodeId,
    /// 스캔 결과의 경로(화면 표시용).
    pub path: PathBuf,
    /// 열린 핸들의 실제 경로와 비교할 경로: 스캔 루트의 실제 경로 + 루트 아래 이름들.
    /// 루트가 짧은 이름(`C:\PROGRA~1`)이나 다른 대소문자로 적혀도 실제 경로는 긴 이름이라 맞춰 둔다.
    pub expected: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// 스캔 때의 속성. 주의 표시(시스템 파일)에 쓴다.
    pub attributes: u32,
}

/// 디스크를 읽기 전에 고른 후보.
#[derive(Debug, Default)]
pub struct Candidates {
    /// 크기가 같은 파일 묶음(2개 이상). 큰 크기부터.
    pub groups: Vec<Vec<Candidate>>,
    pub files: u64,
    /// 앞부분 단계에서 읽을 바이트 합(진행 표시용).
    pub head_bytes: u64,
    /// 모든 파일이 Windows·Program Files 안이라 찾지 않은 크기 묶음 수(사용자 결정, SPEC 7장).
    pub protected_groups: u64,
    /// 재분석 지점이라 읽지 않은 파일 수(클라우드 자리표시자, 중복 제거·압축 파일 등).
    pub special_files: u64,
    /// 스캔 자체가 일부만 본 결과인지.
    pub scan_partial: bool,
}

/// 지금 스캔 결과에서 후보를 고른다. 서비스 잠금 안에서 부르며, 디스크를 읽지 않는다.
pub fn candidates(tree: &ScanTree, min_size: MinSize, dirs: &SystemDirs) -> Candidates {
    let min = min_size.bytes().max(1);
    let mut special_files = 0u64;
    let mut by_size: HashMap<u64, Vec<NodeId>> = HashMap::new();
    for (index, node) in tree.nodes.iter().enumerate() {
        // 휴지통으로 보내 결과에서 뺀 파일은 후보가 아니다.
        if !tree.is_live(index as NodeId)
            || node.kind != NodeKind::File
            || node.size < min
            || is_cloud_not_local(node.attributes)
        {
            continue;
        }
        if node.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            special_files += 1;
            continue;
        }
        by_size.entry(node.size).or_default().push(index as NodeId);
    }

    let mut sizes: Vec<(u64, Vec<NodeId>)> = by_size
        .into_iter()
        .filter(|(_, ids)| ids.len() >= 2)
        .collect();
    // 큰 크기부터: 낭비가 클 가능성이 높은 묶음을 먼저 읽는다. 순서를 정해 두면 결과도 매번 같다.
    sizes.sort_unstable_by_key(|(size, _)| std::cmp::Reverse(*size));

    // 루트의 실제 경로를 한 번 구한다. 실패하면 스캔 경로를 그대로 쓴다(비교에서 다르면 빼므로 안전한 쪽).
    let real_root = imp::final_dir(&tree.root_path);
    let expected_of = |path: &Path| match (&real_root, path.strip_prefix(&tree.root_path)) {
        (Some(root), Ok(rel)) if rel.as_os_str().is_empty() => root.clone(),
        (Some(root), Ok(rel)) => root.join(rel),
        _ => path.to_path_buf(),
    };

    let mut result = Candidates {
        special_files,
        scan_partial: tree.is_partial(),
        ..Default::default()
    };
    for (size, ids) in sizes {
        let members: Vec<Candidate> = ids
            .into_iter()
            .filter_map(|id| {
                let node = tree.node(id)?;
                let path = tree.path_of(id)?;
                Some(Candidate {
                    id,
                    expected: expected_of(&path),
                    path,
                    size,
                    modified: node.modified,
                    attributes: node.attributes,
                })
            })
            .collect();
        if members.len() < 2 {
            continue;
        }
        if members.iter().all(|c| is_protected(&c.expected, dirs)) {
            result.protected_groups += 1;
            continue;
        }
        result.files += members.len() as u64;
        result.head_bytes += size.min(HEAD_BYTES) * members.len() as u64;
        result.groups.push(members);
    }
    result
}

/// 앱이 지우지 않는 보호 경로(SPEC 5.2): Windows와 Program Files 아래 전체.
fn is_protected(path: &Path, dirs: &SystemDirs) -> bool {
    dirs.windows.as_deref().is_some_and(|d| is_within(path, d))
        || dirs.program_files.iter().any(|d| is_within(path, d))
}

/// 파일 하나를 가리키는 값: 볼륨 일련번호 + 128비트 파일 ID(`FileIdInfo`).
/// ReFS에서는 64비트 파일 인덱스가 고유하지 않아 128비트를 쓴다(GPT 교차 검토).
/// 이 탐색 안에서만 쓴다(파일 시스템은 지워진 파일의 ID를 다시 쓸 수 있다).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileKey {
    volume: u64,
    id: [u8; 16],
}

/// 읽지 않고 뺀 이유. 그 파일만 빼고 계속한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// 스캔 뒤에 크기·수정 시각·파일이 바뀌었거나 사라졌다.
    Changed,
    /// 열린 파일의 실제 경로가 스캔 때의 경로와 다르다(상위 폴더가 링크로 바뀜 등).
    PathChanged,
    /// 재분석 지점이 되었거나 클라우드 전용이 되었다.
    Special,
    AccessDenied,
    /// 다른 프로그램이 쓰고 있어 열거나 읽을 수 없다(공유 위반, 잠금).
    InUse,
    ReadFailed,
}

/// 이유별로 뺀 파일 수. 화면에 "확인한 범위"를 알리는 데 쓴다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkipCounts {
    pub changed: u64,
    pub path_changed: u64,
    pub special: u64,
    pub access_denied: u64,
    pub in_use: u64,
    pub read_failed: u64,
}

impl SkipCounts {
    fn add(&mut self, skip: Skip) {
        let slot = match skip {
            Skip::Changed => &mut self.changed,
            Skip::PathChanged => &mut self.path_changed,
            Skip::Special => &mut self.special,
            Skip::AccessDenied => &mut self.access_denied,
            Skip::InUse => &mut self.in_use,
            Skip::ReadFailed => &mut self.read_failed,
        };
        *slot += 1;
    }

    pub fn total(&self) -> u64 {
        self.changed
            + self.path_changed
            + self.special
            + self.access_denied
            + self.in_use
            + self.read_failed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Head,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// 최종 그룹의 파일 하나.
#[derive(Debug, Clone)]
pub struct FoundFile {
    pub id: NodeId,
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub attributes: u32,
    /// 이 파일의 하드 링크 수. 2 이상이면 이 경로를 지워도 공간이 늘지 않을 수 있다.
    pub links: u32,
    /// 같은 파일(같은 파일 ID)을 가리키는 이 스캔 안의 다른 경로 수. 중복으로 세지 않는다(F-DUP-5).
    pub other_paths: u32,
    /// 해시할 때의 볼륨 일련번호 + 128비트 파일 ID. 지울 때 "그 파일"인지 대조한다(v0.6 설계 2장).
    pub file_id: FileId,
    /// 해시할 때의 변경 시각(FILETIME 원값). 내용을 쓰면 바뀐다.
    pub change_time: i64,
}

/// 내용이 같은 서로 다른 파일 2개 이상.
#[derive(Debug, Clone)]
pub struct FoundGroup {
    pub size: u64,
    pub files: Vec<FoundFile>,
    /// 전체 해시(blake3). 남길 파일을 실행 직전에 다시 해시해 비교한다(F-DUP-7).
    pub hash: [u8; 32],
}

impl FoundGroup {
    /// 낭비 용량(F-DUP-4): 하나만 남기면 덜 쓰게 되는 논리 크기. (서로 다른 파일 수 − 1) × 크기.
    pub fn wasted(&self) -> u64 {
        self.size
            .saturating_mul(self.files.len().saturating_sub(1) as u64)
    }
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// 낭비 용량이 큰 순.
    pub groups: Vec<FoundGroup>,
    pub skipped: SkipCounts,
    /// 실제로 읽은 바이트 합(앞부분 + 전체).
    pub bytes_read: u64,
}

/// 앞부분 단계를 통과한 파일.
struct Entry {
    cand: Candidate,
    key: FileKey,
    links: u32,
    /// 앞부분을 읽을 때의 변경 시각. 전체를 읽기 전후에 같아야 한다.
    changed: i64,
    other_paths: u32,
}

/// 후보를 읽어 중복 그룹을 찾는다. 취소되면 `None`(중간 결과는 버린다).
/// `progress`는 최대 `PROGRESS_INTERVAL`마다, 그리고 단계가 바뀔 때 불린다.
pub fn find(
    candidates: Candidates,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&Progress),
) -> Option<Outcome> {
    let mut outcome = Outcome::default();
    let mut reporter = Reporter::new(Progress {
        stage: Stage::Head,
        files_done: 0,
        files_total: candidates.files,
        bytes_done: 0,
        bytes_total: candidates.head_bytes,
    });
    reporter.force(&mut progress);

    // 2단계: 앞부분. 같은 파일 ID는 한 번만 센다(하드 링크).
    let mut head_groups: Vec<Vec<Entry>> = Vec::new();
    for group in candidates.groups {
        let mut entries: Vec<(Entry, [u8; 32])> = Vec::new();
        let mut by_key: HashMap<FileKey, usize> = HashMap::new();
        for cand in group {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let read = cand.size.min(HEAD_BYTES);
            match read_head(&cand) {
                Ok(head) => {
                    outcome.bytes_read += read;
                    match by_key.get(&head.key) {
                        Some(&at) => entries[at].0.other_paths += 1,
                        None => {
                            by_key.insert(head.key, entries.len());
                            let entry = Entry {
                                cand,
                                key: head.key,
                                links: head.links,
                                changed: head.changed,
                                other_paths: 0,
                            };
                            entries.push((entry, head.hash));
                        }
                    }
                }
                Err(skip) => outcome.skipped.add(skip),
            }
            reporter.state.files_done += 1;
            reporter.state.bytes_done += read;
            reporter.maybe(&mut progress);
        }
        head_groups.extend(split_by_hash(entries).into_iter().map(|(_, group)| group));
    }

    // 3단계: 전체. 다시 열 때마다 처음 본 파일 ID와 같은지 확인한다.
    reporter.state = Progress {
        stage: Stage::Full,
        files_done: 0,
        files_total: head_groups.iter().map(|g| g.len() as u64).sum(),
        bytes_done: 0,
        bytes_total: head_groups
            .iter()
            .flat_map(|g| g.iter().map(|e| e.cand.size))
            .sum(),
    };
    reporter.force(&mut progress);

    let mut buffer = vec![0u8; CHUNK];
    for group in head_groups {
        let mut hashed: Vec<(Entry, [u8; 32])> = Vec::new();
        for entry in group {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let size = entry.cand.size;
            let mut read_so_far = 0u64;
            let result = read_full(&entry, &mut buffer, cancel, |n| {
                read_so_far += n;
                reporter.state.bytes_done += n;
                reporter.maybe(&mut progress);
            });
            outcome.bytes_read += read_so_far;
            // 실패한 파일은 남은 몫을 건너뛴 것으로 쳐서 진행 막대가 끝까지 가게 한다.
            reporter.state.bytes_done += size - read_so_far;
            reporter.state.files_done += 1;
            match result {
                Ok(hash) => hashed.push((entry, hash)),
                Err(ReadError::Cancelled) => return None,
                Err(ReadError::Skip(skip)) => outcome.skipped.add(skip),
            }
            reporter.maybe(&mut progress);
        }
        for (hash, entries) in split_by_hash(hashed) {
            outcome.groups.push(FoundGroup {
                size: entries[0].cand.size,
                hash,
                files: entries
                    .into_iter()
                    .map(|e| FoundFile {
                        id: e.cand.id,
                        path: e.cand.path,
                        modified: e.cand.modified,
                        attributes: e.cand.attributes,
                        links: e.links,
                        other_paths: e.other_paths,
                        file_id: FileId {
                            volume: e.key.volume,
                            id: e.key.id,
                        },
                        change_time: e.changed,
                    })
                    .collect(),
            });
        }
    }
    reporter.force(&mut progress);

    for group in &mut outcome.groups {
        group.files.sort_by_key(|f| f.id);
    }
    sort_groups(&mut outcome.groups);
    Some(outcome)
}

/// 낭비 용량이 큰 순, 같으면 크기, 그다음 첫 파일 ID(결과가 매번 같게).
fn sort_groups(groups: &mut [FoundGroup]) {
    groups.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then(b.size.cmp(&a.size))
            .then(a.files[0].id.cmp(&b.files[0].id))
    });
}

/// 휴지통으로 옮긴 파일을 중복 결과에서 뺀 결과(v0.6 설계 4장).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// 옮긴 파일 중 중복 결과에 있는 것이 없다.
    Unchanged,
    /// 뺐다. 그룹이 줄거나 없어졌고 순서를 다시 정했다.
    Updated,
    /// 같은 노드인데 파일 ID가 해시 때와 다르다: 어느 파일을 뺐는지 입증할 수 없다. 결과를 버려야 한다.
    Mismatch,
}

/// 옮긴 파일(노드 ID, 승인한 파일 ID)을 그룹에서 뺀다. 서로 다른 파일이 2개 미만이 된 그룹은 없애고
/// 낭비 용량 순서를 다시 정한다. 하나라도 파일 ID가 맞지 않으면 아무것도 바꾸지 않고 `Mismatch`.
pub fn remove_recycled(groups: &mut Vec<FoundGroup>, removed: &[(NodeId, FileId)]) -> Removal {
    let mut hits: Vec<(usize, usize)> = Vec::new();
    for &(node, file_id) in removed {
        for (g, group) in groups.iter().enumerate() {
            if let Some(f) = group.files.iter().position(|f| f.id == node) {
                if group.files[f].file_id != file_id {
                    return Removal::Mismatch;
                }
                hits.push((g, f));
            }
        }
    }
    if hits.is_empty() {
        return Removal::Unchanged;
    }
    // 뒤에서부터 지워야 앞 번호가 그대로다.
    hits.sort_unstable();
    hits.dedup();
    for &(g, f) in hits.iter().rev() {
        groups[g].files.remove(f);
    }
    groups.retain(|g| g.files.len() >= 2);
    sort_groups(groups);
    Removal::Updated
}

/// 해시가 같은 것끼리 묶고 2개 이상인 묶음만 남긴다. 묶음 안의 순서는 들어온 순서를 지킨다.
fn split_by_hash(entries: Vec<(Entry, [u8; 32])>) -> Vec<([u8; 32], Vec<Entry>)> {
    let mut order: Vec<[u8; 32]> = Vec::new();
    let mut by_hash: HashMap<[u8; 32], Vec<Entry>> = HashMap::new();
    for (entry, hash) in entries {
        by_hash
            .entry(hash)
            .or_insert_with(|| {
                order.push(hash);
                Vec::new()
            })
            .push(entry);
    }
    order
        .into_iter()
        .filter_map(|hash| by_hash.remove(&hash).map(|group| (hash, group)))
        .filter(|(_, group)| group.len() >= 2)
        .collect()
}

struct Reporter {
    state: Progress,
    last: Option<Instant>,
}

impl Reporter {
    fn new(state: Progress) -> Self {
        Self { state, last: None }
    }

    fn maybe(&mut self, progress: &mut impl FnMut(&Progress)) {
        if self.last.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL) {
            self.force(progress);
        }
    }

    fn force(&mut self, progress: &mut impl FnMut(&Progress)) {
        self.last = Some(Instant::now());
        progress(&self.state);
    }
}

enum ReadError {
    Cancelled,
    Skip(Skip),
}

impl From<Skip> for ReadError {
    fn from(skip: Skip) -> Self {
        ReadError::Skip(skip)
    }
}

/// 열린 파일과 그 파일의 신원.
struct Opened {
    file: File,
    key: FileKey,
    links: u32,
    changed: i64,
}

/// 앞부분을 읽은 결과.
struct Head {
    key: FileKey,
    links: u32,
    changed: i64,
    hash: [u8; 32],
}

/// 앞부분 해시. 파일 ID, 링크 수, 변경 시각도 함께 돌려준다.
fn read_head(cand: &Candidate) -> Result<Head, Skip> {
    let mut opened = open_checked(cand)?;
    let mut buf = vec![0u8; cand.size.min(HEAD_BYTES) as usize];
    opened.file.read_exact(&mut buf).map_err(read_skip)?;
    Ok(Head {
        key: opened.key,
        links: opened.links,
        changed: opened.changed,
        hash: *blake3::hash(&buf).as_bytes(),
    })
}

/// 전체 해시. 다시 열어 처음 본 파일과 같은지 확인하고, 다 읽은 뒤에도 바뀌지 않았는지 본다.
fn read_full(
    entry: &Entry,
    buffer: &mut [u8],
    cancel: &AtomicBool,
    mut on_read: impl FnMut(u64),
) -> Result<[u8; 32], ReadError> {
    let cand = &entry.cand;
    let mut opened = open_checked(cand)?;
    // 다른 파일로 바뀌었거나, 수정 시각은 그대로 두고 내용을 바꿨으면 변경 시각이 다르다.
    if opened.key != entry.key || opened.changed != entry.changed {
        return Err(Skip::Changed.into());
    }
    let mut hasher = blake3::Hasher::new();
    let mut left = cand.size;
    while left > 0 {
        if cancel.load(Ordering::Relaxed) {
            return Err(ReadError::Cancelled);
        }
        let n = left.min(buffer.len() as u64) as usize;
        opened
            .file
            .read_exact(&mut buffer[..n])
            .map_err(read_skip)?;
        hasher.update(&buffer[..n]);
        left -= n as u64;
        on_read(n as u64);
    }
    // 크기보다 더 있으면(읽는 사이에 커짐) 바뀐 것이다.
    let mut one = [0u8; 1];
    if opened.file.read(&mut one).map_err(read_skip)? != 0 {
        return Err(Skip::Changed.into());
    }
    check_unchanged(&opened.file, cand)?;
    // 읽는 동안 다른 프로그램이 썼으면 앞뒤가 섞인 내용을 해시했을 수 있다.
    if imp::change_time(&opened.file) != Some(entry.changed) {
        return Err(Skip::Changed.into());
    }
    Ok(*hasher.finalize().as_bytes())
}

/// 경로를 열고, 열린 핸들로 스캔 때의 그 파일인지 확인한다.
///
/// - 링크를 따라가지 않고 링크 자체를 연다(`FILE_FLAG_OPEN_REPARSE_POINT`). 재분석 지점이면 읽지 않는다.
/// - 클라우드 속성이면 읽지 않는다(읽으면 내려받을 수 있다).
/// - 크기·수정 시각이 스캔 때와 같아야 한다.
/// - 핸들의 실제 경로가 스캔 때의 경로와 같아야 한다. 상위 폴더가 정션으로 바뀌면 여기서 걸린다.
///   이미 연 핸들을 보므로 "확인한 뒤 여는 사이에 바뀌는" 틈이 없다.
fn open_checked(cand: &Candidate) -> Result<Opened, Skip> {
    let file = imp::open(&cand.path).map_err(open_skip)?;
    let meta = file.metadata().map_err(read_skip)?;
    let attributes = imp::attributes(&meta);
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || is_cloud_not_local(attributes) {
        return Err(Skip::Special);
    }
    check_unchanged(&file, cand)?;
    let final_path = imp::final_path(&file).ok_or(Skip::ReadFailed)?;
    if !same_path(&final_path, &cand.expected) {
        return Err(Skip::PathChanged);
    }
    let (key, links) = imp::identity(&file).ok_or(Skip::ReadFailed)?;
    let changed = imp::change_time(&file).ok_or(Skip::ReadFailed)?;
    Ok(Opened {
        file,
        key,
        links,
        changed,
    })
}

fn check_unchanged(file: &File, cand: &Candidate) -> Result<(), Skip> {
    let meta = file.metadata().map_err(read_skip)?;
    if !meta.is_file() || meta.len() != cand.size || meta.modified().ok() != cand.modified {
        return Err(Skip::Changed);
    }
    Ok(())
}

// Windows 오류 코드. 출처: "System Error Codes".
const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_LOCK_VIOLATION: i32 = 33;

fn open_skip(err: io::Error) -> Skip {
    if let Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) = err.raw_os_error() {
        return Skip::InUse;
    }
    match err.kind() {
        io::ErrorKind::NotFound => Skip::Changed,
        io::ErrorKind::PermissionDenied => Skip::AccessDenied,
        _ => Skip::ReadFailed,
    }
}

fn read_skip(err: io::Error) -> Skip {
    if err.kind() == io::ErrorKind::UnexpectedEof {
        // 크기보다 짧게 읽혔다: 읽는 사이에 줄었다.
        return Skip::Changed;
    }
    open_skip(err)
}

#[cfg(windows)]
mod imp {
    use super::FileKey;
    use std::ffi::OsString;
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_SEQUENTIAL_SCAN, FILE_ID_INFO,
        FILE_NAME_NORMALIZED, FILE_STANDARD_INFO, FileBasicInfo, FileIdInfo, FileStandardInfo,
        GetFileInformationByHandleEx, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };

    /// 읽기 전용으로 연다. 공유 모드는 Rust 기본값(읽기·쓰기·삭제 공유)이라 다른 프로그램을 막지 않는다.
    /// `OPEN_NO_RECALL`은 원격 저장소 파일을 불러오지 말라는 보조 힌트다(클라우드 판단은 속성으로 따로 한다).
    /// 폴더의 실제 경로(짧은 이름은 긴 이름으로, 대소문자는 디스크에 적힌 대로).
    /// 폴더 핸들은 `FILE_FLAG_BACKUP_SEMANTICS`로 연다. 스캔 루트는 사용자가 고른 곳이라 링크여도 따라간다.
    pub fn final_dir(path: &Path) -> Option<PathBuf> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        final_path(&dir)
    }

    pub fn open(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN | FILE_FLAG_OPEN_NO_RECALL,
            )
            .open(path)
    }

    pub fn attributes(meta: &Metadata) -> u32 {
        meta.file_attributes()
    }

    /// 핸들이 가리키는 파일의 실제 경로(`\\?\C:\...`에서 `\\?\`를 뗀 것).
    pub fn final_path(file: &File) -> Option<PathBuf> {
        let handle = file.as_raw_handle();
        let mut buf = vec![0u16; 512];
        loop {
            let cap = u32::try_from(buf.len()).ok()?;
            // SAFETY: `handle`은 살아 있는 파일 핸들이고 `buf`는 `cap`개의 u16을 쓸 수 있다.
            let len = unsafe {
                GetFinalPathNameByHandleW(
                    handle,
                    buf.as_mut_ptr(),
                    cap,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            } as usize;
            if len == 0 {
                return None;
            }
            // 버퍼가 작으면 끝의 0을 포함한 필요한 길이를 돌려준다.
            if len < buf.len() {
                buf.truncate(len);
                break;
            }
            buf.resize(len + 1, 0);
        }
        let full = OsString::from_wide(&buf);
        let text = full.to_string_lossy();
        // 드라이브 경로만 받는다. `\\?\UNC\...`(네트워크) 등은 그대로 두어 비교에서 다르게 나온다.
        match text.strip_prefix(r"\\?\") {
            Some(rest) if rest.as_bytes().get(1) == Some(&b':') => Some(PathBuf::from(rest)),
            _ => Some(PathBuf::from(full)),
        }
    }

    /// 볼륨 일련번호 + 128비트 파일 ID, 그리고 하드 링크 수.
    pub fn identity(file: &File) -> Option<(FileKey, u32)> {
        let handle = file.as_raw_handle();
        let mut id = FILE_ID_INFO::default();
        let mut standard = FILE_STANDARD_INFO::default();
        // SAFETY: 구조체 크기를 함께 넘기고, 함수는 그 크기 안에서만 쓴다.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&raw mut id).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            ) != 0
                && GetFileInformationByHandleEx(
                    handle,
                    FileStandardInfo,
                    (&raw mut standard).cast(),
                    size_of::<FILE_STANDARD_INFO>() as u32,
                ) != 0
        };
        ok.then_some((
            FileKey {
                volume: id.VolumeSerialNumber,
                id: id.FileId.Identifier,
            },
            standard.NumberOfLinks,
        ))
    }

    /// 파일의 변경 시각(`ChangeTime`). 내용·속성이 바뀌면 함께 바뀐다.
    /// 다른 프로그램이 수정 시각을 그대로 두고 내용을 바꿔도 이 값은 바뀐다.
    pub fn change_time(file: &File) -> Option<i64> {
        let mut basic = FILE_BASIC_INFO::default();
        // SAFETY: 구조체 크기를 함께 넘기고, 함수는 그 크기 안에서만 쓴다.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                (&raw mut basic).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            ) != 0
        };
        ok.then_some(basic.ChangeTime)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::FileKey;
    use std::fs::{File, Metadata};
    use std::io;
    use std::path::{Path, PathBuf};

    pub fn open(path: &Path) -> io::Result<File> {
        File::open(path)
    }
    pub fn attributes(_meta: &Metadata) -> u32 {
        0
    }
    pub fn final_path(_file: &File) -> Option<PathBuf> {
        None
    }
    pub fn final_dir(_path: &Path) -> Option<PathBuf> {
        None
    }
    pub fn identity(_file: &File) -> Option<(FileKey, u32)> {
        None
    }
    pub fn change_time(_file: &File) -> Option<i64> {
        None
    }
}

// ---------- 화면에 보내는 모양 ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DupSummary {
    pub dup_id: u64,
    pub scan_id: u64,
    pub min_size: u64,
    pub group_count: u64,
    /// 그룹에 든 서로 다른 파일 수.
    pub file_count: u64,
    /// 낭비 용량 합(논리 크기).
    pub wasted: u64,
    /// 비교한 후보 파일 수와 실제로 읽은 바이트.
    pub candidate_files: u64,
    pub bytes_read: u64,
    pub skipped: SkipCounts,
    pub protected_groups: u64,
    pub special_files: u64,
    /// 스캔이 일부만 봤거나, 읽지 못하고 뺀 파일이 있다: "확인한 범위에서"의 결과다.
    pub partial: bool,
    /// 끝난 시각(1970-01-01 UTC부터 밀리초).
    pub finished_at: i64,
}

impl DupSummary {
    pub fn of(
        dup_id: u64,
        scan_id: u64,
        min_size: MinSize,
        candidates: &CandidateCounts,
        outcome: &Outcome,
    ) -> Self {
        Self {
            dup_id,
            scan_id,
            min_size: min_size.bytes(),
            group_count: outcome.groups.len() as u64,
            file_count: outcome.groups.iter().map(|g| g.files.len() as u64).sum(),
            wasted: outcome.groups.iter().map(FoundGroup::wasted).sum(),
            candidate_files: candidates.files,
            bytes_read: outcome.bytes_read,
            skipped: outcome.skipped.clone(),
            protected_groups: candidates.protected_groups,
            special_files: candidates.special_files,
            partial: candidates.scan_partial || outcome.skipped.total() > 0,
            finished_at: epoch_millis(SystemTime::now()).unwrap_or(0),
        }
    }
}

impl DupSummary {
    /// 삭제를 반영한 뒤의 요약: 새 번호와 그룹·파일 수·낭비 용량만 다시 센다(탐색 범위 정보는 그대로).
    pub fn after_removal(&self, dup_id: u64, groups: &[FoundGroup]) -> Self {
        Self {
            dup_id,
            group_count: groups.len() as u64,
            file_count: groups.iter().map(|g| g.files.len() as u64).sum(),
            wasted: groups.iter().map(FoundGroup::wasted).sum(),
            ..self.clone()
        }
    }
}

/// 후보에서 요약에 필요한 수만 떼어 둔 것(후보 자체는 작업 스레드로 넘어간다).
#[derive(Debug, Clone, Copy, Default)]
pub struct CandidateCounts {
    pub files: u64,
    pub protected_groups: u64,
    pub special_files: u64,
    pub scan_partial: bool,
}

impl From<&Candidates> for CandidateCounts {
    fn from(c: &Candidates) -> Self {
        Self {
            files: c.files,
            protected_groups: c.protected_groups,
            special_files: c.special_files,
            scan_partial: c.scan_partial,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DupGroupRow {
    /// 그룹 순번(낭비 용량 순). 파일 목록을 요청할 때 쓴다.
    pub index: u32,
    pub size: u64,
    pub file_count: u32,
    pub wasted: u64,
    /// 첫 파일의 이름(표시용).
    pub name: String,
    pub category: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DupGroupPage {
    pub dup_id: u64,
    pub total: u32,
    pub items: Vec<DupGroupRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DupFileRow {
    /// 스캔 결과의 항목 ID. 탐색기에서 보기는 기존 `reveal_item(scan_id, id)`로 한다.
    pub id: NodeId,
    pub name: String,
    /// 표시용 폴더 경로. 화면은 이 경로로 어떤 작업도 요청하지 않는다.
    pub folder: String,
    pub modified: Option<i64>,
    pub caution: Option<Caution>,
    /// 다른 곳에 하드 링크가 더 있는 파일. 지워도 공간이 늘지 않을 수 있다.
    pub hard_link: bool,
    /// 같은 파일을 가리키는 이 스캔 안의 다른 경로 수.
    pub other_paths: u32,
    /// "지울 수 없음" 표시(경로 규칙, v0.5 설계 8장). 서비스가 채운다. 남길 파일도 같은 규칙을 따른다(v0.6 D6).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<BlockReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DupFilePage {
    pub dup_id: u64,
    pub group: u32,
    pub total: u32,
    pub items: Vec<DupFileRow>,
}

pub fn group_page(dup_id: u64, groups: &[FoundGroup], offset: u32, limit: u32) -> DupGroupPage {
    let limit = limit.min(MAX_PAGE) as usize;
    let items = groups
        .iter()
        .enumerate()
        .skip(offset as usize)
        .take(limit)
        .map(|(index, g)| {
            let name = g.files[0]
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            DupGroupRow {
                index: index as u32,
                size: g.size,
                file_count: g.files.len() as u32,
                wasted: g.wasted(),
                category: g.files[0]
                    .path
                    .file_name()
                    .map(|n| FileCategory::of(n).as_str())
                    .unwrap_or("other"),
                name,
            }
        })
        .collect();
    DupGroupPage {
        dup_id,
        total: groups.len() as u32,
        items,
    }
}

pub fn file_page(
    dup_id: u64,
    group_index: u32,
    group: &FoundGroup,
    offset: u32,
    limit: u32,
    dirs: &SystemDirs,
) -> DupFilePage {
    let limit = limit.min(MAX_PAGE) as usize;
    let items = group
        .files
        .iter()
        .skip(offset as usize)
        .take(limit)
        .map(|f| DupFileRow {
            id: f.id,
            name: f
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            folder: f
                .path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            modified: f.modified.and_then(epoch_millis),
            caution: Caution::of(&f.path, f.attributes, dirs),
            hard_link: f.links > 1,
            other_paths: f.other_paths,
            block: None,
        })
        .collect();
    DupFilePage {
        dup_id,
        group: group_index,
        total: group.files.len() as u32,
        items,
    }
}

fn epoch_millis(time: SystemTime) -> Option<i64> {
    let after = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    i64::try_from(after.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::scan;
    use std::fs;
    use std::io::{Seek, SeekFrom, Write};
    use tempfile::TempDir;

    const KB: usize = 1024;

    /// 앞 16 KiB가 같고 마지막 바이트만 다른 내용을 만든다.
    fn content(len: usize, seed: u8, last: u8) -> Vec<u8> {
        let mut v: Vec<u8> = (0..len)
            .map(|i| (i as u8).wrapping_mul(31) ^ seed)
            .collect();
        *v.last_mut().unwrap() = last;
        v
    }

    fn scan_dir(root: &Path) -> ScanTree {
        scan(root, &AtomicBool::new(false), |_| {}).unwrap()
    }

    fn run(tree: &ScanTree, min: MinSize) -> (CandidateCounts, Outcome) {
        let c = candidates(tree, min, &SystemDirs::default());
        let counts = CandidateCounts::from(&c);
        let outcome = find(c, &AtomicBool::new(false), |_| {}).unwrap();
        (counts, outcome)
    }

    fn names(group: &FoundGroup) -> Vec<String> {
        group
            .files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    /// 짧은 이름(8.3)으로 적은 경로. 볼륨이 짧은 이름을 만들지 않으면 긴 경로 그대로다.
    #[cfg(windows)]
    fn short_path(path: &Path) -> PathBuf {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: `wide`는 0으로 끝나고 `buf`는 1024개의 u16을 쓸 수 있다.
        let len = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), 1024) } as usize;
        assert!(len > 0 && len < buf.len());
        PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]))
    }

    /// 스캔 루트를 짧은 이름으로 골라도(CI의 `C:\Users\RUNNER~1\...` 임시 폴더처럼) 경로가 바뀐 것으로 보지 않는다.
    #[cfg(windows)]
    #[test]
    fn short_name_root_is_not_a_changed_path() {
        let tmp = TempDir::new().unwrap();
        let long = tmp.path().join("a folder with a long name");
        fs::create_dir(&long).unwrap();
        let data = content(150 * KB, 5, 0);
        fs::write(long.join("x.bin"), &data).unwrap();
        fs::write(long.join("y.bin"), &data).unwrap();

        let root = short_path(&long);
        let tree = scan_dir(&root);
        let (_, outcome) = run(&tree, MinSize::Kb100);
        assert_eq!(outcome.skipped.total(), 0, "{:?}", outcome.skipped);
        assert_eq!(outcome.groups.len(), 1);
    }

    #[test]
    fn groups_same_content_and_splits_same_size_different_content() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let a = content(200 * KB, 1, 0);
        fs::write(root.join("a1.bin"), &a).unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub").join("a2-renamed.dat"), &a).unwrap();
        // 같은 크기, 앞 16 KiB도 같고 마지막 바이트만 다르다: 전체 해시에서 갈라진다.
        fs::write(root.join("b.bin"), content(200 * KB, 1, 9)).unwrap();
        // 크기가 다르면 후보도 아니다.
        fs::write(root.join("c.bin"), content(300 * KB, 1, 0)).unwrap();
        // 최소 크기 미만과 0바이트는 보지 않는다.
        fs::write(root.join("small1.bin"), [7u8; 10]).unwrap();
        fs::write(root.join("small2.bin"), [7u8; 10]).unwrap();
        fs::write(root.join("empty1"), []).unwrap();
        fs::write(root.join("empty2"), []).unwrap();

        let tree = scan_dir(root);
        let (counts, outcome) = run(&tree, MinSize::Kb100);
        assert_eq!(counts.files, 3, "200 KB 세 개만 후보");
        assert_eq!(outcome.groups.len(), 1);
        let group = &outcome.groups[0];
        let mut got = names(group);
        got.sort();
        assert_eq!(got, ["a1.bin", "a2-renamed.dat"]);
        assert_eq!(group.wasted(), 200 * KB as u64);
        // 해시 때의 값이 결과에 남는다(v0.6: 지울 때 같은 파일인지 대조, 남길 파일 다시 해시).
        assert_eq!(group.hash, *blake3::hash(&a).as_bytes());
        for file in &group.files {
            let (facts, _) = crate::delete::fileinfo::inspect(&file.path).unwrap();
            assert_eq!(file.file_id, facts.id);
            assert_eq!(file.change_time, facts.change_time);
        }
        assert_ne!(group.files[0].file_id, group.files[1].file_id);
        assert_eq!(outcome.skipped.total(), 0);
        // 앞부분 3개(16 KiB씩) + 전체 3개(200 KB씩, 앞부분이 같으므로 셋 다)
        assert_eq!(outcome.bytes_read, 3 * 16 * KB as u64 + 3 * 200 * KB as u64);
    }

    #[test]
    fn hard_links_are_one_file_not_duplicates() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let data = content(150 * KB, 3, 0);
        fs::write(root.join("orig.bin"), &data).unwrap();
        fs::hard_link(root.join("orig.bin"), root.join("link.bin")).unwrap();

        // 하드 링크 두 경로뿐: 같은 파일 하나라 그룹이 없다(F-DUP-5).
        let (_, outcome) = run(&scan_dir(root), MinSize::Kb100);
        assert!(outcome.groups.is_empty(), "{:?}", outcome.groups);

        // 별도 복사본을 더하면: 서로 다른 파일 2개(링크 쪽은 한 번만 센다).
        fs::write(root.join("copy.bin"), &data).unwrap();
        let (_, outcome) = run(&scan_dir(root), MinSize::Kb100);
        assert_eq!(outcome.groups.len(), 1);
        let group = &outcome.groups[0];
        assert_eq!(group.files.len(), 2);
        assert_eq!(group.wasted(), 150 * KB as u64);
        let linked = group.files.iter().find(|f| f.links > 1).expect("링크 파일");
        assert_eq!(linked.links, 2);
        assert_eq!(linked.other_paths, 1);
        let copy = group.files.iter().find(|f| f.links == 1).unwrap();
        assert_eq!(copy.path.file_name().unwrap(), "copy.bin");
    }

    #[test]
    fn groups_are_sorted_by_wasted_space() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        // 작은 파일 3개(낭비 2 × 120 KB) vs 큰 파일 2개(낭비 1 × 200 KB): 240 KB 쪽이 먼저.
        for i in 0..3 {
            fs::write(root.join(format!("s{i}.bin")), content(120 * KB, 5, 0)).unwrap();
        }
        for i in 0..2 {
            fs::write(root.join(format!("l{i}.bin")), content(200 * KB, 6, 0)).unwrap();
        }
        let (_, outcome) = run(&scan_dir(root), MinSize::Kb100);
        let wasted: Vec<u64> = outcome.groups.iter().map(FoundGroup::wasted).collect();
        assert_eq!(wasted, [240 * KB as u64, 200 * KB as u64]);
    }

    #[test]
    fn files_changed_after_the_scan_are_skipped() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let data = content(120 * KB, 7, 0);
        for name in ["x.bin", "y.bin", "z.bin"] {
            fs::write(root.join(name), &data).unwrap();
        }
        let tree = scan_dir(root);
        // 스캔 뒤: 하나는 크기가 바뀌고, 하나는 사라진다.
        fs::write(root.join("y.bin"), content(130 * KB, 7, 0)).unwrap();
        fs::remove_file(root.join("z.bin")).unwrap();
        let (_, outcome) = run(&tree, MinSize::Kb100);
        assert!(outcome.groups.is_empty());
        assert_eq!(outcome.skipped.changed, 2);
    }

    #[test]
    fn replaced_file_with_same_size_and_time_is_caught_by_file_id() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let data = content(120 * KB, 8, 0);
        fs::write(root.join("p.bin"), &data).unwrap();
        let tree = scan_dir(root);
        let c = candidates(&tree, MinSize::Kb100, &SystemDirs::default());
        assert!(c.groups.is_empty(), "파일 하나는 후보가 아니다");

        // 앞부분 단계에서 본 파일을, 전체 단계 전에 크기·수정 시각이 같은 다른 파일로 바꾼다.
        let real = imp::final_dir(root).unwrap();
        let cand = Candidate {
            id: 1,
            path: root.join("p.bin"),
            expected: real.join("p.bin"),
            size: data.len() as u64,
            modified: fs::metadata(root.join("p.bin")).unwrap().modified().ok(),
            attributes: 0,
        };
        let head = read_head(&cand).unwrap();
        let entry = Entry {
            cand: cand.clone(),
            key: head.key,
            links: head.links,
            changed: head.changed,
            other_paths: 0,
        };
        let modified = fs::metadata(root.join("p.bin"))
            .unwrap()
            .modified()
            .unwrap();
        fs::write(root.join("q.bin"), &data).unwrap();
        fs::File::options()
            .write(true)
            .open(root.join("q.bin"))
            .unwrap()
            .set_modified(modified)
            .unwrap();
        fs::remove_file(root.join("p.bin")).unwrap();
        fs::rename(root.join("q.bin"), root.join("p.bin")).unwrap();

        let mut buffer = vec![0u8; CHUNK];
        let result = read_full(&entry, &mut buffer, &AtomicBool::new(false), |_| {});
        assert!(matches!(result, Err(ReadError::Skip(Skip::Changed))));
    }

    #[test]
    fn rewritten_in_place_with_same_time_is_caught_by_change_time() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("p.bin");
        let data = content(120 * KB, 9, 0);
        fs::write(&path, &data).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let cand = Candidate {
            id: 1,
            path: path.clone(),
            expected: imp::final_dir(tmp.path()).unwrap().join("p.bin"),
            size: data.len() as u64,
            modified: Some(modified),
            attributes: 0,
        };
        let head = read_head(&cand).unwrap();
        let entry = Entry {
            cand,
            key: head.key,
            links: head.links,
            changed: head.changed,
            other_paths: 0,
        };

        // 같은 파일(같은 ID)의 뒷부분을 같은 길이로 덮어쓰고 수정 시각을 되돌린다.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut file = fs::File::options().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(100 * KB as u64)).unwrap();
        file.write_all(&[0xAB; 1024]).unwrap();
        file.set_modified(modified).unwrap();
        drop(file);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);

        let mut buffer = vec![0u8; CHUNK];
        let result = read_full(&entry, &mut buffer, &AtomicBool::new(false), |_| {});
        assert!(matches!(result, Err(ReadError::Skip(Skip::Changed))));
    }

    #[test]
    fn parent_folder_swapped_for_a_junction_is_caught_by_the_final_path() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let data = content(120 * KB, 9, 0);
        fs::create_dir(root.join("a")).unwrap();
        fs::write(root.join("a").join("f.bin"), &data).unwrap();
        fs::write(root.join("b.bin"), &data).unwrap();
        let tree = scan_dir(root);

        // 스캔 뒤: a를 옮기고, 같은 파일(수정 시각까지 같은 복사본)이 든 폴더로 가는 정션을 a 자리에 둔다.
        // 정션은 관리자 권한 없이 만들 수 있다(테스트 임시 폴더 안에서만).
        fs::rename(root.join("a"), root.join("a_old")).unwrap();
        fs::create_dir(root.join("elsewhere")).unwrap();
        fs::copy(
            root.join("a_old").join("f.bin"),
            root.join("elsewhere").join("f.bin"),
        )
        .unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("a"))
            .arg(root.join("elsewhere"))
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok);

        let (_, outcome) = run(&tree, MinSize::Kb100);
        assert!(outcome.groups.is_empty());
        assert_eq!(outcome.skipped.path_changed, 1);
    }

    #[test]
    fn groups_only_inside_protected_folders_are_not_read() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let data = content(120 * KB, 10, 0);
        let other = content(140 * KB, 11, 0);
        fs::create_dir(root.join("win")).unwrap();
        fs::create_dir(root.join("pf")).unwrap();
        // 보호 폴더끼리만: 찾지 않는다.
        fs::write(root.join("win").join("1.bin"), &data).unwrap();
        fs::write(root.join("pf").join("2.bin"), &data).unwrap();
        // 보호 폴더 하나 + 밖 하나: 찾는다.
        fs::write(root.join("pf").join("3.bin"), &other).unwrap();
        fs::write(root.join("4.bin"), &other).unwrap();

        // 실제 앱의 보호 경로는 Known Folder API가 주는 실제 경로(긴 이름)다.
        let real = imp::final_dir(root).unwrap();
        let dirs = SystemDirs {
            windows: Some(real.join("win")),
            program_files: vec![real.join("pf")],
            program_data: None,
        };
        let tree = scan_dir(root);
        let c = candidates(&tree, MinSize::Kb100, &dirs);
        assert_eq!(c.protected_groups, 1);
        let outcome = find(c, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(outcome.groups.len(), 1);
        assert_eq!(outcome.groups[0].size, 140 * KB as u64);
    }

    #[test]
    fn cancel_returns_nothing_and_progress_reaches_both_stages() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        for i in 0..2 {
            fs::write(root.join(format!("{i}.bin")), content(120 * KB, 12, 0)).unwrap();
        }
        let tree = scan_dir(root);

        let cancelled = AtomicBool::new(true);
        let c = candidates(&tree, MinSize::Kb100, &SystemDirs::default());
        assert!(find(c, &cancelled, |_| {}).is_none());

        let mut seen = Vec::new();
        let c = candidates(&tree, MinSize::Kb100, &SystemDirs::default());
        find(c, &AtomicBool::new(false), |p| seen.push(p.clone())).unwrap();
        let last = seen.last().unwrap();
        assert_eq!(last.stage, Stage::Full);
        assert_eq!(last.files_done, last.files_total);
        assert_eq!(last.bytes_done, last.bytes_total);
        assert!(seen.iter().any(|p| p.stage == Stage::Head));
    }

    #[test]
    fn pages_and_rows() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        for i in 0..3 {
            fs::write(root.join(format!("{i}.mp4")), content(120 * KB, 13, 0)).unwrap();
        }
        let (_, outcome) = run(&scan_dir(root), MinSize::Kb100);
        let page = group_page(5, &outcome.groups, 0, 10);
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].file_count, 3);
        assert_eq!(page.items[0].category, "video");
        let files = file_page(5, 0, &outcome.groups[0], 1, 10, &SystemDirs::default());
        assert_eq!(files.total, 3);
        assert_eq!(files.items.len(), 2);
        assert!(!files.items[0].hard_link);
        assert!(group_page(5, &outcome.groups, 1, 10).items.is_empty());
    }
}
