//! 폴더 스캔(F-SCAN-1 ~ 7). 읽기 전용이며 파일을 바꾸거나 지우지 않는다.
//!
//! 순회는 walkdir 대신 표준 라이브러리 `read_dir`로 직접 한다.
//! 폴더에 들어가기 *전에* 그 폴더가 링크인지, 내려받아지지 않은 클라우드 폴더인지 보고
//! 들어갈지 정해야 하는데, walkdir은 판단할 기회를 주기 전에 폴더를 먼저 연다.

#[cfg(feature = "bench")]
pub mod bench;
pub mod category;
pub mod duplicates;
pub mod locations;
pub mod recommend;
pub mod reveal;
pub mod service;
pub mod system_paths;
mod tree;
pub mod treemap;
pub mod view;
pub mod volume;
mod worker;

#[cfg(test)]
mod tests;

pub use tree::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use worker::{Batch, CloseOnDrop, DirEnd, Item, WorkQueue};

/// 진행 상황을 화면에 보내는 최소 간격. 너무 자주 보내면 화면이 느려진다.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// 시간 확인(진행 보고)을 몇 항목마다 할지.
const PROGRESS_CHECK_EVERY: u32 = 256;
/// 폴더를 읽는 작업자 스레드의 최대 수.
/// 측정(docs/PROGRESS.md "성능 측정")에서 8개일 때 약 3배 빨라졌고, 그 이상은 이득이 거의 없었다.
const MAX_WORKERS: usize = 8;

/// 작업자 수: CPU 논리 코어 수와 `MAX_WORKERS` 중 작은 값.
fn default_workers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, MAX_WORKERS)
}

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
    scan_with_workers(root, cancel, on_progress, default_workers())
}

/// `scan`과 같고 작업자 수만 정할 수 있다(테스트와 측정용).
fn scan_with_workers(
    root: &Path,
    cancel: &AtomicBool,
    on_progress: impl FnMut(&ScanProgress),
    workers: usize,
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
        removed: Default::default(),
        child_live_end: Vec::new(),
    };

    let mut scanner = Scanner::new(tree, cancel, on_progress);
    scanner.run(root_entries, workers.max(1));
    Ok(scanner.finish())
}

/// 스캔 한 번의 진행 상태. 트리를 만드는 "빌더"로, 스캔을 부른 스레드에서 돈다.
/// 폴더 읽기는 작업자 스레드(`worker` 모듈)가 하고, 노드 추가·ID 부여·진행 보고·취소 판단은 여기서만 한다.
struct Scanner<'a, F: FnMut(&ScanProgress)> {
    tree: ScanTree,
    cancel: &'a AtomicBool,
    on_progress: F,
    /// 큐에 넣었지만 아직 마지막 결과(`end`)를 반영하지 않은 폴더 수. 0이 되면 스캔이 끝난다.
    /// 종료 판단을 빌더 한 곳이 이 값으로만 하므로, "큐가 잠깐 비었다"를 끝으로 오해하지 않는다.
    outstanding: usize,
    /// 취소를 처리했는지. 이후에 도착한 결과는 반영하지 않는다.
    stopped: bool,
    files_scanned: u64,
    bytes_scanned: u64,
    since_progress_check: u32,
    /// 마지막으로 진행을 보고한 시각. `None`이면 아직 보고하지 않았다(첫 확인 때 바로 보고).
    last_progress: Option<Instant>,
}

impl<'a, F: FnMut(&ScanProgress)> Scanner<'a, F> {
    fn new(tree: ScanTree, cancel: &'a AtomicBool, on_progress: F) -> Self {
        Scanner {
            tree,
            cancel,
            on_progress,
            outstanding: 0,
            stopped: false,
            files_scanned: 0,
            bytes_scanned: 0,
            since_progress_check: 0,
            last_progress: None,
        }
    }

    fn run(&mut self, root_entries: fs::ReadDir, workers: usize) {
        // 루트는 이미 열어 둔 핸들로 빌더가 직접 읽는다.
        let root_path = self.tree.root_path.clone();
        let mut discovered = Vec::new();
        for entry in root_entries {
            if self.should_stop(&root_path) {
                self.mark_incomplete(ROOT_ID);
                self.abandon(&mut discovered);
                return;
            }
            let item = worker::read_item(entry, &root_path);
            self.apply(ROOT_ID, item, &mut discovered);
        }
        // 루트의 마지막 항목에서 취소됐을 수 있다. 하위 폴더를 작업자에게 넘기기 전에 확인한다.
        if self.is_cancelled() {
            self.abandon(&mut discovered);
            return;
        }
        if discovered.is_empty() {
            return;
        }

        let queue = WorkQueue::new();
        let cancel = self.cancel;
        // scope: 이 블록이 끝나기 전에 안에서 만든 스레드가 모두 끝나는 것을 보장한다.
        // 그래서 스레드들이 지역 변수(queue, cancel)를 빌려 쓸 수 있다.
        std::thread::scope(|scope| {
            // 채널 용량에 상한을 둬, 빌더가 밀려도 결과가 끝없이 쌓이지 않게 한다.
            let (sender, results) = mpsc::sync_channel::<Batch>(workers * 4);
            // 이 블록을 어떻게 빠져나가든 큐를 닫아 작업자를 끝낸다.
            let _close = CloseOnDrop(&queue);
            for _ in 0..workers {
                let sender = sender.clone();
                let queue = &queue;
                scope.spawn(move || worker::run(queue, &sender, cancel));
            }
            // 빌더는 보내지 않는다. 작업자가 모두 끝나면 채널이 끊긴 것을 알 수 있게 원본을 버린다.
            drop(sender);

            self.publish(&queue, &mut discovered);
            self.receive(&queue, &results);
        });
    }

    /// 작업자 결과를 받아 트리에 반영한다. 기다리는 폴더가 없어지면 끝난다.
    fn receive(&mut self, queue: &WorkQueue, results: &Receiver<Batch>) {
        let mut discovered = Vec::new();
        while self.outstanding > 0 {
            if !self.stopped && self.is_cancelled() {
                self.stop(queue);
                continue;
            }
            // 결과가 한동안 없어도(느린 디스크) 취소를 늦지 않게 확인하도록 기다리는 시간을 제한한다.
            let batch = match results.recv_timeout(PROGRESS_INTERVAL) {
                Ok(batch) => {
                    // 기다리는 동안 취소됐을 수 있다. 취소 뒤에 도착한 결과는 반영하지 않는다.
                    if !self.stopped && self.is_cancelled() {
                        self.stop(queue);
                    }
                    batch
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    // 작업자가 모두 끝났는데 기다리는 폴더가 남았다. 정상 흐름에서는 일어나지 않지만,
                    // 무한 대기 대신 "끝까지 읽지 못한 결과"로 마무리한다.
                    self.mark_incomplete(ROOT_ID);
                    return;
                }
            };
            self.apply_batch(queue, batch, &mut discovered);
        }
    }

    fn apply_batch(
        &mut self,
        queue: &WorkQueue,
        batch: Batch,
        discovered: &mut Vec<(NodeId, PathBuf)>,
    ) {
        let Batch {
            dir_id,
            dir_path,
            items,
            end,
        } = batch;
        let is_last = end.is_some();

        if self.stopped {
            // 취소한 뒤에 도착한 결과는 반영하지 않는다. 그 폴더는 끝까지 읽지 못한 것으로 둔다.
            self.mark_incomplete(dir_id);
        } else {
            for item in items {
                if self.should_stop(&dir_path) {
                    self.mark_incomplete(dir_id);
                    self.abandon(discovered);
                    self.stop(queue);
                    break;
                }
                self.apply(dir_id, item, discovered);
            }
            if self.stopped {
                // 묶음을 반영하는 중에 취소됐다. 위에서 이미 표시했다.
            } else if matches!(end, Some(DirEnd::Cancelled)) {
                // 작업자가 취소를 먼저 봤다. 빌더도 같은 취소로 처리해야 결과가 "취소됨"으로 남는다.
                self.tree.cancelled = true;
                self.mark_incomplete(dir_id);
                self.abandon(discovered);
                self.stop(queue);
            } else {
                // 묶음을 다 반영한 뒤에 하위 폴더를 공개한다.
                self.publish(queue, discovered);
                if let Some(DirEnd::Failed(reason)) = end {
                    self.skip(dir_id, dir_path, reason);
                }
            }
        }

        if is_last {
            self.outstanding -= 1;
        }
    }

    /// 항목 하나를 노드로 추가한다. 들어가 읽을 하위 폴더는 `discovered`에 모은다.
    fn apply(&mut self, dir_id: NodeId, item: Item, discovered: &mut Vec<(NodeId, PathBuf)>) {
        let (name, kind, size, modified, attributes, dir_path) = match item {
            Item::Error { path, reason } => {
                self.skip(dir_id, path, reason);
                return;
            }
            Item::Entry {
                name,
                kind,
                size,
                modified,
                attributes,
                dir_path,
            } => (name, kind, size, modified, attributes, dir_path),
        };

        let id = self.push_node(Node {
            name: name.into_boxed_os_str(),
            parent: Some(dir_id),
            kind,
            size,
            file_count: u64::from(kind == NodeKind::File),
            modified,
            attributes,
            incomplete: false,
        });

        match (kind, dir_path) {
            (NodeKind::File, _) => {
                self.files_scanned += 1;
                self.bytes_scanned += size;
            }
            (NodeKind::Dir, Some(path)) if is_cloud_not_local(attributes) => {
                self.skip(id, path, SkipReason::CloudNotLocal);
            }
            (NodeKind::Dir, Some(path)) => discovered.push((id, path)),
            _ => {}
        }
    }

    /// 하위 폴더들을 작업자에게 넘긴다.
    fn publish(&mut self, queue: &WorkQueue, discovered: &mut Vec<(NodeId, PathBuf)>) {
        self.outstanding += discovered.len();
        queue.push(discovered);
    }

    /// 발견했지만 읽지 않을 폴더들을 "끝까지 읽지 못함"으로 표시한다.
    fn abandon(&mut self, discovered: &mut Vec<(NodeId, PathBuf)>) {
        for (id, _) in discovered.drain(..) {
            self.mark_incomplete(id);
        }
    }

    /// 취소 처리: 큐를 닫고, 아무도 꺼내지 않은 폴더는 읽지 못한 것으로 표시한다.
    /// 작업자가 읽던 폴더는 결과(`end`)가 도착할 때 표시된다.
    fn stop(&mut self, queue: &WorkQueue) {
        self.stopped = true;
        for (id, _) in queue.close() {
            self.mark_incomplete(id);
            self.outstanding -= 1;
        }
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
                    bytes_scanned: self.bytes_scanned,
                    current_dir: current_dir.to_path_buf(),
                });
            }
        }
        false
    }

    fn finish(mut self) -> ScanTree {
        // 여러 스레드가 읽으므로 건너뛴 항목이 쌓이는 순서는 실행마다 다르다. 경로순으로 정리한다.
        self.tree.skipped.sort_by(|a, b| a.path.cmp(&b.path));
        // 순회는 취소할 수 있지만, 이미 읽은 결과의 집계와 색인은 끝까지 마무리한다.
        self.tree.aggregate();
        self.tree.build_child_index();
        self.tree
    }
}
