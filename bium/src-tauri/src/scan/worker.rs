//! 폴더를 읽는 작업자 스레드 쪽. 트리는 만들지 않고, 읽은 항목을 묶어 빌더(`Scanner`)에 보낸다.
//!
//! 측정 결과 스캔 시간의 대부분은 Windows가 폴더 목록을 만들어 주는 커널 작업이었다.
//! 그래서 폴더 읽기만 여러 스레드로 나누고, 노드 ID를 매기는 일은 빌더 한 곳에서 한다.
//! 이렇게 하면 "부모 ID < 자식 ID" 같은 트리의 규칙이 지금과 똑같이 유지된다.

use super::{NodeId, NodeKind, SkipReason, file_attributes};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

/// 작업자가 빌더에 한 번에 보내는 최대 항목 수.
/// 큰 폴더도 이만큼씩 나눠 보내므로 진행 표시가 멈추지 않고, 보내기 대기 중인 메모리에 상한이 생긴다.
pub(super) const BATCH_SIZE: usize = 256;

/// 폴더 안 항목 하나. 노드 ID는 아직 없다(빌더가 매긴다).
pub(super) enum Item {
    Entry {
        name: OsString,
        kind: NodeKind,
        size: u64,
        modified: Option<SystemTime>,
        attributes: u32,
        /// 폴더일 때만 채운다. 들어가 읽거나 건너뛴 기록에 쓸 전체 경로.
        dir_path: Option<PathBuf>,
    },
    /// 항목 하나를 읽지 못했다. 폴더의 나머지는 계속 읽는다.
    Error { path: PathBuf, reason: SkipReason },
}

/// 폴더 하나를 다 읽었을 때의 결과.
pub(super) enum DirEnd {
    Complete,
    /// 취소 신호를 보고 중간에 멈췄다.
    Cancelled,
    /// 폴더를 열지 못했다(접근 거부 등).
    Failed(SkipReason),
}

/// 작업자 → 빌더 메시지. 한 폴더의 묶음은 한 작업자가 순서대로 보낸다.
/// `end`가 있는 묶음이 그 폴더의 마지막이다. 작은 폴더는 묶음 하나로 끝난다.
pub(super) struct Batch {
    pub dir_id: NodeId,
    pub dir_path: PathBuf,
    pub items: Vec<Item>,
    pub end: Option<DirEnd>,
}

/// `read_dir`가 돌려준 항목 하나를 `Item`으로 바꾼다. 빌더(루트 폴더)와 작업자가 함께 쓴다.
pub(super) fn read_item(entry: std::io::Result<fs::DirEntry>, dir_path: &Path) -> Item {
    let entry = match entry {
        Ok(entry) => entry,
        Err(err) => {
            return Item::Error {
                path: dir_path.to_path_buf(),
                reason: SkipReason::from_io(&err),
            };
        }
    };
    // Windows에서 DirEntry의 metadata와 file_type은 폴더 목록을 읽을 때 받은 정보라
    // 파일을 따로 열지 않는다. 그래서 클라우드 파일도 내려받지 않는다.
    let metadata = match entry.metadata() {
        Ok(metadata) => metadata,
        Err(err) => {
            return Item::Error {
                path: entry.path(),
                reason: SkipReason::from_io(&err),
            };
        }
    };
    let file_type = metadata.file_type();

    // is_symlink는 Windows에서 심볼릭 링크와 정션 모두에 참이다.
    let kind = if file_type.is_symlink() {
        NodeKind::Link
    } else if file_type.is_dir() {
        NodeKind::Dir
    } else {
        NodeKind::File
    };

    Item::Entry {
        name: entry.file_name(),
        kind,
        size: if kind == NodeKind::File {
            metadata.len()
        } else {
            0
        },
        modified: metadata.modified().ok(),
        attributes: file_attributes(&metadata),
        dir_path: (kind == NodeKind::Dir).then(|| entry.path()),
    }
}

/// 읽을 폴더 목록. 빌더가 넣고 작업자들이 꺼낸다.
pub(super) struct WorkQueue {
    state: Mutex<QueueState>,
    /// 일이 생기거나 큐가 닫히면 기다리던 작업자를 깨운다.
    ready: Condvar,
}

struct QueueState {
    /// 스택(LIFO)이라 깊이 우선에 가깝게 읽어, 쌓여 있는 폴더 수가 적게 유지된다.
    tasks: Vec<(NodeId, PathBuf)>,
    closed: bool,
}

impl WorkQueue {
    pub fn new() -> Self {
        WorkQueue {
            state: Mutex::new(QueueState {
                tasks: Vec::new(),
                closed: false,
            }),
            ready: Condvar::new(),
        }
    }

    /// 다른 스레드가 패닉으로 잠금을 "오염"시켜도 큐 자체는 멀쩡하므로 계속 쓴다.
    fn lock(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 폴더들을 넣는다. `tasks`는 비워진다.
    pub fn push(&self, tasks: &mut Vec<(NodeId, PathBuf)>) {
        if tasks.is_empty() {
            return;
        }
        self.lock().tasks.append(tasks);
        self.ready.notify_all();
    }

    /// 다음 폴더를 꺼낸다. 일이 없으면 생길 때까지 기다리고, 큐가 닫히면 `None`.
    fn next(&self) -> Option<(NodeId, PathBuf)> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            if let Some(task) = state.tasks.pop() {
                return Some(task);
            }
            // wait는 잠금을 풀고 잠들었다가, 깨어나면 다시 잠근다. 깨어난 뒤 조건을 다시 확인한다.
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// 큐를 닫아 작업자들이 끝나게 하고, 아직 아무도 꺼내지 않은 폴더를 돌려준다.
    pub fn close(&self) -> Vec<(NodeId, PathBuf)> {
        let rest = {
            let mut state = self.lock();
            state.closed = true;
            std::mem::take(&mut state.tasks)
        };
        self.ready.notify_all();
        rest
    }
}

/// 빌더 쪽 코드가 어떤 이유로 끝나든(패닉 포함) 큐를 닫아, 기다리던 작업자가 영원히 잠들지 않게 한다.
pub(super) struct CloseOnDrop<'a>(pub &'a WorkQueue);

impl Drop for CloseOnDrop<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// 작업자 스레드 본체. 큐가 닫히거나 빌더가 사라질 때까지 폴더를 하나씩 읽는다.
pub(super) fn run(queue: &WorkQueue, results: &SyncSender<Batch>, cancel: &AtomicBool) {
    while let Some((dir_id, dir_path)) = queue.next() {
        let mut reader = DirReader {
            results,
            dir_id,
            dir_path,
            items: Vec::new(),
            finished: false,
        };
        if !reader.read(cancel) {
            return; // 빌더가 사라져 보낼 곳이 없다.
        }
    }
}

/// 폴더 하나를 읽는 동안의 상태.
struct DirReader<'a> {
    results: &'a SyncSender<Batch>,
    dir_id: NodeId,
    dir_path: PathBuf,
    items: Vec<Item>,
    /// 마지막 묶음(`end` 포함)을 보냈는지.
    finished: bool,
}

impl DirReader<'_> {
    /// 폴더를 끝까지 읽어 보낸다. 빌더에 보낼 수 없게 되면 `false`.
    fn read(&mut self, cancel: &AtomicBool) -> bool {
        if cancel.load(Ordering::Relaxed) {
            return self.finish(DirEnd::Cancelled);
        }
        let mut entries = match fs::read_dir(&self.dir_path) {
            Ok(entries) => entries,
            Err(err) => return self.finish(DirEnd::Failed(SkipReason::from_io(&err))),
        };
        loop {
            // 다음 항목을 읽기(OS 호출) 전에 취소를 확인한다.
            if cancel.load(Ordering::Relaxed) {
                return self.finish(DirEnd::Cancelled);
            }
            let Some(entry) = entries.next() else {
                break;
            };
            let item = read_item(entry, &self.dir_path);
            self.items.push(item);
            if self.items.len() >= BATCH_SIZE && !self.send(None) {
                return false;
            }
        }
        self.finish(DirEnd::Complete)
    }

    fn finish(&mut self, end: DirEnd) -> bool {
        self.finished = true;
        self.send(Some(end))
    }

    fn send(&mut self, end: Option<DirEnd>) -> bool {
        let batch = Batch {
            dir_id: self.dir_id,
            dir_path: self.dir_path.clone(),
            items: std::mem::take(&mut self.items),
            end,
        };
        // 채널이 가득 차 있으면 빌더가 받을 때까지 기다린다(메모리 상한).
        self.results.send(batch).is_ok()
    }
}

impl Drop for DirReader<'_> {
    fn drop(&mut self) {
        // 패닉 등으로 폴더의 끝을 알리지 못했으면 실패로 알린다.
        // 그러지 않으면 빌더가 이 폴더의 결과를 끝없이 기다린다.
        if !self.finished {
            self.finished = true;
            let _ = self.send(Some(DirEnd::Failed(SkipReason::Other(None))));
        }
    }
}
