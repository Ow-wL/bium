//! 드라이브(볼륨) 정보. 진행률 어림(F-SCAN-2)에 쓴다. 읽기 전용이다.

use std::path::Path;

/// 경로가 드라이브의 맨 위(예: `C:\`)인지. 이때만 드라이브 사용량으로 진행률을 어림할 수 있다.
pub fn is_volume_root(path: &Path) -> bool {
    path.has_root() && path.parent().is_none()
}

/// 드라이브 전체를 스캔할 때, 진행률의 분모로 쓸 "사용 중인 용량"(바이트).
/// 드라이브의 맨 위가 아니거나 읽지 못하면 `None`(화면은 진행률 없이 표시한다).
pub fn estimated_total_bytes(root: &Path) -> Option<u64> {
    if !is_volume_root(root) {
        return None;
    }
    used_bytes(root)
}

#[cfg(windows)]
fn used_bytes(root: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    // Windows API는 끝에 0이 붙은 UTF-16 문자열을 받는다.
    let wide: Vec<u16> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: `wide`는 0으로 끝나는 문자열이고 호출이 끝날 때까지 살아 있다.
    // 값을 받을 두 변수는 쓰기 가능한 u64이고, 필요 없는 인자는 null로 넘긴다(문서상 허용).
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) };
    (ok != 0).then(|| total.saturating_sub(free))
}

#[cfg(not(windows))]
fn used_bytes(_root: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_drive_roots_count_as_volume_roots() {
        assert!(is_volume_root(Path::new(r"C:\")));
        assert!(!is_volume_root(Path::new(r"C:\Windows")));
        assert!(!is_volume_root(Path::new("relative")));
    }

    #[test]
    fn folders_have_no_estimate_but_their_drive_does() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(estimated_total_bytes(tmp.path()), None);

        // 임시 폴더가 있는 드라이브의 맨 위. 사용량을 읽기만 한다.
        let drive = tmp.path().ancestors().last().unwrap();
        assert!(estimated_total_bytes(drive).is_some_and(|used| used > 0));
    }
}
