//! 파일 종류 나누기(F-VIZ-4). 트리맵 색과 목록의 색 표시에 쓴다.
//!
//! 파일 내용을 읽지 않고 확장자만 본다. 스캔은 파일을 열지 않는다는 원칙(F-SCAN-7)과 같고,
//! 100만 개를 나눠도 비용이 거의 없다. 확장자가 실제 내용과 다를 수 있어 색은 참고용이다.

use std::ffi::OsStr;
use std::path::Path;

/// 파일 종류. 화면에는 `as_str()`의 문자열로 보내고, 번역과 색은 화면이 정한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCategory {
    Video,
    Image,
    Audio,
    Document,
    Archive,
    /// 실행 파일, 라이브러리, 설치 파일, 드라이버.
    Program,
    Other,
}

const VIDEO: &[&str] = &[
    // "ts"는 넣지 않는다. 개발 폴더의 TypeScript 파일이 영상으로 칠해진다.
    "mp4", "mkv", "avi", "mov", "wmv", "webm", "flv", "m4v", "mpg", "mpeg", "m2ts", "3gp",
];
const IMAGE: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "heic", "heif", "tif", "tiff", "svg", "ico", "raw",
    "cr2", "nef", "arw", "dng", "psd",
];
const AUDIO: &[&str] = &[
    "mp3", "wav", "flac", "aac", "m4a", "ogg", "opus", "wma", "mid", "midi",
];
const DOCUMENT: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "hwp", "hwpx", "txt", "md", "rtf", "odt",
    "ods", "odp", "csv", "epub",
];
const ARCHIVE: &[&str] = &[
    "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab", "iso", "img", "vhd", "vhdx",
    "wim",
];
const PROGRAM: &[&str] = &[
    "exe", "dll", "msi", "msix", "appx", "sys", "com", "bat", "cmd", "ps1", "jar", "apk",
];

impl FileCategory {
    /// 파일 이름의 확장자로 종류를 정한다. 확장자가 없거나 모르는 확장자는 `Other`.
    pub fn of(name: &OsStr) -> Self {
        let Some(ext) = Path::new(name).extension().and_then(OsStr::to_str) else {
            return FileCategory::Other;
        };
        // 대부분의 확장자는 짧은 ASCII라 소문자로 바꾼 사본을 비교한다.
        let ext = ext.to_ascii_lowercase();
        let ext = ext.as_str();
        let table: [(&[&str], FileCategory); 6] = [
            (VIDEO, FileCategory::Video),
            (IMAGE, FileCategory::Image),
            (AUDIO, FileCategory::Audio),
            (DOCUMENT, FileCategory::Document),
            (ARCHIVE, FileCategory::Archive),
            (PROGRAM, FileCategory::Program),
        ];
        table
            .iter()
            .find(|(list, _)| list.contains(&ext))
            .map_or(FileCategory::Other, |&(_, category)| category)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FileCategory::Video => "video",
            FileCategory::Image => "image",
            FileCategory::Audio => "audio",
            FileCategory::Document => "document",
            FileCategory::Archive => "archive",
            FileCategory::Program => "program",
            FileCategory::Other => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(name: &str) -> FileCategory {
        FileCategory::of(OsStr::new(name))
    }

    #[test]
    fn classifies_by_extension_ignoring_case() {
        assert_eq!(of("movie.MP4"), FileCategory::Video);
        assert_eq!(of("photo.jpeg"), FileCategory::Image);
        assert_eq!(of("song.flac"), FileCategory::Audio);
        assert_eq!(of("보고서.HWPX"), FileCategory::Document);
        assert_eq!(of("backup.tar.gz"), FileCategory::Archive);
        assert_eq!(of("setup.exe"), FileCategory::Program);
    }

    #[test]
    fn unknown_or_missing_extension_is_other() {
        assert_eq!(of("README"), FileCategory::Other);
        assert_eq!(of("data.bin"), FileCategory::Other);
        // 점으로 시작하는 이름은 확장자가 아니라 이름이다(Path::extension 규칙).
        assert_eq!(of(".mp4"), FileCategory::Other);
        assert_eq!(of("trailing."), FileCategory::Other);
    }

    #[test]
    fn category_lists_do_not_overlap() {
        let lists = [VIDEO, IMAGE, AUDIO, DOCUMENT, ARCHIVE, PROGRAM];
        for (i, a) in lists.iter().enumerate() {
            for b in &lists[i + 1..] {
                assert!(
                    a.iter().all(|ext| !b.contains(ext)),
                    "겹치는 확장자: {a:?} / {b:?}"
                );
            }
        }
        // 비교는 소문자로 하므로 목록도 소문자여야 한다.
        assert!(
            lists
                .iter()
                .flat_map(|l| l.iter())
                .all(|e| *e == e.to_ascii_lowercase())
        );
    }
}
