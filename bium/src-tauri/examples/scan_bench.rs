//! 스캔 성능 측정(읽기 전용).
//!
//! 사용법 (bium/src-tauri에서):
//!   cargo run --release --features bench --example scan_bench -- <경로> [scan [작업자 수]|raw|raw-par <스레드 수>]
//!
//! - scan: 앱과 같은 스캔 (기본값). 작업자 수를 주면 그 수로 실행한다.
//! - raw: 폴더만 읽고 저장하지 않는 비교 기준
//! - raw-par <스레드 수>: raw를 여러 스레드로 (병렬화 효과 실험)
//!
//! 메모리는 프로세스 최대 사용량이므로 모드마다 따로 실행한다.

use bium_lib::bench;
use std::path::PathBuf;

fn mib(bytes: u64) -> f64 {
    bytes as f64 / 1024.0 / 1024.0
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next().map(PathBuf::from) else {
        eprintln!("사용법: scan_bench <경로> [scan|raw]");
        std::process::exit(2);
    };
    let mode = args.next().unwrap_or_else(|| "scan".into());

    match mode.as_str() {
        "scan" => {
            let workers: Option<usize> = args.next().and_then(|n| n.parse().ok());
            match bench::run_scan(&path, workers) {
                Ok(r) => {
                    let entries = r.dirs + r.files + r.links;
                    println!(
                        "mode=scan workers={} path={}",
                        workers.unwrap_or_else(bench::default_worker_count),
                        path.display()
                    );
                    println!("elapsed_ms={}", r.elapsed.as_millis());
                    println!("index_rebuild_ms={}", r.index_rebuild.as_millis());
                    println!(
                        "entries={entries} dirs={} files={} links={} skipped={}",
                        r.dirs, r.files, r.links, r.skipped
                    );
                    println!(
                        "total_size_gib={:.2}",
                        r.total_size as f64 / 1024f64.powi(3)
                    );
                    println!(
                        "entries_per_sec={:.0}",
                        entries as f64 / r.elapsed.as_secs_f64()
                    );
                    if let Some((peak, current)) = r.memory_after_scan {
                        println!(
                            "after_scan_peak_mib={:.1} after_scan_current_mib={:.1}",
                            mib(peak),
                            mib(current)
                        );
                    }
                    println!("node_size_bytes={}", r.node_size);
                }
                Err(err) => {
                    eprintln!("스캔 실패: {err}");
                    std::process::exit(1);
                }
            }
        }
        "progress-log" => match bench::run_scan_logged(&path) {
            // CSV: 경과 ms, 센 크기, 센 파일 수. 첫 줄에 전체 시간과 드라이브 사용량.
            Ok((samples, total, estimate)) => {
                println!(
                    "# total_ms={} estimate_bytes={:?}",
                    total.as_millis(),
                    estimate
                );
                for (elapsed, bytes, files) in samples {
                    println!("{},{bytes},{files}", elapsed.as_millis());
                }
            }
            Err(err) => {
                eprintln!("스캔 실패: {err}");
                std::process::exit(1);
            }
        },
        "raw" => {
            let r = bench::run_raw(&path);
            println!("mode=raw path={}", path.display());
            println!("elapsed_ms={}", r.elapsed.as_millis());
            println!("entries={} errors={}", r.entries, r.errors);
            println!(
                "entries_per_sec={:.0}",
                r.entries as f64 / r.elapsed.as_secs_f64()
            );
        }
        "raw-par" => {
            let threads: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(4);
            let r = bench::run_raw_parallel(&path, threads);
            println!("mode=raw-par threads={threads} path={}", path.display());
            println!("elapsed_ms={}", r.elapsed.as_millis());
            println!("entries={} errors={}", r.entries, r.errors);
            println!(
                "entries_per_sec={:.0}",
                r.entries as f64 / r.elapsed.as_secs_f64()
            );
        }
        other => {
            eprintln!("알 수 없는 모드: {other}");
            std::process::exit(2);
        }
    }
    if let Some((kernel, user)) = bench::cpu_times() {
        println!(
            "cpu_kernel_ms={} cpu_user_ms={}",
            kernel.as_millis(),
            user.as_millis()
        );
    }
    if let Some(peak) = bench::peak_working_set() {
        println!("peak_working_set_mib={:.1}", mib(peak));
    }
}
