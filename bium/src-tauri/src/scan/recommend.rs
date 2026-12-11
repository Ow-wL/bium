//! 정리 추천(F-REC-1, F-REC-2): 스캔 결과에서 큰 파일과 오래 수정되지 않은 큰 파일을 고른다.
//!
//! 읽기 전용이다. 고르기만 하고 선택 상태나 삭제는 없다(F-REC-5는 v0.5에서 삭제가 붙을 때 적용).
//!
//! 100만 항목 트리에서도 빠르도록 전체를 정렬하지 않는다. 크기 N의 힙(가장 작은 것이 맨 위)에
//! 지금까지의 상위 N개만 두고, 새 파일이 맨 위보다 크면 바꿔 넣는다. 시간 O(n log N), 추가 메모리 O(N).
//! 경로·종류·주의 표시는 마지막에 남은 N개에만 만든다.

use super::category::FileCategory;
use super::system_paths::{SystemDirs, is_within};
use super::{NodeId, NodeKind, ScanTree, is_cloud_not_local};
use crate::delete::BlockReason;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 한 목록의 최대 항목 수. 화면이 더 크게 요청해도 여기서 자른다.
pub const MAX_LIST: u32 = 500;

const FILE_ATTRIBUTE_SYSTEM: u32 = 0x0000_0004;

/// "오래 수정되지 않음"의 기준 기간. 화면은 이 네 값만 보낼 수 있다.
/// 달력 계산(윤년, 달 길이)을 하지 않고 고정 일수로 센다. 화면에도 "약 n개월"로 보여 준다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgePeriod {
    /// 183일
    SixMonths,
    /// 365일
    OneYear,
    /// 730일
    TwoYears,
    /// 1095일
    ThreeYears,
}

impl AgePeriod {
    pub fn days(self) -> u64 {
        match self {
            AgePeriod::SixMonths => 183,
            AgePeriod::OneYear => 365,
            AgePeriod::TwoYears => 730,
            AgePeriod::ThreeYears => 1095,
        }
    }
}

/// 지우기 전에 다시 생각해야 하는 위치나 파일(F-REC-4). 표시만 하며, 표시가 없다고 안전하다는 뜻은 아니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Caution {
    /// Windows 폴더 아래.
    Windows,
    /// Program Files 아래(설치된 프로그램).
    ProgramFiles,
    /// ProgramData 아래(프로그램이 모든 사용자용으로 쓰는 데이터).
    ProgramData,
    /// 시스템 속성 파일(pagefile.sys 등).
    SystemFile,
}

impl Caution {
    pub fn of(path: &Path, attributes: u32, dirs: &SystemDirs) -> Option<Self> {
        if dirs.windows.as_deref().is_some_and(|d| is_within(path, d)) {
            Some(Caution::Windows)
        } else if dirs.program_files.iter().any(|d| is_within(path, d)) {
            Some(Caution::ProgramFiles)
        } else if dirs
            .program_data
            .as_deref()
            .is_some_and(|d| is_within(path, d))
        {
            Some(Caution::ProgramData)
        } else if attributes & FILE_ATTRIBUTE_SYSTEM != 0 {
            Some(Caution::SystemFile)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecFile {
    pub id: NodeId,
    pub name: String,
    /// 표시용: 파일이 있는 폴더의 전체 경로. 화면은 이 경로로 어떤 작업도 요청하지 않는다.
    pub folder: String,
    /// 논리 크기(F-SCAN-3).
    pub size: u64,
    /// 수정 날짜(1970-01-01 UTC부터 밀리초). 읽지 못했으면 `None`.
    pub modified: Option<i64>,
    pub category: &'static str,
    pub caution: Option<Caution>,
    /// "지울 수 없음" 표시(설계 8장). 서비스가 채운다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<BlockReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecList {
    pub scan_id: u64,
    /// 조건에 맞는 파일 전체 수와 크기 합. `items`는 그중 큰 것부터 최대 `limit`개다.
    pub matched_count: u64,
    pub matched_size: u64,
    /// 스캔이 취소됐거나 건너뛴 항목이 있으면 이 목록도 일부만 본 것이다.
    pub partial: bool,
    pub items: Vec<RecFile>,
}

/// 추천 목록에 넣을 수 있는 파일인지. 링크와 클라우드 전용(데이터가 이 PC에 없거나 일부만 있음) 파일은 뺀다.
fn eligible(tree: &ScanTree, id: usize) -> bool {
    let node = &tree.nodes[id];
    tree.is_live(id as NodeId)
        && node.kind == NodeKind::File
        && !is_cloud_not_local(node.attributes)
}

/// 크기 상위 `limit`개(F-REC-1).
pub fn large_files(tree: &ScanTree, scan_id: u64, limit: u32, dirs: &SystemDirs) -> RecList {
    pick(tree, scan_id, limit, dirs, |_| true)
}

/// `now`보다 `period` 이상 전에 수정된 파일 중 `min_size` 이상인 것의 크기 상위 `limit`개(F-REC-2).
/// 수정 날짜가 없거나 `now`보다 뒤인 파일은 넣지 않는다.
pub fn old_files(
    tree: &ScanTree,
    scan_id: u64,
    now: SystemTime,
    period: AgePeriod,
    min_size: u64,
    limit: u32,
    dirs: &SystemDirs,
) -> RecList {
    let cutoff = now.checked_sub(Duration::from_secs(period.days() * 86_400));
    pick(tree, scan_id, limit, dirs, |id| {
        let node = &tree.nodes[id];
        node.size >= min_size
            && match (node.modified, cutoff) {
                (Some(modified), Some(cutoff)) => modified <= cutoff,
                _ => false,
            }
    })
}

fn pick(
    tree: &ScanTree,
    scan_id: u64,
    limit: u32,
    dirs: &SystemDirs,
    matches: impl Fn(usize) -> bool,
) -> RecList {
    let limit = limit.min(MAX_LIST) as usize;
    // 순위 키: 크기가 클수록, 같으면 ID가 작을수록 앞. Reverse로 감싸 힙의 맨 위가 "가장 뒤 순위"가 된다.
    let mut heap: BinaryHeap<Reverse<(u64, Reverse<NodeId>)>> =
        BinaryHeap::with_capacity(limit + 1);
    let (mut matched_count, mut matched_size) = (0u64, 0u64);

    for id in 0..tree.nodes.len() {
        if !eligible(tree, id) || !matches(id) {
            continue;
        }
        let size = tree.nodes[id].size;
        matched_count += 1;
        matched_size += size;
        if limit == 0 {
            continue;
        }
        let key = (size, Reverse(id as NodeId));
        if heap.len() < limit {
            heap.push(Reverse(key));
        } else if heap.peek().is_some_and(|Reverse(worst)| key > *worst) {
            heap.pop();
            heap.push(Reverse(key));
        }
    }

    // into_sorted_vec: 오름차순. Reverse 키라서 "가장 앞 순위"부터 나온다.
    let items = heap
        .into_sorted_vec()
        .into_iter()
        .map(|Reverse((_, Reverse(id)))| rec_file(tree, id, dirs))
        .collect();

    RecList {
        scan_id,
        matched_count,
        matched_size,
        partial: tree.is_partial(),
        items,
    }
}

fn rec_file(tree: &ScanTree, id: NodeId, dirs: &SystemDirs) -> RecFile {
    let node = &tree.nodes[id as usize];
    let path = tree.path_of(id).unwrap_or_default();
    let folder = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    RecFile {
        id,
        name: node.name.to_string_lossy().into_owned(),
        folder,
        size: node.size,
        modified: node.modified.and_then(epoch_millis),
        category: FileCategory::of(&node.name).as_str(),
        caution: Caution::of(&path, node.attributes, dirs),
        block: None,
    }
}

fn epoch_millis(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).ok(),
        // 1970년 이전 날짜(드물지만 가능).
        Err(before) => i64::try_from(before.duration().as_millis())
            .ok()
            .map(|ms| -ms),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::scan;
    use std::fs::{self, File};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use tempfile::TempDir;

    fn write(path: PathBuf, len: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        File::create(&path).unwrap().set_len(len).unwrap();
    }

    fn set_modified(path: PathBuf, time: SystemTime) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    fn names(list: &RecList) -> Vec<&str> {
        list.items.iter().map(|f| f.name.as_str()).collect()
    }

    /// root/{a.mp4 500, b.zip 300, sub/c.txt 300, sub/d.bin 100, sub/e 0}
    fn sample() -> (TempDir, ScanTree) {
        let tmp = TempDir::new().unwrap();
        write(tmp.path().join("a.mp4"), 500);
        write(tmp.path().join("b.zip"), 300);
        write(tmp.path().join("sub").join("c.txt"), 300);
        write(tmp.path().join("sub").join("d.bin"), 100);
        write(tmp.path().join("sub").join("e"), 0);
        let tree = scan(tmp.path(), &AtomicBool::new(false), |_| {}).unwrap();
        (tmp, tree)
    }

    #[test]
    fn large_files_are_biggest_first_with_stable_ties() {
        let (tmp, tree) = sample();
        let dirs = SystemDirs::default();
        let list = large_files(&tree, 7, 3, &dirs);
        assert_eq!(list.scan_id, 7);
        assert_eq!(list.matched_count, 5);
        assert_eq!(list.matched_size, 1200);
        assert_eq!(list.items.len(), 3);
        assert_eq!(list.items[0].name, "a.mp4");
        assert_eq!(list.items[0].category, "video");
        assert_eq!(list.items[0].folder, tmp.path().to_string_lossy());
        // 같은 크기(300)는 ID가 작은 것이 먼저다. 두 번 불러도 순서가 같다.
        let tie: Vec<_> = list.items[1..].iter().map(|f| f.id).collect();
        assert!(tie[0] < tie[1]);
        assert_eq!(names(&large_files(&tree, 7, 3, &dirs)), names(&list));
        assert!(!list.partial);
    }

    #[test]
    fn limit_is_capped_and_zero_still_counts() {
        let (_tmp, tree) = sample();
        let dirs = SystemDirs::default();
        let none = large_files(&tree, 1, 0, &dirs);
        assert!(none.items.is_empty());
        assert_eq!(none.matched_count, 5);
        assert_eq!(large_files(&tree, 1, u32::MAX, &dirs).items.len(), 5);
    }

    #[test]
    fn old_files_use_modified_date_and_min_size() {
        let (tmp, tree0) = sample();
        drop(tree0);
        let now = SystemTime::now();
        let day = Duration::from_secs(86_400);
        // a.mp4: 400일 전, b.zip: 200일 전, c.txt: 400일 전(크기 기준 미달용), d.bin: 미래
        set_modified(tmp.path().join("a.mp4"), now - day * 400);
        set_modified(tmp.path().join("b.zip"), now - day * 200);
        set_modified(tmp.path().join("sub").join("c.txt"), now - day * 400);
        set_modified(tmp.path().join("sub").join("d.bin"), now + day * 30);
        let tree = scan(tmp.path(), &AtomicBool::new(false), |_| {}).unwrap();
        let dirs = SystemDirs::default();

        let year = old_files(&tree, 1, now, AgePeriod::OneYear, 300, 10, &dirs);
        assert_eq!(names(&year), ["a.mp4", "c.txt"]);
        assert_eq!(year.matched_size, 800);

        let half = old_files(&tree, 1, now, AgePeriod::SixMonths, 300, 10, &dirs);
        assert_eq!(names(&half), ["a.mp4", "b.zip", "c.txt"]);

        // 최소 크기를 올리면 c.txt(300)가 빠진다. 미래 날짜인 d.bin은 기준과 상관없이 빠진다.
        let big = old_files(&tree, 1, now, AgePeriod::SixMonths, 301, 10, &dirs);
        assert_eq!(names(&big), ["a.mp4"]);
        let all = old_files(&tree, 1, now, AgePeriod::SixMonths, 0, 10, &dirs);
        assert!(!names(&all).contains(&"d.bin"));
        assert!(all.items.iter().all(|f| f.modified.is_some()));
    }

    #[test]
    fn caution_is_by_component_and_order() {
        let dirs = SystemDirs {
            windows: Some(PathBuf::from(r"C:\Windows")),
            program_files: vec![
                PathBuf::from(r"C:\Program Files"),
                PathBuf::from(r"C:\Program Files (x86)"),
            ],
            program_data: Some(PathBuf::from(r"C:\ProgramData")),
        };
        let at = |p: &str, attr| Caution::of(Path::new(p), attr, &dirs);
        assert_eq!(at(r"c:\windows\temp\x.log", 0), Some(Caution::Windows));
        assert_eq!(at(r"C:\WindowsBackup\x", 0), None);
        assert_eq!(
            at(r"C:\Program Files (x86)\App\a.exe", 0),
            Some(Caution::ProgramFiles)
        );
        assert_eq!(at(r"C:\ProgramData\x", 0), Some(Caution::ProgramData));
        assert_eq!(
            at(r"C:\pagefile.sys", FILE_ATTRIBUTE_SYSTEM),
            Some(Caution::SystemFile)
        );
        // 폴더 기준이 속성보다 앞선다.
        assert_eq!(
            at(r"C:\Windows\x.sys", FILE_ATTRIBUTE_SYSTEM),
            Some(Caution::Windows)
        );
        assert_eq!(at(r"D:\Videos\a.mp4", 0), None);
    }

    #[test]
    fn age_periods_parse_from_screen_values() {
        let p: AgePeriod = serde_json::from_str("\"twoYears\"").unwrap();
        assert_eq!(p.days(), 730);
        assert!(serde_json::from_str::<AgePeriod>("\"tenYears\"").is_err());
    }
}
