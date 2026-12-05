//! 폴더 스캔(F-SCAN-1 ~ 7). 읽기 전용이며 파일을 바꾸거나 지우지 않는다.
//!
//! 순회는 walkdir 대신 표준 라이브러리 `read_dir`로 직접 한다.
//! 폴더에 들어가기 *전에* 그 폴더가 링크인지, 내려받아지지 않은 클라우드 폴더인지 보고
//! 들어갈지 정해야 하는데, walkdir은 판단할 기회를 주기 전에 폴더를 먼저 연다.

pub mod service;
mod tree;
pub mod view;

#[cfg(test)]
mod tests;

pub use tree::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 진행 상황을 화면에 보내는 최소 간격. 너무 자주 보내면 화면이 느려진다.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// 시간 확인(진행 보고)을 몇 항목마다 할지.
const PROGRESS_CHECK_EVERY: u32 = 256;

// Windows 파일 속성 값. 출처: Microsoft "File Attribute Constants".
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
/// 폴더 목록을 읽을 때 붙는 값이면 "열면 클라우드에서 내용을 가져온다"는 뜻이다.
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// 데이터가 이 PC에 없거나 일부만 있어서, 읽으면 클라우드에서 가져올 수 있는 항목인지(F-SCAN-7).
pub fn is_cloud_not_local(attributes: u32) -> bool {
    attributes
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

#[cfg(windows)]
fn file_attributes(metadata: &fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes()
}

#[cfg(not(windows))]
fn file_attributes(_metadata: &fs::Metadata) -> u32 {
    0
}

/// `root` 아래를 모두 훑어 폴더별 크기와 파일 수를 계산한다.
///
/// - `cancel`: 다른 스레드에서 `true`로 바꾸면 곧 멈추고 그때까지의 결과를 돌려준다.
/// - `on_progress`: 진행 상황 콜백. 최대 `PROGRESS_INTERVAL`마다 한 번 불린다.
///
/// 시작 자체가 불가능하면 `Err`, 시작한 뒤의 문제(접근 거부 등)는 결과의 `skipped`에 기록한다.
pub fn scan(
    root: &Path,
    cancel: &AtomicBool,
    on_progress: impl FnMut(&ScanProgress),
) -> Result<ScanTree, ScanError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ScanError::Cancelled);
    }

    // symlink_metadata: 링크를 따라가지 않고 링크 자체의 정보를 읽는다.
    let metadata = fs::symlink_metadata(root).map_err(|err| ScanError::from_io(&err))?;
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        return Err(ScanError::RootIsLink);
    }
    if !file_type.is_dir() {
        return Err(ScanError::NotADirectory);
    }
    let attributes = file_attributes(&metadata);
    if is_cloud_not_local(attributes) {
        return Err(ScanError::RootIsCloudOnly);
    }
    // 루트를 열 수 없으면 결과가 아무 의미가 없으므로 시작 실패로 본다.
    let root_entries = fs::read_dir(root).map_err(|err| ScanError::from_io(&err))?;

    let tree = ScanTree {
        root_path: root.to_path_buf(),
        nodes: vec![Node {
            name: Box::default(),
            parent: None,
            kind: NodeKind::Dir,
            size: 0,
            file_count: 0,
            modified: metadata.modified().ok(),
            attributes,
            incomplete: false,
        }],
        skipped: Vec::new(),
        cancelled: false,
        child_offsets: Vec::new(),
        child_ids: Vec::new(),
    };

    let mut scanner = Scanner {
        tree,
        cancel,
        on_progress,
        pending: Vec::new(),
        files_scanned: 0,
        since_progress_check: 0,
        last_progress: None,
    };
    scanner.run(root_entries);
    Ok(scanner.finish())
}

/// 스캔 한 번의 진행 상태. `scan` 함수 안에서만 쓴다.
struct Scanner<'a, F: FnMut(&ScanProgress)> {
    tree: ScanTree,
    cancel: &'a AtomicBool,
    on_progress: F,
    /// 아직 읽지 않은 폴더 (노드 ID, 전체 경로). 스택이라 깊이 우선으로 돈다.
    pending: Vec<(NodeId, PathBuf)>,
    files_scanned: u64,
    since_progress_check: u32,
    /// 마지막으로 진행을 보고한 시각. `None`이면 아직 보고하지 않았다(첫 확인 때 바로 보고).
    last_progress: Option<Instant>,
}

impl<F: FnMut(&ScanProgress)> Scanner<'_, F> {
    fn run(&mut self, root_entries: fs::ReadDir) {
        let root_path = self.tree.root_path.clone();
        if !self.read_entries(ROOT_ID, &root_path, root_entries) {
            return;
        }

        while let Some((dir_id, dir_path)) = self.pending.pop() {
            // 빈 폴더가 이어지면 항목 단위 확인(should_stop)이 불리지 않으므로 폴더마다 한 번 더 본다.
            if self.is_cancelled() {
                self.mark_incomplete(dir_id);
                return;
            }
            match fs::read_dir(&dir_path) {
                Ok(entries) => {
                    if !self.read_entries(dir_id, &dir_path, entries) {
                        return;
                    }
                }
                Err(err) => self.skip(dir_id, dir_path, SkipReason::from_io(&err)),
            }
        }
    }

    /// 폴더 하나의 항목을 모두 기록한다. 취소되면 `false`를 돌려준다.
    fn read_entries(&mut self, dir_id: NodeId, dir_path: &Path, entries: fs::ReadDir) -> bool {
        for entry in entries {
            if self.should_stop(dir_path) {
                self.mark_incomplete(dir_id);
                return false;
            }

            // 항목 하나를 읽다 실패해도 폴더 전체를 포기하지 않고 기록한 뒤 다음으로 넘어간다.
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    self.skip(dir_id, dir_path.to_path_buf(), SkipReason::from_io(&err));
                    continue;
                }
            };
            // Windows에서 DirEntry의 metadata와 file_type은 폴더 목록을 읽을 때 받은 정보라
            // 파일을 따로 열지 않는다. 그래서 클라우드 파일도 내려받지 않는다.
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(err) => {
                    self.skip(dir_id, entry.path(), SkipReason::from_io(&err));
                    continue;
                }
            };
            let file_type = metadata.file_type();
            let attributes = file_attributes(&metadata);

            // is_symlink는 Windows에서 심볼릭 링크와 정션 모두에 참이다.
            let kind = if file_type.is_symlink() {
                NodeKind::Link
            } else if file_type.is_dir() {
                NodeKind::Dir
            } else {
                NodeKind::File
            };

            let id = self.push_node(Node {
                name: entry.file_name().into_boxed_os_str(),
                parent: Some(dir_id),
                kind,
                size: if kind == NodeKind::File {
                    metadata.len()
                } else {
                    0
                },
                file_count: if kind == NodeKind::File { 1 } else { 0 },
                modified: metadata.modified().ok(),
                attributes,
                incomplete: false,
            });

            match kind {
                NodeKind::File => self.files_scanned += 1,
                NodeKind::Dir if is_cloud_not_local(attributes) => {
                    self.skip(id, entry.path(), SkipReason::CloudNotLocal);
                }
                NodeKind::Dir => self.pending.push((id, entry.path())),
                NodeKind::Link => {}
            }
        }
        true
    }

    fn push_node(&mut self, node: Node) -> NodeId {
        let id = NodeId::try_from(self.tree.nodes.len())
            .expect("스캔 항목이 u32 범위(약 42억 개)를 넘었습니다");
        self.tree.nodes.push(node);
        id
    }

    fn skip(&mut self, dir_id: NodeId, path: PathBuf, reason: SkipReason) {
        self.mark_incomplete(dir_id);
        self.tree.skipped.push(SkippedEntry { path, reason });
    }

    fn mark_incomplete(&mut self, id: NodeId) {
        self.tree.nodes[id as usize].incomplete = true;
    }

    fn is_cancelled(&mut self) -> bool {
        // Relaxed: 다른 데이터와의 순서는 필요 없고 "언젠가 true가 보이면" 충분하다.
        if self.cancel.load(Ordering::Relaxed) {
            self.tree.cancelled = true;
        }
        self.tree.cancelled
    }

    /// 취소 여부를 확인하고, 때가 되면 진행 상황을 보고한다.
    fn should_stop(&mut self, current_dir: &Path) -> bool {
        if self.is_cancelled() {
            return true;
        }

        self.since_progress_check += 1;
        if self.since_progress_check >= PROGRESS_CHECK_EVERY {
            self.since_progress_check = 0;
            let due = self
                .last_progress
                .is_none_or(|last| last.elapsed() >= PROGRESS_INTERVAL);
            if due {
                self.last_progress = Some(Instant::now());
                (self.on_progress)(&ScanProgress {
                    files_scanned: self.files_scanned,
                    current_dir: current_dir.to_path_buf(),
                });
            }
        }
        false
    }

    fn finish(mut self) -> ScanTree {
        // 취소로 읽지 못한 폴더도 "끝까지 읽지 못함"으로 표시한다.
        for (id, _) in std::mem::take(&mut self.pending) {
            self.mark_incomplete(id);
        }
        // 순회는 취소할 수 있지만, 이미 읽은 결과의 집계와 색인은 끝까지 마무리한다.
        self.tree.aggregate();
        self.tree.build_child_index();
        self.tree
    }
}
