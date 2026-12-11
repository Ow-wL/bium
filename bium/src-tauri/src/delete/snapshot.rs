//! 스냅샷과 재확인(설계 5.1, 5.2), 파일 자체 조건(3.5), 상위 폴더의 재분석 지점(3.1).
//!
//! 확인 창을 띄울 때 찍은 스냅샷이 "사용자가 확인한 파일"이고 승인 기준이다(SPEC 5.4).
//! 실행 직전에 같은 값을 다시 읽어 하나라도 다르면 옮기지 않는다.

use super::BlockReason;
use super::fileinfo::{self, FileFacts, FileId, OpenError};
use super::path;
use super::policy::RealDir;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 파일 속성 값(`FILE_ATTRIBUTE_*`).
pub mod attr {
    pub const SYSTEM: u32 = 0x4;
    pub const DIRECTORY: u32 = 0x10;
    pub const REPARSE_POINT: u32 = 0x400;
    pub const OFFLINE: u32 = 0x1000;
    // `RECALL_ON_OPEN`(0x40000)은 폴더 열거 결과에만 나오는 값이고, 핸들로 읽은 속성에서는 같은 비트가
    // `FILE_ATTRIBUTE_EA`(확장 속성 있음)라 일반 파일에도 붙을 수 있다. 그래서 핸들 검사에는 쓰지 않는다.
    pub const PINNED: u32 = 0x80000;
    pub const UNPINNED: u32 = 0x100000;
    pub const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
    /// 클라우드·원격 저장소 파일 표시. 하나라도 있으면 동기화 프로그램이 관리하는 파일로 본다(설계 3.4).
    pub const CLOUD: u32 = OFFLINE | PINNED | UNPINNED | RECALL_ON_DATA_ACCESS;
}

/// 확인 창 시점의 파일 상태.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub facts: FileFacts,
    /// 핸들에서 얻은 실제 경로(`X:\...`).
    pub real_path: PathBuf,
}

/// 스캔이 기록한 값. 스캔한 대상은 파일이었다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanValues {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// 무엇이 달라졌는지.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ChangeReason {
    /// 파일이 없다.
    Missing,
    /// 파일이 아니게 됐다(폴더, 링크 등).
    Kind,
    Size,
    Modified,
    /// 같은 경로에 다른 파일이 있다(파일 ID가 다름).
    Identity,
    /// 변경 시각이 다르다(내용·속성·이름이 바뀜).
    ChangeTime,
    Attributes,
    Links,
    /// 실제 경로가 달라졌다.
    Path,
}

/// 파일 자체에서 걸리는 이유. 실패는 둘로 나눈다: 호출 전에 막을 이유와, 열지 못함.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeError {
    Changed(ChangeReason),
    Blocked(BlockReason),
    /// 열지 못했다(권한, 공유 위반 등. Win32 오류 코드).
    Unreadable(u32),
}

/// `path`를 링크를 따라가지 않고 열어 지금 상태를 읽는다.
pub fn take(path: &Path) -> Result<Snapshot, TakeError> {
    let (facts, real) = fileinfo::inspect(path).map_err(|err| match err {
        OpenError::Missing => TakeError::Changed(ChangeReason::Missing),
        OpenError::Failed(code) => TakeError::Unreadable(code),
    })?;
    let real_path = match real {
        RealDir::Found(real) => real,
        RealDir::NotDrive => return Err(TakeError::Blocked(BlockReason::UnsupportedPath)),
        RealDir::Missing => return Err(TakeError::Changed(ChangeReason::Missing)),
        RealDir::Failed => return Err(TakeError::Blocked(BlockReason::PathUnverified)),
    };
    Ok(Snapshot { facts, real_path })
}

/// `SystemTime`을 FILETIME 원값(1601년부터 100ns 단위)으로. Windows의 `SystemTime`은 FILETIME을 그대로
/// 담고 있어 손실이 없다.
pub fn filetime(time: SystemTime) -> Option<i64> {
    const UNIX_EPOCH_AS_FILETIME: i128 = 116_444_736_000_000_000;
    let ticks = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => (after.as_nanos() / 100) as i128,
        Err(before) => -((before.duration().as_nanos() / 100) as i128),
    };
    i64::try_from(ticks + UNIX_EPOCH_AS_FILETIME).ok()
}

/// 준비 때: 스캔이 기록한 값과 지금 상태를 비교한다. 스캔 수정 시각이 없으면 비교할 수 없으므로 다르다고 본다.
pub fn compare_scan(scan: &ScanValues, now: &Snapshot) -> Result<(), ChangeReason> {
    let facts = &now.facts;
    if facts.directory || facts.attributes & (attr::DIRECTORY | attr::REPARSE_POINT) != 0 {
        return Err(ChangeReason::Kind);
    }
    if facts.size != scan.size {
        return Err(ChangeReason::Size);
    }
    if scan.modified.and_then(filetime) != Some(facts.last_write) {
        return Err(ChangeReason::Modified);
    }
    Ok(())
}

/// 실행 직전: 승인한 스냅샷과 지금 상태의 모든 값을 비교한다.
pub fn compare_snapshot(approved: &Snapshot, now: &Snapshot) -> Result<(), ChangeReason> {
    let (a, n) = (&approved.facts, &now.facts);
    if n.directory != a.directory || n.reparse_tag != a.reparse_tag {
        return Err(ChangeReason::Kind);
    }
    if n.id != a.id {
        return Err(ChangeReason::Identity);
    }
    if n.size != a.size {
        return Err(ChangeReason::Size);
    }
    if n.last_write != a.last_write {
        return Err(ChangeReason::Modified);
    }
    if n.change_time != a.change_time {
        return Err(ChangeReason::ChangeTime);
    }
    if n.attributes != a.attributes {
        return Err(ChangeReason::Attributes);
    }
    if n.links != a.links {
        return Err(ChangeReason::Links);
    }
    // 실제 경로는 구성 요소 단위로, 대소문자를 무시하지 않고 비교한다(이름만 바꾼 경우도 다르게 본다).
    if now.real_path.as_os_str() != approved.real_path.as_os_str() {
        return Err(ChangeReason::Path);
    }
    Ok(())
}

/// 파일 자체 조건(설계 3.5, 3.4의 속성 신호). 경로 길이는 정책(`policy`)이 본다.
pub fn file_conditions(facts: &FileFacts) -> Result<(), BlockReason> {
    // 정션은 폴더이면서 링크다. 더 정확한 사유(링크)를 먼저 본다.
    if facts.attributes & attr::REPARSE_POINT != 0 || facts.reparse_tag != 0 {
        return Err(BlockReason::LinkOrReparsePoint);
    }
    if facts.directory || facts.attributes & attr::DIRECTORY != 0 {
        return Err(BlockReason::NotAFile);
    }
    if facts.attributes & attr::CLOUD != 0 {
        return Err(BlockReason::CloudFile);
    }
    if facts.links != 1 {
        return Err(BlockReason::HardLinked);
    }
    if facts.attributes & attr::SYSTEM != 0 {
        return Err(BlockReason::SystemFile);
    }
    Ok(())
}

/// 상위 폴더 하나를 열어 본 결과.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ancestor {
    /// 재분석 지점이 아닌 폴더.
    Plain,
    /// 재분석 지점(정션·심볼릭 링크·마운트 지점·클라우드 폴더 등).
    Reparse,
    /// 폴더가 아니다.
    NotDir,
    /// 열지 못했다.
    Unreadable,
}

/// 드라이브 루트 바로 아래부터 대상의 부모까지 각 폴더를 링크를 따라가지 않고 열어 본다(설계 3.1).
/// 드라이브 루트 자체는 열지 않는다.
pub fn check_ancestors(target: &Path) -> Result<(), BlockReason> {
    let parsed = path::parse(target).ok_or(BlockReason::UnsupportedPath)?;
    let mut current = PathBuf::from(format!("{}:\\", parsed.letter as char));
    let mut seen = Vec::new();
    for name in parsed
        .names
        .iter()
        .take(parsed.names.len().saturating_sub(1))
    {
        current.push(name);
        seen.push(match fileinfo::inspect(&current) {
            Ok((facts, _)) => classify_ancestor(&facts),
            Err(_) => Ancestor::Unreadable,
        });
    }
    judge_ancestors(&seen)
}

fn classify_ancestor(facts: &FileFacts) -> Ancestor {
    if facts.attributes & attr::REPARSE_POINT != 0 || facts.reparse_tag != 0 {
        Ancestor::Reparse
    } else if !facts.directory {
        Ancestor::NotDir
    } else {
        Ancestor::Plain
    }
}

pub fn judge_ancestors(seen: &[Ancestor]) -> Result<(), BlockReason> {
    for ancestor in seen {
        match ancestor {
            Ancestor::Plain => {}
            Ancestor::Reparse => return Err(BlockReason::LinkInPath),
            Ancestor::NotDir | Ancestor::Unreadable => return Err(BlockReason::PathUnverified),
        }
    }
    Ok(())
}

/// 스냅샷의 파일 ID.
impl Snapshot {
    pub fn id(&self) -> FileId {
        self.facts.id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> FileFacts {
        FileFacts {
            id: FileId {
                volume: 7,
                id: [1; 16],
            },
            size: 100,
            last_write: 133_000_000_000_000_000,
            change_time: 133_000_000_000_000_001,
            attributes: 0x20, // ARCHIVE
            reparse_tag: 0,
            links: 1,
            directory: false,
        }
    }

    fn snap() -> Snapshot {
        Snapshot {
            facts: facts(),
            real_path: PathBuf::from(r"C:\Data\a.bin"),
        }
    }

    fn time_of(filetime: i64) -> SystemTime {
        let since_unix = filetime - 116_444_736_000_000_000;
        SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(since_unix as u64 * 100)
    }

    #[test]
    fn filetime_round_trips_at_100ns() {
        let t = facts().last_write;
        assert_eq!(filetime(time_of(t)), Some(t));
        assert_eq!(
            filetime(SystemTime::UNIX_EPOCH),
            Some(116_444_736_000_000_000)
        );
    }

    #[test]
    fn scan_values_must_match() {
        let now = snap();
        let scan = ScanValues {
            size: 100,
            modified: Some(time_of(now.facts.last_write)),
        };
        assert_eq!(compare_scan(&scan, &now), Ok(()));
        let bigger = ScanValues { size: 101, ..scan };
        assert_eq!(compare_scan(&bigger, &now), Err(ChangeReason::Size));
        let older = ScanValues {
            modified: Some(time_of(now.facts.last_write - 1)),
            ..scan
        };
        assert_eq!(compare_scan(&older, &now), Err(ChangeReason::Modified));
        let unknown = ScanValues {
            modified: None,
            ..scan
        };
        assert_eq!(compare_scan(&unknown, &now), Err(ChangeReason::Modified));
        let mut dir = snap();
        dir.facts.directory = true;
        assert_eq!(compare_scan(&scan, &dir), Err(ChangeReason::Kind));
    }

    #[test]
    fn every_snapshot_field_is_compared() {
        type Change = fn(&mut Snapshot);
        let cases: [(Change, ChangeReason); 9] = [
            (|s| s.facts.directory = true, ChangeReason::Kind),
            (|s| s.facts.reparse_tag = 0xA000_000C, ChangeReason::Kind),
            (|s| s.facts.id.id[15] = 9, ChangeReason::Identity),
            (|s| s.facts.id.volume = 8, ChangeReason::Identity),
            (|s| s.facts.size = 1, ChangeReason::Size),
            (|s| s.facts.last_write += 1, ChangeReason::Modified),
            (|s| s.facts.change_time += 1, ChangeReason::ChangeTime),
            (|s| s.facts.attributes |= 0x1, ChangeReason::Attributes),
            (|s| s.facts.links = 2, ChangeReason::Links),
        ];
        assert_eq!(compare_snapshot(&snap(), &snap()), Ok(()));
        for (change, reason) in cases {
            let mut now = snap();
            change(&mut now);
            assert_eq!(compare_snapshot(&snap(), &now), Err(reason), "{now:?}");
        }
        let mut renamed = snap();
        renamed.real_path = PathBuf::from(r"C:\Data\A.bin");
        assert_eq!(compare_snapshot(&snap(), &renamed), Err(ChangeReason::Path));
    }

    #[test]
    fn file_conditions_block_non_plain_files() {
        assert_eq!(file_conditions(&facts()), Ok(()));
        type Change = fn(&mut FileFacts);
        let cases: [(Change, BlockReason); 8] = [
            (|f| f.directory = true, BlockReason::NotAFile),
            (
                |f| f.attributes |= attr::REPARSE_POINT,
                BlockReason::LinkOrReparsePoint,
            ),
            (
                |f| f.reparse_tag = 0xA000_000C,
                BlockReason::LinkOrReparsePoint,
            ),
            (
                |f| f.attributes |= attr::RECALL_ON_DATA_ACCESS,
                BlockReason::CloudFile,
            ),
            (|f| f.attributes |= attr::UNPINNED, BlockReason::CloudFile),
            (|f| f.attributes |= attr::OFFLINE, BlockReason::CloudFile),
            (|f| f.links = 2, BlockReason::HardLinked),
            (|f| f.attributes |= attr::SYSTEM, BlockReason::SystemFile),
        ];
        for (change, reason) in cases {
            let mut f = facts();
            change(&mut f);
            assert_eq!(file_conditions(&f), Err(reason), "{f:?}");
        }
    }

    #[test]
    fn ancestors_must_be_plain_folders() {
        use Ancestor::*;
        assert_eq!(judge_ancestors(&[]), Ok(()));
        assert_eq!(judge_ancestors(&[Plain, Plain]), Ok(()));
        assert_eq!(
            judge_ancestors(&[Plain, Reparse]),
            Err(BlockReason::LinkInPath)
        );
        assert_eq!(
            judge_ancestors(&[Unreadable]),
            Err(BlockReason::PathUnverified)
        );
        assert_eq!(judge_ancestors(&[NotDir]), Err(BlockReason::PathUnverified));
    }

    // ---- 2층: 임시 폴더의 실제 파일. 휴지통을 쓰지 않는다. ----

    #[cfg(windows)]
    mod on_disk {
        use super::super::*;
        use std::fs;
        use std::process::Command;

        fn real(path: &Path) -> PathBuf {
            crate::delete::policy::real_path(path).unwrap()
        }

        #[test]
        fn snapshot_reads_the_file_and_sees_replacement() {
            let temp = tempfile::tempdir().unwrap();
            let file = real(temp.path()).join("a.bin");
            fs::write(&file, b"hello").unwrap();
            let first = take(&file).unwrap();
            assert_eq!(first.facts.size, 5);
            assert_eq!(first.facts.links, 1);
            assert!(!first.facts.directory);
            assert_eq!(first.real_path, file);
            assert_eq!(file_conditions(&first.facts), Ok(()));
            let scan = ScanValues {
                size: 5,
                modified: fs::metadata(&file).unwrap().modified().ok(),
            };
            assert_eq!(compare_scan(&scan, &first), Ok(()));
            assert_eq!(compare_snapshot(&first, &take(&file).unwrap()), Ok(()));

            // 같은 크기·같은 수정 시각의 다른 파일로 바꿔치기: 파일 ID가 달라 잡힌다.
            let modified = fs::metadata(&file).unwrap().modified().unwrap();
            let other = real(temp.path()).join("b.bin");
            fs::write(&other, b"world").unwrap();
            fs::File::options()
                .write(true)
                .open(&other)
                .unwrap()
                .set_modified(modified)
                .unwrap();
            fs::rename(&other, &file).unwrap();
            let swapped = take(&file).unwrap();
            assert_eq!(compare_scan(&scan, &swapped), Ok(())); // 스캔 값으로는 구분 못 함(남는 위험 3)
            assert_eq!(
                compare_snapshot(&first, &swapped),
                Err(ChangeReason::Identity)
            );

            // 내용만 바꾸고 수정 시각을 되돌려도 변경 시각으로 잡힌다.
            let again = take(&file).unwrap();
            let handle = fs::File::options().write(true).open(&file).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
            use std::io::Write;
            (&handle).write_all(b"W").unwrap();
            handle.set_modified(modified).unwrap();
            drop(handle);
            assert_eq!(
                compare_snapshot(&again, &take(&file).unwrap()),
                Err(ChangeReason::ChangeTime)
            );

            fs::remove_file(&file).unwrap();
            assert_eq!(take(&file), Err(TakeError::Changed(ChangeReason::Missing)));
        }

        #[test]
        fn folders_hard_links_and_links_are_blocked() {
            let temp = tempfile::tempdir().unwrap();
            let root = real(temp.path());
            let dir = root.join("folder");
            fs::create_dir(&dir).unwrap();
            assert_eq!(
                file_conditions(&take(&dir).unwrap().facts),
                Err(BlockReason::NotAFile)
            );

            let file = root.join("a.txt");
            fs::write(&file, b"x").unwrap();
            fs::hard_link(&file, root.join("a-link.txt")).unwrap();
            assert_eq!(
                file_conditions(&take(&file).unwrap().facts),
                Err(BlockReason::HardLinked)
            );

            // 정션(일반 사용자도 만들 수 있다): 정션 자체는 링크로, 정션을 거친 경로는 상위 링크로 막힌다.
            let target = root.join("target");
            fs::create_dir(&target).unwrap();
            fs::write(target.join("in.txt"), b"x").unwrap();
            let junction = root.join("junction");
            let status = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction)
                .arg(&target)
                .output()
                .unwrap();
            assert!(status.status.success(), "{status:?}");
            assert_eq!(
                file_conditions(&take(&junction).unwrap().facts),
                Err(BlockReason::LinkOrReparsePoint)
            );
            let through = junction.join("in.txt");
            assert_eq!(check_ancestors(&through), Err(BlockReason::LinkInPath));
            // 정션을 거친 경로의 실제 경로는 대상 폴더 쪽이다(정책의 두 경로 비교에서도 걸린다).
            assert_eq!(take(&through).unwrap().real_path, target.join("in.txt"));
            assert_eq!(check_ancestors(&target.join("in.txt")), Ok(()));
            fs::remove_dir(&junction).unwrap();
        }

        #[test]
        fn system_attribute_is_blocked() {
            let temp = tempfile::tempdir().unwrap();
            let file = real(temp.path()).join("s.dat");
            fs::write(&file, b"x").unwrap();
            let status = Command::new("attrib")
                .arg("+S")
                .arg(&file)
                .status()
                .unwrap();
            assert!(status.success());
            assert_eq!(
                file_conditions(&take(&file).unwrap().facts),
                Err(BlockReason::SystemFile)
            );
            Command::new("attrib")
                .arg("-S")
                .arg(&file)
                .status()
                .unwrap();
        }
    }
}
