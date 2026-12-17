//! 삭제 기록(write-ahead, 설계 6장).
//!
//! 휴지통으로 보내기 전에 "무엇을 보내려 하는지"(`intent`)를 먼저 파일에 쓰고 디스크까지 내린 뒤에만 호출한다.
//! 호출이 끝나면 결과(`outcome`)를 쓴다. 앱이 중간에 꺼지면 `outcome` 없는 `intent`가 남고, 다음에 기록을 열 때
//! 그 항목에 `recovered`(확인 필요)를 붙여 사용자에게 알린다. 자동으로 다시 시도하지는 않는다.
//!
//! 파일(모두 앱 로컬 데이터 폴더):
//! - `deletions.jsonl`: 현재 기록. 한 줄에 JSON 하나.
//! - `deletions.1.jsonl`: 회전본(이전 기록) 하나.
//! - `deletions.lock`: 잠금. 공유 없이 열어 두는 동안만 기록을 읽고 쓰고 회전한다. 회전하지 않는다.

use super::fileinfo::{FileFacts, FileId};
use super::outcome::Status;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LOG_FILE: &str = "deletions.jsonl";
pub const ROTATED_FILE: &str = "deletions.1.jsonl";
pub const LOCK_FILE: &str = "deletions.lock";
/// 현재 기록이 이보다 크면 실행을 시작할 때 회전을 시도한다.
pub const ROTATE_AT: u64 = 5 * 1024 * 1024;

pub(crate) const ERROR_SHARING_VIOLATION: i32 = 32;
pub(crate) const FILE_SHARE_READ: u32 = 0x1;
pub(crate) const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

#[derive(Debug)]
pub enum OpenError {
    /// 다른 비움 창(또는 같은 앱의 다른 작업)이 기록을 잡고 있다.
    Busy,
    /// 폴더·잠금·기록 파일을 열거나 쓰지 못했다. `report`는 실패하기 전까지 한 일이다
    /// (`recovered`를 일부 붙였으면 그 수도 들어 있으므로 화면 알림에 쓴다).
    Io { error: io::Error, report: Report },
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        OpenError::Io {
            error,
            report: Report::default(),
        }
    }
}

/// 기록을 열 때 한 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Report {
    /// 마지막 줄이 줄바꿈 없이 끊겨 있어 잘라 냈다.
    pub repaired_tail: bool,
    /// 해석하지 못해 건너뛴 줄 수(외부 편집 등).
    pub damaged_lines: usize,
    /// 이번에 `recovered`를 붙인(또는 붙이려 한) 항목 수. 화면의 "확인이 필요한 항목 N개".
    /// 쓰기 도중 실패해 실제로 남았는지 모르는 것도 센다: 알림이 한 번 더 뜨는 쪽이 빠지는 쪽보다 낫다.
    pub recovered: usize,
}

/// 배치 하나를 묶는 무작위 ID(128비트, 16진수 32자).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobId(String);

impl JobId {
    pub fn new() -> io::Result<JobId> {
        let bytes = imp::random_16()?;
        Ok(JobId(hex(&bytes)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 잠금을 잡고 연 기록. 버리면(`Drop`) 잠금이 풀린다.
///
/// 필드는 선언 순서대로 닫힌다. 기록 핸들을 먼저 닫고 잠금을 마지막에 풀어야, 잠금을 이어받은 다른 창이
/// 아직 열려 있는 기록 핸들 때문에 기록을 못 여는 일이 없다.
pub struct Journal {
    dir: PathBuf,
    /// 현재 기록. 회전 뒤에는 `None`이고, 다음 쓰기 때 새로 만든다.
    log: Option<File>,
    /// 파일에 쓰다가 한 번 실패하면 줄이 반쯤 남았을 수 있으므로 이번 잠금 동안은 더 쓰지 않는다.
    /// 다음에 열 때 잘린 꼬리를 고친다. (JSON으로 바꾸다 실패한 경우는 파일에 손대지 않았으므로 해당하지 않는다.)
    poisoned: bool,
    /// 시험용: 이 횟수만큼 쓴 뒤 다음 쓰기를 실패시킨다.
    #[cfg(test)]
    fail_after: Option<u32>,
    /// 잠금 파일 핸들. 들고 있는 것 자체가 잠금이다.
    _lock: File,
}

impl Journal {
    /// 잠금을 잡고, 잘린 꼬리를 고치고, 끝나지 않은 `intent`에 `recovered`를 붙인다.
    ///
    /// 잠금을 잡은 동안에는 다른 배치가 돌 수 없으므로, 이때 `outcome` 없는 `intent`는 모두 중단된 배치의 것이다.
    /// 앱 시작 때뿐 아니라 실행을 시작할 때 열어도 같은 처리를 한다(시작 때 잠금을 못 잡아 건너뛴 경우를 메운다).
    /// 이 과정에서 쓰기가 하나라도 실패하면 `Err`를 돌려준다. 이미 붙인 `recovered`는 남고, 나머지는 다음에 다시 붙인다.
    pub fn open(dir: &Path) -> Result<(Journal, Report), OpenError> {
        fs::create_dir_all(dir)?;
        let lock = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(dir.join(LOCK_FILE))
        {
            Ok(f) => f,
            Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
                return Err(OpenError::Busy);
            }
            Err(e) => return Err(e.into()),
        };
        let mut journal = Journal {
            dir: dir.to_path_buf(),
            log: None,
            poisoned: false,
            #[cfg(test)]
            fail_after: None,
            _lock: lock,
        };
        let mut report = Report::default();
        match journal.recover(&mut report) {
            Ok(()) => Ok((journal, report)),
            Err(error) => Err(OpenError::Io { error, report }),
        }
    }

    fn recover(&mut self, report: &mut Report) -> io::Result<()> {
        if let Some(removed) = self.repair_tail()? {
            report.repaired_tail = true;
            self.append(&json!({
                "phase": "repaired",
                "time": now_ms(),
                "removedBytes": removed,
            }))?;
        }

        let scan = self.scan()?;
        report.damaged_lines = scan.damaged;
        for (_, intent) in scan.unresolved() {
            // intent의 내용(경로·크기·파일 ID)을 그대로 옮겨 적는다. intent가 회전본에 있고 나중에 회전으로
            // 덮어써져도, 확인이 필요한 파일이 무엇이었는지 이 줄만으로 알 수 있다.
            let mut record = intent.clone();
            record["phase"] = json!("recovered");
            record["intentTime"] = intent["time"].clone();
            record["time"] = json!(now_ms());
            record["status"] = json!("needsCheck");
            report.recovered += 1;
            self.append(&record)?;
        }
        Ok(())
    }

    /// 휴지통으로 보내기 전 기록. 디스크까지 내린 뒤에 돌아온다. 실패하면 그 항목을 시도하지 않고 배치를 멈춘다.
    pub fn intent(
        &mut self,
        job: &JobId,
        seq: u32,
        path: &Path,
        facts: &FileFacts,
        keep: Option<(&Path, FileId)>,
    ) -> io::Result<()> {
        let mut record = json!({
            "phase": "intent",
            "job": job.as_str(),
            "seq": seq,
            "time": now_ms(),
            "path": path.to_string_lossy(),
            "size": facts.size,
            "modified": facts.last_write,
            "fileId": file_id_text(facts.id),
        });
        if path.to_str().is_none() {
            // UTF-16로 짝이 맞지 않는 문자가 있어 경로를 정확히 옮겨 적지 못했다. 파일 ID로 찾을 수 있다.
            record["pathLossy"] = json!(true);
        }
        if let Some((keep_path, keep_id)) = keep {
            // 중복 정리: 이 파일과 내용이 같아 남긴 파일(v0.6 설계 3장 6). 복구는 이 필드를 보지 않는다.
            record["keep"] = json!({
                "path": keep_path.to_string_lossy(),
                "fileId": file_id_text(keep_id),
            });
        }
        self.append(&record)
    }

    /// 결과 기록. `bin_settings_missing`은 사전 검사 때 이 드라이브의 휴지통 설정 키가 없었는지다(검사 전에 끝난 항목은 `None`).
    /// `bin_file_id`는 휴지통 안에서 확인한 새 항목의 파일 ID다. 승인한 파일과 다른 파일이 옮겨졌을 때
    /// 나중에 어떤 파일이었는지 대조할 수 있게 남긴다.
    pub fn outcome(
        &mut self,
        job: &JobId,
        seq: u32,
        status: &Status,
        bin_settings_missing: Option<bool>,
        bin_file_id: Option<FileId>,
    ) -> io::Result<()> {
        let result = serde_json::to_value(status).map_err(io::Error::other)?;
        let mut record = json!({
            "phase": "outcome",
            "job": job.as_str(),
            "seq": seq,
            "time": now_ms(),
            "result": result,
        });
        if let Some(missing) = bin_settings_missing {
            record["binSettingsMissing"] = json!(missing);
        }
        if let Some(id) = bin_file_id {
            record["binFileId"] = json!(file_id_text(id));
        }
        self.append(&record)
    }

    /// 실행을 시작할 때 부른다. 현재 기록이 `limit`보다 크고, 현재 기록과 덮어쓸 회전본 어디에도 끝나지 않은
    /// `intent`가 없을 때만 현재 기록을 회전본으로 바꾼다. 바꿨으면 `true`.
    /// 실패해도 기록은 현재 파일에 이어 쓰면 되므로, 부르는 쪽은 오류를 배치 중단 사유로 삼지 않아도 된다.
    pub fn rotate_if_over(&mut self, limit: u64) -> io::Result<bool> {
        let current = self.dir.join(LOG_FILE);
        let len = match fs::metadata(&current) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        if len <= limit {
            return Ok(false);
        }
        if self.scan()?.unresolved().next().is_some() {
            return Ok(false);
        }
        // 열어 둔 핸들이 있으면 이름을 바꿀 수 없다. 닫고 바꾼 뒤 다음 쓰기 때 새 파일을 만든다.
        self.log = None;
        // Windows에서 `fs::rename`은 대상이 있으면 바꿔 쓴다(`MoveFileExW(REPLACE_EXISTING)`와 같은 동작).
        fs::rename(&current, self.dir.join(ROTATED_FILE))?;
        Ok(true)
    }

    /// 시험용: 쓰기 실패 뒤 상태를 만든다.
    #[cfg(test)]
    pub(crate) fn poison_for_test(&mut self) {
        self.poisoned = true;
    }

    /// 시험용: `writes`번 더 쓴 뒤 실패시킨다.
    #[cfg(test)]
    pub(crate) fn fail_after_for_test(&mut self, writes: u32) {
        self.fail_after = Some(writes);
    }

    /// 마지막 줄이 줄바꿈으로 끝나지 않으면 마지막 줄바꿈 뒤를 잘라 낸다. 잘라 낸 바이트 수를 돌려준다.
    fn repair_tail(&mut self) -> io::Result<Option<u64>> {
        // `exists()`는 권한 오류 등도 "없음"으로 바꾸므로 쓰지 않는다. 없다고 확인된 경우만 건너뛴다.
        if !self.dir.join(LOG_FILE).try_exists()? {
            return Ok(None);
        }
        let file = self.log_file()?;
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut bytes)?;
        let Some(keep) = complete_len(&bytes) else {
            return Ok(None);
        };
        file.set_len(keep)?;
        file.sync_all()?;
        Ok(Some(bytes.len() as u64 - keep))
    }

    /// 현재 기록과 회전본을 읽어 줄 단위로 해석한다.
    fn scan(&mut self) -> io::Result<Scan> {
        let mut scan = Scan::default();
        let rotated = self.dir.join(ROTATED_FILE);
        match fs::read(&rotated) {
            Ok(bytes) => scan.add(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        if self.dir.join(LOG_FILE).try_exists()? {
            let file = self.log_file()?;
            let mut bytes = Vec::new();
            file.seek(SeekFrom::Start(0))?;
            file.read_to_end(&mut bytes)?;
            scan.add(&bytes);
        }
        Ok(scan)
    }

    /// 한 줄을 끝에 붙이고 디스크까지 내린다.
    fn append(&mut self, record: &Value) -> io::Result<()> {
        if self.poisoned {
            return Err(io::Error::other(
                "삭제 기록 쓰기가 앞서 실패해 이번에는 더 쓰지 않는다",
            ));
        }
        #[cfg(test)]
        if let Some(left) = self.fail_after.as_mut() {
            if *left == 0 {
                self.poisoned = true;
                return Err(io::Error::other("시험용 쓰기 실패"));
            }
            *left -= 1;
        }
        let mut line = serde_json::to_vec(record).map_err(io::Error::other)?;
        line.push(b'\n');
        let result = (|| {
            let file = self.log_file()?;
            file.seek(SeekFrom::End(0))?;
            file.write_all(&line)?;
            // Windows에서 `sync_all`은 `FlushFileBuffers`다. 이게 끝나야 기록이 디스크에 있다고 본다.
            file.sync_all()
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }

    /// 현재 기록 핸들. 없으면 연다(없는 파일은 만든다).
    /// 다른 프로그램은 읽기만 할 수 있게 연다: 배치 도중 외부에서 고쳐 쓰는 것을 막는다.
    ///
    /// 기록 파일은 꼬리를 잘라 내기도 하므로, 링크를 따라가지 않고 열어 "링크가 하나뿐인 일반 파일"일 때만 쓴다.
    /// 기록 이름이 다른 파일의 하드 링크나 심볼릭 링크라면 그 파일을 잘라 버릴 수 있기 때문이다.
    fn log_file(&mut self) -> io::Result<&mut File> {
        if self.log.is_none() {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.dir.join(LOG_FILE))?;
            if !imp::is_single_plain_file(&file)? {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "삭제 기록이 링크가 하나뿐인 일반 파일이 아니다",
                ));
            }
            self.log = Some(file);
        }
        Ok(self.log.as_mut().expect("방금 채움"))
    }
}

/// 마지막 줄이 끊겨 있으면, 남길 길이(마지막 줄바꿈까지). 온전하면 `None`.
pub(crate) fn complete_len(bytes: &[u8]) -> Option<u64> {
    match bytes.last() {
        None | Some(b'\n') => None,
        Some(_) => Some(
            bytes
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |i| i as u64 + 1),
        ),
    }
}

/// 복구 판단에 필요한 것만 읽는다. 나머지 필드는 무시한다.
#[derive(Deserialize)]
struct Line {
    phase: String,
    job: Option<String>,
    seq: Option<u64>,
    /// `outcome`의 결과(`{"status": ...}`).
    result: Option<Value>,
    /// `recovered`의 상태.
    status: Option<String>,
}

type Key = (String, u64);

#[derive(Debug, Default)]
struct Scan {
    /// `intent` 순서대로(중복 제거)와 그 줄의 내용.
    intents: Vec<(Key, Value)>,
    seen: HashSet<Key>,
    /// `outcome` 또는 `recovered`가 있는 항목.
    resolved: HashSet<Key>,
    damaged: usize,
}

impl Scan {
    fn add(&mut self, bytes: &[u8]) {
        let mut pieces: Vec<&[u8]> = bytes.split(|&b| b == b'\n').collect();
        // 마지막 조각은 줄바꿈으로 끝나지 않은 부분이다. 현재 기록은 열 때 이미 잘라 냈으므로, 여기 남는 것은
        // 회전본의 끊긴 조각뿐이다. 온전한 줄로 믿지 않는다.
        if let Some(tail) = pieces.pop()
            && !tail.is_empty()
        {
            self.damaged += 1;
        }
        for raw in pieces {
            if raw.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let (Ok(line), Ok(value)) = (
                serde_json::from_slice::<Line>(raw),
                serde_json::from_slice::<Value>(raw),
            ) else {
                self.damaged += 1;
                continue;
            };
            let is_item = matches!(line.phase.as_str(), "intent" | "outcome" | "recovered");
            if !is_item {
                continue; // `repaired` 등
            }
            // 결과가 빠진 줄을 "끝남"으로 치면 복구가 억제된다. 형식이 온전한 줄만 끝남으로 본다.
            let well_formed = match line.phase.as_str() {
                "outcome" => line
                    .result
                    .as_ref()
                    .is_some_and(|r| r["status"].is_string()),
                "recovered" => line.status.is_some(),
                _ => true,
            };
            let (Some(job), Some(seq), true) = (line.job, line.seq, well_formed) else {
                self.damaged += 1;
                continue;
            };
            let key = (job, seq);
            if line.phase == "intent" {
                if self.seen.insert(key.clone()) {
                    self.intents.push((key, value));
                }
            } else {
                self.resolved.insert(key);
            }
        }
    }

    fn unresolved(&self) -> impl Iterator<Item = &(Key, Value)> + '_ {
        self.intents
            .iter()
            .filter(|(key, _)| !self.resolved.contains(key))
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `볼륨 일련번호-파일 ID`(16진수).
pub(crate) fn file_id_text(id: FileId) -> String {
    format!("{:016x}-{}", id.volume, hex(&id.id))
}

pub(crate) mod imp {
    use std::fs::File;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        GetFileInformationByHandle,
    };

    /// 폴더·재분석 지점이 아니고 하드 링크가 하나뿐인 파일인지.
    pub fn is_single_plain_file(file: &File) -> io::Result<bool> {
        // SAFETY: 구조체는 0으로 채운 값이 유효하고, 핸들은 `file`이 살아 있는 동안 유효하다.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let special = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
        Ok(info.dwFileAttributes & special == 0 && info.nNumberOfLinks == 1)
    }

    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };

    /// 운영체제의 암호 난수 16바이트.
    pub fn random_16() -> io::Result<[u8; 16]> {
        let mut buf = [0u8; 16];
        // SAFETY: 버퍼 포인터와 길이가 일치하고, 시스템 기본 난수 생성기를 쓰므로 알고리즘 핸들은 null이다.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return Err(io::Error::other(format!(
                "BCryptGenRandom 실패: 0x{status:08x}"
            )));
        }
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delete::outcome::{CheckReason, FailReason};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bium-journal-{name}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn facts() -> FileFacts {
        FileFacts {
            id: FileId {
                volume: 0x1234,
                id: [7; 16],
            },
            size: 42,
            last_write: 133_000_000_000_000_000,
            change_time: 133_000_000_000_000_001,
            attributes: 0x20,
            reparse_tag: 0,
            links: 1,
            directory: false,
        }
    }

    fn lines(dir: &Path, name: &str) -> Vec<Value> {
        let text = fs::read_to_string(dir.join(name)).unwrap();
        assert!(
            text.is_empty() || text.ends_with('\n'),
            "줄바꿈으로 끝나야 함"
        );
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn phases(dir: &Path, name: &str) -> Vec<String> {
        lines(dir, name)
            .iter()
            .map(|v| v["phase"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn job_ids_are_random_hex() {
        let a = JobId::new().unwrap();
        let b = JobId::new().unwrap();
        assert_eq!(a.as_str().len(), 32);
        assert!(a.as_str().bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn complete_len_cuts_after_last_newline() {
        assert_eq!(complete_len(b""), None);
        assert_eq!(complete_len(b"{}\n"), None);
        assert_eq!(complete_len(b"{}\n{\"pha"), Some(3));
        assert_eq!(complete_len(b"{\"pha"), Some(0));
        // CRLF는 LF까지 남기고, CR에서 끊긴 줄은 버린다.
        assert_eq!(complete_len(b"{}\r\n{\"a"), Some(4));
        assert_eq!(complete_len(b"{}\r\n{}\r"), Some(4));
        // 다중 바이트 문자 중간에서 끊긴 조각도 통째로 버린다.
        let mut cut = "{}\n가".as_bytes().to_vec();
        cut.pop();
        assert_eq!(complete_len(&cut), Some(3));
    }

    #[test]
    fn scan_pairs_intents_with_outcomes() {
        let mut scan = Scan::default();
        scan.add(
            br#"{"phase":"intent","job":"a","seq":0}
{"phase":"intent","job":"a","seq":1}
{"phase":"outcome","job":"a","seq":0,"result":{"status":"recycled"}}
not json
{"phase":"intent","job":"b"}
{"phase":"repaired","time":1}
{"phase":"intent","job":"c","seq":0}
{"phase":"recovered","job":"c","seq":0,"status":"needsCheck"}
{"phase":"intent","job":"d","seq":0}
{"phase":"outcome","job":"d","seq":0}
{"phase":"recovered","job":"d","seq":0}
{"phase":"intent","job":"e","seq":0}
{"phase":"outcome","job":"e","se"#,
        );
        let left: Vec<_> = scan.unresolved().map(|(k, _)| k.clone()).collect();
        // d: 결과·상태가 빠진 줄은 끝남으로 치지 않는다. e: 끊긴 마지막 조각은 믿지 않는다.
        assert_eq!(
            left,
            vec![
                ("a".to_string(), 1),
                ("d".to_string(), 0),
                ("e".to_string(), 0)
            ]
        );
        assert_eq!(scan.damaged, 5);
    }

    #[test]
    fn records_round_trip_and_finished_items_are_not_recovered() {
        let dir = temp_dir("roundtrip");
        let job = JobId::new().unwrap();
        {
            let (mut j, report) = Journal::open(&dir).unwrap();
            assert_eq!(report, Report::default());
            let path = Path::new(r"C:\사용자\문서\보고서.txt");
            j.intent(&job, 0, path, &facts(), None).unwrap();
            j.outcome(
                &job,
                0,
                &Status::Recycled {
                    bin_path: PathBuf::from(r"C:\$Recycle.Bin\S-1\$R1.txt"),
                },
                Some(false),
                Some(facts().id),
            )
            .unwrap();
            j.intent(&job, 1, path, &facts(), None).unwrap();
            j.outcome(
                &job,
                1,
                &Status::Failed {
                    reason: FailReason::InUse,
                },
                None,
                None,
            )
            .unwrap();
        }
        let records = lines(&dir, LOG_FILE);
        assert_eq!(records.len(), 4);
        assert_eq!(records[0]["path"], r"C:\사용자\문서\보고서.txt");
        assert_eq!(records[0]["job"], job.as_str());
        assert_eq!(records[0]["size"], 42);
        assert_eq!(
            records[0]["fileId"],
            "0000000000001234-07070707070707070707070707070707"
        );
        assert_eq!(records[1]["result"]["status"], "recycled");
        assert_eq!(records[1]["binSettingsMissing"], false);
        assert_eq!(
            records[1]["binFileId"],
            "0000000000001234-07070707070707070707070707070707"
        );
        assert!(records[3].get("binSettingsMissing").is_none());

        let (_j, report) = Journal::open(&dir).unwrap();
        assert_eq!(report, Report::default());
        assert_eq!(lines(&dir, LOG_FILE).len(), 4);
        drop(_j);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unfinished_intent_is_recovered_once() {
        let dir = temp_dir("recover");
        let job = JobId::new().unwrap();
        {
            let (mut j, _) = Journal::open(&dir).unwrap();
            j.intent(&job, 0, Path::new(r"C:\a.txt"), &facts(), None)
                .unwrap();
            // 여기서 앱이 꺼졌다고 본다(outcome 없음).
        }
        let (j, report) = Journal::open(&dir).unwrap();
        assert_eq!(report.recovered, 1);
        drop(j);
        let records = lines(&dir, LOG_FILE);
        let last = records.last().unwrap();
        assert_eq!(last["phase"], "recovered");
        assert_eq!(last["job"], job.as_str());
        assert_eq!(last["seq"], 0);
        assert_eq!(last["status"], "needsCheck");
        // intent의 내용을 옮겨 적어, 이 줄만으로 어떤 파일인지 알 수 있다.
        assert_eq!(last["path"], r"C:\a.txt");
        assert_eq!(last["fileId"], records[0]["fileId"]);
        assert_eq!(last["size"], 42);
        assert_eq!(last["intentTime"], records[0]["time"]);

        let (_j, report) = Journal::open(&dir).unwrap();
        assert_eq!(report.recovered, 0, "재시작을 반복해도 한 번만");
        assert_eq!(phases(&dir, LOG_FILE), ["intent", "recovered"]);
        drop(_j);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn old_and_new_intent_lines_mix_and_recover_alike() {
        use crate::delete::keep::KeepReason;
        let dir = temp_dir("mixed");
        let job = JobId::new().unwrap();
        let keep_id = FileId {
            volume: 7,
            id: [9; 16],
        };
        {
            let (mut j, _) = Journal::open(&dir).unwrap();
            // v0.5 줄(남길 파일 없음)과 v0.6 줄(남길 파일 있음)이 한 파일에 섞인다.
            j.intent(&job, 0, Path::new(r"C:\a.txt"), &facts(), None)
                .unwrap();
            j.outcome(&job, 0, &Status::NotAttempted, None, None)
                .unwrap();
            let keep = Some((Path::new(r"C:\keep.txt"), keep_id));
            j.intent(&job, 1, Path::new(r"C:\b.txt"), &facts(), keep)
                .unwrap();
            let failed = Status::KeepFailed {
                reason: KeepReason::ContentDiffers,
            };
            j.outcome(&job, 1, &failed, None, None).unwrap();
            // 결과 없는 신형 intent: 앱이 꺼졌다.
            j.intent(&job, 2, Path::new(r"C:\c.txt"), &facts(), keep)
                .unwrap();
        }
        let (j, report) = Journal::open(&dir).unwrap();
        assert_eq!(report.recovered, 1, "keepFailed 결과는 끝난 항목이다");
        drop(j);
        let records = lines(&dir, LOG_FILE);
        assert!(records[0].get("keep").is_none());
        assert_eq!(records[2]["keep"]["path"], r"C:\keep.txt");
        assert_eq!(records[3]["result"]["status"], "keepFailed");
        let last = records.last().unwrap();
        assert_eq!(last["phase"], "recovered");
        assert_eq!(last["seq"], 2);
        assert_eq!(
            last["keep"], records[4]["keep"],
            "남길 파일도 함께 옮겨 적는다"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn truncated_outcome_is_cut_and_its_intent_recovered() {
        let dir = temp_dir("tail");
        let job = JobId::new().unwrap();
        {
            let (mut j, _) = Journal::open(&dir).unwrap();
            j.intent(&job, 0, Path::new(r"C:\a.txt"), &facts(), None)
                .unwrap();
        }
        // outcome을 쓰다가 끊긴 상태를 흉내 낸다.
        let mut f = OpenOptions::new()
            .append(true)
            .open(dir.join(LOG_FILE))
            .unwrap();
        f.write_all(br#"{"phase":"outcome","job":"#).unwrap();
        drop(f);

        let (_j, report) = Journal::open(&dir).unwrap();
        assert!(report.repaired_tail);
        assert_eq!(report.damaged_lines, 0);
        assert_eq!(report.recovered, 1);
        let records = lines(&dir, LOG_FILE);
        assert_eq!(phases(&dir, LOG_FILE), ["intent", "repaired", "recovered"]);
        assert_eq!(records[1]["removedBytes"], 25);
        drop(_j);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn truncated_single_line_is_cut_to_empty() {
        let dir = temp_dir("tail-only");
        fs::write(dir.join(LOG_FILE), br#"{"phase":"intent","jo"#).unwrap();
        let (_j, report) = Journal::open(&dir).unwrap();
        assert!(report.repaired_tail);
        assert_eq!(
            report.recovered, 0,
            "동기화를 마치지 못한 intent는 호출도 없었다"
        );
        assert_eq!(phases(&dir, LOG_FILE), ["repaired"]);
        drop(_j);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn damaged_middle_line_is_skipped() {
        let dir = temp_dir("damaged");
        fs::write(
            dir.join(LOG_FILE),
            "{\"phase\":\"intent\",\"job\":\"x\",\"seq\":0}\n누군가 고친 줄\n\
             {\"phase\":\"intent\",\"job\":\"x\",\"seq\":1}\n\
             {\"phase\":\"outcome\",\"job\":\"x\",\"seq\":1,\"result\":{\"status\":\"failed\"}}\n",
        )
        .unwrap();
        let (_j, report) = Journal::open(&dir).unwrap();
        assert!(!report.repaired_tail);
        assert_eq!(report.damaged_lines, 1);
        assert_eq!(report.recovered, 1);
        drop(_j);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn second_open_is_busy_until_first_is_dropped() {
        let dir = temp_dir("busy");
        let (first, _) = Journal::open(&dir).unwrap();
        assert!(matches!(Journal::open(&dir), Err(OpenError::Busy)));
        drop(first);
        assert!(Journal::open(&dir).is_ok());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn log_cannot_be_written_by_others_while_open() {
        let dir = temp_dir("share");
        let (mut j, _) = Journal::open(&dir).unwrap();
        j.intent(
            &JobId::new().unwrap(),
            0,
            Path::new(r"C:\a.txt"),
            &facts(),
            None,
        )
        .unwrap();
        assert!(fs::read(dir.join(LOG_FILE)).is_ok(), "읽기는 된다");
        let write = OpenOptions::new().append(true).open(dir.join(LOG_FILE));
        assert_eq!(
            write.unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION)
        );
        drop(j);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rotates_only_when_big_and_resolved() {
        let dir = temp_dir("rotate");
        let job = JobId::new().unwrap();
        let (mut j, _) = Journal::open(&dir).unwrap();
        assert!(!j.rotate_if_over(0).unwrap(), "기록 파일이 아직 없음");

        j.intent(&job, 0, Path::new(r"C:\a.txt"), &facts(), None)
            .unwrap();
        assert!(!j.rotate_if_over(0).unwrap(), "끝나지 않은 intent가 있음");
        j.outcome(&job, 0, &Status::NotAttempted, None, None)
            .unwrap();
        assert!(!j.rotate_if_over(u64::MAX).unwrap(), "크기가 기준 이하");

        assert!(j.rotate_if_over(0).unwrap());
        assert!(!dir.join(LOG_FILE).exists());
        assert_eq!(phases(&dir, ROTATED_FILE), ["intent", "outcome"]);

        // 다음 쓰기 때 새 현재 기록을 만든다.
        j.intent(&job, 1, Path::new(r"C:\b.txt"), &facts(), None)
            .unwrap();
        assert_eq!(phases(&dir, LOG_FILE), ["intent"]);
        drop(j);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rotation_is_skipped_when_rotated_file_has_unresolved_intent() {
        let dir = temp_dir("rotate-keep");
        let job = JobId::new().unwrap();
        let (mut j, _) = Journal::open(&dir).unwrap();
        j.intent(&job, 0, Path::new(r"C:\a.txt"), &facts(), None)
            .unwrap();
        j.outcome(&job, 0, &Status::NotAttempted, None, None)
            .unwrap();
        // 덮어쓸 회전본에 끝나지 않은 intent가 있는 상황(예: recovered 쓰기 실패)을 흉내 낸다.
        fs::write(
            dir.join(ROTATED_FILE),
            "{\"phase\":\"intent\",\"job\":\"old\",\"seq\":0}\n",
        )
        .unwrap();
        assert!(!j.rotate_if_over(0).unwrap());
        assert!(dir.join(LOG_FILE).exists());
        assert_eq!(phases(&dir, ROTATED_FILE), ["intent"]);
        drop(j);

        // 다음에 열면 회전본의 intent에도 recovered가 붙고(현재 기록에), 그 뒤에는 회전할 수 있다.
        let (mut j, report) = Journal::open(&dir).unwrap();
        assert_eq!(report.recovered, 1);
        assert!(j.rotate_if_over(0).unwrap());
        assert_eq!(
            phases(&dir, ROTATED_FILE),
            ["intent", "outcome", "recovered"]
        );
        drop(j);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_a_log_that_is_a_hard_link_to_another_file() {
        let dir = temp_dir("hardlink");
        let other = dir.join("사용자 파일.txt");
        fs::write(&other, "끝에 줄바꿈 없음").unwrap();
        fs::hard_link(&other, dir.join(LOG_FILE)).unwrap();
        // 꼬리를 자르기 전에 거절해야 한다(다른 파일이 잘리면 안 된다).
        assert!(matches!(Journal::open(&dir), Err(OpenError::Io { .. })));
        assert_eq!(fs::read_to_string(&other).unwrap(), "끝에 줄바꿈 없음");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn poisoned_journal_refuses_more_writes() {
        let dir = temp_dir("poison");
        let (mut j, _) = Journal::open(&dir).unwrap();
        j.poisoned = true;
        let err = j
            .outcome(
                &JobId::new().unwrap(),
                0,
                &Status::NeedsCheck {
                    reason: CheckReason::ResultUnknown,
                    bin_path: None,
                },
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert!(!dir.join(LOG_FILE).exists());
        drop(j);
        fs::remove_dir_all(&dir).unwrap();
    }
}
