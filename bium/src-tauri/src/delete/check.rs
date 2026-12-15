//! 한 항목의 판정(설계 2.1의 2, 2.2의 3-2). 준비 때와 실행 직전에 같은 순서를 쓴다.
//!
//! 순서: 기록 경로의 보호 규칙(열기 전) → 스냅샷 → 비교(준비: 스캔 값, 실행: 승인한 스냅샷) →
//! 두 경로 보호 규칙 → 파일 자체 조건 → 두 경로의 상위 폴더 링크 → 드라이브 → 휴지통 설정 → 동기화 폴더.
//! 하나라도 걸리면 그 자리에서 멈추고, 파일은 열어 보기만 한다.

use super::BlockReason;
use super::bin_settings::{self, Passed};
use super::policy::{self, Roots};
use super::snapshot::{self, ChangeReason, ScanValues, Snapshot, TakeError};
use super::sync::{self, SyncRoots};
use super::volume::{self, Volume};
use std::path::Path;

/// 준비·실행 한 번 동안 쓰는 규칙. 시작할 때 한 번 읽는다.
#[derive(Debug, Clone)]
pub struct Context {
    pub roots: Roots,
    pub sync: SyncRoots,
}

impl Context {
    /// 이 PC의 보호 경로와 동기화 폴더를 읽는다. 하나라도 확인하지 못하면 이번 준비·실행 전체를 막는다.
    pub fn load(app_data: &Path, scan_root: Option<&Path>) -> Result<Self, BlockReason> {
        Ok(Self {
            roots: policy::resolve(app_data, scan_root)?,
            sync: SyncRoots::load()?,
        })
    }
}

/// 무엇과 비교할지.
#[derive(Debug, Clone, Copy)]
pub enum Expect<'a> {
    /// 준비 때: 스캔이 기록한 값.
    Scan(ScanValues),
    /// 실행 직전: 확인 창 시점의 스냅샷.
    Approved(&'a Snapshot),
}

/// 모든 검사를 통과한 항목.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleared {
    pub snapshot: Snapshot,
    pub volume: Volume,
    pub settings: Passed,
}

/// 통과하지 못한 이유.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Blocked(BlockReason),
    Changed(ChangeReason),
    /// 열지 못했다(Win32 오류 코드). 준비 때는 `Blocked(CannotOpen)`, 실행 때는 `Failed(재확인할 수 없음)`로 알린다.
    Unreadable(u32),
}

impl From<BlockReason> for Verdict {
    fn from(reason: BlockReason) -> Self {
        Verdict::Blocked(reason)
    }
}

/// `recorded`(스캔이 기록한 경로)를 판정한다.
pub fn assess(ctx: &Context, recorded: &Path, expect: Expect) -> Result<Cleared, Verdict> {
    let (snapshot, volume) = inspect(ctx, recorded, expect)?;
    let settings = bin_settings::judge(
        &bin_settings::read(&volume.guid),
        snapshot.facts.size,
        volume.total_bytes,
    )?;
    let real = snapshot.real_path.as_path();
    ctx.sync.check(real, sync::cf_state(real))?;
    Ok(Cleared {
        snapshot,
        volume,
        settings,
    })
}

/// 중복 정리에서 남길 파일을 판정한다(v0.6 설계 D6). 그 자리에서 지울 수 있는 파일과 같은 조건을 보되,
/// 휴지통 설정만 보지 않는다(남길 파일은 휴지통으로 가지 않는다).
pub fn assess_keep(ctx: &Context, recorded: &Path, expect: Expect) -> Result<Kept, Verdict> {
    let (snapshot, volume) = inspect(ctx, recorded, expect)?;
    let real = snapshot.real_path.as_path();
    ctx.sync.check(real, sync::cf_state(real))?;
    Ok(Kept { snapshot, volume })
}

/// 남길 파일 판정을 통과한 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub snapshot: Snapshot,
    pub volume: Volume,
}

/// 휴지통 설정·동기화 폴더를 뺀 공통 검사: 보호 경로, 스냅샷, 파일 조건, 상위 폴더, 드라이브.
fn inspect(ctx: &Context, recorded: &Path, expect: Expect) -> Result<(Snapshot, Volume), Verdict> {
    // 보호 경로는 열어 보지도 않는다.
    ctx.roots.check_one(recorded)?;
    let snapshot = snapshot::take(recorded).map_err(|err| match (err, expect) {
        // 실행 직전에 없어졌으면 "재확인할 수 없음"이다(설계 5.2). ERROR_FILE_NOT_FOUND = 2.
        (TakeError::Changed(ChangeReason::Missing), Expect::Approved(_)) => Verdict::Unreadable(2),
        (TakeError::Changed(reason), _) => Verdict::Changed(reason),
        (TakeError::Blocked(reason), _) => Verdict::Blocked(reason),
        (TakeError::Unreadable(code), _) => Verdict::Unreadable(code),
    })?;
    match expect {
        Expect::Scan(scan) => snapshot::compare_scan(&scan, &snapshot),
        Expect::Approved(approved) => snapshot::compare_snapshot(approved, &snapshot),
    }
    .map_err(Verdict::Changed)?;
    let real = snapshot.real_path.as_path();
    ctx.roots.check_target(recorded, Some(real))?;
    snapshot::file_conditions(&snapshot.facts)?;
    // Shell에는 기록 경로를 넘기므로 그 상위 폴더도 직접 연다. 두 경로는 대소문자를 무시하고 같다고
    // 봤지만, 대소문자를 구분하는 폴더에서는 `link`(정션)와 `LINK`(실제 폴더)가 다른 항목일 수 있다.
    snapshot::check_ancestors(recorded)?;
    snapshot::check_ancestors(real)?;
    let volume = volume::check(real)?;
    Ok((snapshot, volume))
}

/// 2층: 임시 폴더의 실제 파일로 전체 순서를 확인한다. 휴지통을 쓰지 않는다.
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::delete::policy::{RootParts, real_path};
    use std::fs;
    use std::path::PathBuf;

    /// 이 PC의 보호 경로와 동기화 폴더. 앱 설정 폴더는 테스트에 없는 곳으로 둔다.
    fn context() -> Context {
        Context::load(Path::new(r"C:\Nowhere\bium-settings"), None).expect("규칙")
    }

    fn scan_of(path: &Path) -> ScanValues {
        let meta = fs::metadata(path).unwrap();
        ScanValues {
            size: meta.len(),
            modified: meta.modified().ok(),
        }
    }

    fn temp_file(name: &str, body: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let file = real_path(temp.path()).unwrap().join(name);
        fs::write(&file, body).unwrap();
        (temp, file)
    }

    #[test]
    fn a_plain_temp_file_is_cleared_then_rechecked() {
        let ctx = context();
        let (_temp, file) = temp_file("bium-check.bin", b"12345");
        let cleared = assess(&ctx, &file, Expect::Scan(scan_of(&file))).expect("통과");
        assert_eq!(cleared.snapshot.facts.size, 5);
        assert_eq!(cleared.snapshot.real_path, file);
        // 실행 직전 재확인: 그대로면 통과.
        let again = assess(&ctx, &file, Expect::Approved(&cleared.snapshot)).expect("재확인");
        assert_eq!(again.snapshot, cleared.snapshot);
        assert_eq!(again.volume, cleared.volume);

        // 내용이 바뀌면 재확인에서 걸린다.
        fs::write(&file, b"123456").unwrap();
        assert!(matches!(
            assess(&ctx, &file, Expect::Approved(&cleared.snapshot)),
            Err(Verdict::Changed(_))
        ));
        // 스캔 뒤 크기가 바뀌었으면 준비에서 걸린다.
        let stale = ScanValues {
            size: 5,
            ..scan_of(&file)
        };
        assert_eq!(
            assess(&ctx, &file, Expect::Scan(stale)),
            Err(Verdict::Changed(ChangeReason::Size))
        );
        fs::remove_file(&file).unwrap();
        assert_eq!(
            assess(&ctx, &file, Expect::Scan(stale)),
            Err(Verdict::Changed(ChangeReason::Missing))
        );
        // 실행 직전에 없어졌으면 "재확인할 수 없음"(설계 5.2).
        assert_eq!(
            assess(&ctx, &file, Expect::Approved(&cleared.snapshot)),
            Err(Verdict::Unreadable(2))
        );
    }

    #[test]
    fn a_path_through_a_junction_is_blocked() {
        let ctx = context();
        let (temp, _) = temp_file("unused.txt", b"x");
        let root = real_path(temp.path()).unwrap();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        let inner = target.join("in.txt");
        fs::write(&inner, b"x").unwrap();
        let junction = root.join("junction");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let through = junction.join("in.txt");
        let result = assess(&ctx, &through, Expect::Scan(scan_of(&inner)));
        // 두 경로 불일치(PathMismatch)가 먼저 걸린다. 어느 쪽이든 막혀야 한다.
        assert!(
            matches!(
                result,
                Err(Verdict::Blocked(
                    BlockReason::PathMismatch | BlockReason::LinkInPath
                ))
            ),
            "{result:?}"
        );
        // 정션을 지나지 않는 실제 경로는 통과한다.
        assert!(assess(&ctx, &inner, Expect::Scan(scan_of(&inner))).is_ok());
        fs::remove_dir(&junction).unwrap();
    }

    #[test]
    fn protected_and_special_targets_are_blocked_in_order() {
        let ctx = context();
        // 보호 경로는 열기 전에 막힌다(존재하지 않는 이름이라도 같은 사유).
        let windows = crate::scan::system_paths::SystemDirs::current()
            .windows
            .unwrap();
        let scan = ScanValues {
            size: 0,
            modified: None,
        };
        assert_eq!(
            assess(&ctx, &windows.join("bium-not-here.dll"), Expect::Scan(scan)),
            Err(Verdict::Blocked(BlockReason::Protected(
                crate::delete::Protect::Windows
            )))
        );

        // 하드 링크가 둘인 파일.
        let (temp, file) = temp_file("linked.txt", b"x");
        fs::hard_link(&file, file.with_file_name("linked-2.txt")).unwrap();
        assert_eq!(
            assess(&ctx, &file, Expect::Scan(scan_of(&file))),
            Err(Verdict::Blocked(BlockReason::HardLinked))
        );

        // 짧은 이름(8.3)으로 기록된 경로: 실제 경로와 달라 막힌다(이 볼륨에서 짧은 이름이 켜져 있을 때).
        // 프로필 폴더 이름까지 짧은 이름이면(CI의 `C:\Users\RUNNER~1`) 경로 규칙이 먼저 "다른 사용자의
        // 프로필"로 막는다. 어느 쪽이든 막히면 된다.
        let dir = real_path(temp.path())
            .unwrap()
            .join("long folder name for bium");
        fs::create_dir(&dir).unwrap();
        let inner = dir.join("a.txt");
        fs::write(&inner, b"x").unwrap();
        if let Some(short) = short_name(&inner).filter(|s| s != &inner) {
            let result = assess(&ctx, &short, Expect::Scan(scan_of(&inner)));
            assert!(
                matches!(
                    result,
                    Err(Verdict::Blocked(
                        BlockReason::PathMismatch
                            | BlockReason::Protected(crate::delete::Protect::OtherUserProfile)
                    ))
                ),
                "{result:?}"
            );
        }
        drop(temp);

        // 다른 사용자 규칙 등 보호 경로가 없는 가짜 규칙에서도 동기화 폴더는 막힌다.
        let (_temp2, synced) = temp_file("synced.txt", b"x");
        let fake = Context {
            roots: Roots::new(RootParts::default()),
            sync: SyncRoots::from_paths(vec![synced.parent().unwrap().to_path_buf()]).unwrap(),
        };
        assert_eq!(
            assess(&fake, &synced, Expect::Scan(scan_of(&synced))),
            Err(Verdict::Blocked(BlockReason::SyncFolder))
        );
    }

    fn short_name(path: &Path) -> Option<PathBuf> {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: 입력은 0으로 끝나고 출력 버퍼는 그 길이만큼 쓸 수 있다.
        let len = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) }
            as usize;
        (len > 0 && len < buf.len())
            .then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])))
    }
}
