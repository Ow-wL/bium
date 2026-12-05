//! 성능 측정 도구(9단계). `--features bench`로만 빌드되며 앱에는 들어가지 않는다.
//! 읽기 전용이다. 실제 스캔과 같은 함수를 부르고 시간과 메모리를 잰다.

use super::{NodeKind, ScanTree, default_workers, scan_with_workers};
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub struct ScanReport {
    pub elapsed: Duration,
    /// 스캔이 끝난 트리로 자식 색인만 다시 만드는 데 걸린 시간(후처리 비용 추정).
    pub index_rebuild: Duration,
    pub dirs: u64,
    pub files: u64,
    pub links: u64,
    pub skipped: usize,
    pub total_size: u64,
    /// 스캔 직후(색인 재생성 전) 측정한 (최대, 현재) 메모리. 바이트.
    pub memory_after_scan: Option<(u64, u64)>,
    pub node_size: usize,
}

/// 앱이 쓰는 기본 작업자 수.
pub fn default_worker_count() -> usize {
    default_workers()
}

/// 진행 기록 한 줄: (경과 시간, 센 파일 크기 합, 센 파일 수).
pub type ProgressSample = (Duration, u64, u64);

/// 앱과 같은 스캔을 하며 진행 보고를 모두 기록한다. 남은 시간 예측이 얼마나 맞는지 보는 실험용.
/// 돌려주는 값: (기록, 전체 걸린 시간, 드라이브 사용량)
pub fn run_scan_logged(
    root: &Path,
) -> Result<(Vec<ProgressSample>, Duration, Option<u64>), String> {
    let cancel = AtomicBool::new(false);
    let estimate = super::volume::estimated_total_bytes(root);
    let mut samples = Vec::new();
    let started = Instant::now();
    scan_with_workers(
        root,
        &cancel,
        |p| samples.push((started.elapsed(), p.bytes_scanned, p.files_scanned)),
        default_workers(),
    )
    .map_err(|err| format!("{err:?}"))?;
    Ok((samples, started.elapsed(), estimate))
}

/// 실제 앱과 같은 스캔을 한 번 실행한다. `workers`가 없으면 앱과 같은 기본값.
pub fn run_scan(root: &Path, workers: Option<usize>) -> Result<ScanReport, String> {
    let cancel = AtomicBool::new(false);
    let workers = workers.unwrap_or_else(default_workers);
    let started = Instant::now();
    let mut tree: ScanTree =
        scan_with_workers(root, &cancel, |_| {}, workers).map_err(|err| format!("{err:?}"))?;
    let elapsed = started.elapsed();
    let memory_after_scan = memory();

    let started = Instant::now();
    tree.build_child_index();
    let index_rebuild = started.elapsed();

    let (mut dirs, mut files, mut links) = (0, 0, 0);
    for node in &tree.nodes {
        match node.kind {
            NodeKind::Dir => dirs += 1,
            NodeKind::File => files += 1,
            NodeKind::Link => links += 1,
        }
    }
    Ok(ScanReport {
        elapsed,
        index_rebuild,
        dirs,
        files,
        links,
        skipped: tree.skipped.len(),
        total_size: tree.root().size,
        memory_after_scan,
        node_size: std::mem::size_of::<super::Node>(),
    })
}

pub struct RawReport {
    pub elapsed: Duration,
    pub entries: u64,
    pub errors: u64,
}

/// 비교 기준: 같은 순서로 폴더만 읽고 아무것도 저장하지 않는다.
/// 스캔 시간과 거의 같으면 병목은 OS의 폴더 읽기이고, 차이가 크면 우리 코드다.
pub fn run_raw(root: &Path) -> RawReport {
    let started = Instant::now();
    let (mut entries, mut errors) = (0u64, 0u64);
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(read) = fs::read_dir(&dir) else {
            errors += 1;
            continue;
        };
        for entry in read {
            let Ok(entry) = entry else {
                errors += 1;
                continue;
            };
            entries += 1;
            let Ok(metadata) = entry.metadata() else {
                errors += 1;
                continue;
            };
            let file_type = metadata.file_type();
            if file_type.is_dir() && !file_type.is_symlink() {
                // 실제 스캔처럼 클라우드 전용 폴더에는 들어가지 않는다.
                if !super::is_cloud_not_local(super::file_attributes(&metadata)) {
                    pending.push(entry.path());
                }
            }
        }
    }
    RawReport {
        elapsed: started.elapsed(),
        entries,
        errors,
    }
}

/// 실험: `run_raw`와 같은 일을 스레드 여러 개로 나눠 한다. 폴더 단위로 일을 나눠 갖는다.
/// 병렬로 읽어 빨라지는지(병목이 폴더 하나하나의 대기 시간인지)를 확인하는 용도다.
pub fn run_raw_parallel(root: &Path, threads: usize) -> RawReport {
    let started = Instant::now();
    let queue = Mutex::new(vec![root.to_path_buf()]);
    // 지금 폴더를 읽고 있는 스레드 수. 큐가 비어도 누가 읽고 있으면 새 폴더가 더 생길 수 있다.
    let busy = AtomicUsize::new(0);
    let entries = AtomicU64::new(0);
    let errors = AtomicU64::new(0);

    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut found: Vec<PathBuf> = Vec::new();
                loop {
                    let next = {
                        let mut queue = queue.lock().unwrap();
                        let next = queue.pop();
                        if next.is_some() {
                            busy.fetch_add(1, Ordering::SeqCst);
                        }
                        next
                    };
                    let Some(dir) = next else {
                        if busy.load(Ordering::SeqCst) == 0 && queue.lock().unwrap().is_empty() {
                            return;
                        }
                        std::thread::yield_now();
                        continue;
                    };
                    let (mut local_entries, mut local_errors) = (0u64, 0u64);
                    match fs::read_dir(&dir) {
                        Ok(read) => {
                            for entry in read {
                                let Ok(entry) = entry else {
                                    local_errors += 1;
                                    continue;
                                };
                                local_entries += 1;
                                let Ok(metadata) = entry.metadata() else {
                                    local_errors += 1;
                                    continue;
                                };
                                let file_type = metadata.file_type();
                                if file_type.is_dir()
                                    && !file_type.is_symlink()
                                    && !super::is_cloud_not_local(super::file_attributes(&metadata))
                                {
                                    found.push(entry.path());
                                }
                            }
                        }
                        Err(_) => local_errors += 1,
                    }
                    entries.fetch_add(local_entries, Ordering::Relaxed);
                    errors.fetch_add(local_errors, Ordering::Relaxed);
                    queue.lock().unwrap().append(&mut found);
                    busy.fetch_sub(1, Ordering::SeqCst);
                }
            });
        }
    });

    RawReport {
        elapsed: started.elapsed(),
        entries: entries.into_inner(),
        errors: errors.into_inner(),
    }
}

/// 이 프로세스가 쓴 CPU 시간 (커널, 사용자). 커널 시간이 크면 OS 안에서 보낸 시간이 많다는 뜻이다.
pub fn cpu_times() -> Option<(Duration, Duration)> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut creation, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: 현재 프로세스의 가상 핸들과 쓰기 가능한 FILETIME 네 개를 넘긴다.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    // FILETIME은 100ns 단위다.
    let to_duration = |t: FILETIME| {
        Duration::from_nanos(
            ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) * 100,
        )
    };
    (ok != 0).then(|| (to_duration(kernel), to_duration(user)))
}

/// 이 프로세스의 최대 메모리 사용량(Peak Working Set, 바이트).
pub fn peak_working_set() -> Option<u64> {
    memory().map(|(peak, _)| peak)
}

/// (최대, 현재) Working Set. 바이트.
fn memory() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: 현재 프로세스 핸들(닫을 필요 없는 가상 핸들)과, 크기를 정확히 알려 준 구조체를 넘긴다.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some((
        counters.PeakWorkingSetSize as u64,
        counters.WorkingSetSize as u64,
    ))
}
