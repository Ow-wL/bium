//! 삭제 준비·실행의 서비스 쪽 규칙(설계 2장, 7장). 임시 폴더의 파일만 쓰고, 휴지통을 부르지 않는다.
//! 실행 결과는 가짜 `BatchResult`로 넣어 트리 반영을 확인한다(실제 휴지통 이동은 VM 통합 테스트).

use super::*;
use crate::delete::fileinfo::{self, FileId};
use crate::delete::keep::KeepReason;
use crate::delete::outcome::{CheckReason, FailReason};
use crate::delete::policy::real_path;
use crate::scan::ROOT_ID;
use crate::scan::duplicates::{DupSummary, FoundFile, FoundGroup, SkipCounts};
use crate::scan::locations::TempEntry;
use crate::scan::service::{DupError, DupStatus};
use crate::scan::service::{MeasureError, StartError, run_worker};
use std::fs;

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    /// 앱 설정 폴더 흉내(보호 경로). 시험 대상과 겹치지 않는 곳.
    app_dir: PathBuf,
    service: Arc<ScanService>,
    scan_id: ScanId,
}

impl Fixture {
    fn new() -> Self {
        Self::with(|_| {})
    }

    /// 기본 파일에 더해 `extra`로 파일을 더 만든 뒤 스캔한다.
    fn with(extra: impl FnOnce(&Path)) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = real_path(temp.path()).unwrap();
        let root = base.join("scan");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("big.bin"), vec![1u8; 300]).unwrap();
        fs::write(root.join("sub").join("small.bin"), vec![2u8; 20]).unwrap();
        extra(&root);
        let app_dir = base.join("app");
        let service = Arc::new(ScanService::default());
        let reservation = service.reserve().unwrap();
        let scan_id = reservation.scan_id;
        run_worker(&service, reservation, root.clone(), |_| {});
        Fixture {
            _temp: temp,
            root,
            app_dir,
            service,
            scan_id,
        }
    }

    fn generation(&self) -> u64 {
        self.service.status().generation
    }

    fn node(&self, name: &str) -> NodeId {
        let inner = self.service.lock();
        let tree = &inner.last.as_ref().unwrap().tree;
        (0..tree.nodes.len() as NodeId)
            .find(|&id| tree.nodes[id as usize].name.as_ref() == std::ffi::OsStr::new(name))
            .unwrap()
    }

    fn prepare(&self, targets: &[Target]) -> Result<PlanView, DeleteError> {
        self.service
            .prepare_delete(&self.app_dir, self.scan_id, self.generation(), targets)
    }

    fn root_size(&self) -> u64 {
        self.service.status().last_summary.unwrap().total_size
    }

    /// 실제 파일의 볼륨+파일 ID.
    fn file_id(&self, rel: &str) -> FileId {
        fileinfo::inspect(&self.root.join(rel)).unwrap().0.id
    }

    /// 중복 찾기 결과를 직접 넣는다(번호 7). 그룹은 (크기, [(노드, 파일 ID)]).
    fn set_duplicates(&self, groups: Vec<(u64, Vec<(NodeId, FileId)>)>) {
        let groups: Vec<FoundGroup> = groups
            .into_iter()
            .map(|(size, files)| FoundGroup {
                size,
                hash: [0; 32],
                files: files
                    .into_iter()
                    .map(|(id, file_id)| FoundFile {
                        id,
                        path: PathBuf::new(),
                        modified: None,
                        attributes: 0,
                        links: 1,
                        other_paths: 0,
                        file_id,
                        change_time: 0,
                    })
                    .collect(),
            })
            .collect();
        let summary = DupSummary {
            dup_id: 7,
            scan_id: self.scan_id,
            min_size: 0,
            group_count: groups.len() as u64,
            file_count: groups.iter().map(|g| g.files.len() as u64).sum(),
            wasted: groups.iter().map(FoundGroup::wasted).sum(),
            candidate_files: 99,
            bytes_read: 1234,
            skipped: SkipCounts::default(),
            protected_groups: 0,
            special_files: 0,
            partial: false,
            finished_at: 0,
        };
        let mut inner = self.service.lock();
        inner.next_dup_id = 7;
        inner.dup_last = Some(super::super::DupDone {
            dup_id: 7,
            scan_id: self.scan_id,
            groups,
            summary,
        });
    }

    fn dup_status(&self) -> DupStatus {
        self.service.duplicate_status(self.scan_id)
    }

    /// 지금 중복 결과의 그룹별 노드 목록.
    fn dup_nodes(&self) -> Vec<Vec<NodeId>> {
        let inner = self.service.lock();
        inner
            .dup_last
            .as_ref()
            .unwrap()
            .groups
            .iter()
            .map(|g| g.files.iter().map(|f| f.id).collect())
            .collect()
    }

    /// 준비하고 실행해 가짜 결과를 반영한다.
    fn run(&self, targets: &[Target], items: Vec<(u32, Status)>, log_failed: bool) {
        let view = self.prepare(targets).unwrap();
        let mut ticket =
            begin_delete(&self.service, self.scan_id, self.generation(), view.plan_id).unwrap();
        let mut result = batch(items);
        for item in &mut result.items {
            item.log_failed = log_failed;
        }
        ticket.finish(&result);
    }

    /// `run`과 같되 배치 결과를 직접 고친다.
    fn run_with(&self, targets: &[Target], result: BatchResult) {
        let view = self.prepare(targets).unwrap();
        let mut ticket =
            begin_delete(&self.service, self.scan_id, self.generation(), view.plan_id).unwrap();
        ticket.finish(&result);
    }
}

/// 다른 노드를 흉내 내는 가짜 파일 ID.
fn fake_id(n: u8) -> FileId {
    FileId {
        volume: 1,
        id: [n; 16],
    }
}

fn recycled(name: &str) -> Status {
    Status::Recycled {
        bin_path: PathBuf::from(format!(r"C:\$Recycle.Bin\S-1\$R{name}")),
    }
}

fn in_use() -> Status {
    Status::Failed {
        reason: FailReason::InUse,
    }
}

fn node(node_id: NodeId) -> Target {
    Target::Node { node_id }
}

fn verdicts(view: &PlanView) -> Vec<PlanVerdict> {
    view.items.iter().map(|i| i.verdict.clone()).collect()
}

fn batch(items: Vec<(u32, Status)>) -> BatchResult {
    BatchResult {
        items: items
            .into_iter()
            .map(|(seq, status)| ItemResult {
                seq,
                status,
                log_failed: false,
            })
            .collect(),
        stopped: None,
        keep_after: None,
    }
}

#[test]
fn prepare_judges_each_target_and_stores_one_plan() {
    let f = Fixture::new();
    let (big, sub) = (f.node("big.bin"), f.node("sub"));
    let view = f.prepare(&[node(big), node(sub)]).unwrap();
    assert_eq!(
        verdicts(&view),
        [
            PlanVerdict::Ready { seq: 0 },
            PlanVerdict::Blocked {
                reason: BlockReason::NotAFile
            }
        ]
    );
    assert_eq!((view.ready_count, view.ready_size), (1, 300));
    assert!(view.items[0].path.ends_with("big.bin"));
    assert!(view.items[0].modified.is_some());
    // 준비는 파일을 바꾸지 않는다.
    assert!(f.root.join("big.bin").exists());
    // 준비가 끝나면 슬롯을 푼다.
    assert!(!f.service.status().deleting);

    // 없는 ID, 루트, 빈 목록은 요청 전체를 거절한다.
    assert_eq!(f.prepare(&[node(9999)]), Err(DeleteError::InvalidTarget));
    assert_eq!(f.prepare(&[node(ROOT_ID)]), Err(DeleteError::InvalidTarget));
    assert_eq!(f.prepare(&[]), Err(DeleteError::NoTargets));
    // 화면이 본 세대가 아니면 거절한다.
    assert_eq!(
        f.service
            .prepare_delete(&f.app_dir, f.scan_id, f.generation() + 1, &[node(big)]),
        Err(DeleteError::StaleScan)
    );
}

#[test]
fn prepare_reports_changes_since_the_scan() {
    let f = Fixture::new();
    fs::write(f.root.join("big.bin"), vec![1u8; 301]).unwrap();
    let view = f.prepare(&[node(f.node("big.bin"))]).unwrap();
    assert_eq!(
        verdicts(&view),
        [PlanVerdict::Changed {
            reason: ChangeReason::Size
        }]
    );
    assert_eq!(view.ready_count, 0);
    // 실행할 항목이 없으면 계획도 없다.
    assert_eq!(
        begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).err(),
        Some(DeleteError::StalePlan)
    );
}

#[test]
fn same_file_from_two_lists_is_merged_and_keeps_the_node() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    // 위치 측정의 임시 파일 목록에 같은 파일이 있는 상황.
    let modified = fs::metadata(f.root.join("big.bin"))
        .unwrap()
        .modified()
        .ok();
    f.service.lock().temp_entries = Some((
        7,
        vec![TempEntry {
            path: f.root.join("big.bin"),
            size: 300,
            modified,
        }],
    ));
    let view = f
        .prepare(&[
            Target::TempFile {
                measure_id: 7,
                index: 0,
            },
            node(big),
        ])
        .unwrap();
    assert_eq!(
        verdicts(&view),
        [
            PlanVerdict::Ready { seq: 0 },
            PlanVerdict::Duplicate { seq: 0 }
        ]
    );
    let inner = f.service.lock();
    let plan = inner.plan.as_ref().unwrap();
    assert_eq!(plan.entries.len(), 1);
    assert_eq!(plan.entries[0].node, Some(big), "합칠 때 노드를 보존한다");
    drop(inner);
    // 지난 측정 번호는 받지 않는다.
    assert_eq!(
        f.prepare(&[Target::TempFile {
            measure_id: 6,
            index: 0
        }]),
        Err(DeleteError::InvalidTarget)
    );
}

#[test]
fn plan_is_consumed_once_and_slot_blocks_other_disk_work() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    let view = f.prepare(&[node(big)]).unwrap();
    let generation = f.generation();
    assert_eq!(
        begin_delete(&f.service, f.scan_id, generation, view.plan_id + 1).err(),
        Some(DeleteError::StalePlan)
    );
    let ticket = begin_delete(&f.service, f.scan_id, generation, view.plan_id).unwrap();
    assert_eq!(ticket.total(), 1);
    assert!(f.service.status().deleting);

    // 삭제 중에는 스캔·측정·중복 찾기·다른 준비를 시작하지 않는다.
    assert_eq!(f.service.reserve().unwrap_err(), StartError::AlreadyRunning);
    assert_eq!(
        f.service.reserve_measure(f.scan_id).unwrap_err(),
        MeasureError::AlreadyRunning
    );
    assert!(
        f.service
            .reserve_duplicates(f.scan_id, crate::scan::duplicates::MinSize::Kb100)
            .is_err()
    );
    assert_eq!(f.prepare(&[node(big)]), Err(DeleteError::Busy));
    // 남은 항목 취소는 그 계획을 실행 중일 때만 된다(늦게 온 다른 계획의 취소는 무시).
    assert!(!f.service.cancel_delete(view.plan_id + 1));
    assert!(!ticket.cancel.load(Ordering::Relaxed));
    assert!(f.service.cancel_delete(view.plan_id));
    assert!(ticket.cancel.load(Ordering::Relaxed));

    // 실행하지 못하고 표를 버리면 슬롯이 풀린다(시작 전이므로 결과는 그대로).
    drop(ticket);
    assert!(!f.service.status().deleting);
    assert!(!f.service.status().outdated);
    // 계획은 한 번만 꺼낸다.
    assert_eq!(
        begin_delete(&f.service, f.scan_id, generation, view.plan_id).err(),
        Some(DeleteError::StalePlan)
    );
    assert!(!f.service.cancel_delete(view.plan_id));
}

#[test]
fn a_running_worker_thread_blocks_delete_even_after_its_reservation_is_cleared() {
    let f = Fixture::new();
    let measure = f.service.reserve_measure(f.scan_id).unwrap();
    // 새 스캔 예약이 측정을 취소하고 예약을 지운 상황: 스레드는 아직 돈다(예약 값을 들고 있음).
    let scan = f.service.reserve().unwrap();
    f.service.release(scan.scan_id);
    drop(scan);
    assert!(f.service.lock().measuring.is_none());
    assert_eq!(
        f.service
            .prepare_delete(&f.app_dir, f.scan_id, f.generation(), &[node(1)]),
        Err(DeleteError::Busy)
    );
    // 작업 스레드가 실제로 끝나면(예약 값을 버리면) 풀린다.
    drop(measure);
    assert!(f.prepare(&[node(f.node("big.bin"))]).is_ok());
}

#[test]
fn recycled_files_leave_the_tree_and_bump_the_generation() {
    let f = Fixture::new();
    let (big, small) = (f.node("big.bin"), f.node("small.bin"));
    let view = f.prepare(&[node(big), node(small)]).unwrap();
    assert_eq!(view.ready_count, 2);
    let before = f.generation();
    assert_eq!(f.root_size(), 320);
    let mut ticket = begin_delete(&f.service, f.scan_id, before, view.plan_id).unwrap();
    // 첫째는 옮겨졌고, 둘째는 사용 중이라 실패(원본 그대로).
    let result = batch(vec![
        (
            0,
            Status::Recycled {
                bin_path: PathBuf::from(r"C:\$Recycle.Bin\S-1\$R1.bin"),
            },
        ),
        (
            1,
            Status::Failed {
                reason: FailReason::InUse,
            },
        ),
    ]);
    let (generation, summary) = ticket.finish(&result);
    assert_eq!(generation, before + 1);
    assert_eq!(summary.unwrap().total_size, 20);
    let status = f.service.status();
    assert!(!status.deleting);
    assert_eq!(status.generation, before + 1);
    assert_eq!(f.root_size(), 20);
    assert!(!status.outdated);
    let inner = f.service.lock();
    let tree = &inner.last.as_ref().unwrap().tree;
    assert!(!tree.is_live(big) && tree.is_live(small));
    drop(inner);
    // 뺀 파일은 다시 고를 수 없다.
    assert_eq!(f.prepare(&[node(big)]), Err(DeleteError::InvalidTarget));
}

#[test]
fn needs_check_blocks_preparing_the_same_file_until_rescan() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    let view = f.prepare(&[node(big)]).unwrap();
    let mut ticket = begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).unwrap();
    let result = batch(vec![(
        0,
        Status::NeedsCheck {
            reason: CheckReason::ResultUnknown,
            bin_path: None,
        },
    )]);
    ticket.finish(&result);
    // 결과를 모르는 파일은 트리에서 빼지 않는다.
    assert_eq!(f.root_size(), 320);
    let view = f.prepare(&[node(big)]).unwrap();
    assert_eq!(
        verdicts(&view),
        [PlanVerdict::Blocked {
            reason: BlockReason::PendingCheck
        }]
    );
    // 다시 스캔하면 풀린다.
    let reservation = f.service.reserve().unwrap();
    run_worker(&f.service, reservation, f.root.clone(), |_| {});
    let scan_id = f.service.status().last_scan_id.unwrap();
    let big = f.node("big.bin");
    let view = f
        .service
        .prepare_delete(&f.app_dir, scan_id, f.generation(), &[node(big)])
        .unwrap();
    assert_eq!(verdicts(&view), [PlanVerdict::Ready { seq: 0 }]);
}

#[test]
fn temp_only_deletion_marks_result_outdated() {
    let f = Fixture::new();
    let modified = fs::metadata(f.root.join("big.bin"))
        .unwrap()
        .modified()
        .ok();
    f.service.lock().temp_entries = Some((
        3,
        vec![TempEntry {
            path: f.root.join("big.bin"),
            size: 300,
            modified,
        }],
    ));
    let view = f
        .prepare(&[Target::TempFile {
            measure_id: 3,
            index: 0,
        }])
        .unwrap();
    let mut ticket = begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).unwrap();
    let result = batch(vec![(
        0,
        Status::Recycled {
            bin_path: PathBuf::from(r"C:\$Recycle.Bin\S-1\$R2.bin"),
        },
    )]);
    ticket.finish(&result);
    let status = f.service.status();
    assert!(
        status.outdated,
        "본 결과의 노드와 같은 파일인지 입증되지 않았다"
    );
    assert_eq!(f.root_size(), 320, "본 트리는 건드리지 않는다");
    assert!(f.service.lock().temp_entries.is_none(), "측정 결과는 무효");
}

#[test]
fn ticket_dropped_after_starting_releases_the_slot_and_marks_outdated() {
    let f = Fixture::new();
    let view = f.prepare(&[node(f.node("big.bin"))]).unwrap();
    let mut ticket = begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).unwrap();
    let before = f.generation();
    // 작업 스레드가 호출을 시작한 뒤 결과를 반영하지 못하고 끝난 경우(패닉 등).
    ticket.started = true;
    drop(ticket);
    let status = f.service.status();
    assert!(!status.deleting && status.outdated);
    assert_eq!(status.generation, before + 1);
    // 정상 반영 때처럼 중복·측정 결과도 무효가 된다.
    let inner = f.service.lock();
    assert!(inner.dup_last.is_none() && inner.temp_entries.is_none());
}

#[test]
fn an_old_ticket_does_not_release_a_newer_slot() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    let view = f.prepare(&[node(big)]).unwrap();
    let mut first = begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).unwrap();
    let result = batch(vec![(
        0,
        Status::Failed {
            reason: FailReason::InUse,
        },
    )]);
    first.finish(&result);
    let view = f.prepare(&[node(big)]).unwrap();
    let second = begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).unwrap();
    drop(first);
    assert!(
        f.service.status().deleting,
        "앞 실행의 표가 뒤 실행의 슬롯을 풀지 않는다"
    );
    drop(second);
    assert!(!f.service.status().deleting);
}

/// 가짜 규칙: `sub` 폴더를 Program Files처럼 보호한다.
fn fake_rules(f: &Fixture) -> MarkRules {
    use crate::delete::policy::{RootParts, Roots};
    use crate::delete::sync::SyncRoots;
    Context {
        roots: Roots::new(RootParts {
            program_files: vec![f.root.join("sub")],
            ..RootParts::default()
        }),
        sync: SyncRoots::from_paths(Vec::new()).unwrap(),
    }
}

fn row_blocks(f: &Fixture, folder: Option<NodeId>) -> Vec<(String, Option<BlockReason>)> {
    f.service
        .children_page(f.scan_id, folder, 0, 100)
        .unwrap()
        .items
        .into_iter()
        .map(|item| (item.name, item.block))
        .collect()
}

#[test]
fn list_rows_carry_delete_marks_from_the_path_rules() {
    let f = Fixture::new();
    // 설정 폴더를 모르면(시험의 기본) 표시하지 않는다.
    assert!(
        row_blocks(&f, None)
            .iter()
            .all(|(_, block)| block.is_none())
    );

    f.service.set_app_dir(f.app_dir.clone());
    assert!(f.service.mark_rules.set(fake_rules(&f)).is_ok());
    // 폴더 행에는 표시하지 않고(화면이 종류로 막는다), 보호 경로 안의 파일은 이유를 붙인다.
    assert_eq!(
        row_blocks(&f, None),
        [("big.bin".to_string(), None), ("sub".to_string(), None)]
    );
    let sub = f.node("sub");
    assert_eq!(
        row_blocks(&f, Some(sub)),
        [(
            "small.bin".to_string(),
            Some(BlockReason::Protected(crate::delete::Protect::ProgramFiles))
        )]
    );
    let large = f.service.large_files(f.scan_id, 10).unwrap();
    let blocks: Vec<_> = large.items.iter().map(|i| i.block).collect();
    assert_eq!(
        blocks,
        [
            None,
            Some(BlockReason::Protected(crate::delete::Protect::ProgramFiles))
        ]
    );

    // 결과를 확인하지 못한 파일은 다시 스캔할 때까지 "확인 필요"로 표시한다.
    let big = f.node("big.bin");
    let view = f.prepare(&[node(big)]).unwrap();
    let mut ticket = begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).unwrap();
    ticket.finish(&batch(vec![(
        0,
        Status::NeedsCheck {
            reason: CheckReason::ResultUnknown,
            bin_path: None,
        },
    )]));
    assert_eq!(row_blocks(&f, None)[0].1, Some(BlockReason::PendingCheck));
}

#[test]
fn rules_that_failed_to_load_mark_every_file() {
    // 규칙 읽기 실패는 서비스에 담아 두지 않으므로(다음 조회에서 다시 읽는다) 표시 규칙만 본다.
    let f = Fixture::new();
    let marker = Marker {
        rules: None,
        pending: &[],
    };
    assert_eq!(
        marker.path(&f.root.join("big.bin"), false),
        Some(BlockReason::ProtectedRootsUnavailable)
    );
}

#[test]
fn startup_log_status_is_remembered_after_the_first_ready() {
    let temp = tempfile::tempdir().unwrap();
    let service = ScanService::default();
    // 다른 쪽이 기록을 쥐고 있으면 Busy이고, 기억하지 않는다.
    let held = Journal::open(temp.path()).unwrap();
    assert_eq!(service.startup_log_status(temp.path()), LogStatus::Busy);
    drop(held);
    let first = service.startup_log_status(temp.path());
    assert!(matches!(first, LogStatus::Ready { .. }));
    // 기억한 뒤에는 기록을 다시 열지 않는다(다른 쪽이 쥐고 있어도 같은 답).
    let _held = Journal::open(temp.path()).unwrap();
    assert_eq!(service.startup_log_status(temp.path()), first);
}

#[test]
fn log_status_recovers_unfinished_items() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(
        log_status(temp.path()),
        LogStatus::Ready {
            recovered: 0,
            damaged_lines: 0,
            repaired_tail: false
        }
    );
    let (_held, _) = Journal::open(temp.path()).unwrap();
    assert_eq!(log_status(temp.path()), LogStatus::Busy);
}

#[test]
fn events_serialize_for_the_screen() {
    let event = DeleteEvent::Progress {
        done: 1,
        total: 2,
        item: ItemResult {
            seq: 0,
            status: Status::Failed {
                reason: FailReason::InUse,
            },
            log_failed: false,
        },
    };
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "event": "progress",
            "data": {
                "done": 1,
                "total": 2,
                "item": {
                    "seq": 0,
                    "status": "failed",
                    "reason": { "kind": "inUse" },
                    "logFailed": false
                }
            }
        })
    );
    let target: Target = serde_json::from_value(serde_json::json!({
        "kind": "tempFile", "measureId": 2, "index": 1
    }))
    .unwrap();
    assert_eq!(
        target,
        Target::TempFile {
            measure_id: 2,
            index: 1
        }
    );
}

#[test]
fn closing_the_window_is_held_only_while_moving() {
    let f = Fixture::new();
    assert!(!f.service.hold_close(), "삭제하지 않을 때는 막지 않는다");
    let big = f.node("big.bin");
    let view = f.prepare(&[node(big)]).unwrap();
    assert!(!f.service.hold_close(), "준비만 했을 때는 막지 않는다");

    let mut ticket = begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).unwrap();
    assert!(f.service.hold_close(), "옮기는 중에는 막는다");
    assert!(f.service.hold_close(), "여러 번 닫아도 막는다");
    ticket.finish(&batch(vec![(
        0,
        Status::Failed {
            reason: FailReason::InUse,
        },
    )]));
    drop(ticket);
    assert!(!f.service.hold_close(), "끝난 뒤에는 막지 않는다");

    // 다음 실행도 막는다.
    let view = f.prepare(&[node(big)]).unwrap();
    let _ticket = begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).unwrap();
    assert!(f.service.hold_close());
}

// --- v0.6 설계 4장: 삭제 뒤 중복 결과 ---

#[test]
fn recycled_files_leave_the_duplicate_groups_with_a_new_id() {
    let f = Fixture::new();
    let (big, small) = (f.node("big.bin"), f.node("small.bin"));
    let (big_id, small_id) = (f.file_id("big.bin"), f.file_id(r"sub\small.bin"));
    // 300바이트 그룹 둘(하나는 big + 가짜 둘, 하나는 big + 가짜 하나)과 small 그룹.
    // 실제로는 한 파일이 두 그룹에 있을 수 없지만, 빼는 규칙만 본다.
    f.set_duplicates(vec![
        (
            300,
            vec![(big, big_id), (900, fake_id(1)), (901, fake_id(2))],
        ),
        (20, vec![(small, small_id), (902, fake_id(3))]),
        (10, vec![(big, big_id), (903, fake_id(4))]),
    ]);
    f.run(
        &[node(big), node(small)],
        vec![(0, recycled("1")), (1, in_use())],
        false,
    );
    // big만 옮겨졌다: 첫 그룹은 둘이 남고, 마지막 그룹은 하나가 남아 사라진다. 낭비 용량 순서.
    assert_eq!(f.dup_nodes(), vec![vec![900, 901], vec![small, 902]]);
    let DupStatus::Done { summary } = f.dup_status() else {
        panic!("결과가 남아야 한다");
    };
    assert_eq!(summary.dup_id, 8, "새 번호");
    assert_eq!(
        (summary.group_count, summary.file_count, summary.wasted),
        (2, 4, 320)
    );
    assert_eq!(
        (summary.candidate_files, summary.bytes_read),
        (99, 1234),
        "탐색 범위는 그대로"
    );
    // 예전 번호로는 조회할 수 없다.
    assert_eq!(
        f.service.duplicate_groups(7, 0, 10).err(),
        Some(DupError::StaleScan)
    );
    assert!(f.service.duplicate_groups(8, 0, 10).is_ok());
}

#[test]
fn nothing_moved_keeps_the_duplicate_result_and_its_id() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    f.set_duplicates(vec![(
        300,
        vec![(big, f.file_id("big.bin")), (900, fake_id(1))],
    )]);
    f.run(&[node(big)], vec![(0, in_use())], false);
    let DupStatus::Done { summary } = f.dup_status() else {
        panic!("그대로여야 한다");
    };
    assert_eq!(summary.dup_id, 7);
    assert_eq!(f.dup_nodes(), vec![vec![big, 900]]);
}

#[test]
fn moving_a_file_outside_the_groups_keeps_the_id() {
    let f = Fixture::new();
    let (big, small) = (f.node("big.bin"), f.node("small.bin"));
    f.set_duplicates(vec![(
        300,
        vec![(big, f.file_id("big.bin")), (900, fake_id(1))],
    )]);
    f.run(&[node(small)], vec![(0, recycled("2"))], false);
    let DupStatus::Done { summary } = f.dup_status() else {
        panic!("그대로여야 한다");
    };
    assert_eq!(summary.dup_id, 7, "그룹이 바뀌지 않았으면 번호도 그대로");
}

#[test]
fn a_file_id_that_differs_from_the_hash_time_clears_the_result() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    // 해시 때 이 노드는 다른 파일이었다(그 뒤 바뀜).
    f.set_duplicates(vec![(300, vec![(big, fake_id(9)), (900, fake_id(1))])]);
    f.run(&[node(big)], vec![(0, recycled("3"))], false);
    assert_eq!(f.dup_status(), DupStatus::Cleared);
}

#[test]
fn needs_check_clears_the_result_even_when_nothing_moved() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    f.set_duplicates(vec![(
        300,
        vec![(big, f.file_id("big.bin")), (900, fake_id(1))],
    )]);
    f.run(
        &[node(big)],
        vec![(
            0,
            Status::NeedsCheck {
                reason: CheckReason::ResultUnknown,
                bin_path: None,
            },
        )],
        false,
    );
    assert_eq!(f.dup_status(), DupStatus::Cleared);
}

#[test]
fn a_log_failure_clears_the_result_even_when_nothing_moved() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    f.set_duplicates(vec![(
        300,
        vec![(big, f.file_id("big.bin")), (900, fake_id(1))],
    )]);
    f.run(&[node(big)], vec![(0, in_use())], true);
    assert_eq!(f.dup_status(), DupStatus::Cleared);
}

#[test]
fn a_moved_temp_folder_file_clears_the_result_but_an_unmoved_one_does_not() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    let modified = fs::metadata(f.root.join("big.bin"))
        .unwrap()
        .modified()
        .ok();
    let temp = |f: &Fixture| {
        f.service.lock().temp_entries = Some((
            3,
            vec![TempEntry {
                path: f.root.join("big.bin"),
                size: 300,
                modified,
            }],
        ));
    };
    let target = Target::TempFile {
        measure_id: 3,
        index: 0,
    };
    f.set_duplicates(vec![(
        300,
        vec![(big, f.file_id("big.bin")), (900, fake_id(1))],
    )]);
    temp(&f);
    f.run(&[target], vec![(0, in_use())], false);
    assert!(matches!(f.dup_status(), DupStatus::Done { .. }));
    temp(&f);
    f.run(&[target], vec![(0, recycled("4"))], false);
    assert_eq!(f.dup_status(), DupStatus::Cleared);
}

#[test]
fn a_new_search_or_scan_lowers_the_cleared_notice() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    f.set_duplicates(vec![(300, vec![(big, fake_id(9)), (900, fake_id(1))])]);
    f.run(&[node(big)], vec![(0, recycled("5"))], false);
    assert_eq!(f.dup_status(), DupStatus::Cleared);
    let reservation = f
        .service
        .reserve_duplicates(f.scan_id, crate::scan::duplicates::MinSize::Kb100)
        .unwrap();
    assert_eq!(f.dup_status(), DupStatus::None);
    drop(reservation);
}

// --- v0.6 설계 2장: 중복 그룹 정리 준비 ---

/// `dup\a.bin`, `b.bin`, `c.bin`: 내용이 같은 120 KiB 파일 셋. 실제로 중복을 찾아 둔다.
fn dup_fixture() -> Fixture {
    let f = Fixture::with(|root| {
        fs::create_dir(root.join("dup")).unwrap();
        for name in ["a.bin", "b.bin", "c.bin"] {
            fs::write(root.join("dup").join(name), vec![7u8; 120 * 1024]).unwrap();
        }
    });
    f.search();
    f
}

impl Fixture {
    /// 실제 중복 찾기(100 KB 이상). 끝난 번호를 돌려준다.
    fn search(&self) -> u64 {
        let reservation = self
            .service
            .reserve_duplicates(self.scan_id, crate::scan::duplicates::MinSize::Kb100)
            .unwrap();
        let dup_id = reservation.dup_id;
        crate::scan::service::run_duplicates_worker(&self.service, reservation, |_| {});
        assert!(matches!(self.dup_status(), DupStatus::Done { .. }));
        dup_id
    }

    fn dup_id(&self) -> u64 {
        match self.dup_status() {
            DupStatus::Done { summary } => summary.dup_id,
            other => panic!("중복 결과 없음: {other:?}"),
        }
    }

    fn prepare_dup(&self, keep: &str, remove: &[&str]) -> Result<PlanView, DeleteError> {
        let request = DupRequest {
            dup_id: self.dup_id(),
            keep: self.node(keep),
            remove: remove.iter().map(|n| self.node(n)).collect(),
        };
        self.service
            .prepare_dup_delete(&self.app_dir, self.scan_id, self.generation(), &request)
    }

    fn stored_keep_dup_id(&self) -> Option<u64> {
        let inner = self.service.lock();
        inner
            .plan
            .as_ref()
            .and_then(|p| p.keep.as_ref())
            .map(|k| k.dup_id)
    }
}

#[test]
fn dup_prepare_stores_a_plan_with_the_keeper() {
    let f = dup_fixture();
    let view = f.prepare_dup("a.bin", &["b.bin", "c.bin"]).unwrap();
    assert_eq!(view.ready_count, 2);
    assert_eq!(view.ready_size, 2 * 120 * 1024);
    assert!(matches!(
        verdicts(&view)[..],
        [PlanVerdict::Ready { .. }, PlanVerdict::Ready { .. }]
    ));
    let keep = view.keep.unwrap();
    assert_eq!(keep.verdict, KeepVerdict::Ready);
    assert!(keep.path.ends_with(r"dup\a.bin"), "{}", keep.path);
    let inner = f.service.lock();
    let plan = inner.plan.as_ref().unwrap();
    let kept = plan.keep.as_ref().unwrap();
    assert_eq!(kept.spec.path, f.root.join(r"dup\a.bin"));
    assert_eq!(kept.spec.snapshot.facts.id, f.file_id(r"dup\a.bin"));
    assert_eq!(
        kept.spec.hash,
        *blake3::hash(&vec![7u8; 120 * 1024]).as_bytes()
    );
    assert_eq!(plan.entries.len(), 2);
    drop(inner);
    // 다른 탭의 준비는 남길 파일이 없다.
    let other = f.prepare(&[node(f.node("big.bin"))]).unwrap();
    assert!(other.keep.is_none());
    assert_eq!(f.stored_keep_dup_id(), None);
}

#[test]
fn dup_prepare_rejects_requests_outside_one_group() {
    let f = dup_fixture();
    let dup_id = f.dup_id();
    let (a, b, c) = (f.node("a.bin"), f.node("b.bin"), f.node("c.bin"));
    let ask = |keep, remove: Vec<NodeId>, dup_id| {
        f.service.prepare_dup_delete(
            &f.app_dir,
            f.scan_id,
            f.generation(),
            &DupRequest {
                dup_id,
                keep,
                remove,
            },
        )
    };
    assert_eq!(ask(a, vec![], dup_id), Err(DeleteError::NoTargets));
    assert_eq!(
        ask(a, vec![a, b], dup_id),
        Err(DeleteError::InvalidTarget),
        "남길 파일을 지움"
    );
    assert_eq!(
        ask(a, vec![b, b], dup_id),
        Err(DeleteError::InvalidTarget),
        "같은 파일 두 번"
    );
    let big = f.node("big.bin");
    assert_eq!(
        ask(a, vec![big], dup_id),
        Err(DeleteError::InvalidTarget),
        "그룹 밖 파일"
    );
    assert_eq!(
        ask(big, vec![b], dup_id),
        Err(DeleteError::InvalidTarget),
        "그룹 밖 남길 파일"
    );
    assert_eq!(ask(a, vec![9999], dup_id), Err(DeleteError::InvalidTarget));
    assert_eq!(
        ask(a, vec![b, c], dup_id + 1),
        Err(DeleteError::StaleScan),
        "다른 번호"
    );
    assert!(f.service.lock().plan.is_none());
    assert!(ask(a, vec![b, c], dup_id).is_ok());
}

#[test]
fn a_new_search_makes_the_old_dup_id_stale_for_prepare_and_execute() {
    let f = dup_fixture();
    let old = f.dup_id();
    let view = f.prepare_dup("a.bin", &["b.bin"]).unwrap();
    assert_eq!(f.stored_keep_dup_id(), Some(old));
    // 같은 트리에서 새로 찾기 시작(결과 지워짐): 실행 거절.
    let reservation = f
        .service
        .reserve_duplicates(f.scan_id, crate::scan::duplicates::MinSize::Kb100)
        .unwrap();
    assert_eq!(
        begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).err(),
        Some(DeleteError::Busy),
        "찾는 동안은 디스크 작업 중"
    );
    crate::scan::service::run_duplicates_worker(&f.service, reservation, |_| {});
    assert_ne!(f.dup_id(), old);
    // 새로 찾기를 끝내 번호가 바뀜: 예전 계획은 실행할 수 없다.
    assert_eq!(
        begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).err(),
        Some(DeleteError::StalePlan)
    );
    // 새 번호로 다시 준비하면 된다.
    let again = f.prepare_dup("a.bin", &["b.bin"]).unwrap();
    assert!(begin_delete(&f.service, f.scan_id, f.generation(), again.plan_id).is_ok());
}

#[test]
fn a_new_search_started_after_prepare_blocks_execute() {
    let f = dup_fixture();
    let view = f.prepare_dup("a.bin", &["b.bin"]).unwrap();
    let reservation = f
        .service
        .reserve_duplicates(f.scan_id, crate::scan::duplicates::MinSize::Kb100)
        .unwrap();
    // 취소해 결과 없이 끝남: 지금 중복 결과가 없다.
    reservation
        .cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    crate::scan::service::run_duplicates_worker(&f.service, reservation, |_| {});
    assert_eq!(f.dup_status(), DupStatus::None);
    assert_eq!(
        begin_delete(&f.service, f.scan_id, f.generation(), view.plan_id).err(),
        Some(DeleteError::StalePlan)
    );
}

#[test]
fn a_keeper_that_cannot_be_kept_blocks_the_whole_group() {
    let f = dup_fixture();
    // 해시 뒤 남길 파일에 하드 링크가 생겼다(D6: 하드 링크는 남길 파일이 될 수 없다).
    fs::hard_link(f.root.join(r"dup\a.bin"), f.root.join("a-link.bin")).unwrap();
    let view = f.prepare_dup("a.bin", &["b.bin", "c.bin"]).unwrap();
    assert_eq!(
        view.keep.clone().unwrap().verdict,
        KeepVerdict::Blocked {
            reason: BlockReason::HardLinked
        }
    );
    assert_eq!(
        verdicts(&view),
        vec![PlanVerdict::KeepBlocked, PlanVerdict::KeepBlocked]
    );
    assert_eq!((view.ready_count, view.ready_size), (0, 0));
    assert!(f.service.lock().plan.is_none(), "계획을 저장하지 않는다");
}

#[test]
fn a_pending_keeper_blocks_the_group() {
    let f = dup_fixture();
    f.service.lock().pending.push(Pending {
        id: f.file_id(r"dup\a.bin"),
        path: PathBuf::from(r"C:\elsewhere\a.bin"),
    });
    let view = f.prepare_dup("a.bin", &["b.bin"]).unwrap();
    assert_eq!(
        view.keep.clone().unwrap().verdict,
        KeepVerdict::Blocked {
            reason: BlockReason::PendingCheck
        }
    );
    assert_eq!(verdicts(&view), vec![PlanVerdict::KeepBlocked]);
}

/// 같은 내용·같은 수정 시각으로 다시 쓴다: 스캔 값(크기·수정 시각)은 그대로지만 변경 시각이 바뀐다.
fn rewrite_keeping_mtime(path: &Path) {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    fs::write(path, vec![7u8; 120 * 1024]).unwrap();
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(modified).unwrap();
}

#[test]
fn a_file_rewritten_after_hashing_is_caught_by_the_change_time() {
    let f = dup_fixture();
    let before = fileinfo::inspect(&f.root.join(r"dup\b.bin")).unwrap().0;
    rewrite_keeping_mtime(&f.root.join(r"dup\b.bin"));
    let after = fileinfo::inspect(&f.root.join(r"dup\b.bin")).unwrap().0;
    assert_eq!(
        (after.size, after.last_write),
        (before.size, before.last_write)
    );
    assert_ne!(after.change_time, before.change_time);
    // 지울 파일: 그 항목만 바뀜.
    let view = f.prepare_dup("a.bin", &["b.bin", "c.bin"]).unwrap();
    assert_eq!(
        verdicts(&view)[0],
        PlanVerdict::Changed {
            reason: ChangeReason::ChangeTime
        }
    );
    assert!(matches!(verdicts(&view)[1], PlanVerdict::Ready { .. }));
    assert_eq!(view.ready_count, 1);
    // 남길 파일: 그룹 전체를 막는다.
    let view = f.prepare_dup("b.bin", &["c.bin"]).unwrap();
    assert_eq!(
        view.keep.clone().unwrap().verdict,
        KeepVerdict::Changed {
            reason: ChangeReason::ChangeTime
        }
    );
    assert_eq!(verdicts(&view), vec![PlanVerdict::KeepBlocked]);
}

#[test]
fn a_keeper_failure_clears_the_duplicate_result_even_when_nothing_moved() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    f.set_duplicates(vec![(
        300,
        vec![(big, f.file_id("big.bin")), (900, fake_id(1))],
    )]);
    f.run(
        &[node(big)],
        vec![(
            0,
            Status::KeepFailed {
                reason: KeepReason::ContentDiffers,
            },
        )],
        false,
    );
    assert_eq!(f.dup_status(), DupStatus::Cleared);
}

#[test]
fn a_keeper_check_failing_after_the_last_move_clears_the_result() {
    let f = Fixture::new();
    let big = f.node("big.bin");
    f.set_duplicates(vec![(
        300,
        vec![(big, f.file_id("big.bin")), (900, fake_id(1))],
    )]);
    let mut result = batch(vec![(0, recycled("6"))]);
    result.keep_after = Some(KeepReason::Moved);
    f.run_with(&[node(big)], result);
    assert_eq!(f.dup_status(), DupStatus::Cleared);
    assert_eq!(f.root_size(), 20, "옮긴 파일은 트리에서 빠진다");
}

#[test]
fn dup_file_rows_carry_the_path_rule_marks() {
    let f = dup_fixture();
    f.service.set_app_dir(f.app_dir.clone());
    assert!(f.service.mark_rules.set(fake_rules(&f)).is_ok());
    let b = f.root.join(r"dup\b.bin");
    f.service.lock().pending.push(Pending {
        id: f.file_id(r"dup\b.bin"),
        path: b,
    });
    let page = f.service.duplicate_files(f.dup_id(), 0, 0, 10).unwrap();
    let marks: Vec<(String, Option<BlockReason>)> = page
        .items
        .iter()
        .map(|row| (row.name.clone(), row.block))
        .collect();
    assert_eq!(
        marks,
        vec![
            ("a.bin".to_string(), None),
            ("b.bin".to_string(), Some(BlockReason::PendingCheck)),
            ("c.bin".to_string(), None),
        ]
    );
}
