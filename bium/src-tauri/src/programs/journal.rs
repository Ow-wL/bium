//! 제거 기록 `uninstalls.jsonl`(v0.7 설계 4장). v0.5 삭제 기록과 같은 방식이다: 한 줄에 JSON 하나, 쓴 뒤 디스크까지
//! 내리고(`FlushFileBuffers`), 잠금 파일로 다른 비움 창과 겹치지 않게 하고, 줄바꿈 없이 끊긴 마지막 줄은 열 때 잘라 낸다.
//! 넘김(회전)은 하지 않는다(설계 U9: v0.8·v0.9의 근거를 잃지 않게).
//!
//! 한 작업의 줄: `intent`(호출 전) → `invoked`(호출 결과) → `observed`(판정, 다시 확인할 때마다 한 줄 더).
//! 판정 없이 끝난 작업은 다음에 열 때 `interrupted`를 붙인다. 자동으로 다시 실행하거나 `removed`로 올리지 않는다.
//!
//! 잠금은 작업 하나가 `intent`부터 첫 `observed`까지 쥔다. 그래서 잠금을 잡고 열었을 때 판정이 없는 작업은
//! 모두 앱이 꺼져 중단된 작업이다.

use crate::delete::journal::{
    ERROR_SHARING_VIOLATION, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, complete_len,
    imp::is_single_plain_file, now_ms,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const LOG_FILE: &str = "uninstalls.jsonl";
pub const LOCK_FILE: &str = "uninstalls.lock";

#[derive(Debug)]
pub enum OpenError {
    /// 다른 비움 창이 제거 중이다(잠금을 쥐고 있다).
    Busy,
    /// 폴더·잠금·기록 파일을 열거나 쓰지 못했다. `recovered`는 실패 전에 이미 `interrupted`를 써 둔 작업 수
    /// (다음 열기는 이 작업들을 다시 세지 않으므로 알림을 잃지 않게 돌려준다).
    Io { recovered: usize },
}

impl From<io::Error> for OpenError {
    fn from(_: io::Error) -> Self {
        OpenError::Io { recovered: 0 }
    }
}

/// 열 때 중단된 작업을 위해 등록을 다시 본다(`invoked{started:true}` 뒤 판정이 없는 작업만). `intent` 줄을 받아
/// `"present"`·`"absent"`·`"unknown"` 중 하나를 돌려준다. 판정은 올리지 않고 기록만 한다.
pub type Observe<'a> = &'a mut dyn FnMut(&Value) -> &'static str;

/// 잠금을 잡고 연 기록. 버리면 잠금이 풀린다. 필드는 선언 순서대로 닫히므로 잠금을 마지막에 둔다.
pub struct Journal {
    dir: PathBuf,
    log: Option<File>,
    /// 쓰기가 한 번 실패하면 줄이 반쯤 남았을 수 있으므로 이번 잠금 동안은 더 쓰지 않는다.
    poisoned: bool,
    _lock: File,
}

impl Journal {
    /// 잠금을 잡고, 잘린 꼬리를 고치고, 판정 없이 끝난 작업에 `interrupted`를 붙인다. 붙인 수를 함께 돌려준다.
    pub fn open(dir: &Path, observe: Observe) -> Result<(Journal, usize), OpenError> {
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
            _lock: lock,
        };
        let mut recovered = 0;
        match journal.recover(observe, &mut recovered) {
            Ok(()) => Ok((journal, recovered)),
            Err(_) => Err(OpenError::Io { recovered }),
        }
    }

    fn recover(&mut self, observe: Observe, recovered: &mut usize) -> io::Result<()> {
        if let Some(removed) = self.repair_tail()? {
            self.append(&json!({
                "phase": "repaired",
                "time": now_ms(),
                "removedBytes": removed,
            }))?;
        }
        let jobs = self.scan()?;
        for job in jobs.into_iter().filter(|job| !job.resolved) {
            let mut record = json!({
                "phase": "interrupted",
                "job": job.id,
                "time": now_ms(),
                "intentTime": job.intent["time"].clone(),
                // 호출했는지: true(호출함), false(호출하지 않음), null(`invoked` 줄이 없어 모름).
                "invokedStarted": job.started,
            });
            if job.started == Some(true) {
                record["registry"] = json!(observe(&job.intent));
            }
            self.append(&record)?;
            *recovered += 1;
        }
        Ok(())
    }

    /// 호출 전 기록(설계 4장 `intent`). 디스크까지 내린 뒤 돌아온다. 실패하면 호출하지 않는다.
    pub fn intent(&mut self, job: &str, details: Value) -> io::Result<()> {
        let mut record = json!({ "phase": "intent", "job": job, "time": now_ms() });
        merge(&mut record, details);
        self.append(&record)
    }

    /// 호출 결과(`invoked`). `started`가 false면 호출하지 않았다.
    pub fn invoked(&mut self, job: &str, started: bool, details: Value) -> io::Result<()> {
        let mut record = json!({
            "phase": "invoked",
            "job": job,
            "time": now_ms(),
            "started": started,
        });
        merge(&mut record, details);
        self.append(&record)
    }

    /// 관찰과 판정(`observed`). 다시 확인할 때마다 새 줄.
    pub fn observed(&mut self, job: &str, details: Value) -> io::Result<()> {
        let mut record = json!({ "phase": "observed", "job": job, "time": now_ms() });
        merge(&mut record, details);
        self.append(&record)
    }

    fn repair_tail(&mut self) -> io::Result<Option<u64>> {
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

    fn scan(&mut self) -> io::Result<Vec<Job>> {
        if !self.dir.join(LOG_FILE).try_exists()? {
            return Ok(Vec::new());
        }
        let file = self.log_file()?;
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut bytes)?;
        Ok(scan(&bytes))
    }

    fn append(&mut self, record: &Value) -> io::Result<()> {
        if self.poisoned {
            return Err(io::Error::other(
                "제거 기록 쓰기가 앞서 실패해 이번에는 더 쓰지 않는다",
            ));
        }
        #[cfg(test)]
        if let Some(left) = FAIL_AFTER.with(std::cell::Cell::get) {
            if left == 0 {
                self.poisoned = true;
                return Err(io::Error::other("시험용 쓰기 실패"));
            }
            FAIL_AFTER.with(|cell| cell.set(Some(left - 1)));
        }
        let mut line = serde_json::to_vec(record).map_err(io::Error::other)?;
        line.push(b'\n');
        let result = (|| {
            let file = self.log_file()?;
            file.seek(SeekFrom::End(0))?;
            file.write_all(&line)?;
            file.sync_all()
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }

    /// 기록 파일 핸들. 링크를 따라가지 않고 열어 "링크가 하나뿐인 일반 파일"일 때만 쓴다(꼬리를 잘라 내므로).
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
            if !is_single_plain_file(&file)? {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "제거 기록이 링크가 하나뿐인 일반 파일이 아니다",
                ));
            }
            self.log = Some(file);
        }
        Ok(self.log.as_mut().expect("방금 채움"))
    }
}

#[cfg(test)]
thread_local! {
    /// 시험용: 이 스레드에서 몇 번 더 쓴 뒤 쓰기를 실패시킬지.
    static FAIL_AFTER: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// 시험용: 이 스레드의 기록 쓰기를 `writes`번 뒤부터 실패시킨다(`None`이면 끈다).
#[cfg(test)]
pub fn fail_writes_after(writes: Option<u32>) {
    FAIL_AFTER.with(|cell| cell.set(writes));
}

fn merge(record: &mut Value, details: Value) {
    if let (Some(record), Value::Object(details)) = (record.as_object_mut(), details) {
        for (key, value) in details {
            record.entry(key).or_insert(value);
        }
    }
}

#[derive(Deserialize)]
struct Line {
    phase: String,
    job: Option<String>,
    started: Option<bool>,
    verdict: Option<String>,
}

/// 기록에서 읽은 작업 하나.
#[derive(Debug)]
struct Job {
    id: String,
    intent: Value,
    /// `invoked` 줄의 `started`. 줄이 없으면 `None`.
    started: Option<bool>,
    /// `observed`(판정이 있는) 또는 `interrupted` 줄이 있다.
    resolved: bool,
}

/// `intent` 순서대로 작업을 모은다. 해석하지 못한 줄과 `intent` 없는 작업의 줄은 건너뛴다.
fn scan(bytes: &[u8]) -> Vec<Job> {
    let mut jobs: Vec<Job> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for raw in bytes.split(|&b| b == b'\n') {
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let (Ok(line), Ok(value)) = (
            serde_json::from_slice::<Line>(raw),
            serde_json::from_slice::<Value>(raw),
        ) else {
            continue;
        };
        let Some(id) = line.job else {
            continue;
        };
        match line.phase.as_str() {
            "intent" => {
                if !index.contains_key(&id) {
                    index.insert(id.clone(), jobs.len());
                    jobs.push(Job {
                        id,
                        intent: value,
                        started: None,
                        resolved: false,
                    });
                }
            }
            "invoked" => {
                if let Some(&i) = index.get(&id) {
                    jobs[i].started = line.started.or(jobs[i].started);
                }
            }
            // 판정이 적힌 온전한 줄만 끝남으로 본다(빠진 줄로 복구가 억제되지 않게).
            "observed" if line.verdict.is_some() => {
                if let Some(&i) = index.get(&id) {
                    jobs[i].resolved = true;
                }
            }
            "interrupted" => {
                if let Some(&i) = index.get(&id) {
                    jobs[i].resolved = true;
                }
            }
            _ => {}
        }
    }
    jobs
}
