//! 휴지통 이동 실행(설계 2.2, 5.3). **휴지통 API를 부르는 곳은 이 모듈의 `shell::Shell::recycle` 하나뿐이고,
//! 그 함수에 닿는 길은 `execute` 하나뿐이다**(F-DEL-4).
//!
//! 한 항목의 순서: 기록 `intent`(디스크까지) → 실행 직전 재확인 → `RecycleItem` 한 번 → 결과 관찰·판정 →
//! 기록 `outcome`(디스크까지). 결과를 확인할 수 없으면(`NeedsCheck`) 그 자리에서 배치를 멈추고,
//! 기록을 쓰지 못해도 멈춘다. 남은 항목은 `NotAttempted`다. 실패했을 때 영구 삭제로 넘어가는 길은 없다.
//!
//! 재확인·호출·관찰은 `Steps`로 묶어, 배치 순서와 정지 규칙은 가짜 단계로 항상 시험한다(설계 9장 1층).
//! 실제 휴지통을 쓰는 시험은 일회용 VM에서만 한다(9장 3층).

use super::check::{self, Cleared, Context, Expect, Verdict};
use super::journal::{self, JobId, Journal};
use super::outcome::{self, Batch, BinItem, Observed, Status};
use super::path;
use super::snapshot::Snapshot;
use super::volume;
use serde::Serialize;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// 확인 창에서 승인된 항목 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approved {
    /// 기록에서 배치 안 순서로 쓰는 번호.
    pub seq: u32,
    /// 스캔이 기록한 경로. Shell에 이 경로를 넘긴다.
    pub path: PathBuf,
    /// 확인 창 시점의 스냅샷(승인 기준).
    pub snapshot: Snapshot,
}

/// `RecycleItem`이 돌려준 새 항목.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Returned {
    /// 돌려준 항목이 없다.
    None,
    /// 항목은 있는데 파일 시스템 경로를 얻지 못했다.
    NoPath,
    Path(PathBuf),
}

/// 휴지통 호출 한 번의 결과. HRESULT는 원값 그대로다(0보다 큰 "완료 아님" 코드를 성공으로 뭉개지 않는다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub hr: i32,
    pub item: Returned,
}

/// 한 항목의 재확인·호출·관찰. 실제로는 `ShellSteps`, 시험에서는 가짜를 쓴다.
pub trait Steps {
    fn recheck(&mut self, item: &Approved) -> Result<Cleared, Verdict>;
    fn recycle(&mut self, item: &Approved) -> Call;
    fn observe(&mut self, item: &Approved, cleared: &Cleared, call: &Call) -> Observed;
}

/// 항목 하나의 결과.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemResult {
    pub seq: u32,
    #[serde(flatten)]
    pub status: Status,
    /// 결과를 기록 파일에 남기지 못했다(화면에 실제 결과와 함께 알린다).
    pub log_failed: bool,
}

/// 배치를 끝까지 하지 않은 이유.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stopped {
    /// 결과를 확인할 수 없는 항목이 있어 멈췄다.
    NeedsCheck,
    /// 기록을 쓰지 못해 멈췄다.
    LogFailed,
    /// 사용자가 남은 항목을 취소했다.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchResult {
    pub items: Vec<ItemResult>,
    pub stopped: Option<Stopped>,
}

/// 배치를 시작하지 못한 이유. 이때는 어떤 항목도 시도하지 않았다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "code", rename_all = "camelCase")]
pub enum StartError {
    /// 내 SID를 읽지 못했다(휴지통 위치를 확인할 수 없다).
    NoSid,
    /// 배치 ID 난수를 만들지 못했다.
    NoJobId,
    /// COM 초기화나 휴지통 폴더 항목을 얻지 못했다(HRESULT).
    ShellUnavailable(i32),
}

/// 단일 삭제 함수. 승인된 항목을 순서대로 휴지통으로 보낸다.
///
/// 이 함수는 부른 스레드에서 COM을 초기화하므로, 전용 작업 스레드에서 불러야 한다.
/// `journal`은 이미 잠금을 잡고 연 기록이다(열지 못했으면 이 함수까지 오지 않는다).
/// `on_item`은 항목 하나가 끝날 때마다 불린다(진행 표시).
pub fn execute(
    items: &[Approved],
    ctx: &Context,
    journal: &mut Journal,
    cancel: &AtomicBool,
    on_item: impl FnMut(usize, &ItemResult),
) -> Result<BatchResult, StartError> {
    execute_with(items, ctx, journal, cancel, on_item, &mut |_| {})
}

/// `execute`의 본체. `before_call`은 실행 직전 재확인을 통과한 뒤, Shell 항목을 만들기 바로 전에 불린다.
/// 제품 경로(`execute`)는 아무것도 하지 않는 함수를 넘긴다. VM 통합 테스트만 이 자리에서 파일을
/// 바꿔치기하고 Shell 호출 횟수를 센다(설계 9장 3층).
fn execute_with(
    items: &[Approved],
    ctx: &Context,
    journal: &mut Journal,
    cancel: &AtomicBool,
    on_item: impl FnMut(usize, &ItemResult),
    before_call: &mut dyn FnMut(&Approved),
) -> Result<BatchResult, StartError> {
    let sid = super::sync::current_sid().ok_or(StartError::NoSid)?;
    let job = JobId::new().map_err(|_| StartError::NoJobId)?;
    let shell = shell::Shell::new().map_err(StartError::ShellUnavailable)?;
    // 회전 실패는 배치를 막지 않는다(현재 기록에 이어 쓴다).
    let _ = journal.rotate_if_over(journal::ROTATE_AT);
    let mut steps = ShellSteps {
        ctx,
        sid: &sid,
        shell,
        before_call,
    };
    Ok(run(items, &mut steps, journal, &job, cancel, on_item))
}

/// 배치 순서와 정지 규칙. `Steps`만 바꿔 끼워 시험한다.
pub(crate) fn run(
    items: &[Approved],
    steps: &mut dyn Steps,
    journal: &mut Journal,
    job: &JobId,
    cancel: &AtomicBool,
    mut on_item: impl FnMut(usize, &ItemResult),
) -> BatchResult {
    let mut results = Vec::with_capacity(items.len());
    let mut stopped = None;
    for (index, item) in items.iter().enumerate() {
        if stopped.is_none() && cancel.load(Ordering::Relaxed) {
            stopped = Some(Stopped::Cancelled);
        }
        if stopped.is_some() {
            let result = ItemResult {
                seq: item.seq,
                status: Status::NotAttempted,
                log_failed: false,
            };
            on_item(index, &result);
            results.push(result);
            continue;
        }

        // 기록이 디스크에 내려간 뒤에만 재확인·호출한다. 못 쓰면 이 항목부터 시도하지 않는다.
        if journal
            .intent(job, item.seq, &item.path, &item.snapshot.facts)
            .is_err()
        {
            stopped = Some(Stopped::LogFailed);
            let result = ItemResult {
                seq: item.seq,
                status: Status::NotAttempted,
                log_failed: true,
            };
            on_item(index, &result);
            results.push(result);
            continue;
        }

        let (status, batch, settings_missing, bin_id) = match steps.recheck(item) {
            // 재확인에서 걸리면 부르지 않는다. 파일은 손대지 않은 상태이므로 배치는 계속한다.
            Err(verdict) => (outcome::not_called(verdict), Batch::Continue, None, None),
            Ok(cleared) => {
                let call = steps.recycle(item);
                let observed = steps.observe(item, &cleared, &call);
                let (status, batch) = outcome::judge(&observed, item.snapshot.facts.id);
                let bin_id = match &observed.item {
                    Some(BinItem::Verified { id, .. }) => Some(*id),
                    _ => None,
                };
                (
                    status,
                    batch,
                    Some(cleared.settings.volume_settings_missing),
                    bin_id,
                )
            }
        };

        let log_failed = journal
            .outcome(job, item.seq, &status, settings_missing, bin_id)
            .is_err();
        if batch == Batch::Stop {
            stopped = Some(Stopped::NeedsCheck);
        } else if log_failed {
            stopped = Some(Stopped::LogFailed);
        }
        let result = ItemResult {
            seq: item.seq,
            status,
            log_failed,
        };
        on_item(index, &result);
        results.push(result);
    }
    BatchResult {
        items: results,
        stopped,
    }
}

/// 실제 단계: 재확인은 `check::assess`, 호출은 Shell, 관찰은 휴지통 위치·원래 경로·드라이브 매핑.
struct ShellSteps<'a> {
    ctx: &'a Context,
    sid: &'a OsStr,
    shell: shell::Shell,
    before_call: &'a mut dyn FnMut(&Approved),
}

impl Steps for ShellSteps<'_> {
    fn recheck(&mut self, item: &Approved) -> Result<Cleared, Verdict> {
        check::assess(self.ctx, &item.path, Expect::Approved(&item.snapshot))
    }

    fn recycle(&mut self, item: &Approved) -> Call {
        (self.before_call)(item);
        self.shell.recycle(&item.path)
    }

    fn observe(&mut self, item: &Approved, cleared: &Cleared, call: &Call) -> Observed {
        let observed = observe(item, cleared, call, self.sid);
        // 시험 빌드에서만: VM 통합 테스트 로그에 판정 전 관찰을 남긴다(제품 빌드에는 없다).
        #[cfg(test)]
        eprintln!("관찰: {call:?} → {observed:?}");
        observed
    }
}

fn observe(item: &Approved, cleared: &Cleared, call: &Call, sid: &OsStr) -> Observed {
    let letter = path::parse(&item.path).map(|p| p.letter);
    let bin_item = match &call.item {
        Returned::None => None,
        Returned::NoPath => Some(BinItem::Unverified),
        Returned::Path(returned) => Some(match letter {
            Some(letter) => outcome::verify_bin_item(
                returned,
                &outcome::bin_dir(letter, sid),
                cleared.snapshot.facts.id.volume,
            ),
            None => BinItem::Unverified,
        }),
    };
    Observed {
        hr: call.hr,
        item: bin_item,
        original: outcome::probe_original(&item.path, &item.snapshot),
        mapping_unchanged: letter.is_some_and(|l| volume::still_mapped(l, &cleared.volume)),
    }
}

/// Shell 호출. 이 모듈 밖에서는 쓸 수 없다.
mod shell {
    use super::{Call, Returned};
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        BHID_Transfer, FOLDERID_RecycleBinFolder, IShellItem, ITransferSource, KF_FLAG_DEFAULT,
        SHCreateItemFromParsingName, SHGetKnownFolderItem, SIGDN_FILESYSPATH, TSF_NORMAL,
    };
    use windows::core::{HSTRING, Interface};

    #[cfg(test)]
    thread_local! {
        /// 이 스레드에서 `RecycleItem`을 실제로 부른 횟수(시험 빌드에만 있다).
        pub static RECYCLE_ITEM_CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// 이 스레드의 COM 초기화. 버리면 해제한다.
    struct Com;

    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: `Shell::new`에서 초기화에 성공했을 때만 만들어지고, 같은 스레드에서 버려진다(`Shell`은 Send가 아니다).
            unsafe { CoUninitialize() };
        }
    }

    /// 필드는 선언 순서대로 해제된다: COM 객체(`bin`)를 먼저 놓고 COM 해제(`_com`)를 마지막에 한다.
    pub struct Shell {
        bin: IShellItem,
        _com: Com,
    }

    impl Shell {
        pub fn new() -> Result<Shell, i32> {
            // SAFETY: 인자 없는 초기화. 실패(다른 방식으로 이미 초기화됨 등)면 해제하지 않는다.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr.is_err() {
                return Err(hr.0);
            }
            let com = Com;
            // SAFETY: 알려진 폴더 ID 상수의 포인터를 넘긴다.
            let bin: IShellItem =
                unsafe { SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None) }
                    .map_err(|e| e.code().0)?;
            Ok(Shell { bin, _com: com })
        }

        /// `ITransferSource::RecycleItem`을 한 번 부른다. 실패해도 다른 방법(영구 삭제 등)으로 넘어가지 않는다.
        pub fn recycle(&self, path: &Path) -> Call {
            let failed = |e: windows::core::Error| Call {
                hr: e.code().0,
                item: Returned::None,
            };
            let wide = HSTRING::from(path.as_os_str());
            // SAFETY: 아래 호출은 모두 COM 계약대로 유효한 인터페이스와 널 종료 문자열을 넘긴다.
            let item: IShellItem = match unsafe { SHCreateItemFromParsingName(&wide, None) } {
                Ok(item) => item,
                Err(e) => return failed(e),
            };
            let parent = match unsafe { item.GetParent() } {
                Ok(parent) => parent,
                Err(e) => return failed(e),
            };
            let source: ITransferSource =
                match unsafe { parent.BindToHandler(None, &BHID_Transfer) } {
                    Ok(source) => source,
                    Err(e) => return failed(e),
                };
            // `windows` 크레이트의 `RecycleItem` 래퍼는 0 이상인 HRESULT를 모두 `Ok`로 바꾼다.
            // "보류"·"무시" 같은 완료 아님 코드를 구분하려고 함수 테이블을 직접 불러 원값을 받는다.
            let mut out: *mut core::ffi::c_void = std::ptr::null_mut();
            // VM 통합 테스트가 Shell 항목 만들기 단계가 아니라 `RecycleItem`까지 갔는지 확인한다.
            #[cfg(test)]
            RECYCLE_ITEM_CALLS.with(|n| n.set(n.get() + 1));
            // SAFETY: `source`·`item`·`bin`은 살아 있는 인터페이스이고, `out`은 출력 포인터 하나를 받을 자리다.
            let hr = unsafe {
                (Interface::vtable(&source).RecycleItem)(
                    Interface::as_raw(&source),
                    Interface::as_raw(&item),
                    Interface::as_raw(&self.bin),
                    TSF_NORMAL.0 as u32,
                    &mut out,
                )
            };
            // 실패 코드일 때 출력 포인터는 쓰지 않는다(규약상 널이어야 하고, 아니어도 해제하다 잘못될 위험을 지지 않는다).
            let returned = if hr.0 >= 0 && !out.is_null() {
                // SAFETY: 성공한 호출이 넘긴 참조 하나를 소유권째 받는다(버릴 때 해제된다).
                let newly = unsafe { IShellItem::from_raw(out) };
                match file_system_path(&newly) {
                    Some(path) => Returned::Path(path),
                    None => Returned::NoPath,
                }
            } else {
                Returned::None
            };
            Call {
                hr: hr.0,
                item: returned,
            }
        }
    }

    fn file_system_path(item: &IShellItem) -> Option<PathBuf> {
        // SAFETY: 성공하면 COM 메모리에 할당된 널 종료 문자열을 받고, 복사한 뒤 해제한다.
        unsafe {
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            if raw.is_null() {
                return None;
            }
            let text = OsString::from_wide(raw.as_wide());
            CoTaskMemFree(Some(raw.0 as *const _));
            Some(PathBuf::from(text))
        }
    }
}

/// 3층: 실제 휴지통을 쓰는 통합 테스트. `vm-tests` 기능을 켠 시험 빌드에만 들어가고, 일회용 VM에서만 돈다
/// (`vm_tests.rs` 맨 위 참고).
#[cfg(all(test, windows, feature = "vm-tests"))]
mod vm_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delete::BlockReason;
    use crate::delete::bin_settings::Passed;
    use crate::delete::fileinfo::{FileFacts, FileId};
    use crate::delete::outcome::{CheckReason, FailReason, Original};
    use crate::delete::snapshot::ChangeReason;
    use crate::delete::volume::Volume;
    use std::collections::VecDeque;

    fn facts(n: u8) -> FileFacts {
        FileFacts {
            id: FileId {
                volume: 9,
                id: [n; 16],
            },
            size: 10,
            last_write: 1,
            change_time: 1,
            attributes: 0x20,
            reparse_tag: 0,
            links: 1,
            directory: false,
        }
    }

    fn item(seq: u32) -> Approved {
        let path = PathBuf::from(format!(r"C:\t\{seq}.txt"));
        Approved {
            seq,
            path: path.clone(),
            snapshot: Snapshot {
                facts: facts(seq as u8),
                real_path: path,
            },
        }
    }

    fn cleared(item: &Approved) -> Cleared {
        Cleared {
            snapshot: item.snapshot.clone(),
            volume: Volume {
                guid: "{v}".into(),
                total_bytes: 1 << 30,
                device: r"\Device\HarddiskVolume3".into(),
            },
            settings: Passed {
                volume_settings_missing: true,
            },
        }
    }

    /// 항목마다 미리 정한 결과를 내는 가짜 단계. Shell 호출 횟수를 센다.
    #[derive(Default)]
    struct Fake {
        rechecks: VecDeque<Result<(), Verdict>>,
        observations: VecDeque<(i32, Option<BinItem>, Original, bool)>,
        calls: Vec<u32>,
        /// 첫 호출 뒤 사용자가 취소 단추를 누른 상황.
        cancel_after_call: Option<&'static AtomicBool>,
    }

    impl Steps for Fake {
        fn recheck(&mut self, item: &Approved) -> Result<Cleared, Verdict> {
            self.rechecks
                .pop_front()
                .unwrap_or(Ok(()))
                .map(|()| cleared(item))
        }
        fn recycle(&mut self, item: &Approved) -> Call {
            self.calls.push(item.seq);
            if let Some(cancel) = self.cancel_after_call {
                cancel.store(true, Ordering::Relaxed);
            }
            Call {
                hr: 0,
                item: Returned::None,
            }
        }
        fn observe(&mut self, _: &Approved, _: &Cleared, _: &Call) -> Observed {
            let (hr, item, original, mapping_unchanged) =
                self.observations.pop_front().expect("관찰 결과");
            Observed {
                hr,
                item,
                original,
                mapping_unchanged,
            }
        }
    }

    fn recycled(item: &Approved) -> (i32, Option<BinItem>, Original, bool) {
        (
            0,
            Some(BinItem::Verified {
                id: item.snapshot.facts.id,
                path: PathBuf::from(format!(r"C:\$Recycle.Bin\S-1\$R{}.txt", item.seq)),
            }),
            Original::Gone,
            true,
        )
    }

    fn journal_dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn run_fake(
        items: &[Approved],
        fake: &mut Fake,
        cancel: &AtomicBool,
    ) -> (BatchResult, Vec<String>) {
        let dir = journal_dir();
        let (mut journal, _) = Journal::open(dir.path()).unwrap();
        let job = JobId::new().unwrap();
        let mut seen = Vec::new();
        let result = run(items, fake, &mut journal, &job, cancel, |i, r| {
            seen.push((i, r.seq));
        });
        assert_eq!(
            seen,
            (0..items.len())
                .map(|i| (i, items[i].seq))
                .collect::<Vec<_>>(),
            "항목마다 한 번씩 순서대로 알린다"
        );
        drop(journal);
        let text = std::fs::read_to_string(dir.path().join(journal::LOG_FILE)).unwrap_or_default();
        let phases = text
            .lines()
            .map(|l| {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                format!("{}:{}", v["phase"].as_str().unwrap(), v["seq"])
            })
            .collect();
        (result, phases)
    }

    fn statuses(result: &BatchResult) -> Vec<Status> {
        result.items.iter().map(|r| r.status.clone()).collect()
    }

    #[test]
    fn all_recycled_writes_intent_then_outcome_for_each() {
        let items = [item(0), item(1)];
        let mut fake = Fake::default();
        fake.observations
            .extend([recycled(&items[0]), recycled(&items[1])]);
        let (result, phases) = run_fake(&items, &mut fake, &AtomicBool::new(false));
        assert_eq!(result.stopped, None);
        assert!(matches!(result.items[0].status, Status::Recycled { .. }));
        assert!(matches!(result.items[1].status, Status::Recycled { .. }));
        assert_eq!(fake.calls, [0, 1]);
        assert_eq!(phases, ["intent:0", "outcome:0", "intent:1", "outcome:1"]);
    }

    #[test]
    fn needs_check_stops_the_batch_before_the_next_shell_call() {
        let items = [item(0), item(1), item(2)];
        let mut fake = Fake::default();
        // 첫 항목: 성공이라는데 휴지통 항목을 확인하지 못함 → 확인 필요, 정지.
        fake.observations
            .push_back((0, Some(BinItem::Unverified), Original::Gone, true));
        let (result, phases) = run_fake(&items, &mut fake, &AtomicBool::new(false));
        assert_eq!(result.stopped, Some(Stopped::NeedsCheck));
        assert_eq!(
            statuses(&result),
            [
                Status::NeedsCheck {
                    reason: CheckReason::ResultUnknown,
                    bin_path: None
                },
                Status::NotAttempted,
                Status::NotAttempted
            ]
        );
        assert_eq!(fake.calls, [0], "뒤 항목은 Shell을 부르지 않는다");
        assert_eq!(phases, ["intent:0", "outcome:0"]);
    }

    #[test]
    fn wrong_file_recycled_stops_with_bin_path() {
        let items = [item(0), item(1)];
        let mut fake = Fake::default();
        let mut wrong = recycled(&items[1]); // 다른 파일 ID
        wrong.2 = Original::OtherFile;
        fake.observations.push_back(wrong);
        let (result, _) = run_fake(&items, &mut fake, &AtomicBool::new(false));
        assert!(matches!(
            result.items[0].status,
            Status::NeedsCheck {
                reason: CheckReason::WrongFileRecycled,
                bin_path: Some(_)
            }
        ));
        assert_eq!(result.items[1].status, Status::NotAttempted);
        assert_eq!(fake.calls, [0]);
    }

    #[test]
    fn failed_or_not_called_items_do_not_stop_the_batch() {
        let items = [item(0), item(1), item(2), item(3)];
        let mut fake = Fake::default();
        fake.rechecks.extend([
            Err(Verdict::Changed(ChangeReason::Size)),
            Err(Verdict::Blocked(BlockReason::SyncFolder)),
            Ok(()),
            Ok(()),
        ]);
        // 셋째: 사용 중이라 실패했고 원본이 그대로.
        fake.observations
            .push_back((0x8027_0027u32 as i32, None, Original::SameFile, true));
        fake.observations.push_back(recycled(&items[3]));
        let (result, phases) = run_fake(&items, &mut fake, &AtomicBool::new(false));
        assert_eq!(result.stopped, None);
        assert_eq!(
            statuses(&result)[..3],
            [
                Status::Changed {
                    reason: ChangeReason::Size
                },
                Status::Blocked {
                    reason: BlockReason::SyncFolder
                },
                Status::Failed {
                    reason: FailReason::InUse
                },
            ]
        );
        assert!(matches!(result.items[3].status, Status::Recycled { .. }));
        assert_eq!(fake.calls, [2, 3], "재확인에서 걸린 항목은 부르지 않는다");
        assert_eq!(
            phases.len(),
            8,
            "부르지 않은 항목도 intent·outcome을 남긴다"
        );
    }

    #[test]
    fn unreadable_on_recheck_is_failed_cannot_recheck() {
        let items = [item(0)];
        let mut fake = Fake::default();
        fake.rechecks.push_back(Err(Verdict::Unreadable(2)));
        let (result, _) = run_fake(&items, &mut fake, &AtomicBool::new(false));
        assert_eq!(
            result.items[0].status,
            Status::Failed {
                reason: FailReason::CannotRecheck(2)
            }
        );
        assert!(fake.calls.is_empty());
    }

    #[test]
    fn cancel_marks_the_rest_not_attempted() {
        let items = [item(0), item(1)];
        let mut fake = Fake::default();
        let cancel = AtomicBool::new(true);
        let (result, phases) = run_fake(&items, &mut fake, &cancel);
        assert_eq!(result.stopped, Some(Stopped::Cancelled));
        assert_eq!(
            statuses(&result),
            [Status::NotAttempted, Status::NotAttempted]
        );
        assert!(fake.calls.is_empty());
        assert!(phases.is_empty());
    }

    #[test]
    fn cancel_during_an_item_finishes_it_and_skips_the_rest() {
        let items = [item(0), item(1), item(2)];
        let cancel: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let mut fake = Fake {
            cancel_after_call: Some(cancel),
            ..Fake::default()
        };
        fake.observations.push_back(recycled(&items[0]));
        let (result, phases) = run_fake(&items, &mut fake, cancel);
        assert_eq!(result.stopped, Some(Stopped::Cancelled));
        assert!(matches!(result.items[0].status, Status::Recycled { .. }));
        assert_eq!(
            statuses(&result)[1..],
            [Status::NotAttempted, Status::NotAttempted]
        );
        assert_eq!(fake.calls, [0]);
        assert_eq!(phases, ["intent:0", "outcome:0"]);
    }

    #[test]
    fn outcome_log_failure_after_a_move_reports_it_and_stops() {
        let items = [item(0), item(1)];
        let mut fake = Fake::default();
        fake.observations.push_back(recycled(&items[0]));
        let dir = journal_dir();
        let (mut journal, _) = Journal::open(dir.path()).unwrap();
        // intent 하나는 쓰고, 옮긴 뒤 outcome 쓰기에서 실패한다.
        journal.fail_after_for_test(1);
        let job = JobId::new().unwrap();
        let result = run(
            &items,
            &mut fake,
            &mut journal,
            &job,
            &AtomicBool::new(false),
            |_, _| {},
        );
        assert!(
            matches!(result.items[0].status, Status::Recycled { .. }),
            "실제 결과는 그대로 알린다"
        );
        assert!(result.items[0].log_failed);
        assert_eq!(result.stopped, Some(Stopped::LogFailed));
        assert_eq!(result.items[1].status, Status::NotAttempted);
        assert_eq!(fake.calls, [0], "기록을 못 남기면 뒤 항목은 부르지 않는다");
    }

    #[test]
    fn odd_bin_paths_still_serialize_for_the_screen_and_the_log() {
        use std::os::windows::ffi::OsStringExt;
        // 짝이 맞지 않는 UTF-16이 든 휴지통 경로도 화면 이벤트·기록에서 빠지지 않는다.
        let odd = PathBuf::from(std::ffi::OsString::from_wide(&[
            b'C' as u16,
            b':' as u16,
            b'\\' as u16,
            0xD800,
        ]));
        let item = ItemResult {
            seq: 0,
            status: Status::Recycled {
                bin_path: odd.clone(),
            },
            log_failed: false,
        };
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["status"], "recycled");
        assert!(json["binPath"].as_str().unwrap().starts_with("C:\\"));
        let check = Status::NeedsCheck {
            reason: CheckReason::WrongFileRecycled,
            bin_path: Some(odd),
        };
        assert!(serde_json::to_value(&check).is_ok());
        let none = Status::NeedsCheck {
            reason: CheckReason::ResultUnknown,
            bin_path: None,
        };
        assert_eq!(
            serde_json::to_value(&none).unwrap()["binPath"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn log_failure_stops_before_any_shell_call() {
        let items = [item(0), item(1)];
        let mut fake = Fake::default();
        let dir = journal_dir();
        let (mut journal, _) = Journal::open(dir.path()).unwrap();
        journal.poison_for_test();
        let job = JobId::new().unwrap();
        let result = run(
            &items,
            &mut fake,
            &mut journal,
            &job,
            &AtomicBool::new(false),
            |_, _| {},
        );
        assert_eq!(result.stopped, Some(Stopped::LogFailed));
        assert!(result.items[0].log_failed);
        assert_eq!(
            statuses(&result),
            [Status::NotAttempted, Status::NotAttempted]
        );
        assert!(fake.calls.is_empty(), "intent를 못 쓰면 부르지 않는다");
    }

    #[test]
    fn real_observation_without_bin_item_on_a_temp_file() {
        // 실제 관찰 함수: 휴지통을 부르지 않고, 원래 경로에 파일이 그대로 있을 때 실패 코드 → Failed.
        let temp = tempfile::tempdir().unwrap();
        let file = crate::delete::policy::real_path(temp.path())
            .unwrap()
            .join("keep.txt");
        std::fs::write(&file, b"x").unwrap();
        let snapshot = crate::delete::snapshot::take(&file).unwrap();
        let volume = volume::check(&file).unwrap();
        let approved = Approved {
            seq: 0,
            path: file.clone(),
            snapshot: snapshot.clone(),
        };
        let cleared = Cleared {
            snapshot,
            volume,
            settings: Passed {
                volume_settings_missing: false,
            },
        };
        let call = Call {
            hr: 0x8027_0037u32 as i32,
            item: Returned::None,
        };
        let observed = observe(&approved, &cleared, &call, OsStr::new("S-1-5-21-0"));
        assert_eq!(observed.original, Original::SameFile);
        assert!(observed.mapping_unchanged);
        assert_eq!(observed.item, None);
        // 휴지통 밖 경로를 돌려받았다고 해도 확인된 휴지통 항목이 아니다.
        let fake_return = Call {
            hr: 0,
            item: Returned::Path(file.clone()),
        };
        let observed = observe(&approved, &cleared, &fake_return, OsStr::new("S-1-5-21-0"));
        assert_eq!(observed.item, Some(BinItem::Unverified));
        assert!(file.exists());
    }
}
