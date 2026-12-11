//! 정해진 위치 요약(F-REC-3): 사용자 임시 폴더, Windows 임시 폴더, 다운로드, 휴지통.
//!
//! 본 스캔 대상과 상관없이 따로 측정한다(D:만 스캔해도 임시 폴더를 볼 수 있게). 읽기 전용이다.
//! 화면은 위치 종류(`LocationKind`)만 보내고 경로는 Rust가 OS API로 정한다(SPEC 2장).
//!
//! 폴더는 본 스캔과 같은 `scan()`으로 훑는다. 링크를 따라가지 않기, 클라우드 전용 폴더 건너뛰기,
//! 취소 같은 규칙을 새로 만들지 않고 검증된 것을 그대로 쓰기 위해서다. 만든 트리에서 합계와
//! 큰 임시 파일 후보만 꺼내고 바로 버린다. 임시 폴더와 다운로드는 보통 드라이브 전체보다 훨씬 작다.

use super::is_cloud_not_local;
use super::recommend::{self, Caution, RecFile};
use super::system_paths::{self, SystemDirs, is_within, same_path};
use super::{ScanError, ScanTree, scan};
use crate::delete::BlockReason;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// 임시 폴더의 큰 파일 목록에 보여 줄 최대 개수.
pub const TEMP_FILES_LIMIT: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocationKind {
    UserTemp,
    WindowsTemp,
    Downloads,
    RecycleBin,
}

impl LocationKind {
    pub const ALL: [LocationKind; 4] = [
        LocationKind::UserTemp,
        LocationKind::WindowsTemp,
        LocationKind::Downloads,
        LocationKind::RecycleBin,
    ];

    fn is_temp(self) -> bool {
        matches!(self, LocationKind::UserTemp | LocationKind::WindowsTemp)
    }
}

/// 위치 하나의 측정 결과 상태. "0개"와 "읽지 못함"을 구분해 보여 주기 위해 나눈다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LocationStatus {
    /// 끝까지 읽었다.
    Ok,
    /// 읽었지만 건너뛴 항목이 있다(권한 등). 합계는 읽은 만큼이다.
    Partial,
    /// 측정 중에 취소됐다. 합계는 그때까지다.
    Cancelled,
    /// 폴더가 없다.
    NotFound,
    /// 폴더 자체를 열 권한이 없다. 관리자 권한으로 다시 시도하지 않는다.
    AccessDenied,
    /// 위치를 구하지 못했거나, 링크·네트워크·클라우드 위치라서 측정하지 않았다.
    Unavailable,
    /// 사용자 임시 폴더와 같은 폴더라 한 번만 셌다.
    SameAsUserTemp,
    /// 그 밖의 오류(휴지통 조회 실패 포함).
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationSummary {
    pub kind: LocationKind,
    /// 표시용 경로. 휴지통이나 위치를 구하지 못한 경우는 `None`.
    pub path: Option<String>,
    pub status: LocationStatus,
    /// 논리 크기 합계(휴지통은 Windows가 알려 주는 값).
    pub size: u64,
    /// 파일 수(휴지통은 항목 수).
    pub count: u64,
    /// 건너뛴 항목 수.
    pub skipped: u64,
}

impl LocationSummary {
    fn empty(kind: LocationKind, path: Option<&Path>, status: LocationStatus) -> Self {
        Self {
            kind,
            path: path.map(|p| p.to_string_lossy().into_owned()),
            status,
            size: 0,
            count: 0,
            skipped: 0,
        }
    }
}

/// 임시 폴더의 큰 파일 하나. 탐색기에서 보기는 (측정 번호, `index`)로 요청한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TempFile {
    pub index: u32,
    pub location: LocationKind,
    pub name: String,
    /// 표시용 폴더 경로. 화면은 이 경로로 어떤 작업도 요청하지 않는다.
    pub folder: String,
    pub size: u64,
    pub modified: Option<i64>,
    pub category: &'static str,
    /// 주의 표시(F-REC-4). 예: 읽을 수 있는 Windows 임시 폴더의 파일, 시스템 속성 파일.
    pub caution: Option<Caution>,
    /// "지울 수 없음" 표시(설계 8장). 서비스가 측정을 받을 때 채운다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<BlockReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationReport {
    pub measure_id: u64,
    /// 측정을 마친 시각(1970-01-01 UTC부터 밀리초).
    pub measured_at: i64,
    pub locations: Vec<LocationSummary>,
    /// 두 임시 폴더를 합쳐 큰 것부터 최대 `TEMP_FILES_LIMIT`개.
    pub temp_files: Vec<TempFile>,
}

/// 측정 결과와 함께 서비스에 남겨 두는 것: 임시 파일 목록의 실제 경로(탐색기에서 보기용).
pub struct Measured {
    pub report: LocationReport,
    /// `report.temp_files`와 같은 순서의 실제 경로와 측정 때 값. 화면에는 보내지 않는다.
    pub temp_entries: Vec<TempEntry>,
}

/// 임시 폴더 큰 파일 하나의 실제 경로와 측정 때 값(v0.5: 삭제 준비 때 지금 상태와 비교한다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempEntry {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
}

/// 위치 측정에 쓰는 OS 정보. 테스트에서는 임시 폴더로 바꿔 끼운다.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    pub user_temp: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub dirs: SystemDirs,
}

impl Environment {
    pub fn current() -> Self {
        Self {
            user_temp: system_paths::temp_dir(),
            downloads: system_paths::downloads_dir(),
            profile: system_paths::profile_dir(),
            dirs: SystemDirs::current(),
        }
    }

    /// 위치 종류의 폴더 경로. 측정하면 안 되는 위치면 `None`.
    ///
    /// 임시 폴더 경로는 `TMP`/`TEMP` 환경 변수로 바뀔 수 있다. 그 값이 드라이브 맨 위,
    /// 사용자 프로필 전체, Windows 폴더를 품고 있으면 "임시 파일"로 셀 수 없으므로 거절한다.
    pub fn folder(&self, kind: LocationKind) -> Option<PathBuf> {
        let path = match kind {
            LocationKind::UserTemp => self.user_temp.clone(),
            LocationKind::WindowsTemp => self.dirs.windows.as_ref().map(|w| w.join("Temp")),
            LocationKind::Downloads => self.downloads.clone(),
            LocationKind::RecycleBin => None,
        }?;
        let too_wide =
            |inner: &Option<PathBuf>| inner.as_deref().is_some_and(|i| is_within(i, &path));
        let acceptable = path.is_absolute()
            && path.parent().is_some()
            && !system_paths::is_remote(&path)
            && !too_wide(&self.profile)
            && !too_wide(&self.dirs.windows);
        acceptable.then_some(path)
    }
}

/// 네 위치를 차례로 측정한다. `cancel`이 켜지면 남은 위치는 `Cancelled`로 둔다.
pub fn measure(env: &Environment, measure_id: u64, cancel: &AtomicBool) -> Measured {
    let mut locations = Vec::with_capacity(LocationKind::ALL.len());
    #[allow(clippy::type_complexity)]
    let mut temp_candidates: Vec<(
        LocationKind,
        RecFile,
        PathBuf,
        Option<std::time::SystemTime>,
    )> = Vec::new();
    let user_temp = env.folder(LocationKind::UserTemp);

    for kind in LocationKind::ALL {
        if cancel.load(Ordering::Relaxed) {
            locations.push(LocationSummary::empty(
                kind,
                None,
                LocationStatus::Cancelled,
            ));
            continue;
        }
        if kind == LocationKind::RecycleBin {
            locations.push(recycle_bin());
            continue;
        }
        let Some(folder) = env.folder(kind) else {
            locations.push(LocationSummary::empty(
                kind,
                None,
                LocationStatus::Unavailable,
            ));
            continue;
        };
        if kind == LocationKind::WindowsTemp
            && user_temp.as_deref().is_some_and(|u| same_path(u, &folder))
        {
            locations.push(LocationSummary::empty(
                kind,
                Some(&folder),
                LocationStatus::SameAsUserTemp,
            ));
            continue;
        }
        // 드라이브 맨 위부터 한 단계씩 확인한다. 전체 경로를 먼저 조회하면 중간의 링크를 거쳐 다른 곳을 보게 된다.
        if let Err(err) = check_dir_chain(&folder) {
            let status = match err {
                ChainError::NotFound => LocationStatus::NotFound,
                ChainError::AccessDenied => LocationStatus::AccessDenied,
                ChainError::Changed | ChainError::Failed => LocationStatus::Unavailable,
            };
            locations.push(LocationSummary::empty(kind, Some(&folder), status));
            continue;
        }
        match scan(&folder, cancel, |_| {}) {
            Ok(tree) => {
                if kind.is_temp() {
                    let list = recommend::large_files(&tree, 0, TEMP_FILES_LIMIT, &env.dirs);
                    for file in list.items {
                        if let (Some(path), Some(node)) =
                            (tree.path_of(file.id), tree.node(file.id))
                        {
                            let modified = node.modified;
                            temp_candidates.push((kind, file, path, modified));
                        }
                    }
                }
                locations.push(summary_of(kind, &folder, &tree));
            }
            Err(err) => {
                locations.push(LocationSummary::empty(kind, Some(&folder), status_of(&err)));
            }
        }
    }

    // 두 임시 폴더의 후보를 합쳐 다시 큰 순으로 자른다. 같은 크기는 위치 순서, 경로 순서로 고정한다.
    temp_candidates.sort_by(|a, b| b.1.size.cmp(&a.1.size).then_with(|| a.2.cmp(&b.2)));
    temp_candidates.truncate(TEMP_FILES_LIMIT as usize);
    let mut temp_files = Vec::with_capacity(temp_candidates.len());
    let mut temp_entries = Vec::with_capacity(temp_candidates.len());
    for (index, (location, file, path, modified)) in temp_candidates.into_iter().enumerate() {
        temp_entries.push(TempEntry {
            path,
            size: file.size,
            modified,
        });
        // 트리의 ID는 측정이 끝나면 의미가 없으므로 보내지 않는다. 화면은 index로 가리킨다.
        temp_files.push(TempFile {
            index: index as u32,
            location,
            name: file.name,
            folder: file.folder,
            size: file.size,
            modified: file.modified,
            category: file.category,
            caution: file.caution,
            block: None,
        });
    }

    Measured {
        report: LocationReport {
            measure_id,
            measured_at: now_millis(),
            locations,
            temp_files,
        },
        temp_entries,
    }
}

fn summary_of(kind: LocationKind, folder: &Path, tree: &ScanTree) -> LocationSummary {
    let status = if tree.cancelled {
        LocationStatus::Cancelled
    } else if tree.is_partial() {
        LocationStatus::Partial
    } else {
        LocationStatus::Ok
    };
    LocationSummary {
        kind,
        path: Some(folder.to_string_lossy().into_owned()),
        status,
        size: tree.root().size,
        count: tree.root().file_count,
        skipped: tree.skipped.len() as u64,
    }
}

fn status_of(err: &ScanError) -> LocationStatus {
    match err {
        ScanError::Cancelled => LocationStatus::Cancelled,
        ScanError::NotFound => LocationStatus::NotFound,
        ScanError::AccessDenied => LocationStatus::AccessDenied,
        ScanError::NotADirectory | ScanError::RootIsLink | ScanError::RootIsCloudOnly => {
            LocationStatus::Unavailable
        }
        ScanError::Other(_) => LocationStatus::Failed,
    }
}

fn recycle_bin() -> LocationSummary {
    match system_paths::recycle_bin() {
        Ok((size, count)) => LocationSummary {
            kind: LocationKind::RecycleBin,
            path: None,
            status: LocationStatus::Ok,
            size,
            count,
            skipped: 0,
        },
        Err(_) => LocationSummary::empty(LocationKind::RecycleBin, None, LocationStatus::Failed),
    }
}

/// 경로 확인 실패 이유.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainError {
    NotFound,
    AccessDenied,
    /// 중간이나 끝이 링크·클라우드 전용이거나, 폴더여야 할 곳이 폴더가 아니다.
    Changed,
    Failed,
}

fn chain_error(err: &io::Error) -> ChainError {
    match err.kind() {
        io::ErrorKind::NotFound => ChainError::NotFound,
        io::ErrorKind::PermissionDenied => ChainError::AccessDenied,
        _ => ChainError::Failed,
    }
}

/// 링크·클라우드 전용이 아닌 폴더인지(`symlink_metadata`로 마지막 구성 요소 자신을 본다).
fn check_plain_dir(path: &Path) -> Result<(), ChainError> {
    let meta = fs::symlink_metadata(path).map_err(|e| chain_error(&e))?;
    if !meta.is_dir() || meta.file_type().is_symlink() || is_cloud_not_local(attributes(&meta)) {
        return Err(ChainError::Changed);
    }
    Ok(())
}

/// 드라이브 맨 위부터 `path`까지 한 단계씩, 모든 구성 요소가 링크가 아닌 폴더인지 확인한다.
/// 중간에 정션·심볼릭 링크·마운트 지점이 있으면 같은 이름이라도 다른 곳을 가리키므로 멈춘다.
/// 앞 단계를 확인한 뒤에만 다음 단계를 조회하므로, 확인하지 않은 링크를 거쳐 다른 곳을 조회하지 않는다.
/// (Rust 표준 라이브러리는 Windows의 정션과 마운트 지점도 `is_symlink()`로 알려 준다.)
pub fn check_dir_chain(path: &Path) -> Result<(), ChainError> {
    if !path.is_absolute() {
        return Err(ChainError::Changed);
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if matches!(component, Component::Prefix(_)) {
            continue;
        }
        check_plain_dir(&current)?;
    }
    Ok(())
}

/// 폴더를 지금 권한으로 열어 목록을 읽을 수 있는지. 탐색기로 열기 전에 확인한다.
/// 읽을 수 없는 폴더를 탐색기로 열면 "계속"을 눌러 폴더 권한을 영구히 바꾸는 창이 뜰 수 있다.
pub fn check_readable_dir(path: &Path) -> Result<(), ChainError> {
    check_dir_chain(path)?;
    fs::read_dir(path).map(drop).map_err(|e| chain_error(&e))
}

/// 임시 파일 목록의 항목이 지금도 "링크가 아닌 폴더 안의 링크가 아닌 파일"인지.
pub fn check_plain_file(path: &Path) -> Result<(), ChainError> {
    let parent = path.parent().ok_or(ChainError::Changed)?;
    check_dir_chain(parent)?;
    let meta = fs::symlink_metadata(path).map_err(|e| chain_error(&e))?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(ChainError::Changed);
    }
    Ok(())
}

#[cfg(windows)]
fn attributes(meta: &fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes()
}

#[cfg(not(windows))]
fn attributes(_meta: &fs::Metadata) -> u32 {
    0
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use tempfile::TempDir;

    fn write(path: PathBuf, len: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        File::create(&path).unwrap().set_len(len).unwrap();
    }

    /// 임시 폴더 안에 가짜 프로필·Windows·임시·다운로드 폴더를 만든다.
    fn fake_env() -> (TempDir, Environment) {
        let tmp = TempDir::new().unwrap();
        let base = tmp.path();
        let windows = base.join("Windows");
        let profile = base.join("Users").join("me");
        write(windows.join("Temp").join("w.log"), 50);
        write(
            profile
                .join("AppData")
                .join("Local")
                .join("Temp")
                .join("big.tmp"),
            300,
        );
        write(
            profile
                .join("AppData")
                .join("Local")
                .join("Temp")
                .join("x")
                .join("small.tmp"),
            10,
        );
        write(profile.join("Downloads").join("setup.exe"), 700);
        let env = Environment {
            user_temp: Some(profile.join("AppData").join("Local").join("Temp")),
            downloads: Some(profile.join("Downloads")),
            profile: Some(profile),
            dirs: SystemDirs {
                windows: Some(windows),
                ..SystemDirs::default()
            },
        };
        (tmp, env)
    }

    fn find(report: &LocationReport, kind: LocationKind) -> &LocationSummary {
        report.locations.iter().find(|l| l.kind == kind).unwrap()
    }

    #[test]
    fn measures_each_folder_and_merges_temp_files() {
        let (_tmp, env) = fake_env();
        let measured = measure(&env, 3, &AtomicBool::new(false));
        let report = &measured.report;
        assert_eq!(report.measure_id, 3);

        let user = find(report, LocationKind::UserTemp);
        assert_eq!(
            (user.status, user.size, user.count),
            (LocationStatus::Ok, 310, 2)
        );
        let win = find(report, LocationKind::WindowsTemp);
        assert_eq!(
            (win.status, win.size, win.count),
            (LocationStatus::Ok, 50, 1)
        );
        let down = find(report, LocationKind::Downloads);
        assert_eq!((down.size, down.count), (700, 1));
        // 휴지통은 실제 Windows 값을 읽기만 한다.
        assert_eq!(
            find(report, LocationKind::RecycleBin).status,
            LocationStatus::Ok
        );

        // 임시 파일은 두 임시 폴더만, 큰 순서. 다운로드의 setup.exe는 들어가지 않는다.
        let names: Vec<_> = report.temp_files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["big.tmp", "w.log", "small.tmp"]);
        assert_eq!(report.temp_files[1].location, LocationKind::WindowsTemp);
        assert_eq!(
            report
                .temp_files
                .iter()
                .map(|f| f.index)
                .collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(measured.temp_entries.len(), 3);
        assert!(measured.temp_entries[0].path.ends_with("big.tmp"));
        assert_eq!(
            measured.temp_entries[0].size,
            measured.report.temp_files[0].size
        );
        assert!(measured.temp_entries[0].modified.is_some());
        assert_eq!(check_plain_file(&measured.temp_entries[0].path), Ok(()));
    }

    #[test]
    fn missing_folders_and_cancel_are_reported_not_zeroed() {
        let (tmp, mut env) = fake_env();
        env.downloads = Some(tmp.path().join("nope"));
        let report = measure(&env, 1, &AtomicBool::new(false)).report;
        assert_eq!(
            find(&report, LocationKind::Downloads).status,
            LocationStatus::NotFound
        );

        let cancelled = measure(&env, 2, &AtomicBool::new(true)).report;
        assert!(
            cancelled
                .locations
                .iter()
                .all(|l| l.status == LocationStatus::Cancelled)
        );
        assert!(cancelled.temp_files.is_empty());
    }

    #[test]
    fn too_wide_or_duplicate_temp_folders_are_not_counted() {
        let (tmp, mut env) = fake_env();
        // TEMP가 프로필 전체를 가리키면 거절한다.
        env.user_temp = env.profile.clone();
        assert_eq!(env.folder(LocationKind::UserTemp), None);
        // 드라이브 맨 위도 거절한다.
        env.user_temp = tmp.path().ancestors().last().map(Path::to_path_buf);
        assert_eq!(env.folder(LocationKind::UserTemp), None);

        // 사용자 임시 폴더가 Windows 임시 폴더와 같으면 한 번만 센다.
        let windows_temp = env.folder(LocationKind::WindowsTemp).unwrap();
        env.user_temp = Some(windows_temp);
        let report = measure(&env, 1, &AtomicBool::new(false)).report;
        assert_eq!(
            find(&report, LocationKind::UserTemp).status,
            LocationStatus::Ok
        );
        assert_eq!(
            find(&report, LocationKind::WindowsTemp).status,
            LocationStatus::SameAsUserTemp
        );
        assert_eq!(report.temp_files.len(), 1);
    }

    #[test]
    fn links_in_the_path_are_refused() {
        let (tmp, mut env) = fake_env();
        let real = env.downloads.clone().unwrap();
        let link = tmp.path().join("link");
        // 정션은 관리자 권한 없이 만들 수 있다(테스트 임시 폴더 안에서만).
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok);
        assert_eq!(check_dir_chain(&real), Ok(()));
        assert_eq!(check_readable_dir(&real), Ok(()));
        assert_eq!(check_dir_chain(&link), Err(ChainError::Changed));
        // 링크 안의 파일: 링크를 확인하는 단계에서 멈춘다.
        assert_eq!(
            check_plain_file(&link.join("setup.exe")),
            Err(ChainError::Changed)
        );
        // 링크 너머가 없어도 "폴더 없음"이 아니라 링크로 판단한다(링크를 먼저 본다).
        assert_eq!(
            check_dir_chain(&link.join("nope")),
            Err(ChainError::Changed)
        );

        env.downloads = Some(link);
        let report = measure(&env, 1, &AtomicBool::new(false)).report;
        assert_eq!(
            find(&report, LocationKind::Downloads).status,
            LocationStatus::Unavailable
        );
    }
}
