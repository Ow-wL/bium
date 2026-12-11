//! 드라이브·볼륨 판정(설계 3.3). 허용: 로컬 고정 디스크 + NTFS + 내장 디스크 연결 방식 + 마운트 관리자가 붙인 드라이브 문자.
//!
//! `subst`나 `DefineDosDeviceW`로 만든 드라이브는 `GetDriveTypeW`가 고정 디스크라고 답한다. 휴지통이 없어
//! 실험에서 영구 삭제가 일어난 곳이라, 드라이브 문자를 세 가지로 교차 확인한다:
//! 1. 드라이브 문자로 얻은 볼륨 GUID(마운트 관리자 등록. `subst` 드라이브는 여기서 실패한다)
//! 2. 대상 파일 핸들이 실제로 있는 볼륨의 GUID
//! 3. 드라이브 문자와 볼륨 GUID가 가리키는 장치 이름(`QueryDosDeviceW`의 첫 문자열 = 현재 매핑)이 같음

use super::BlockReason;
use std::ffi::OsString;
use std::path::Path;

/// `GetDriveTypeW`의 고정 디스크 값.
pub const DRIVE_FIXED: u32 = 3;
/// `STORAGE_BUS_TYPE`의 USB 값.
pub const BUS_USB: i32 = 7;

/// 내장 디스크로 인정하는 연결 방식(`STORAGE_BUS_TYPE`). 이 목록 밖의 값은 모두 막는다.
/// SCSI 1, ATAPI 2, ATA 3, RAID 8, SAS 10, SATA 11, Virtual 14(가상 머신의 디스크),
/// 저장소 공간 16, NVMe 17, SCM 18, UFS 19.
/// 막는 값: 알 수 없음 0, 1394 4, SSA 5, Fibre 6, USB 7, iSCSI 9, SD 12, MMC 13,
/// 파일 기반 가상 디스크 15(VHD 파일이 이동식 디스크에 있을 수 있다), 그 밖의 값.
const INTERNAL_BUSES: [i32; 11] = [1, 2, 3, 8, 10, 11, 14, 16, 17, 18, 19];

/// 판정에 쓰는 사실들. OS에서 읽지 못한 값은 `None`이다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VolumeFacts {
    pub drive_type: u32,
    pub file_system: Option<String>,
    /// 드라이브 문자로 얻은 볼륨 GUID(`{...}` 부분).
    pub letter_volume: Option<String>,
    /// 대상 핸들로 얻은 볼륨 GUID.
    pub handle_volume: Option<String>,
    /// `QueryDosDeviceW("X:")`의 첫 문자열.
    pub letter_device: Option<OsString>,
    /// `QueryDosDeviceW("Volume{...}")`의 첫 문자열.
    pub volume_device: Option<OsString>,
    /// 볼륨이 걸친 모든 디스크의 버스 종류. 하나라도 확인하지 못하면 `None`.
    pub buses: Option<Vec<i32>>,
    /// 볼륨 전체 크기(바이트). 휴지통 비율 정책 계산에 쓴다.
    pub total_bytes: Option<u64>,
}

/// 판정을 통과한 볼륨.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    /// `{...}` 형태의 볼륨 GUID. 휴지통 설정 레지스트리 키 이름이다.
    pub guid: OsString,
    pub total_bytes: u64,
    /// 드라이브 문자가 가리키는 장치 이름(`QueryDosDeviceW`의 첫 문자열).
    pub device: OsString,
}

pub fn judge(facts: &VolumeFacts) -> Result<Volume, BlockReason> {
    if facts.drive_type != DRIVE_FIXED {
        return Err(BlockReason::NotFixedDrive);
    }
    match &facts.file_system {
        None => return Err(BlockReason::VolumeCheckFailed),
        Some(fs) if !fs.eq_ignore_ascii_case("NTFS") => return Err(BlockReason::NotNtfs),
        Some(_) => {}
    }
    let Some(letter_volume) = &facts.letter_volume else {
        return Err(BlockReason::AliasDrive);
    };
    let Some(handle_volume) = &facts.handle_volume else {
        return Err(BlockReason::VolumeCheckFailed);
    };
    // 두 값 모두 `valid_guid`를 통과한 16진수 문자열이라 ASCII 대소문자만 무시하면 된다.
    if !letter_volume.eq_ignore_ascii_case(handle_volume) {
        return Err(BlockReason::AliasDrive);
    }
    let device = match (&facts.letter_device, &facts.volume_device) {
        (Some(letter), Some(volume)) if letter == volume => letter.clone(),
        _ => return Err(BlockReason::AliasDrive),
    };
    let Some(buses) = facts.buses.as_ref().filter(|b| !b.is_empty()) else {
        return Err(BlockReason::VolumeCheckFailed);
    };
    if buses.contains(&BUS_USB) {
        return Err(BlockReason::UsbDrive);
    }
    if !buses.iter().all(|bus| INTERNAL_BUSES.contains(bus)) {
        return Err(BlockReason::UnsupportedDiskBus);
    }
    let total_bytes = facts
        .total_bytes
        .filter(|&t| t > 0)
        .ok_or(BlockReason::VolumeCheckFailed)?;
    Ok(Volume {
        guid: letter_volume.into(),
        total_bytes,
        device,
    })
}

/// 드라이브 문자가 지금도 `volume`과 같은 볼륨·장치를 가리키는지(설계 5.3 사후 확인).
/// 대상 파일이 옮겨진 뒤에도 쓸 수 있게 파일을 열지 않고 드라이브 문자만 본다.
pub fn still_mapped(letter: u8, volume: &Volume) -> bool {
    let (guid, device) = imp::letter_mapping(letter as char);
    guid.is_some_and(|g| volume.guid.eq_ignore_ascii_case(&g))
        && device.as_ref() == Some(&volume.device)
}

/// `path`(이미 `X:\...` 형태로 확인한 경로)의 볼륨을 읽어 판정한다. 대상은 열기만 하고 바꾸지 않는다.
pub fn check(path: &Path) -> Result<Volume, BlockReason> {
    let letter = super::path::parse(path)
        .ok_or(BlockReason::UnsupportedPath)?
        .letter;
    judge(&imp::facts(letter, path))
}

/// 볼륨 GUID 경로(`\\?\Volume{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}\...`)의 맨 앞에서 `{...}`를 꺼낸다.
/// 형식이 정확히 맞지 않으면 `None`. 마운트 지점 조회 결과는 `}\`에서 끝나야 하므로 `whole`로 확인한다.
pub fn guid_of(volume_path: &str, whole: bool) -> Option<&str> {
    let rest = volume_path.strip_prefix(r"\\?\Volume")?;
    let guid = rest.get(..38)?;
    let after = rest.get(38..)?;
    if !valid_guid(guid) || !after.starts_with('\\') || (whole && after != "\\") {
        return None;
    }
    Some(guid)
}

/// `{8-4-4-4-12}` 16진수 GUID 형식인지.
fn valid_guid(guid: &str) -> bool {
    let bytes = guid.as_bytes();
    bytes.len() == 38
        && bytes[0] == b'{'
        && bytes[37] == b'}'
        && bytes[1..37].iter().enumerate().all(|(i, &c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS`의 응답(실제로 받은 바이트만)에서 디스크 번호를 꺼낸다.
/// 구조: 개수(u32) + 맞춤(4바이트) + 항목들(각 24바이트: 디스크 번호 u32, 맞춤, 시작 i64, 길이 i64).
/// `Err(Some(n))`: 버퍼가 작아 항목 n개가 필요하다. `Err(None)`: 응답이 잘못됐다.
pub fn disks_from_extents(bytes: &[u8], complete: bool) -> Result<Vec<u32>, Option<usize>> {
    const HEADER: usize = 8;
    const EXTENT: usize = 24;
    let count = read_u32(bytes, 0).ok_or(None)? as usize;
    if !(1..=1024).contains(&count) {
        return Err(None);
    }
    if !complete {
        return Err(Some(count));
    }
    if bytes.len() < HEADER + count * EXTENT {
        return Err(None);
    }
    let mut disks: Vec<u32> = (0..count)
        .map(|i| read_u32(bytes, HEADER + i * EXTENT))
        .collect::<Option<_>>()
        .ok_or(None)?;
    disks.sort_unstable();
    disks.dedup();
    Ok(disks)
}

/// `STORAGE_DEVICE_DESCRIPTOR` 응답(실제로 받은 바이트만)에서 버스 종류를 꺼낸다.
/// `Err(Some(n))`: 설명자 전체 크기가 n바이트라 다시 받아야 한다. `Err(None)`: 응답이 잘못됐다.
pub fn bus_from_descriptor(bytes: &[u8]) -> Result<i32, Option<usize>> {
    // Version(u32) Size(u32) DeviceType(u8) Modifier(u8) Removable(u8) Queueing(u8)
    // VendorIdOffset ProductIdOffset ProductRevisionOffset SerialNumberOffset(각 u32) BusType(i32)
    const BUS_OFFSET: usize = 28;
    let version = read_u32(bytes, 0).ok_or(None)? as usize;
    let size = read_u32(bytes, 4).ok_or(None)? as usize;
    // Version은 구조체 크기다. 버스 종류 칸이 없는 옛 형식이나 이상한 값은 받지 않는다.
    if version < BUS_OFFSET + 4 || version > size || !(BUS_OFFSET + 4..=64 * 1024).contains(&size) {
        return Err(None);
    }
    if bytes.len() < BUS_OFFSET + 4 {
        return Err(Some(size));
    }
    read_u32(bytes, BUS_OFFSET).map(|b| b as i32).ok_or(None)
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let raw = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes(raw.try_into().ok()?))
}

#[cfg(windows)]
mod imp {
    use super::{VolumeFacts, bus_from_descriptor, disks_from_extents, guid_of};
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{
        ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, GetLastError,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW,
        GetFinalPathNameByHandleW, GetVolumeInformationW, GetVolumeNameForVolumeMountPointW,
        IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, QueryDosDeviceW, VOLUME_NAME_GUID,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
        StorageDeviceProperty,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn letter_mapping(letter: char) -> (Option<String>, Option<OsString>) {
        let root = wide(&format!("{letter}:\\"));
        let guid = volume_name_of_root(&root)
            .as_deref()
            .and_then(|name| guid_of(name, true))
            .map(str::to_owned);
        (guid, first_dos_target(&format!("{letter}:")))
    }

    pub fn facts(letter: u8, path: &Path) -> VolumeFacts {
        let letter = letter as char;
        let root = wide(&format!("{letter}:\\"));
        // SAFETY: `root`는 0으로 끝나는 "X:\" 문자열이다.
        let drive_type = unsafe { GetDriveTypeW(root.as_ptr()) };
        let letter_volume = volume_name_of_root(&root)
            .as_deref()
            .and_then(|name| guid_of(name, true))
            .map(str::to_owned);
        let volume_device = letter_volume
            .as_ref()
            .and_then(|guid| first_dos_target(&format!("Volume{guid}")));
        VolumeFacts {
            drive_type,
            file_system: file_system(&root),
            letter_volume,
            handle_volume: handle_volume_guid(path),
            letter_device: first_dos_target(&format!("{letter}:")),
            volume_device,
            buses: buses(letter),
            total_bytes: total_bytes(&root),
        }
    }

    /// 0으로 끝나는 UTF-16 버퍼에서 첫 0 앞까지를 문자열로. ASCII가 아니면 `None`(GUID·파일 시스템 이름은 ASCII다).
    fn ascii_until_nul(buf: &[u16]) -> Option<String> {
        let len = buf.iter().position(|&c| c == 0)?;
        String::from_utf16(&buf[..len])
            .ok()
            .filter(|s| s.is_ascii())
    }

    fn volume_name_of_root(root: &[u16]) -> Option<String> {
        let mut buf = [0u16; 64];
        // SAFETY: `root`는 0으로 끝나고, 볼륨 GUID 경로는 49자 + 0이므로 64면 충분하다(문서).
        let ok = unsafe {
            GetVolumeNameForVolumeMountPointW(root.as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
        };
        if ok == 0 {
            return None;
        }
        ascii_until_nul(&buf)
    }

    fn file_system(root: &[u16]) -> Option<String> {
        let mut name = [0u16; 64];
        // SAFETY: 필요 없는 출력은 null, 파일 시스템 이름 버퍼는 크기를 함께 넘긴다.
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        ascii_until_nul(&name)
    }

    /// 볼륨 전체 크기. 사용자 디스크 할당량이 걸려 있으면 할당량만큼 작게 나온다. 그러면 휴지통 비율
    /// 한도도 작아져 더 일찍 막는 쪽(안전한 쪽)으로 틀린다. 할당량과 무관한 `GetDiskSpaceInformationW`는
    /// Windows 10 1809부터라 지원 범위(Windows 10 이상)를 위해 쓰지 않는다.
    fn total_bytes(root: &[u16]) -> Option<u64> {
        let mut total = 0u64;
        // SAFETY: `root`는 0으로 끝나고, 필요 없는 출력은 null이다.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                root.as_ptr(),
                std::ptr::null_mut(),
                &mut total,
                std::ptr::null_mut(),
            )
        };
        (ok != 0 && total > 0).then_some(total)
    }

    /// `QueryDosDeviceW`의 첫 문자열(현재 매핑). 뒤의 문자열은 이전 매핑이라 보지 않는다.
    fn first_dos_target(device: &str) -> Option<OsString> {
        let device = wide(device);
        let mut buf = vec![0u16; 1024];
        let written = loop {
            // SAFETY: `device`는 0으로 끝나고 `buf`는 그 길이만큼 쓸 수 있다.
            let len =
                unsafe { QueryDosDeviceW(device.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
            if len != 0 {
                break (len as usize).min(buf.len());
            }
            // SAFETY: 바로 앞 호출의 오류 코드를 읽는다.
            if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || buf.len() >= 65536 {
                return None;
            }
            buf.resize(buf.len() * 4, 0);
        };
        // 돌려준 길이 안에서 첫 문자열의 끝(0)을 찾는다.
        let len = buf[..written].iter().position(|&c| c == 0)?;
        (len > 0).then(|| OsString::from_wide(&buf[..len]))
    }

    /// 대상 자체(링크를 따라가지 않음)를 열어 그 핸들이 있는 볼륨의 GUID를 얻는다.
    fn handle_volume_guid(path: &Path) -> Option<String> {
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        let mut buf = vec![0u16; 512];
        loop {
            // SAFETY: 핸들은 살아 있고 `buf`는 그 길이만큼 쓸 수 있다.
            let len = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    VOLUME_NAME_GUID,
                )
            } as usize;
            if len == 0 {
                return None;
            }
            if len < buf.len() {
                buf.truncate(len);
                break;
            }
            buf.resize(len + 1, 0);
        }
        // 앞의 `\\?\Volume{...}\`(49자)는 ASCII다. 뒤의 파일 경로는 보지 않는다.
        let head = String::from_utf16(buf.get(..49)?).ok()?;
        guid_of(&head, true).map(str::to_owned)
    }

    /// 접근 권한 없이(속성 조회만) 장치를 연다. 일반 사용자 권한에서도 열 수 있는 방식이다.
    fn open_device(name: &str) -> Option<File> {
        OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(name)
            .ok()
    }

    /// 출력만 있는 장치 제어 호출. 받은 바이트 수와 성공 여부, 실패 코드를 돌려준다.
    fn ioctl(device: &File, code: u32, input: &[u8], out: &mut [u8]) -> (usize, Result<(), u32>) {
        let mut returned = 0u32;
        // SAFETY: 입력·출력 버퍼와 크기가 정확히 맞는다. METHOD_BUFFERED라 정렬은 요구되지 않는다.
        let ok = unsafe {
            DeviceIoControl(
                device.as_raw_handle(),
                code,
                input.as_ptr().cast(),
                input.len() as u32,
                out.as_mut_ptr().cast(),
                out.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        let returned = (returned as usize).min(out.len());
        // SAFETY: 바로 앞 호출의 오류 코드를 읽는다.
        let result = if ok != 0 {
            Ok(())
        } else {
            Err(unsafe { GetLastError() })
        };
        (returned, result)
    }

    /// 볼륨이 걸친 모든 디스크의 버스 종류. 하나라도 읽지 못하면 `None`.
    fn buses(letter: char) -> Option<Vec<i32>> {
        let volume = open_device(&format!(r"\\.\{letter}:"))?;
        disk_numbers(&volume)?
            .into_iter()
            .map(|disk| bus_type(&open_device(&format!(r"\\.\PhysicalDrive{disk}"))?))
            .collect()
    }

    fn disk_numbers(volume: &File) -> Option<Vec<u32>> {
        let mut size = 8 + 4 * 24;
        for _ in 0..3 {
            let mut buf = vec![0u8; size];
            let (returned, result) =
                ioctl(volume, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut buf);
            let complete = match result {
                Ok(()) => true,
                Err(ERROR_MORE_DATA) => false,
                Err(_) => return None,
            };
            match disks_from_extents(&buf[..returned], complete) {
                Ok(disks) => return Some(disks),
                Err(Some(count)) if !complete => size = 8 + count * 24,
                Err(_) => return None,
            }
        }
        None
    }

    fn bus_type(device: &File) -> Option<i32> {
        // 구조체를 그대로 바이트로 보면 끝의 맞춤용 빈칸(초기화되지 않은 바이트)까지 읽게 된다.
        // 0으로 채운 바이트 배열에 필드를 직접 쓴다: PropertyId(i32) + QueryType(i32) + AdditionalParameters.
        let mut input = [0u8; std::mem::size_of::<STORAGE_PROPERTY_QUERY>()];
        input[0..4].copy_from_slice(&StorageDeviceProperty.to_le_bytes());
        input[4..8].copy_from_slice(&PropertyStandardQuery.to_le_bytes());
        let input = &input[..];
        let mut size = 1024;
        for _ in 0..2 {
            let mut buf = vec![0u8; size];
            let (returned, result) = ioctl(device, IOCTL_STORAGE_QUERY_PROPERTY, input, &mut buf);
            if result.is_err() {
                return None;
            }
            match bus_from_descriptor(&buf[..returned]) {
                Ok(bus) => return Some(bus),
                Err(Some(full)) if full > size => size = full,
                Err(_) => return None,
            }
        }
        None
    }
}

#[cfg(not(windows))]
mod imp {
    use super::VolumeFacts;
    use std::ffi::OsString;
    use std::path::Path;

    pub fn facts(_letter: u8, _path: &Path) -> VolumeFacts {
        VolumeFacts::default()
    }
    pub fn letter_mapping(_letter: char) -> (Option<String>, Option<OsString>) {
        (None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUID: &str = "{e871c140-8e54-4904-91f8-2be79ab291a0}";

    fn good() -> VolumeFacts {
        VolumeFacts {
            drive_type: DRIVE_FIXED,
            file_system: Some("NTFS".into()),
            letter_volume: Some(GUID.into()),
            handle_volume: Some(GUID.to_uppercase()),
            letter_device: Some(r"\Device\HarddiskVolume3".into()),
            volume_device: Some(r"\Device\HarddiskVolume3".into()),
            buses: Some(vec![17]), // NVMe
            total_bytes: Some(1 << 40),
        }
    }

    #[test]
    fn a_local_ntfs_disk_passes() {
        let volume = judge(&good()).unwrap();
        assert_eq!(volume.guid, OsString::from(GUID));
        assert_eq!(volume.total_bytes, 1 << 40);
        // 다른 내장 연결 방식도 통과한다(SATA, 가상 머신 디스크, 여러 디스크에 걸친 볼륨).
        for buses in [vec![11], vec![14], vec![3, 17], vec![16]] {
            let mut facts = good();
            facts.buses = Some(buses);
            assert!(judge(&facts).is_ok(), "{facts:?}");
        }
    }

    #[test]
    fn each_failed_fact_blocks_with_its_reason() {
        type Change = fn(&mut VolumeFacts);
        let cases: [(Change, BlockReason); 17] = [
            (|f| f.drive_type = 2, BlockReason::NotFixedDrive), // 이동식
            (|f| f.drive_type = 4, BlockReason::NotFixedDrive), // 네트워크
            (
                |f| f.file_system = Some("FAT32".into()),
                BlockReason::NotNtfs,
            ),
            (|f| f.file_system = None, BlockReason::VolumeCheckFailed),
            // subst: 드라이브 문자로 볼륨 GUID를 얻지 못한다.
            (|f| f.letter_volume = None, BlockReason::AliasDrive),
            // 드라이브 문자와 대상 파일의 볼륨이 다르다(문자를 다른 볼륨 폴더에 붙인 별칭 등).
            (
                |f| f.handle_volume = Some("{00000000-0000-0000-0000-000000000000}".into()),
                BlockReason::AliasDrive,
            ),
            (|f| f.handle_volume = None, BlockReason::VolumeCheckFailed),
            // DefineDosDeviceW로 같은 볼륨의 원시 장치 경로에 붙인 문자는 장치 이름이 다르거나 없다.
            (
                |f| f.letter_device = Some(r"\??\C:\folder".into()),
                BlockReason::AliasDrive,
            ),
            (|f| f.volume_device = None, BlockReason::AliasDrive),
            (|f| f.buses = Some(vec![17, BUS_USB]), BlockReason::UsbDrive),
            // 알 수 없음, SD 카드, 파일 기반 가상 디스크, 목록에 없는 값.
            (|f| f.buses = Some(vec![0]), BlockReason::UnsupportedDiskBus),
            (
                |f| f.buses = Some(vec![17, 12]),
                BlockReason::UnsupportedDiskBus,
            ),
            (
                |f| f.buses = Some(vec![15]),
                BlockReason::UnsupportedDiskBus,
            ),
            (
                |f| f.buses = Some(vec![99]),
                BlockReason::UnsupportedDiskBus,
            ),
            (|f| f.buses = None, BlockReason::VolumeCheckFailed),
            (|f| f.buses = Some(vec![4]), BlockReason::UnsupportedDiskBus), // 1394
            (|f| f.total_bytes = Some(0), BlockReason::VolumeCheckFailed),
        ];
        for (change, reason) in cases {
            let mut facts = good();
            change(&mut facts);
            assert_eq!(judge(&facts), Err(reason), "{facts:?}");
        }
        let mut no_disks = good();
        no_disks.buses = Some(vec![]);
        assert_eq!(judge(&no_disks), Err(BlockReason::VolumeCheckFailed));
        let mut no_size = good();
        no_size.total_bytes = None;
        assert_eq!(judge(&no_size), Err(BlockReason::VolumeCheckFailed));
    }

    #[test]
    fn guid_is_taken_only_from_well_formed_volume_paths() {
        let mount = format!(r"\\?\Volume{GUID}\");
        assert_eq!(guid_of(&mount, true), Some(GUID));
        let file = format!(r"\\?\Volume{GUID}\Users\me\a.txt");
        assert_eq!(guid_of(&file, false), Some(GUID));
        assert_eq!(guid_of(&file, true), None);
        for bad in [
            r"C:\Users",
            r"\\?\Volume{abc}\",
            r"\\?\Volume{e871c140-8e54-4904-91f8-2be79ab291a0}",
            r"\\?\Volume{e871c140x8e54-4904-91f8-2be79ab291a0}\",
            r"\\?\Volume{g871c140-8e54-4904-91f8-2be79ab291a0}\",
            r"C:\x\\?\Volume{e871c140-8e54-4904-91f8-2be79ab291a0}\",
        ] {
            assert_eq!(guid_of(bad, false), None, "{bad}");
        }
    }

    fn extents(count: u32, disks: &[u32]) -> Vec<u8> {
        let mut bytes = count.to_le_bytes().to_vec();
        bytes.extend([0; 4]);
        for disk in disks {
            bytes.extend(disk.to_le_bytes());
            bytes.extend([0; 20]);
        }
        bytes
    }

    #[test]
    fn disk_extents_are_read_only_from_returned_bytes() {
        assert_eq!(disks_from_extents(&extents(1, &[2]), true), Ok(vec![2]));
        assert_eq!(
            disks_from_extents(&extents(3, &[1, 0, 1]), true),
            Ok(vec![0, 1])
        );
        // 버퍼가 작다는 응답: 필요한 개수만 알려 준다.
        assert_eq!(disks_from_extents(&extents(5, &[]), false), Err(Some(5)));
        // 성공인데 항목이 덜 왔으면(짧은 응답) 0으로 채워진 칸을 디스크 0으로 읽지 않는다.
        let mut short = extents(2, &[3, 4]);
        short.truncate(8 + 24 + 10);
        assert_eq!(disks_from_extents(&short, true), Err(None));
        assert_eq!(disks_from_extents(&[1, 0], true), Err(None));
        assert_eq!(disks_from_extents(&extents(0, &[]), true), Err(None));
    }

    fn descriptor(version: u32, size: u32, bus: i32, len: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; len.max(32)];
        bytes[0..4].copy_from_slice(&version.to_le_bytes());
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes[28..32].copy_from_slice(&bus.to_le_bytes());
        bytes.truncate(len);
        bytes
    }

    #[test]
    fn bus_type_is_read_only_from_a_complete_header() {
        assert_eq!(bus_from_descriptor(&descriptor(40, 120, 17, 120)), Ok(17));
        assert_eq!(bus_from_descriptor(&descriptor(40, 120, 7, 32)), Ok(7));
        // 버스 칸까지 오지 않았으면 전체 크기만큼 다시 받는다.
        assert_eq!(
            bus_from_descriptor(&descriptor(40, 300, 17, 20)),
            Err(Some(300))
        );
        // 버스 칸이 없는 옛 형식, 이상한 크기, 너무 짧은 응답.
        assert_eq!(
            bus_from_descriptor(&descriptor(24, 120, 17, 120)),
            Err(None)
        );
        assert_eq!(
            bus_from_descriptor(&descriptor(40, 1 << 20, 17, 120)),
            Err(None)
        );
        assert_eq!(bus_from_descriptor(&[0; 6]), Err(None));
        // 구조체 크기(Version)가 전체 크기(Size)보다 큰 모순된 헤더.
        assert_eq!(bus_from_descriptor(&descriptor(40, 32, 17, 32)), Err(None));
    }

    /// 이 PC 임시 폴더의 볼륨을 읽기만 한다. 임시 폴더가 내장 NTFS 디스크에 있다고 가정한다.
    /// 일반 사용자 권한(이 테스트를 돌리는 권한)에서 연결 방식 판별까지 되는지 확인하는 테스트이기도 하다.
    #[cfg(windows)]
    #[test]
    fn temp_folder_volume_passes_on_this_pc() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("bium-volume-check.txt");
        std::fs::write(&file, b"x").unwrap();
        let real = crate::delete::policy::real_path(&file).unwrap();
        let letter = crate::delete::path::parse(&real).unwrap().letter;
        let facts = imp::facts(letter, &real);
        eprintln!("buses: {:?}", facts.buses);
        let volume = judge(&facts).expect("내장 NTFS 디스크");
        assert!(valid_guid(&volume.guid.to_string_lossy()));
        assert!(volume.total_bytes > 0);
        assert!(still_mapped(letter, &volume));
        let mut moved = volume.clone();
        moved.device = r"\Device\Elsewhere".into();
        assert!(!still_mapped(letter, &moved));
        assert_eq!(check(&real), Ok(volume));
    }

    /// `subst`처럼 임시 폴더에 드라이브 문자를 붙이면 막힌다. 매핑은 이 테스트가 만든 것만 정확히 지운다.
    #[cfg(windows)]
    #[test]
    fn subst_style_drive_is_blocked() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            DDD_EXACT_MATCH_ON_REMOVE, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
        };
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("bium-subst-check.txt");
        std::fs::write(&file, b"x").unwrap();
        let real = crate::delete::policy::real_path(temp.path()).unwrap();
        // 쓰지 않는 문자를 뒤에서부터 찾는다.
        let letter = (b'M'..=b'Z')
            .rev()
            .map(char::from)
            .find(|l| !Path::new(&format!("{l}:\\")).exists())
            .expect("빈 드라이브 문자");
        let device: Vec<u16> = format!("{letter}:").encode_utf16().chain(Some(0)).collect();
        let mut target: Vec<u16> = r"\??\".encode_utf16().collect();
        target.extend(real.as_os_str().encode_wide());
        target.push(0);
        // SAFETY: 두 문자열 모두 0으로 끝난다.
        let ok = unsafe { DefineDosDeviceW(DDD_RAW_TARGET_PATH, device.as_ptr(), target.as_ptr()) };
        assert_ne!(ok, 0, "DefineDosDeviceW");
        let result = check(Path::new(&format!(r"{letter}:\bium-subst-check.txt")));
        // SAFETY: 같은 문자열로 이 테스트가 만든 매핑만 지운다.
        let removed = unsafe {
            DefineDosDeviceW(
                DDD_RAW_TARGET_PATH | DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE,
                device.as_ptr(),
                target.as_ptr(),
            )
        };
        assert_ne!(removed, 0, "매핑 제거");
        assert_eq!(result, Err(BlockReason::AliasDrive));
    }
}
