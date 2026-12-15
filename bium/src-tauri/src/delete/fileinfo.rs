//! 파일 핸들에서 읽는 값들(설계 3.1, 3.5, 5.1). 열기만 하고 내용은 읽지 않는다.
//!
//! 모두 접근 권한 `FILE_READ_ATTRIBUTES`, 공유 모드 읽기·쓰기·삭제로 연다. 다른 프로그램이 파일을 쓰거나
//! 옮기는 것을 막지 않고, 핸들은 확인이 끝나면 바로 닫는다(`File`이 범위를 벗어나면 닫힌다).

use super::policy::RealDir;
use std::io;
use std::path::Path;

/// 파일 하나를 가리키는 값: 볼륨 일련번호 + 128비트 파일 ID(`FileIdInfo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub struct FileId {
    pub volume: u64,
    pub id: [u8; 16],
}

/// 핸들에서 읽은 파일 정보.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    pub id: FileId,
    /// 논리 크기(`EndOfFile`).
    pub size: u64,
    /// 수정 시각 원값(FILETIME, 100ns).
    pub last_write: i64,
    /// 변경 시각 원값. 내용·속성·이름이 바뀌면 함께 바뀐다(수정 시각을 되돌려도 남는다).
    pub change_time: i64,
    /// `FILE_ATTRIBUTE_*` 원값.
    pub attributes: u32,
    /// 재분석 태그(재분석 지점이 아니면 0).
    pub reparse_tag: u32,
    /// 하드 링크 수.
    pub links: u32,
    pub directory: bool,
}

/// 경로를 연 결과의 실패 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", content = "code")]
pub enum OpenError {
    /// 파일이나 상위 폴더가 없다.
    Missing,
    /// 그 밖의 실패(권한, 공유 위반 등). Win32 오류 코드(알 수 없으면 0).
    Failed(u32),
}

impl From<io::Error> for OpenError {
    fn from(err: io::Error) -> Self {
        // ERROR_FILE_NOT_FOUND(2), ERROR_PATH_NOT_FOUND(3)
        match err.raw_os_error() {
            Some(2 | 3) => OpenError::Missing,
            Some(code) => OpenError::Failed(code as u32),
            None => OpenError::Failed(0),
        }
    }
}

/// 링크를 따라가지 않고 그 자리의 항목(파일·폴더·링크 자체)을 열어 정보와 실제 경로를 읽는다.
pub fn inspect(path: &Path) -> Result<(FileFacts, RealDir), OpenError> {
    imp::inspect(path)
}

/// 링크를 따라가서 연 대상의 실제 경로.
pub fn real_dir(path: &Path) -> RealDir {
    imp::real_dir(path)
}

/// 중복 정리의 남길 파일을 내용 읽기로 연다(v0.6 설계 3장). 공유 모드는 **읽기만** 허락한다: 이 핸들을
/// 쥔 동안 다른 프로그램은 이 파일을 쓰거나 지우거나 이름을 바꿀 수 없다. 이미 다른 프로그램이 쓰기로
/// 열어 두었으면 열기가 공유 위반(32)으로 실패한다. 링크를 따라가지 않는다.
pub fn open_keep(path: &Path) -> std::io::Result<std::fs::File> {
    imp::open_keep(path)
}

/// 열린 핸들의 정보와 실제 경로.
pub fn inspect_handle(file: &std::fs::File) -> Result<(FileFacts, RealDir), OpenError> {
    imp::inspect_handle(file)
}

#[cfg(windows)]
mod imp {
    use super::{FileFacts, FileId, OpenError, RealDir};
    use crate::delete::path::strip_verbatim;
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_SEQUENTIAL_SCAN, FILE_ID_INFO,
        FILE_INFO_BY_HANDLE_CLASS, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileAttributeTagInfo, FileBasicInfo,
        FileIdInfo, FileStandardInfo, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
        VOLUME_NAME_DOS,
    };

    fn open(path: &Path, follow: bool) -> std::io::Result<File> {
        let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
        if !follow {
            flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(flags)
            .open(path)
    }

    /// `GetFileInformationByHandleEx`로 구조체 하나를 읽는다.
    fn info<T: Default>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> Option<T> {
        let mut value = T::default();
        // SAFETY: 구조체 크기를 함께 넘기고, 함수는 그 크기 안에서만 쓴다. 각 정보 종류와 구조체는
        // 문서대로 짝지어 부른다(아래 `facts`).
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                class,
                (&raw mut value).cast(),
                size_of::<T>() as u32,
            )
        };
        (ok != 0).then_some(value)
    }

    fn facts(file: &File) -> Option<FileFacts> {
        let id: FILE_ID_INFO = info(file, FileIdInfo)?;
        let basic: FILE_BASIC_INFO = info(file, FileBasicInfo)?;
        let standard: FILE_STANDARD_INFO = info(file, FileStandardInfo)?;
        let tag: FILE_ATTRIBUTE_TAG_INFO = info(file, FileAttributeTagInfo)?;
        Some(FileFacts {
            id: FileId {
                volume: id.VolumeSerialNumber,
                id: id.FileId.Identifier,
            },
            size: u64::try_from(standard.EndOfFile).ok()?,
            last_write: basic.LastWriteTime,
            change_time: basic.ChangeTime,
            attributes: basic.FileAttributes,
            reparse_tag: tag.ReparseTag,
            links: standard.NumberOfLinks,
            directory: standard.Directory,
        })
    }

    fn final_path(file: &File) -> RealDir {
        let mut buf = vec![0u16; 512];
        loop {
            let Ok(cap) = u32::try_from(buf.len()) else {
                return RealDir::Failed;
            };
            // SAFETY: 핸들은 살아 있고 `buf`는 `cap`개의 u16을 쓸 수 있다.
            let len = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    buf.as_mut_ptr(),
                    cap,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            } as usize;
            if len == 0 {
                return RealDir::Failed;
            }
            // 버퍼가 작으면 끝의 0을 포함한 필요한 길이를 돌려준다.
            if len < buf.len() {
                buf.truncate(len);
                break;
            }
            buf.resize(len + 1, 0);
        }
        let unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        if buf.starts_with(&unc) {
            return RealDir::NotDrive;
        }
        match strip_verbatim(Path::new(&OsString::from_wide(&buf))) {
            Some(real) => RealDir::Found(real),
            None => RealDir::Failed,
        }
    }

    pub fn inspect(path: &Path) -> Result<(FileFacts, RealDir), OpenError> {
        let file = open(path, false)?;
        let facts = facts(&file).ok_or(OpenError::Failed(0))?;
        Ok((facts, final_path(&file)))
    }

    pub fn open_keep(path: &Path) -> std::io::Result<File> {
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN)
            .open(path)
    }

    pub fn inspect_handle(file: &File) -> Result<(FileFacts, RealDir), OpenError> {
        let facts = facts(file).ok_or(OpenError::Failed(0))?;
        Ok((facts, final_path(file)))
    }

    pub fn real_dir(path: &Path) -> RealDir {
        match open(path, true) {
            Ok(file) => final_path(&file),
            Err(err) => match OpenError::from(err) {
                OpenError::Missing => RealDir::Missing,
                OpenError::Failed(_) => RealDir::Failed,
            },
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{FileFacts, OpenError, RealDir};
    use std::path::Path;

    pub fn inspect(_path: &Path) -> Result<(FileFacts, RealDir), OpenError> {
        Err(OpenError::Failed(0))
    }
    pub fn real_dir(_path: &Path) -> RealDir {
        RealDir::Failed
    }
    pub fn open_keep(_path: &Path) -> std::io::Result<std::fs::File> {
        Err(std::io::Error::other("windows only"))
    }
    pub fn inspect_handle(_file: &std::fs::File) -> Result<(FileFacts, RealDir), OpenError> {
        Err(OpenError::Failed(0))
    }
}
