//! 삭제(휴지통 이동, v0.5). 설계: `docs/design/v0.5-delete.md`.
//!
//! 지금까지 들어온 부분:
//! - 1단계: 보호 정책(설계 3장), 드라이브·볼륨 판정(3.3), 휴지통 설정 사전 차단(4장).
//! - 2단계: 동기화 폴더(3.4), 파일 자체 조건(3.5), 상위 폴더 링크(3.1), 스냅샷·재확인(5.1, 5.2),
//!   한 항목의 판정 순서(`check`), 휴지통 이동 결과 판정(5.3, `outcome`).
//! - 3단계: 삭제 기록(6장, `journal`). 앱 로컬 데이터 폴더의 기록 파일만 쓴다.
//! - 4단계: 휴지통 이동 실행(`recycle`). 사용자 파일을 옮기는 곳은 `recycle::execute` 하나뿐이다.
//!   준비·실행 흐름, 작업 슬롯, 트리 반영은 `scan::service`의 `delete_ops`에 있다.

pub mod bin_settings;
pub mod check;
pub mod fileinfo;
pub mod journal;
pub mod keep;
pub mod outcome;
pub mod path;
pub mod policy;
pub mod recycle;
pub mod snapshot;
pub mod sync;
pub mod volume;

use serde::Serialize;

/// 항목을 지울 수 없는 이유. 화면에서 번역할 수 있도록 문장 대신 종류만 담는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum BlockReason {
    /// 보호 경로 안(또는 보호 폴더 자체).
    Protected(Protect),
    /// 필수 보호 경로(Windows, 프로필 등)의 위치를 알아내지 못했다. 이때는 아무것도 지우지 않는다.
    ProtectedRootsUnavailable,
    /// `X:\...` 형태가 아닌 경로(네트워크, `\\?\`, 상대 경로 등).
    UnsupportedPath,
    /// 경로가 260자 이상.
    PathTooLong,
    /// 스캔이 기록한 경로와 파일을 열어 얻은 실제 경로가 다르다(중간에 링크·별칭·짧은 이름 등).
    PathMismatch,
    /// 실제 경로를 확인하지 못했다(열 수 없음, 이름 비교 실패 등).
    PathUnverified,
    /// 고정 디스크가 아님(이동식, 네트워크, CD 등).
    NotFixedDrive,
    /// NTFS가 아닌 파일 시스템.
    NotNtfs,
    /// USB로 연결된 디스크.
    UsbDrive,
    /// 내장 디스크로 확인되지 않는 연결 방식(알 수 없음, SD 카드, 1394, iSCSI 등).
    UnsupportedDiskBus,
    /// `subst` 같은 가상·별칭 드라이브.
    AliasDrive,
    /// 드라이브 종류를 확인하지 못했다.
    VolumeCheckFailed,
    /// 정책(`NoRecycleFiles`)으로 휴지통을 쓰지 않는다.
    RecycleBinDisabledByPolicy,
    /// 이 드라이브의 휴지통 설정이 "휴지통으로 이동하지 않고 바로 제거"다.
    RecycleBinDisabled,
    /// 파일이 휴지통 최대 크기보다 크다.
    TooBigForRecycleBin,
    /// 휴지통 설정을 읽지 못했다(권한·형식 오류).
    RecycleBinSettingsUnreadable,
    /// 동기화 폴더(OneDrive 등) 안.
    SyncFolder,
    /// 동기화 폴더인지 확인하지 못했다.
    SyncCheckFailed,
    /// 클라우드 파일 속성(온라인 전용, 항상 유지 등)이 있다.
    CloudFile,
    /// 파일이 아니다(폴더).
    NotAFile,
    /// 링크나 재분석 지점 자체.
    LinkOrReparsePoint,
    /// 경로 중간의 폴더가 링크·정션·마운트 지점이다.
    LinkInPath,
    /// 하드 링크가 둘 이상이다(한 이름만 옮겨져 공간이 비지 않는다).
    HardLinked,
    /// 시스템 속성 파일.
    SystemFile,
    /// 파일을 열 수 없어 확인하지 못했다(권한, 다른 프로그램이 사용 중 등).
    CannotOpen,
    /// 앞선 삭제에서 결과를 확인할 수 없었던 파일이다. 다시 스캔할 때까지 다시 시도하지 않는다.
    PendingCheck,
}

/// 어떤 보호 규칙에 걸렸는지(설계 3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Protect {
    // 자체와 하위 전체
    Windows,
    ProgramFiles,
    ProgramData,
    /// 사용자별 프로그램 설치 위치(`AppData\Local\Programs`).
    UserPrograms,
    /// 이 앱의 설치 폴더나 설정 폴더.
    BiumApp,
    /// 다른 사용자의 프로필.
    OtherUserProfile,
    /// 각 볼륨의 휴지통, System Volume Information, 부팅·복구 위치, 페이지 파일 등.
    VolumeSystem,
    // 자체만
    DriveRoot,
    UsersFolder,
    PublicProfile,
    Profile,
    KnownFolder,
    ScanRoot,
}

#[cfg(test)]
mod tests {
    /// 설계 5.3: 삭제 모듈의 제품 코드에는 영구 삭제로 이어지는 API가 없다(테스트 준비 코드는 제외).
    /// 소스 문자열 검사라 완전한 증명은 아니지만, 실수로 들어오는 것을 막는다.
    #[test]
    fn no_permanent_delete_api_in_product_code() {
        const FORBIDDEN: [&str; 8] = [
            "DeleteFile",
            "RemoveDirectory",
            "remove_file",
            "remove_dir",
            "IFileOperation",
            "SHFileOperation",
            "FILE_FLAG_DELETE_ON_CLOSE",
            "FileDispositionInfo",
        ];
        // 삭제 모듈뿐 아니라 앱 전체 제품 코드를 본다(명령·서비스에서 우회하는 호출도 잡는다).
        let (found, files) = scan_product_code(&FORBIDDEN);
        assert!(files >= 30, "검사한 파일 {files}개");
        assert!(found.is_empty(), "영구 삭제 API: {found:?}");
    }

    /// v0.7까지 앱은 레지스트리에 쓰지 않는다(읽기와 제거 프로그램 실행만). 레지스트리 삭제는 v0.9에서
    /// 백업과 함께 설계한 뒤 넣는다(SPEC 5장 5). 테스트 전용 키를 만드는 코드는 `tests.rs`에만 있다.
    #[test]
    fn no_registry_write_api_in_product_code() {
        const FORBIDDEN: [&str; 7] = [
            "RegSetValue",
            "RegSetKeyValue",
            "RegCreateKey",
            "RegDeleteKey",
            "RegDeleteTree",
            "RegDeleteValue",
            "SHDeleteKey",
        ];
        let (found, files) = scan_product_code(&FORBIDDEN);
        assert!(files >= 30, "검사한 파일 {files}개");
        assert!(found.is_empty(), "레지스트리 쓰기 API: {found:?}");
    }

    /// `src` 아래 모든 `.rs`의 제품 코드에서 `words`가 나오는 곳(파일, 단어)과 검사한 파일 수.
    fn scan_product_code(
        words: &[&'static str],
    ) -> (Vec<(std::path::PathBuf, &'static str)>, usize) {
        fn walk(
            dir: &std::path::Path,
            words: &[&'static str],
            found: &mut Vec<(std::path::PathBuf, &'static str)>,
            files: &mut usize,
        ) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, words, found, files);
                    continue;
                }
                // 시험 전용 파일(`tests.rs`와 VM 통합 테스트 파일 하나)은 제품 코드가 아니다.
                // VM 테스트 파일이 시험 빌드에만 선언되는지는 아래 테스트가 따로 확인한다.
                if path.extension().is_none_or(|e| e != "rs")
                    || path.file_name().unwrap() == "tests.rs"
                    || path
                        .strip_prefix(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"))
                        .is_ok_and(|relative| relative == std::path::Path::new(VM_TESTS))
                {
                    continue;
                }
                *files += 1;
                let product = product_code(&std::fs::read_to_string(&path).unwrap());
                let code: Vec<&str> = product
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
                    .collect();
                for &word in words {
                    if code.iter().any(|line| line.contains(word)) {
                        found.push((path.clone(), word));
                    }
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut found, mut files) = (Vec::new(), 0);
        walk(&src, words, &mut found, &mut files);
        (found, files)
    }

    /// 소스 검사에서 빼는 VM 통합 테스트 파일(`src` 기준).
    const VM_TESTS: &str = "delete/recycle/vm_tests.rs";

    /// VM 통합 테스트 파일은 `vm-tests` 기능을 켠 시험 빌드에서만 선언된다(제품 빌드에 들어가지 않는다).
    /// 휴지통(v0.5)과 제거 실행(v0.7) 두 곳. 제거 실행 쪽은 소스 검사에서 빼지 않는다(실행·쓰기 API가 없어야 한다).
    #[test]
    fn vm_tests_are_declared_only_for_feature_gated_test_builds() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for (file, parent) in [
            (VM_TESTS, "delete/recycle.rs"),
            ("programs/vm_tests.rs", "programs/mod.rs"),
        ] {
            assert!(src.join(file).exists(), "{file}");
            let parent = std::fs::read_to_string(src.join(parent))
                .unwrap()
                .replace("\r\n", "\n");
            let declared: Vec<usize> = parent
                .match_indices("mod vm_tests;")
                .map(|(i, _)| i)
                .collect();
            assert_eq!(declared.len(), 1, "{file}: 선언은 한 번");
            let before = &parent[..declared[0]];
            let attribute = before.trim_end().lines().last().unwrap().trim();
            assert_eq!(
                attribute, "#[cfg(all(test, windows, feature = \"vm-tests\"))]",
                "{file}"
            );
        }
    }

    /// 첫 테스트 모듈(`#[cfg(test)]` 다음 줄이 `mod`) 앞까지가 제품 코드다.
    /// 함수 하나에 붙은 `#[cfg(test)]`에서 끊으면 그 뒤 제품 코드를 검사하지 못하므로 모듈만 경계로 본다.
    /// CRLF로 체크아웃해도 같은 결과가 나오게 줄바꿈을 먼저 맞춘다.
    fn product_code(source: &str) -> String {
        let source = source.replace("\r\n", "\n");
        let end = ["#[cfg(test)]\nmod ", "#[cfg(all(test, windows))]\nmod "]
            .iter()
            .filter_map(|marker| source.find(marker))
            .min()
            .unwrap_or(source.len());
        source[..end].to_string()
    }

    /// 휴지통 API는 `recycle.rs` 한 곳에서만 부른다(F-DEL-4). 앱 전체 제품 코드를 훑는다.
    #[test]
    fn recycle_api_is_called_only_from_the_recycle_module() {
        const SHELL_ONLY: [&str; 4] = [
            "RecycleItem",
            "ITransferSource",
            "SHCreateItemFromParsingName",
            "FOLDERID_RecycleBinFolder",
        ];
        let (found, files) = scan_product_code(&SHELL_ONLY);
        assert!(files >= 30, "검사한 파일 {files}개");
        for (path, word) in &found {
            assert_eq!(
                path.file_name().unwrap(),
                "recycle.rs",
                "{word}가 {}에 있다",
                path.display()
            );
        }
        assert!(
            found.iter().any(|(_, w)| *w == "RecycleItem"),
            "검사가 실제로 찾는지"
        );
    }

    /// 다른 프로그램을 실행하는 API는 제거 실행 모듈(`programs/launch.rs`)에만 있다(v0.7 설계 U6).
    /// 셸 열기(`ShellExecuteW`)는 고정된 동사·주소로 폴더나 설정 화면을 여는 `scan/system_paths.rs`에만 있다.
    #[test]
    fn process_launch_api_is_called_only_from_the_launch_module() {
        const LAUNCH: [&str; 6] = [
            "CreateProcess",
            "ShellExecuteEx",
            "ShellExecuteW",
            "WinExec",
            "process::Command",
            "Command::new",
        ];
        let (found, files) = scan_product_code(&LAUNCH);
        assert!(files >= 30, "검사한 파일 {files}개");
        for (path, word) in &found {
            let name = path.file_name().unwrap();
            let allowed = (name == "launch.rs" && path.parent().unwrap().ends_with("programs"))
                || (name == "system_paths.rs" && *word == "ShellExecuteW");
            assert!(allowed, "{word}가 {}에 있다", path.display());
        }
        for word in ["CreateProcess", "ShellExecuteEx", "ShellExecuteW"] {
            assert!(
                found.iter().any(|(_, w)| *w == word),
                "검사가 실제로 찾는지: {word}"
            );
        }
    }

    #[test]
    fn product_code_boundary_works_with_crlf() {
        let lf = "fn a() {}\n#[cfg(test)]\nfn helper() {}\nfn b() {}\n#[cfg(test)]\nmod tests {\n    remove_file\n}\n";
        let crlf = lf.replace('\n', "\r\n");
        assert_eq!(product_code(&crlf), product_code(lf));
        assert!(
            product_code(lf).contains("fn b()"),
            "함수에 붙은 cfg(test)에서 끊지 않는다"
        );
        assert!(!product_code(lf).contains("remove_file"));
    }
}
