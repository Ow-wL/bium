//! 휴지통 이동 결과 판정(설계 5.3).
//!
//! 판정 함수 `judge`는 OS에서 관찰한 값만 받는 순수 함수다. 관찰은 `verify_bin_item`(휴지통 안 새 항목의
//! 위치·종류·ID)과 `probe_original`(원래 경로에 무엇이 있는지), `volume::still_mapped`(드라이브 매핑)가 한다.
//! "휴지통에 있음"은 위치와 파일 ID를 모두 확인한 경우에만 말한다.

use super::fileinfo::{self, FileId};
use super::path;
use super::snapshot::{self, ChangeReason, Snapshot, TakeError};
use super::{BlockReason, check::Verdict};
use crate::delete::keep::KeepReason;
use serde::Serialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// 항목 하나의 최종 상태.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Status {
    /// 휴지통으로 옮겼고, 휴지통 안 위치와 파일 ID를 확인했다.
    Recycled {
        #[serde(serialize_with = "lossy_path")]
        bin_path: PathBuf,
    },
    /// 호출하지 않았다: 보호·조건에 걸림.
    Blocked { reason: BlockReason },
    /// 호출하지 않았다: 확인 창 뒤에 파일이 바뀜.
    Changed { reason: ChangeReason },
    /// 옮기지 못했고 원본이 그대로다(또는 호출 전 재확인을 못 해 호출하지 않았다).
    Failed { reason: FailReason },
    /// 결과를 확인할 수 없다. 배치를 멈춘다.
    NeedsCheck {
        reason: CheckReason,
        #[serde(serialize_with = "lossy_optional_path")]
        bin_path: Option<PathBuf>,
    },
    /// 앞 항목에서 멈추거나 취소해 시도하지 않았다.
    NotAttempted,
    /// 중복 정리에서 남길 파일을 확인하지 못해 호출하지 않았다(v0.6 설계 3장). 파일은 손대지 않았다.
    KeepFailed { reason: KeepReason },
}

/// 경로를 표시용 문자열로 적는다. 짝이 맞지 않는 UTF-16이 있어도 실패하지 않는다(그 글자만 대체 문자).
/// 기본 직렬화는 이런 경로에서 실패해, 화면 이벤트와 기록이 통째로 빠진다.
fn lossy_path<S: serde::Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&path.to_string_lossy())
}

fn lossy_optional_path<S: serde::Serializer>(
    path: &Option<PathBuf>,
    s: S,
) -> Result<S::Ok, S::Error> {
    match path {
        Some(path) => lossy_path(path, s),
        None => s.serialize_none(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "code", rename_all = "camelCase")]
pub enum FailReason {
    /// 이 드라이브에 휴지통이 없다(`COPYENGINE_E_RECYCLE_BIN_NOT_FOUND`).
    NoRecycleBin,
    /// 휴지통 사용 안 함(`COPYENGINE_E_RECYCLE_FORCE_NUKE`).
    RecycleBinDisabled,
    /// 휴지통보다 크다(`COPYENGINE_E_RECYCLE_SIZE_TOO_BIG`).
    TooBig,
    /// 경로가 길다(`COPYENGINE_E_RECYCLE_PATH_TOO_LONG`).
    PathTooLong,
    /// 다른 프로그램이 사용 중.
    InUse,
    AccessDenied,
    /// 실행 직전 재확인에서 파일을 열지 못해 호출하지 않았다(Win32 오류 코드).
    CannotRecheck(u32),
    /// 그 밖의 HRESULT.
    Other(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckReason {
    /// 확인한 파일이 아닌 다른 파일이 휴지통으로 갔다.
    WrongFileRecycled,
    /// 옮겨졌는지, 어디로 갔는지 확인할 수 없다.
    ResultUnknown,
    /// 실패라고 했는데 원본이 사라졌다.
    FailedButGone,
}

/// 배치를 계속할지.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Batch {
    Continue,
    Stop,
}

/// 휴지통 안 새 항목을 확인한 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinItem {
    /// 내 휴지통 폴더 바로 아래의 일반 파일이다.
    Verified { id: FileId, path: PathBuf },
    /// 위치·종류를 확인하지 못했다.
    Unverified,
}

/// 호출 뒤 원래 경로에 있는 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Original {
    /// 없다.
    Gone,
    /// 승인한 파일이 그대로 있다.
    SameFile,
    /// 다른 파일이 있다.
    OtherFile,
    /// 열지 못했다.
    Unreadable,
}

/// `RecycleItem` 호출 뒤 관찰한 값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    /// 원값 그대로의 HRESULT.
    pub hr: i32,
    /// 반환된 휴지통 항목(없으면 `None`)과 그 확인 결과.
    pub item: Option<BinItem>,
    pub original: Original,
    /// 드라이브 문자가 여전히 같은 볼륨·장치를 가리킨다.
    pub mapping_unchanged: bool,
}

const S_OK: i32 = 0;
/// `RecycleItem`이 문서에 적힌 반환값으로 "자식 항목은 따로 처리하지 말라"고 답한 것. GitHub VM(Windows
/// 10.0.26100)에서 보통 파일 하나를 실제로 옮기고 이 값을 돌려줬다. `S_OK`와 같은 사후 확인을 모두 거친다.
pub const COPYENGINE_S_DONT_PROCESS_CHILDREN: i32 = 0x0027_0008;

/// 완료로 볼 수 있는 성공 코드. 나머지 성공 코드(보류·무시·처리 안 함 등)는 완료가 아닐 수 있다.
fn completed(hr: i32) -> bool {
    hr == S_OK || hr == COPYENGINE_S_DONT_PROCESS_CHILDREN
}

pub fn judge(observed: &Observed, approved: FileId) -> (Status, Batch) {
    let unknown = |bin_path| {
        (
            Status::NeedsCheck {
                reason: CheckReason::ResultUnknown,
                bin_path,
            },
            Batch::Stop,
        )
    };
    // 드라이브 매핑이 바뀌었거나 확인하지 못했으면, 어떤 관찰도 같은 볼륨의 것이라고 말할 수 없다.
    // 휴지통 경로도 알리지 않는다(설계 3.3: 실행 뒤 매핑이 바뀌면 `NeedsCheck`).
    if !observed.mapping_unchanged {
        return unknown(None);
    }
    if observed.hr < 0 {
        return match observed.original {
            Original::SameFile => (
                Status::Failed {
                    reason: fail_reason(observed.hr),
                },
                Batch::Continue,
            ),
            Original::Gone => (
                Status::NeedsCheck {
                    reason: CheckReason::FailedButGone,
                    bin_path: None,
                },
                Batch::Stop,
            ),
            Original::OtherFile | Original::Unreadable => unknown(None),
        };
    }
    // 완료로 볼 수 없는 성공 코드(보류·무시 등).
    if !completed(observed.hr) {
        return unknown(None);
    }
    match &observed.item {
        Some(BinItem::Verified { id, path }) if *id != approved => (
            Status::NeedsCheck {
                reason: CheckReason::WrongFileRecycled,
                bin_path: Some(path.clone()),
            },
            Batch::Stop,
        ),
        Some(BinItem::Verified { path, .. })
            if matches!(observed.original, Original::Gone | Original::OtherFile) =>
        {
            (
                Status::Recycled {
                    bin_path: path.clone(),
                },
                Batch::Continue,
            )
        }
        // 위치는 확인했지만 원래 경로를 확인하지 못함: 휴지통 경로는 알린다.
        Some(BinItem::Verified { path, .. }) => unknown(Some(path.clone())),
        Some(BinItem::Unverified) | None => unknown(None),
    }
}

/// 실패 HRESULT의 사유.
pub fn fail_reason(hr: i32) -> FailReason {
    match hr as u32 {
        0x8027_003A => FailReason::NoRecycleBin,
        0x8027_0036 => FailReason::RecycleBinDisabled,
        0x8027_0037 => FailReason::TooBig,
        0x8027_0038 => FailReason::PathTooLong,
        // COPYENGINE_E_SHARING_VIOLATION_SRC, HRESULT_FROM_WIN32(ERROR_SHARING_VIOLATION)
        0x8027_0027 | 0x8007_0020 => FailReason::InUse,
        0x8007_0005 => FailReason::AccessDenied,
        _ => FailReason::Other(hr),
    }
}

/// 실행 직전 재확인에서 걸린 경우의 상태(호출하지 않음, 배치 계속).
pub fn not_called(verdict: Verdict) -> Status {
    match verdict {
        Verdict::Blocked(reason) => Status::Blocked { reason },
        Verdict::Changed(reason) => Status::Changed { reason },
        Verdict::Unreadable(code) => Status::Failed {
            reason: FailReason::CannotRecheck(code),
        },
    }
}

/// 이 드라이브의 내 휴지통 폴더: `X:\$Recycle.Bin\<SID>`.
pub fn bin_dir(letter: u8, sid: &OsStr) -> PathBuf {
    let mut dir = PathBuf::from(format!("{}:\\$Recycle.Bin", letter as char));
    dir.push(sid);
    dir
}

/// `item`이 `bin_dir` 바로 아래인지(구성 요소 비교. `$R` 같은 이름 모양은 보지 않는다).
pub fn is_direct_child(item: &Path, bin_dir: &Path) -> bool {
    match (path::parse(item), path::parse(bin_dir)) {
        (Some(item), Some(dir)) => {
            item.letter == dir.letter
                && item.names.len() == dir.names.len() + 1
                && dir
                    .names
                    .iter()
                    .zip(&item.names)
                    .all(|(d, i)| path::same_name(d, i) == Some(true))
        }
        _ => false,
    }
}

/// Shell이 돌려준 휴지통 항목 경로를 확인한다: `bin_dir` 바로 아래, 상위 폴더에 링크 없음,
/// 링크를 따라가지 않고 연 일반 파일, 그 핸들의 볼륨이 원본과 같은 볼륨(`volume_serial`),
/// 그 핸들의 실제 경로도 `bin_dir` 바로 아래.
pub fn verify_bin_item(item: &Path, bin_dir: &Path, volume_serial: u64) -> BinItem {
    if !is_direct_child(item, bin_dir) || snapshot::check_ancestors(item).is_err() {
        return BinItem::Unverified;
    }
    let Ok((facts, super::policy::RealDir::Found(real))) = fileinfo::inspect(item) else {
        return BinItem::Unverified;
    };
    if !plain_file(&facts) || facts.id.volume != volume_serial {
        return BinItem::Unverified;
    }
    if !is_direct_child(&real, bin_dir) {
        return BinItem::Unverified;
    }
    BinItem::Verified {
        id: facts.id,
        path: real,
    }
}

/// 휴지통 안 항목은 일반 파일이기만 하면 된다(폴더·링크·클라우드 파일이 아님). 링크 수·시스템 속성은
/// 원본에서 이미 막았으므로 여기서는 보지 않는다.
fn plain_file(facts: &fileinfo::FileFacts) -> bool {
    use snapshot::attr;
    !facts.directory
        && facts.reparse_tag == 0
        && facts.attributes & (attr::DIRECTORY | attr::REPARSE_POINT | attr::CLOUD) == 0
}

/// 호출 뒤 원래 경로를 다시 열어 본다.
pub fn probe_original(recorded: &Path, approved: &Snapshot) -> Original {
    match snapshot::take(recorded) {
        Ok(now) if now.facts.id == approved.facts.id => Original::SameFile,
        Ok(_) => Original::OtherFile,
        Err(TakeError::Changed(ChangeReason::Missing)) => Original::Gone,
        Err(_) => Original::Unreadable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: FileId = FileId {
        volume: 1,
        id: [7; 16],
    };
    const OTHER: FileId = FileId {
        volume: 1,
        id: [8; 16],
    };

    fn bin() -> PathBuf {
        PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-1\$RABC.txt")
    }

    fn verified(id: FileId) -> Option<BinItem> {
        Some(BinItem::Verified { id, path: bin() })
    }

    fn observed(hr: u32, item: Option<BinItem>, original: Original, mapped: bool) -> Observed {
        Observed {
            hr: hr as i32,
            item,
            original,
            mapping_unchanged: mapped,
        }
    }

    fn stop(reason: CheckReason, bin_path: Option<PathBuf>) -> (Status, Batch) {
        (Status::NeedsCheck { reason, bin_path }, Batch::Stop)
    }

    /// 설계 5.3 표의 모든 줄.
    #[test]
    fn every_row_of_the_result_table() {
        use Original::*;
        let unknown = || stop(CheckReason::ResultUnknown, None);
        let mut cases: Vec<(Observed, (Status, Batch))> = vec![
            // S_OK + 검증된 항목 + 같은 ID + 원래 경로 없음/다른 파일 + 매핑 그대로 → Recycled
            (
                observed(0, verified(ID), Gone, true),
                (Status::Recycled { bin_path: bin() }, Batch::Continue),
            ),
            (
                observed(0, verified(ID), OtherFile, true),
                (Status::Recycled { bin_path: bin() }, Batch::Continue),
            ),
            // 다른 파일이 휴지통으로 감(다른 조건과 상관없이)
            (
                observed(0, verified(OTHER), Gone, true),
                stop(CheckReason::WrongFileRecycled, Some(bin())),
            ),
            // 매핑이 바뀌면 무엇을 봤든 경로 없이 확인 필요(실패 코드여도).
            (observed(0, verified(OTHER), SameFile, false), unknown()),
            (observed(0, verified(ID), Gone, false), unknown()),
            (observed(0x8027_0037, None, SameFile, false), unknown()),
            // 검증 실패, 원래 경로 확인 불가, 원래 파일이 남음, 매핑 바뀜
            (
                observed(0, Some(BinItem::Unverified), Gone, true),
                unknown(),
            ),
            (
                observed(0, verified(ID), Unreadable, true),
                stop(CheckReason::ResultUnknown, Some(bin())),
            ),
            (
                observed(0, verified(ID), SameFile, true),
                stop(CheckReason::ResultUnknown, Some(bin())),
            ),
            // S_OK가 아닌 성공 코드, 성공인데 반환 항목 없음
            (observed(0x0027_0001, verified(ID), Gone, true), unknown()),
            (observed(1, verified(ID), Gone, true), unknown()),
            (observed(0, None, Gone, true), unknown()),
            // 실패 코드
            (
                observed(0x8027_0037, None, SameFile, true),
                (
                    Status::Failed {
                        reason: FailReason::TooBig,
                    },
                    Batch::Continue,
                ),
            ),
            (
                observed(0x8027_003A, None, Gone, true),
                stop(CheckReason::FailedButGone, None),
            ),
            (observed(0x8027_0027, None, Unreadable, true), unknown()),
            (observed(0x8027_0027, None, OtherFile, true), unknown()),
        ];
        // 완료 성공 코드 둘은 같은 표를 따른다: S_OK 줄을 0x00270008로 바꿔 한 번 더 확인한다.
        let same: Vec<_> = cases
            .iter()
            .filter(|(o, _)| o.hr == S_OK)
            .map(|(o, e)| {
                let mut o = o.clone();
                o.hr = COPYENGINE_S_DONT_PROCESS_CHILDREN;
                (o, e.clone())
            })
            .collect();
        assert!(same.len() >= 8, "S_OK 줄이 빠졌다");
        cases.extend(same);
        // 다른 성공 코드는 관찰이 모두 맞아도 확인 필요(PENDING, USER_IGNORED, NOT_HANDLED, S_FALSE).
        for hr in [0x0027_000B, 0x0027_0005, 0x0027_0003, 1] {
            cases.push((observed(hr, verified(ID), Gone, true), unknown()));
        }
        for (input, expected) in cases {
            assert_eq!(judge(&input, ID), expected, "{input:?}");
        }
    }

    #[test]
    fn failure_codes_have_reasons() {
        let reason = |hr: u32| fail_reason(hr as i32);
        assert_eq!(reason(0x8027_003A), FailReason::NoRecycleBin);
        assert_eq!(reason(0x8027_0036), FailReason::RecycleBinDisabled);
        assert_eq!(reason(0x8027_0037), FailReason::TooBig);
        assert_eq!(reason(0x8027_0038), FailReason::PathTooLong);
        assert_eq!(reason(0x8027_0027), FailReason::InUse);
        assert_eq!(reason(0x8007_0020), FailReason::InUse);
        assert_eq!(reason(0x8007_0005), FailReason::AccessDenied);
        assert_eq!(
            reason(0x8007_0057),
            FailReason::Other(0x8007_0057_u32 as i32)
        );
    }

    #[test]
    fn calls_not_made_keep_their_reason() {
        assert_eq!(
            not_called(Verdict::Changed(ChangeReason::Size)),
            Status::Changed {
                reason: ChangeReason::Size
            }
        );
        assert_eq!(
            not_called(Verdict::Blocked(BlockReason::SyncFolder)),
            Status::Blocked {
                reason: BlockReason::SyncFolder
            }
        );
        assert_eq!(
            not_called(Verdict::Unreadable(32)),
            Status::Failed {
                reason: FailReason::CannotRecheck(32)
            }
        );
    }

    #[test]
    fn bin_item_must_be_a_direct_child_of_my_bin_folder() {
        let dir = bin_dir(b'C', OsStr::new("S-1-5-21-1"));
        assert_eq!(dir, PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-1"));
        assert!(is_direct_child(
            Path::new(r"c:\$RECYCLE.BIN\s-1-5-21-1\$RX.txt"),
            &dir
        ));
        for bad in [
            r"C:\$Recycle.Bin\S-1-5-21-1",
            r"C:\$Recycle.Bin\S-1-5-21-1\$RX\inner.txt",
            r"C:\$Recycle.Bin\S-1-5-21-2\$RX.txt",
            r"D:\$Recycle.Bin\S-1-5-21-1\$RX.txt",
            r"C:\Users\me\$RX.txt",
            r"\\?\C:\$Recycle.Bin\S-1-5-21-1\$RX.txt",
        ] {
            assert!(!is_direct_child(Path::new(bad), &dir), "{bad}");
        }
    }

    /// 2층: 휴지통 대신 임시 폴더를 "휴지통 폴더"로 두고 확인 절차를 시험한다. 휴지통을 쓰지 않는다.
    #[cfg(windows)]
    #[test]
    fn bin_item_verification_on_disk() {
        use std::fs;
        let temp = tempfile::tempdir().unwrap();
        let root = crate::delete::policy::real_path(temp.path()).unwrap();
        let fake_bin = root.join("bin");
        fs::create_dir(&fake_bin).unwrap();
        let item = fake_bin.join("$RABC.txt");
        fs::write(&item, b"x").unwrap();
        let id = fileinfo::inspect(&item).unwrap().0.id;
        assert_eq!(
            verify_bin_item(&item, &fake_bin, id.volume),
            BinItem::Verified {
                id,
                path: item.clone()
            }
        );
        // 원본과 다른 볼륨의 항목은 확인으로 치지 않는다.
        assert_eq!(
            verify_bin_item(&item, &fake_bin, id.volume ^ 1),
            BinItem::Unverified
        );
        // 없는 항목, 폴더, 한 단계 더 아래.
        assert_eq!(
            verify_bin_item(&fake_bin.join("none"), &fake_bin, id.volume),
            BinItem::Unverified
        );
        let sub = fake_bin.join("$RDIR");
        fs::create_dir(&sub).unwrap();
        assert_eq!(
            verify_bin_item(&sub, &fake_bin, id.volume),
            BinItem::Unverified
        );
        fs::write(sub.join("a"), b"x").unwrap();
        assert_eq!(
            verify_bin_item(&sub.join("a"), &fake_bin, id.volume),
            BinItem::Unverified
        );

        // 원래 경로 확인.
        let original = root.join("orig.txt");
        fs::write(&original, b"x").unwrap();
        let approved = snapshot::take(&original).unwrap();
        assert_eq!(probe_original(&original, &approved), Original::SameFile);
        fs::remove_file(&original).unwrap();
        fs::write(&original, b"y").unwrap();
        assert_eq!(probe_original(&original, &approved), Original::OtherFile);
        fs::remove_file(&original).unwrap();
        assert_eq!(probe_original(&original, &approved), Original::Gone);
    }
}
