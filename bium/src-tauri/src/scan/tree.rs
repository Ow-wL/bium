//! 스캔 결과 자료구조.
//!
//! 모든 항목(폴더, 파일, 링크)을 하나의 `Vec<Node>`에 평평하게 담고,
//! 각 노드는 부모의 위치(인덱스)만 기억한다. 이 인덱스가 화면과 주고받는 항목 ID다.
//! 노드는 부모를 먼저 넣고 자식을 나중에 넣으므로, 자식의 ID는 항상 부모보다 크다.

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
}

impl ScanTree {
    pub fn root(&self) -> &Node {
        &self.nodes[ROOT_ID as usize]
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id as usize)
    }

    /// 건너뛴 항목이 있거나 취소된 결과는 "부분 결과"다(F-SCAN-5).
    pub fn is_partial(&self) -> bool {
        self.cancelled || !self.skipped.is_empty()
    }

    /// 노드의 전체 경로를 부모를 따라 올라가며 만든다.
    /// 경로를 노드마다 저장하지 않는 대신 필요할 때 계산한다(메모리 절약).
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

    /// `parent`의 바로 아래 항목들을 크기가 큰 순서로 돌려준다(F-SCAN-3).
    ///
    /// 지금은 전체 노드를 훑는다(O(n)). 화면의 목록·트리맵에서 자주 부르게 되면
    /// 부모별 자식 목록 색인을 만든다(PROGRESS.md 참고).
    pub fn children_by_size(&self, parent: NodeId) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = self
            .nodes
            .iter()
            .enumerate()
            // 자식은 부모보다 뒤에만 있으므로 부모 다음부터 찾는다.
            .skip(parent as usize + 1)
            .filter(|(_, node)| node.parent == Some(parent))
            .map(|(index, _)| index as NodeId)
            .collect();
        ids.sort_by(|&a, &b| {
            self.nodes[b as usize]
                .size
                .cmp(&self.nodes[a as usize].size)
        });
        ids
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
