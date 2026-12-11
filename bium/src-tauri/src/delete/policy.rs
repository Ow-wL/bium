//! 보호 경로(설계 3.1, 3.2, SPEC 5.2). 준비 때와 실행 직전에 같은 진입점 `Roots::check_target`을 쓴다.
//!
//! 이 모듈은 경로만 본다. 드라이브 종류, 동기화 폴더, 경로 중간의 재분석 지점, 파일 자체의 조건은
//! 다른 검사가 맡는다.

use super::path::{self, MAX_PATH};
use super::{BlockReason, Protect};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// 각 볼륨 최상위에 있는 시스템 폴더. 그 폴더와 하위 전체를 보호한다.
const VOLUME_SYSTEM_DIRS: [&str; 4] = [
    "$Recycle.Bin",
    "System Volume Information",
    "Recovery",
    "Boot",
];
/// 각 볼륨 최상위에 있는 시스템 파일.
const VOLUME_SYSTEM_FILES: [&str; 4] = ["bootmgr", "pagefile.sys", "hiberfil.sys", "swapfile.sys"];

/// 보호 규칙의 재료. 테스트는 가짜 경로로 직접 만들고, 앱은 `resolve`로 이 PC의 위치를 읽는다.
#[derive(Debug, Clone, Default)]
pub struct RootParts {
    pub windows: Vec<PathBuf>,
    pub program_files: Vec<PathBuf>,
    pub program_data: Vec<PathBuf>,
    pub user_programs: Vec<PathBuf>,
    /// 이 앱의 설치 폴더와 설정 폴더.
    pub bium: Vec<PathBuf>,
    /// 사용자 프로필들이 들어 있는 폴더(보통 `C:\Users`).
    pub users: Vec<PathBuf>,
    pub public: Vec<PathBuf>,
    pub profile: Vec<PathBuf>,
    /// 바탕 화면, 문서, 다운로드, 사진, 음악, 동영상, AppData와 그 아래 Local·Roaming·LocalLow.
    pub known: Vec<PathBuf>,
    pub scan_root: Vec<PathBuf>,
}

/// 보호 규칙. 같은 폴더를 여러 경로로 넣어도 된다(Known Folder API의 경로와 실제 경로).
#[derive(Debug, Clone)]
pub struct Roots {
    subtree: Vec<(PathBuf, Protect)>,
    exact: Vec<(PathBuf, Protect)>,
    users: Vec<PathBuf>,
    /// `Users` 바로 아래 폴더 중 지울 수 있는 곳: 내 프로필과 공용 프로필.
    mine: Vec<PathBuf>,
}

impl Roots {
    pub fn new(parts: RootParts) -> Self {
        let tag = |paths: Vec<PathBuf>, kind: Protect| paths.into_iter().map(move |p| (p, kind));
        let subtree = tag(parts.windows, Protect::Windows)
            .chain(tag(parts.program_files, Protect::ProgramFiles))
            .chain(tag(parts.program_data, Protect::ProgramData))
            .chain(tag(parts.user_programs, Protect::UserPrograms))
            .chain(tag(parts.bium, Protect::BiumApp))
            .collect();
        let exact = tag(parts.users.clone(), Protect::UsersFolder)
            .chain(tag(parts.public.clone(), Protect::PublicProfile))
            .chain(tag(parts.profile.clone(), Protect::Profile))
            .chain(tag(parts.known, Protect::KnownFolder))
            .chain(tag(parts.scan_root, Protect::ScanRoot))
            .collect();
        let mine = parts.profile.into_iter().chain(parts.public).collect();
        Self {
            subtree,
            exact,
            users: parts.users,
            mine,
        }
    }

    /// 지울 대상 하나를 판정한다. `recorded`는 스캔이 기록한 경로, `real`은 대상을 열어 얻은 실제 경로다.
    /// 실제 경로를 얻지 못했거나 두 경로가 다르면 막는다(설계 3.1).
    pub fn check_target(&self, recorded: &Path, real: Option<&Path>) -> Result<(), BlockReason> {
        self.check_one(recorded)?;
        let real = real.ok_or(BlockReason::PathUnverified)?;
        self.check_one(real)?;
        match path::same_path(recorded, real) {
            Some(true) => Ok(()),
            Some(false) => Err(BlockReason::PathMismatch),
            None => Err(BlockReason::PathUnverified),
        }
    }

    /// 경로 하나를 경로 규칙만으로 판정한다. 이름 비교가 실패하면 통과시키지 않는다.
    fn check_one(&self, target: &Path) -> Result<(), BlockReason> {
        let Some(parsed) = path::parse(target) else {
            return Err(BlockReason::UnsupportedPath);
        };
        if path::utf16_len(target) >= MAX_PATH {
            return Err(BlockReason::PathTooLong);
        }
        let protected = |kind| Err(BlockReason::Protected(kind));
        let within = |base: &Path| path::is_within(target, base).ok_or(BlockReason::PathUnverified);
        let same = |a: &Path, b: &Path| path::same_path(a, b).ok_or(BlockReason::PathUnverified);
        match parsed.names.as_slice() {
            [] => return protected(Protect::DriveRoot),
            [first, ..] if is_one_of(first, &VOLUME_SYSTEM_DIRS)? => {
                return protected(Protect::VolumeSystem);
            }
            [only] if is_one_of(only, &VOLUME_SYSTEM_FILES)? => {
                return protected(Protect::VolumeSystem);
            }
            _ => {}
        }
        for (root, kind) in &self.subtree {
            if within(root)? {
                return protected(*kind);
            }
        }
        // 다른 사용자: `Users` 바로 아래 폴더가 내 프로필이나 공용 프로필과 정확히 같을 때만 지울 수 있다.
        for users in &self.users {
            let Some(users_parsed) = path::parse(users) else {
                continue;
            };
            if !within(users)? || same(target, users)? {
                continue;
            }
            let child = users.join(&parsed.names[users_parsed.names.len()]);
            let mut allowed = false;
            for mine in &self.mine {
                if same(&child, mine)? {
                    allowed = true;
                }
            }
            if !allowed {
                return protected(Protect::OtherUserProfile);
            }
        }
        for (root, kind) in &self.exact {
            if same(target, root)? {
                return protected(*kind);
            }
        }
        Ok(())
    }
}

fn is_one_of(name: &OsStr, list: &[&str]) -> Result<bool, BlockReason> {
    for item in list {
        if path::same_name(name, OsStr::new(item)).ok_or(BlockReason::PathUnverified)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 폴더를 열어 실제 경로를 얻은 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealDir {
    /// `X:\...` 형태의 실제 경로.
    Found(PathBuf),
    /// 그 경로에 아무것도 없다.
    Missing,
    /// 실제 위치가 드라이브 경로가 아니다(네트워크로 리디렉션된 폴더 등).
    NotDrive,
    /// 열기나 조회에 실패했다(권한 등).
    Failed,
}

/// 파일이나 폴더를 열어 실제 경로를 얻는다(링크·리디렉션을 따라간다).
pub fn real_dir(path: &Path) -> RealDir {
    imp::real_dir(path)
}

/// `real_dir`에서 실제 경로만 꺼낸다.
pub fn real_path(path: &Path) -> Option<PathBuf> {
    match real_dir(path) {
        RealDir::Found(real) => Some(real),
        _ => None,
    }
}

/// 이 PC의 보호 경로를 읽는다. 필수 위치를 하나라도 알아내지 못하면 `ProtectedRootsUnavailable`.
///
/// - `app_data`: 이 앱의 설정 폴더(`%LOCALAPPDATA%\io.github.ow-wl.bium`).
/// - `scan_root`: 지금 스캔 결과의 시작 폴더(있으면).
///
/// 각 위치는 Known Folder API가 준 경로와 실제 경로를 함께 넣는다(리디렉션·링크로 다를 수 있다).
/// - 필수(Windows, Program Files 둘, ProgramData, Users, 내 프로필, 이 앱 설치 폴더): 경로가 `X:\...`
///   형태이고 실제 경로까지 확인돼야 한다.
/// - 나머지: 폴더가 없으면 API 경로만, 네트워크로 리디렉션돼 있으면 API 경로만 쓴다(네트워크 경로의
///   파일은 어차피 지우지 않는다). 그 밖의 조회 실패는 전체 실패다.
pub fn resolve(app_data: &Path, scan_root: Option<&Path>) -> Result<Roots, BlockReason> {
    let unavailable = BlockReason::ProtectedRootsUnavailable;
    let folders = imp::known_folders().ok_or(unavailable)?;
    let exe = std::env::current_exe().map_err(|_| unavailable)?;
    let install = exe.parent().ok_or(unavailable)?.to_path_buf();
    let required = |paths: Vec<PathBuf>| -> Result<Vec<PathBuf>, BlockReason> {
        let mut out = Vec::new();
        for root in paths {
            let RealDir::Found(real) = real_dir(&root) else {
                return Err(unavailable);
            };
            if path::parse(&root).is_none() {
                return Err(unavailable);
            }
            add_real(&mut out, root, real)?;
        }
        Ok(out)
    };
    let optional = |paths: Vec<PathBuf>| -> Result<Vec<PathBuf>, BlockReason> {
        let mut out = Vec::new();
        for root in paths {
            // 경로 자체가 네트워크(`\\server\...`) 등 드라이브 경로가 아니면 열지 않고 건너뛴다.
            // 그런 곳의 파일은 `parse`에서 이미 막히고, 네트워크 경로는 권한에 따라 조회가 실패할 수 있다.
            if path::parse(&root).is_none() {
                continue;
            }
            match real_dir(&root) {
                RealDir::Found(real) => add_real(&mut out, root, real)?,
                RealDir::Missing | RealDir::NotDrive => out.push(root),
                RealDir::Failed => return Err(unavailable),
            }
        }
        Ok(out)
    };
    let mut known = folders.known;
    known.push(folders.profile.join("AppData"));
    let parts = RootParts {
        windows: required(vec![folders.windows])?,
        program_files: required(folders.program_files)?,
        program_data: required(vec![folders.program_data])?,
        user_programs: optional(vec![folders.user_programs])?,
        bium: {
            let mut bium = required(vec![install])?;
            bium.extend(optional(vec![app_data.to_path_buf()])?);
            bium
        },
        users: required(vec![folders.users])?,
        public: optional(vec![folders.public])?,
        profile: required(vec![folders.profile])?,
        known: optional(known)?,
        scan_root: optional(scan_root.map(Path::to_path_buf).into_iter().collect())?,
    };
    Ok(Roots::new(parts))
}

/// API 경로와, 다르면 실제 경로도 넣는다.
fn add_real(out: &mut Vec<PathBuf>, root: PathBuf, real: PathBuf) -> Result<(), BlockReason> {
    let differs = !path::same_path(&root, &real).ok_or(BlockReason::ProtectedRootsUnavailable)?;
    out.push(root);
    if differs {
        out.push(real);
    }
    Ok(())
}

/// Known Folder API로 읽은 위치들.
struct KnownFolders {
    windows: PathBuf,
    program_files: Vec<PathBuf>,
    program_data: PathBuf,
    user_programs: PathBuf,
    users: PathBuf,
    public: PathBuf,
    profile: PathBuf,
    known: Vec<PathBuf>,
}

#[cfg(windows)]
mod imp {
    use super::{KnownFolders, RealDir};
    use crate::delete::path::strip_verbatim;
    use crate::scan::system_paths::known_folder_path;
    use std::ffi::OsString;
    use std::fs::OpenOptions;
    use std::io::ErrorKind;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
        FOLDERID_LocalAppDataLow, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
        FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Public,
        FOLDERID_RoamingAppData, FOLDERID_UserProfiles, FOLDERID_UserProgramFiles, FOLDERID_Videos,
        FOLDERID_Windows,
    };

    pub fn known_folders() -> Option<KnownFolders> {
        let get = |id| known_folder_path(&id);
        let known = [
            FOLDERID_Desktop,
            FOLDERID_Documents,
            FOLDERID_Downloads,
            FOLDERID_Pictures,
            FOLDERID_Music,
            FOLDERID_Videos,
            FOLDERID_RoamingAppData,
            FOLDERID_LocalAppData,
            FOLDERID_LocalAppDataLow,
        ]
        .into_iter()
        .map(get)
        .collect::<Option<Vec<_>>>()?;
        Some(KnownFolders {
            windows: get(FOLDERID_Windows)?,
            program_files: vec![get(FOLDERID_ProgramFiles)?, get(FOLDERID_ProgramFilesX86)?],
            program_data: get(FOLDERID_ProgramData)?,
            user_programs: get(FOLDERID_UserProgramFiles)?,
            users: get(FOLDERID_UserProfiles)?,
            public: get(FOLDERID_Public)?,
            profile: get(FOLDERID_Profile)?,
            known,
        })
    }

    pub fn real_dir(path: &Path) -> RealDir {
        let opened = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path);
        let handle = match opened {
            Ok(handle) => handle,
            Err(err) if err.kind() == ErrorKind::NotFound => return RealDir::Missing,
            Err(_) => return RealDir::Failed,
        };
        let mut buf = vec![0u16; 512];
        loop {
            let Ok(cap) = u32::try_from(buf.len()) else {
                return RealDir::Failed;
            };
            // SAFETY: 핸들은 살아 있고 `buf`는 `cap`개의 u16을 쓸 수 있다.
            let len = unsafe {
                GetFinalPathNameByHandleW(
                    handle.as_raw_handle(),
                    buf.as_mut_ptr(),
                    cap,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            } as usize;
            if len == 0 {
                return RealDir::Failed;
            }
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
}

#[cfg(not(windows))]
mod imp {
    use super::{KnownFolders, RealDir};
    use std::path::Path;

    pub fn known_folders() -> Option<KnownFolders> {
        None
    }
    pub fn real_dir(_path: &Path) -> RealDir {
        RealDir::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    /// 가짜 PC: 프로필은 C:\Users\me, 문서는 D:\Docs로 리디렉션.
    fn parts() -> RootParts {
        RootParts {
            windows: vec![p(r"C:\Windows")],
            program_files: vec![p(r"C:\Program Files"), p(r"C:\Program Files (x86)")],
            program_data: vec![p(r"C:\ProgramData")],
            user_programs: vec![p(r"C:\Users\me\AppData\Local\Programs")],
            bium: vec![
                p(r"E:\Apps\Bium"),
                p(r"C:\Users\me\AppData\Local\io.github.ow-wl.bium"),
            ],
            users: vec![p(r"C:\Users")],
            public: vec![p(r"C:\Users\Public")],
            profile: vec![p(r"C:\Users\me")],
            known: vec![
                p(r"D:\Docs"),
                p(r"C:\Users\me\Downloads"),
                p(r"C:\Users\me\AppData"),
                p(r"C:\Users\me\AppData\Local"),
            ],
            scan_root: vec![p(r"C:\Data")],
        }
    }

    fn check(path: &str) -> Result<(), BlockReason> {
        Roots::new(parts()).check_one(Path::new(path))
    }

    fn blocked(kind: Protect) -> Result<(), BlockReason> {
        Err(BlockReason::Protected(kind))
    }

    #[test]
    fn subtree_rules_block_the_folder_and_everything_below() {
        let cases = [
            (r"C:\Windows", Protect::Windows),
            (r"c:\windows\System32\drivers\x.sys", Protect::Windows),
            (r"C:\Windows\Temp\old.log", Protect::Windows),
            (r"C:\Program Files\App\a.exe", Protect::ProgramFiles),
            (r"C:\PROGRAM FILES (X86)\a.dll", Protect::ProgramFiles),
            (r"C:\ProgramData\Vendor\cache.bin", Protect::ProgramData),
            (
                r"C:\Users\me\AppData\Local\Programs\Tool\t.exe",
                Protect::UserPrograms,
            ),
            (r"E:\Apps\Bium\bium.exe", Protect::BiumApp),
            (
                r"C:\Users\me\AppData\Local\io.github.ow-wl.bium\deletions.jsonl",
                Protect::BiumApp,
            ),
            (r"C:\Users\other\Documents\a.txt", Protect::OtherUserProfile),
            (r"C:\Users\Default\NTUSER.DAT", Protect::OtherUserProfile),
            (r"C:\Users\desktop.ini", Protect::OtherUserProfile),
        ];
        for (path, kind) in cases {
            assert_eq!(check(path), blocked(kind), "{path}");
        }
        // 형제 폴더는 막지 않는다.
        assert_eq!(check(r"C:\Program Files Backup\a.exe"), Ok(()));
        assert_eq!(check(r"C:\ProgramDataOld\a"), Ok(()));
    }

    #[test]
    fn volume_system_locations_are_blocked_on_every_drive() {
        for path in [
            r"C:\$Recycle.Bin\S-1-5-21\$R123.txt",
            r"D:\$RECYCLE.BIN",
            r"E:\System Volume Information\x",
            r"C:\Recovery\WindowsRE\Winre.wim",
            r"C:\Boot\BCD",
            r"C:\pagefile.sys",
            r"D:\hiberfil.sys",
            r"C:\swapfile.sys",
            r"C:\bootmgr",
        ] {
            assert_eq!(check(path), blocked(Protect::VolumeSystem), "{path}");
        }
        // 최상위가 아니면 같은 이름이라도 막지 않는다.
        assert_eq!(check(r"C:\Data\Boot\a.txt"), Ok(()));
        assert_eq!(check(r"C:\Data\pagefile.sys"), Ok(()));
    }

    #[test]
    fn self_only_rules_block_the_folder_but_not_its_files() {
        let cases = [
            (r"C:\", Protect::DriveRoot),
            (r"D:\", Protect::DriveRoot),
            (r"C:\Users", Protect::UsersFolder),
            (r"C:\Users\Public", Protect::PublicProfile),
            (r"C:\Users\ME", Protect::Profile),
            (r"D:\Docs\", Protect::KnownFolder),
            (r"C:\Users\me\Downloads", Protect::KnownFolder),
            (r"C:\Users\me\AppData", Protect::KnownFolder),
            (r"C:\Data", Protect::ScanRoot),
        ];
        for (path, kind) in cases {
            assert_eq!(check(path), blocked(kind), "{path}");
        }
        for ok in [
            r"C:\Users\me\big.iso",
            r"C:\Users\Public\Videos\clip.mp4",
            r"D:\Docs\report.docx",
            r"C:\Users\me\Downloads\setup.exe",
            r"C:\Users\me\AppData\Local\Temp\x.tmp",
            r"C:\Data\a.zip",
            r"C:\WindowsBackup\a",
            r"D:\Games\save.dat",
        ] {
            assert_eq!(check(ok), Ok(()), "{ok}");
        }
    }

    #[test]
    fn other_user_exception_needs_an_exact_child_of_users() {
        // 내 프로필이 `Users` 자체이거나 그 위로 잘못 들어와도 `Users` 아래 전체가 풀리지 않는다.
        let mut overlap = parts();
        overlap.profile = vec![p(r"C:\Users"), p(r"C:\")];
        let roots = Roots::new(overlap);
        assert_eq!(
            roots.check_one(Path::new(r"C:\Users\other\a.txt")),
            blocked(Protect::OtherUserProfile)
        );
        // 내 프로필이 `Users` 아래 더 깊은 곳이면 예외가 되지 않는다(보수적으로 막힘).
        let mut deep = parts();
        deep.profile = vec![p(r"C:\Users\x\me")];
        assert_eq!(
            Roots::new(deep).check_one(Path::new(r"C:\Users\x\me\a.txt")),
            blocked(Protect::OtherUserProfile)
        );
        // 프로필이 `Users` 밖이면 `Users` 규칙과 상관없다.
        let mut elsewhere = parts();
        elsewhere.profile = vec![p(r"D:\Profiles\me")];
        assert_eq!(
            Roots::new(elsewhere).check_one(Path::new(r"D:\Profiles\me\a.txt")),
            Ok(())
        );
    }

    #[test]
    fn unsupported_forms_and_long_paths_are_blocked() {
        for bad in [
            r"\\server\share\a.txt",
            r"\\?\C:\a.txt",
            r"C:rel.txt",
            r"C:\a\..\Windows\x",
            r"C:\Windows\.\x",
            r"C:\Data\a.txt:hidden",
        ] {
            assert_eq!(check(bad), Err(BlockReason::UnsupportedPath), "{bad}");
        }
        let long = format!(r"C:\Data\{}", "a".repeat(260 - 8));
        assert_eq!(long.encode_utf16().count(), 260);
        assert_eq!(check(&long), Err(BlockReason::PathTooLong));
        assert_eq!(check(&long[..long.len() - 1]), Ok(()));
    }

    #[test]
    fn both_paths_must_pass_and_agree() {
        let roots = Roots::new(parts());
        let target = |recorded: &str, real: Option<&str>| {
            roots.check_target(Path::new(recorded), real.map(Path::new))
        };
        assert_eq!(target(r"C:\Data\a.zip", Some(r"c:\data\A.ZIP")), Ok(()));
        assert_eq!(
            target(r"C:\Data\a.zip", None),
            Err(BlockReason::PathUnverified)
        );
        // 기록 경로는 괜찮아도 실제 위치가 보호 경로면 막힌다(중간 폴더가 링크로 바뀐 경우).
        assert_eq!(
            target(r"C:\Data\link\a.dll", Some(r"C:\Windows\System32\a.dll")),
            blocked(Protect::Windows)
        );
        // 둘 다 보호 경로 밖이어도 서로 다르면 막힌다.
        assert_eq!(
            target(r"C:\Data\link\a.zip", Some(r"D:\Elsewhere\a.zip")),
            Err(BlockReason::PathMismatch)
        );
        // 짧은 이름(8.3)으로 기록된 경로도 실제 경로와 달라 막힌다(앱은 스캔 때 실제 경로를 쓴다).
        assert_eq!(
            target(
                r"C:\Data\LONGFO~1\a.zip",
                Some(r"C:\Data\long folder\a.zip")
            ),
            Err(BlockReason::PathMismatch)
        );
    }

    #[cfg(windows)]
    #[test]
    fn this_pc_roots_resolve_and_block_real_system_files() {
        // 위치를 읽기만 한다. 아무것도 지우지 않는다.
        let roots = resolve(Path::new(r"C:\Nowhere\bium-settings"), None).expect("보호 경로");
        let windows = crate::scan::system_paths::SystemDirs::current()
            .windows
            .unwrap();
        let notepad = windows.join(r"System32\notepad.exe");
        assert_eq!(
            roots.check_target(&notepad, real_path(&notepad).as_deref()),
            Err(BlockReason::Protected(Protect::Windows))
        );
        let exe = std::env::current_exe().unwrap();
        assert_eq!(
            roots.check_one(&real_path(&exe).unwrap()),
            Err(BlockReason::Protected(Protect::BiumApp))
        );
        let profile = crate::scan::system_paths::profile_dir().unwrap();
        assert_eq!(
            roots.check_one(&profile),
            Err(BlockReason::Protected(Protect::Profile))
        );
        // 임시 폴더 안의 파일은 보호 경로가 아니다(정리 추천의 대상).
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("bium-policy-test.tmp");
        std::fs::write(&file, b"x").unwrap();
        let real = real_path(&file).unwrap();
        assert_eq!(roots.check_target(&real, Some(&real)), Ok(()));
    }

    /// 짧은 이름(8.3) 경로로 기록된 파일은 실제 경로와 달라 막힌다. 이 볼륨에서 짧은 이름이 꺼져 있으면 건너뛴다.
    #[cfg(windows)]
    #[test]
    fn short_name_recorded_path_is_blocked() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("long folder name for bium");
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let real = real_path(&file).unwrap();
        let wide: Vec<u16> = real.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: 입력은 0으로 끝나고 출력 버퍼는 그 길이만큼 쓸 수 있다.
        let len = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        assert!(len > 0 && (len as usize) < buf.len());
        let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]));
        if path::same_path(&short, &real) == Some(true) {
            eprintln!("짧은 이름이 꺼진 볼륨이라 건너뜀");
            return;
        }
        // 가짜 PC의 "다른 사용자" 규칙에 걸리지 않게 보호 경로 없는 규칙으로 본다.
        let roots = Roots::new(RootParts::default());
        assert_eq!(roots.check_target(&real, Some(&real)), Ok(()));
        assert_eq!(
            roots.check_target(&short, Some(&real)),
            Err(BlockReason::PathMismatch)
        );
    }
}
