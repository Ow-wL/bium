//! 스캔 결과 자료구조.
//!
//! 모든 항목(폴더, 파일, 링크)을 하나의 `Vec<Node>`에 평평하게 담고,
//! 각 노드는 부모의 위치(인덱스)만 기억한다. 이 인덱스가 화면과 주고받는 항목 ID다.
//! 노드는 부모를 먼저 넣고 자식을 나중에 넣으므로, 자식의 ID는 항상 부모보다 크다.

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::SystemTime;

/// 스캔 결과 안에서 항목을 가리키는 번호. `ScanTree::nodes`의 인덱스다.
///
/// 한 번의 스캔 결과 안에서만 의미가 있다. 다시 스캔하면 같은 번호가 다른 항목을 가리킬 수 있으므로,
/// 화면과 주고받을 때는 7단계에서 스캔 번호(scan_id)를 함께 붙인다.
pub type NodeId = u32;

/// 루트 노드의 ID. 루트는 항상 맨 처음에 들어간다.
pub const ROOT_ID: NodeId = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Dir,
    File,
    /// 심볼릭 링크와 정션. 따라가지 않으며 크기는 0으로 센다(F-SCAN-4).
    Link,
}

#[derive(Debug)]
pub struct Node {
    /// 파일 이름. Windows 이름을 손실 없이 보관하기 위해 `String`이 아니라 `OsStr`를 쓴다.
    /// 루트 노드는 이름 대신 `ScanTree::root_path`를 쓰므로 빈 값이다.
    pub name: Box<OsStr>,
    /// 부모 노드. 루트만 `None`이다.
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
    /// 파일은 논리 크기(바이트), 폴더는 하위 전체 파일의 논리 크기 합계, 링크는 0.
    pub size: u64,
    /// 하위 전체 파일 수. 파일은 1, 링크는 0, 폴더는 하위 합계.
    pub file_count: u64,
    /// 오래된 파일 추천(v0.3)과 삭제 직전 재확인(v0.5)에서 쓴다.
    #[allow(dead_code)]
    pub modified: Option<SystemTime>,
    /// Windows 파일 속성 원값(FILE_ATTRIBUTE_*). 클라우드 파일 판별 등에 쓴다.
    pub attributes: u32,
    /// 이 폴더의 내용을 끝까지 읽지 못했다(접근 거부, 클라우드 전용 폴더, 취소 등).
    /// 크기가 0이어도 "빈 폴더"와 구분하기 위해 둔다.
    pub incomplete: bool,
}

/// 끝까지 읽지 못하고 건너뛴 항목과 그 이유(F-SCAN-5).
#[derive(Debug, Clone)]
pub struct SkippedEntry {
    pub path: PathBuf,
    pub reason: SkipReason,
}

/// 건너뛴 이유. 화면에서 번역할 수 있도록 문장 대신 종류만 담는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    AccessDenied,
    /// 스캔 도중 사라진 항목.
    NotFound,
    /// 내용이 내려받아져 있지 않은 클라우드 폴더. 열면 내려받기가 일어날 수 있어 들어가지 않는다(F-SCAN-7).
    CloudNotLocal,
    /// 그 밖의 오류. Windows 오류 코드가 있으면 담는다.
    Other(Option<i32>),
}

#[derive(Debug)]
pub struct ScanTree {
    /// 사용자가 고른 스캔 시작 경로.
    pub root_path: PathBuf,
    pub nodes: Vec<Node>,
    pub skipped: Vec<SkippedEntry>,
    /// 사용자가 중간에 취소했다.
    pub cancelled: bool,
    /// 부모별 자식 색인(CSR 형식). 부모 p의 자식은 `child_ids[child_offsets[p]..child_offsets[p + 1]]`.
    /// 스캔이 끝난 뒤 `build_child_index`가 채운다. 그 전에는 비어 있다.
    pub(super) child_offsets: Vec<u32>,
    pub(super) child_ids: Vec<NodeId>,
    /// 휴지통으로 보내 결과에서 뺀 파일(v0.5). 노드 ID는 다시 쓰지 않고 "없음"으로만 다룬다.
    pub(super) removed: HashSet<NodeId>,
    /// 뺀 파일이 하나라도 있으면: 부모별 "살아 있는 자식 구간"의 끝(절대 위치). 구간 안에서 뺀 자식은 뒤쪽으로
    /// 옮기고 이 값을 줄인다. 비어 있으면 모든 자식이 살아 있다(처음 뺄 때 만든다).
    pub(super) child_live_end: Vec<u32>,
}

impl ScanTree {
    pub fn root(&self) -> &Node {
        &self.nodes[ROOT_ID as usize]
    }

    /// ID로 노드를 찾는다. 휴지통으로 보내 뺀 노드는 `None`이다(설계 7.2: ID 직접 조회도 "없음").
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        if self.removed.contains(&id) {
            return None;
        }
        self.nodes.get(id as usize)
    }

    /// 결과에 남아 있는 노드인지. 노드 배열을 직접 훑는 곳(추천, 중복 후보)은 이것으로 거른다.
    pub fn is_live(&self, id: NodeId) -> bool {
        (id as usize) < self.nodes.len() && !self.removed.contains(&id)
    }

    /// 휴지통으로 보낸 파일들을 결과에서 뺀다(설계 7.2). 파일만 받고, 이미 뺐거나 파일이 아니면 건너뛴다.
    /// 조상들의 크기·파일 수에서 트리에 기록돼 있던 그 파일의 값을 한 번만 빼고, 값이 바뀐 노드가 든
    /// 부모 구간의 살아 있는 부분을 다시 정렬한다. 실제로 뺀 수를 돌려준다.
    pub fn exclude_files(&mut self, ids: &[NodeId]) -> usize {
        if self.child_live_end.is_empty() {
            self.child_live_end = self.child_offsets.get(1..).unwrap_or_default().to_vec();
        }
        let mut resort: BTreeSet<NodeId> = BTreeSet::new();
        let mut count = 0;
        for &id in ids {
            let Some(node) = self.node(id) else { continue };
            let (NodeKind::File, Some(parent)) = (node.kind, node.parent) else {
                continue;
            };
            let (size, files) = (node.size, node.file_count);
            let p = parent as usize;
            let (Some(&start), Some(&end)) =
                (self.child_offsets.get(p), self.child_live_end.get(p))
            else {
                continue;
            };
            let (start, end) = (start as usize, end as usize);
            let Some(pos) = self.child_ids[start..end].iter().position(|&c| c == id) else {
                continue;
            };
            // 살아 있는 구간의 마지막 칸과 바꾸고 구간을 하나 줄인다. 순서는 아래에서 다시 맞춘다.
            self.child_ids.swap(start + pos, end - 1);
            self.child_live_end[p] -= 1;
            self.removed.insert(id);
            count += 1;
            resort.insert(parent);
            let mut ancestor = Some(parent);
            while let Some(a) = ancestor {
                let node = &mut self.nodes[a as usize];
                node.size = node.size.saturating_sub(size);
                node.file_count = node.file_count.saturating_sub(files);
                ancestor = node.parent;
                if let Some(up) = ancestor {
                    resort.insert(up);
                }
            }
        }
        // 구성원은 그대로라 제자리 정렬이면 된다.
        let mut ids_buf = std::mem::take(&mut self.child_ids);
        for parent in resort {
            let p = parent as usize;
            let range = self.child_offsets[p] as usize..self.child_live_end[p] as usize;
            ids_buf[range].sort_unstable_by(|&a, &b| self.child_order(a, b));
        }
        self.child_ids = ids_buf;
        count
    }

    /// 건너뛴 항목이 있거나 취소된 결과는 "부분 결과"다(F-SCAN-5).
    pub fn is_partial(&self) -> bool {
        self.cancelled || !self.skipped.is_empty()
    }

    /// 노드의 전체 경로를 부모를 따라 올라가며 만든다.
    /// 경로를 노드마다 저장하지 않는 대신 필요할 때 계산한다(메모리 절약).
    /// 파일 탐색기에서 열기(v0.2)와 삭제(v0.5)에서 ID를 실제 경로로 바꿀 때 쓴다.
    #[allow(dead_code)]
    pub fn path_of(&self, id: NodeId) -> Option<PathBuf> {
        let mut names: Vec<&OsStr> = Vec::new();
        let mut current = self.node(id)?;
        while let Some(parent) = current.parent {
            names.push(&current.name);
            current = self.node(parent)?;
        }
        let mut path = self.root_path.clone();
        for name in names.iter().rev() {
            path.push(name);
        }
        Some(path)
    }

    /// `parent`의 바로 아래 항목들. 크기가 큰 순서이고, 크기가 같으면 이름순, 그다음 ID순이다(F-SCAN-3).
    /// 색인에서 잘라 주므로 호출할 때마다 정렬하지 않는다. 없는 ID나 자식이 없으면 빈 조각.
    /// 휴지통으로 보내 뺀 자식은 들어 있지 않다.
    pub fn children(&self, parent: NodeId) -> &[NodeId] {
        let p = parent as usize;
        let end = if self.child_live_end.is_empty() {
            self.child_offsets.get(p + 1)
        } else {
            self.child_live_end.get(p)
        };
        match (self.child_offsets.get(p), end) {
            (Some(&start), Some(&end)) => &self.child_ids[start as usize..end as usize],
            _ => &[],
        }
    }

    /// 루트부터 `id`까지의 노드 ID(양 끝 포함). 화면 상단의 경로 표시에 쓴다.
    pub fn ancestors_and_self(&self, id: NodeId) -> Vec<NodeId> {
        let mut chain = vec![id];
        let mut current = id;
        while let Some(parent) = self.node(current).and_then(|n| n.parent) {
            chain.push(parent);
            current = parent;
        }
        chain.reverse();
        chain
    }

    /// 자식 목록의 순서: 크기 내림차순 → 이름 오름차순 → ID 오름차순.
    /// 마지막 기준까지 두어 같은 결과에서는 순서가 항상 같다. 색인 정렬과 행 위치 찾기(`child_row`)가 함께 쓴다.
    pub(super) fn child_order(&self, a: NodeId, b: NodeId) -> std::cmp::Ordering {
        let (node_a, node_b) = (&self.nodes[a as usize], &self.nodes[b as usize]);
        node_b
            .size
            .cmp(&node_a.size)
            .then_with(|| node_a.name.cmp(&node_b.name))
            .then(a.cmp(&b))
    }

    /// `folder` 바로 아래 항목 중 `id`(또는 `id`를 품은 조상)의 위치와 그 항목의 ID. 목록의 행 번호와 같다.
    /// `id`가 `folder` 자신이거나 `folder` 아래에 없으면 `None`.
    /// 자식 구간이 정렬돼 있으므로 이진 탐색으로 찾는다(넓은 폴더에서도 빠르다).
    pub fn child_row(&self, folder: NodeId, id: NodeId) -> Option<(u32, NodeId)> {
        let chain = self.ancestors_and_self(id);
        let pos = chain.iter().position(|&n| n == folder)?;
        let child = *chain.get(pos + 1)?;
        let row = self
            .children(folder)
            .binary_search_by(|&probe| self.child_order(probe, child))
            .ok()?;
        Some((row as u32, child))
    }

    /// 부모별 자식 색인을 만든다. 집계(`aggregate`)로 폴더 크기가 확정된 뒤에 부른다.
    ///
    /// 부모마다 Vec을 따로 두는 대신, 모든 자식 ID를 한 배열에 부모 순서대로 모으고
    /// 각 부모의 시작 위치만 기억한다(CSR 형식). 100만 노드 기준 약 8 MB.
    pub(super) fn build_child_index(&mut self) {
        let n = self.nodes.len();

        // 1) 부모별 자식 수를 세고, 2) 누적합으로 각 부모 구간의 시작 위치를 만든다.
        let mut offsets = vec![0u32; n + 1];
        for node in &self.nodes {
            if let Some(parent) = node.parent {
                offsets[parent as usize + 1] += 1;
            }
        }
        for i in 0..n {
            offsets[i + 1] += offsets[i];
        }

        // 3) 각 자식을 부모 구간의 다음 빈 칸에 넣는다.
        let mut next_slot: Vec<u32> = offsets[..n].to_vec();
        let mut ids: Vec<NodeId> = vec![0; offsets[n] as usize];
        for (index, node) in self.nodes.iter().enumerate() {
            if let Some(parent) = node.parent {
                let slot = &mut next_slot[parent as usize];
                ids[*slot as usize] = index as NodeId;
                *slot += 1;
            }
        }

        // 4) 구간마다 `child_order` 순서(크기 내림차순 → 이름 → ID)로 정렬한다.
        for parent in 0..n {
            let range = offsets[parent] as usize..offsets[parent + 1] as usize;
            ids[range].sort_unstable_by(|&a, &b| self.child_order(a, b));
        }

        self.child_offsets = offsets;
        self.child_ids = ids;
    }

    /// 파일 크기와 파일 수를 부모 폴더로 올려 더한다.
    /// 자식이 항상 부모보다 뒤에 있으므로 뒤에서부터 한 번만 돌면 된다(O(n)).
    /// 하위에 끝까지 읽지 못한 폴더가 있으면 상위 폴더도 "끝까지 읽지 못함"이 된다.
    pub(super) fn aggregate(&mut self) {
        for index in (1..self.nodes.len()).rev() {
            let node = &self.nodes[index];
            let (size, file_count, incomplete, parent) =
                (node.size, node.file_count, node.incomplete, node.parent);
            if let Some(parent) = parent {
                let parent = &mut self.nodes[parent as usize];
                parent.size += size;
                parent.file_count += file_count;
                parent.incomplete |= incomplete;
            }
        }
    }
}

/// 스캔 중 화면에 보낼 진행 상황(F-SCAN-2).
#[derive(Debug, Clone)]
pub struct ScanProgress {
    /// 지금까지 기록한 파일 수.
    pub files_scanned: u64,
    /// 지금까지 기록한 파일 크기의 합(논리 크기). 진행률 어림에 쓴다.
    pub bytes_scanned: u64,
    /// 지금 읽고 있는 폴더.
    pub current_dir: PathBuf,
}

/// 스캔을 시작조차 못 한 경우의 오류. 시작한 뒤의 문제는 `SkippedEntry`로 기록한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    /// 시작하기 전에 취소됐다.
    Cancelled,
    NotFound,
    NotADirectory,
    /// 스캔 시작 경로가 심볼릭 링크나 정션이다(F-SCAN-4).
    RootIsLink,
    /// 스캔 시작 경로가 내려받아져 있지 않은 클라우드 폴더다(F-SCAN-7).
    RootIsCloudOnly,
    AccessDenied,
    Other(Option<i32>),
}

impl ScanError {
    pub(super) fn from_io(err: &std::io::Error) -> Self {
        match SkipReason::from_io(err) {
            SkipReason::AccessDenied => ScanError::AccessDenied,
            SkipReason::NotFound => ScanError::NotFound,
            SkipReason::CloudNotLocal => ScanError::RootIsCloudOnly,
            SkipReason::Other(code) => ScanError::Other(code),
        }
    }
}

impl SkipReason {
    pub(super) fn from_io(err: &std::io::Error) -> Self {
        match err.kind() {
            std::io::ErrorKind::PermissionDenied => SkipReason::AccessDenied,
            std::io::ErrorKind::NotFound => SkipReason::NotFound,
            _ => SkipReason::Other(err.raw_os_error()),
        }
    }
}
