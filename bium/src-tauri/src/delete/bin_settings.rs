//! 휴지통 설정 사전 차단(설계 4장).
//!
//! 실험에서 휴지통보다 큰 파일과 "휴지통 사용 안 함" 설정은 영구 삭제로 이어질 수 있는 조건이었다
//! (`IFileOperation`). 실행 API(`RecycleItem`)가 이 경우 오류를 돌려주는 것은 관측일 뿐이라,
//! 설정을 미리 읽어 "막으라"고 할 때 호출 전에 막는다. 이 값들을 "허용"의 근거로는 쓰지 않는다.

use super::BlockReason;
use std::ffi::OsStr;

const MIB: u64 = 1024 * 1024;

/// 레지스트리 DWORD 값 하나를 읽은 결과. 없음과 읽기 실패를 구분한다(실패를 없음으로 처리하면 차단이 조용히 빠진다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dword {
    /// 키나 값이 없다.
    Missing,
    /// 권한 오류, 형식 오류(DWORD가 아님) 등.
    Unreadable,
    Value(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinSettings {
    /// 정책 `NoRecycleFiles`(사용자 구성, `HKCU`).
    pub no_recycle_user: Dword,
    /// 같은 값이 `HKLM`에 있으면 이 앱이 보수적으로 막는다.
    pub no_recycle_machine: Dword,
    /// 정책 `RecycleBinSize`(볼륨 공간 대비 %, 모든 볼륨). `HKCU`와 `HKLM`.
    pub size_percent_user: Dword,
    pub size_percent_machine: Dword,
    /// 볼륨별 설정 `BitBucket\Volume\{GUID}\NukeOnDelete`.
    pub nuke_on_delete: Dword,
    /// 볼륨별 설정 `MaxCapacity`(MB).
    pub max_capacity_mb: Dword,
}

/// 판정을 통과했을 때, 볼륨별 설정이 없었는지(기록에 남긴다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Passed {
    pub volume_settings_missing: bool,
}

pub fn judge(
    settings: &BinSettings,
    file_size: u64,
    volume_total: u64,
) -> Result<Passed, BlockReason> {
    let all = [
        settings.no_recycle_user,
        settings.no_recycle_machine,
        settings.size_percent_user,
        settings.size_percent_machine,
        settings.nuke_on_delete,
        settings.max_capacity_mb,
    ];
    // 비율 정책은 0~100%다. 범위 밖 값은 형식 오류로 본다(고쳐서 쓰지 않는다).
    let bad_percent = |value: Dword| matches!(value, Dword::Value(v) if v > 100);
    if all.contains(&Dword::Unreadable)
        || bad_percent(settings.size_percent_user)
        || bad_percent(settings.size_percent_machine)
    {
        return Err(BlockReason::RecycleBinSettingsUnreadable);
    }
    let on = |value: Dword| matches!(value, Dword::Value(v) if v != 0);
    if on(settings.no_recycle_user) || on(settings.no_recycle_machine) {
        return Err(BlockReason::RecycleBinDisabledByPolicy);
    }
    if on(settings.nuke_on_delete) {
        return Err(BlockReason::RecycleBinDisabled);
    }
    if let Dword::Value(mb) = settings.max_capacity_mb
        && file_size > u64::from(mb) * MIB
    {
        return Err(BlockReason::TooBigForRecycleBin);
    }
    for percent in [settings.size_percent_user, settings.size_percent_machine] {
        if let Dword::Value(percent) = percent {
            // 곱셈 넘침을 피하려고 u128로 계산한다.
            let limit = u128::from(volume_total) * u128::from(percent) / 100;
            if u128::from(file_size) > limit {
                return Err(BlockReason::TooBigForRecycleBin);
            }
        }
    }
    Ok(Passed {
        volume_settings_missing: settings.nuke_on_delete == Dword::Missing
            || settings.max_capacity_mb == Dword::Missing,
    })
}

/// 이 PC의 설정을 읽는다(읽기만 한다). `volume_guid`는 `{...}` 형태.
pub fn read(volume_guid: &OsStr) -> BinSettings {
    imp::read(volume_guid)
}

/// `RegGetValueW`의 결과를 해석한다. 성공이어도 정확히 4바이트를 받았을 때만 값으로 믿는다.
fn classify(status: u32, size: u32, data: u32) -> Dword {
    const ERROR_SUCCESS: u32 = 0;
    // 키가 없거나 값이 없을 때 모두 이 코드다.
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    match status {
        ERROR_SUCCESS if size == 4 => Dword::Value(data),
        ERROR_FILE_NOT_FOUND => Dword::Missing,
        // 길이가 이상한 성공, 형식이 DWORD가 아님(ERROR_UNSUPPORTED_TYPE), 권한 없음 등.
        _ => Dword::Unreadable,
    }
}

#[cfg(windows)]
mod imp {
    use super::{BinSettings, Dword};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
    };

    const POLICIES: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
    const VOLUMES: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\";

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    fn dword(root: HKEY, key: &OsStr, value: &str) -> Dword {
        let key = wide(key);
        let value = wide(OsStr::new(value));
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: 문자열은 0으로 끝나고, `data`는 `size` 바이트를 쓸 수 있다. 형식은 REG_DWORD만 받는다.
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        super::classify(status, size, data)
    }

    pub fn read(volume_guid: &OsStr) -> BinSettings {
        let policies = OsStr::new(POLICIES);
        let mut volume = OsStr::new(VOLUMES).to_os_string();
        volume.push(volume_guid);
        BinSettings {
            no_recycle_user: dword(HKEY_CURRENT_USER, policies, "NoRecycleFiles"),
            no_recycle_machine: dword(HKEY_LOCAL_MACHINE, policies, "NoRecycleFiles"),
            size_percent_user: dword(HKEY_CURRENT_USER, policies, "RecycleBinSize"),
            size_percent_machine: dword(HKEY_LOCAL_MACHINE, policies, "RecycleBinSize"),
            nuke_on_delete: dword(HKEY_CURRENT_USER, &volume, "NukeOnDelete"),
            max_capacity_mb: dword(HKEY_CURRENT_USER, &volume, "MaxCapacity"),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{BinSettings, Dword};
    use std::ffi::OsStr;

    pub fn read(_volume_guid: &OsStr) -> BinSettings {
        BinSettings {
            no_recycle_user: Dword::Unreadable,
            no_recycle_machine: Dword::Unreadable,
            size_percent_user: Dword::Unreadable,
            size_percent_machine: Dword::Unreadable,
            nuke_on_delete: Dword::Unreadable,
            max_capacity_mb: Dword::Unreadable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * MIB;

    fn usual() -> BinSettings {
        BinSettings {
            no_recycle_user: Dword::Missing,
            no_recycle_machine: Dword::Missing,
            size_percent_user: Dword::Missing,
            size_percent_machine: Dword::Missing,
            nuke_on_delete: Dword::Value(0),
            max_capacity_mb: Dword::Value(10_000),
        }
    }

    fn judge_with(change: impl FnOnce(&mut BinSettings), size: u64) -> Result<Passed, BlockReason> {
        let mut settings = usual();
        change(&mut settings);
        judge(&settings, size, 500 * GB)
    }

    #[test]
    fn registry_results_are_classified_strictly() {
        assert_eq!(classify(0, 4, 7), Dword::Value(7));
        assert_eq!(classify(2, 0, 0), Dword::Missing);
        // 성공인데 길이가 4가 아니면 믿지 않는다.
        assert_eq!(classify(0, 2, 7), Dword::Unreadable);
        assert_eq!(classify(0, 0, 0), Dword::Unreadable);
        // 형식 다름(1630), 권한 없음(5).
        assert_eq!(classify(1630, 4, 0), Dword::Unreadable);
        assert_eq!(classify(5, 4, 0), Dword::Unreadable);
    }

    #[test]
    fn usual_settings_pass() {
        assert_eq!(
            judge_with(|_| {}, GB),
            Ok(Passed {
                volume_settings_missing: false
            })
        );
    }

    #[test]
    fn disabled_recycle_bin_blocks() {
        assert_eq!(
            judge_with(|s| s.nuke_on_delete = Dword::Value(1), 1),
            Err(BlockReason::RecycleBinDisabled)
        );
        assert_eq!(
            judge_with(|s| s.no_recycle_user = Dword::Value(1), 1),
            Err(BlockReason::RecycleBinDisabledByPolicy)
        );
        assert_eq!(
            judge_with(|s| s.no_recycle_machine = Dword::Value(1), 1),
            Err(BlockReason::RecycleBinDisabledByPolicy)
        );
        // 0은 꺼짐이다.
        assert!(judge_with(|s| s.no_recycle_user = Dword::Value(0), 1).is_ok());
    }

    #[test]
    fn size_limits_block_only_bigger_files() {
        let max = 10_000 * MIB;
        assert!(judge_with(|_| {}, max).is_ok()); // 같으면 통과(경계값은 VM에서 실제 동작을 확인한다)
        assert_eq!(
            judge_with(|_| {}, max + 1),
            Err(BlockReason::TooBigForRecycleBin)
        );
        // 정책 비율: 500 GB의 1% = 5 GB.
        let percent = |s: &mut BinSettings| s.size_percent_user = Dword::Value(1);
        assert!(judge_with(percent, 5 * GB).is_ok());
        assert_eq!(
            judge_with(percent, 5 * GB + 1),
            Err(BlockReason::TooBigForRecycleBin)
        );
        let machine = |s: &mut BinSettings| s.size_percent_machine = Dword::Value(1);
        assert_eq!(
            judge_with(machine, 6 * GB),
            Err(BlockReason::TooBigForRecycleBin)
        );
        // 어느 한도도 다른 한도를 덮지 않는다: MaxCapacity가 넉넉해도 비율 정책이 작으면 막는다.
        let both = |s: &mut BinSettings| {
            s.max_capacity_mb = Dword::Value(u32::MAX);
            s.size_percent_user = Dword::Value(1);
        };
        assert_eq!(
            judge_with(both, 6 * GB),
            Err(BlockReason::TooBigForRecycleBin)
        );
        // 100%를 넘는 비율은 형식 오류다.
        let over = |s: &mut BinSettings| s.size_percent_user = Dword::Value(101);
        assert_eq!(
            judge_with(over, 1),
            Err(BlockReason::RecycleBinSettingsUnreadable)
        );
        let full = |s: &mut BinSettings| {
            s.max_capacity_mb = Dword::Value(u32::MAX);
            s.size_percent_machine = Dword::Value(100);
        };
        assert!(judge_with(full, 500 * GB).is_ok());
    }

    #[test]
    fn missing_values_pass_but_are_reported() {
        let missing = |s: &mut BinSettings| {
            s.nuke_on_delete = Dword::Missing;
            s.max_capacity_mb = Dword::Missing;
        };
        assert_eq!(
            judge_with(missing, 100 * GB),
            Ok(Passed {
                volume_settings_missing: true
            })
        );
    }

    #[test]
    fn unreadable_values_block() {
        let setters: [fn(&mut BinSettings); 6] = [
            |s| s.no_recycle_user = Dword::Unreadable,
            |s| s.no_recycle_machine = Dword::Unreadable,
            |s| s.size_percent_user = Dword::Unreadable,
            |s| s.size_percent_machine = Dword::Unreadable,
            |s| s.nuke_on_delete = Dword::Unreadable,
            |s| s.max_capacity_mb = Dword::Unreadable,
        ];
        for set in setters {
            assert_eq!(
                judge_with(set, 1),
                Err(BlockReason::RecycleBinSettingsUnreadable)
            );
        }
    }

    /// 이 PC 임시 폴더 볼륨의 설정을 읽기만 한다(바꾸지 않는다).
    #[cfg(windows)]
    #[test]
    fn this_pc_settings_are_readable() {
        let temp = tempfile::tempdir().unwrap();
        let real = crate::delete::policy::real_path(temp.path()).unwrap();
        let volume = crate::delete::volume::check(&real).expect("내장 NTFS 디스크");
        let settings = read(&volume.guid);
        let values = [
            settings.no_recycle_user,
            settings.no_recycle_machine,
            settings.size_percent_user,
            settings.size_percent_machine,
            settings.nuke_on_delete,
            settings.max_capacity_mb,
        ];
        assert!(!values.contains(&Dword::Unreadable), "{settings:?}");
    }
}
