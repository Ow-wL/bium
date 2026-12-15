//! 중복 정리의 남길 파일 조건(v0.6 설계 3장, F-DUP-7).
//!
//! 첫 `intent` 전에 남길 파일을 읽기 공유만 허락한 핸들로 열고(`fileinfo::open_keep`), 확인 창 시점의 스냅샷과
//! 같은지 본 뒤 전체를 해시해 그룹 해시와 비교한다. 이 핸들은 배치가 끝날 때까지 쥔다(그동안 다른 프로그램은
//! 내용을 쓰거나 지우거나 이름을 바꿀 수 없다). 휴지통 호출마다 바로 앞에서, 그리고 마지막 호출 뒤에 다시
//! 경로·자격·핸들 정보를 확인한다. 휴지통 API는 부르지 않는다.

use super::BlockReason;
use super::check::{self, Context, Expect, Verdict};
use super::fileinfo::{self, FileId, OpenError};
use super::policy::RealDir;
use super::snapshot::{self, ChangeReason, Snapshot};
use serde::Serialize;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// 해시할 때 한 번에 읽는 크기.
const CHUNK: usize = 1 << 20;
/// 다른 프로그램이 쓰기로 열어 두었다.
const ERROR_SHARING_VIOLATION: i32 = 32;

/// 남길 파일 조건: 기록 경로, 확인 창 시점의 스냅샷, 그룹의 전체 해시.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepSpec {
    pub path: PathBuf,
    pub snapshot: Snapshot,
    pub hash: [u8; 32],
}

/// 남길 파일을 확인하지 못한 이유. 이 이유로 멈춘 항목은 호출하지 않았다(파일을 손대지 않음).
/// JSON 모양: `{ "kind": "changed", "detail": "size" }`, `{ "kind": "contentDiffers" }`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum KeepReason {
    /// 확인 창 뒤에 크기·수정 시각·변경 시각·속성·링크 수 등이 바뀌었다.
    Changed(ChangeReason),
    /// 다시 읽은 내용이 그룹 해시와 다르다.
    ContentDiffers,
    /// 다른 프로그램이 쓰기로 열어 두어 내용을 잠글 수 없다.
    InUse,
    /// 열거나 읽지 못했다(Win32 오류 코드).
    Unreadable(u32),
    /// 기록 경로가 더는 그 파일을 가리키지 않는다(없어짐, 다른 파일, 경로 중간에 링크).
    Moved,
    /// 남길 파일 자격(보호 경로·동기화·드라이브 등)을 잃었다.
    NotEligible(BlockReason),
}

/// 첫 `intent` 전 확인이 끝나지 않은 이유.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Begin {
    Cancelled,
    Failed(KeepReason),
}

/// 남길 파일 핸들. 버리면 닫힌다.
pub struct KeepGuard {
    file: File,
    id: FileId,
}

impl KeepGuard {
    /// 남길 파일을 열어 확인하고 전체를 해시한다(설계 3장 1). 청크마다 취소를 본다.
    pub fn open(ctx: &Context, spec: &KeepSpec, cancel: &AtomicBool) -> Result<KeepGuard, Begin> {
        policy(ctx, spec).map_err(Begin::Failed)?;
        let file = fileinfo::open_keep(&spec.path).map_err(|e| {
            Begin::Failed(match e.raw_os_error() {
                Some(ERROR_SHARING_VIOLATION) => KeepReason::InUse,
                Some(2 | 3) => KeepReason::Moved,
                Some(code) => KeepReason::Unreadable(code as u32),
                None => KeepReason::Unreadable(0),
            })
        })?;
        let mut guard = KeepGuard {
            file,
            id: spec.snapshot.facts.id,
        };
        guard.unchanged(spec).map_err(Begin::Failed)?;
        guard.hash(spec, cancel)?;
        // 다 읽은 뒤에도 같은 핸들의 정보가 그대로인지.
        guard.unchanged(spec).map_err(Begin::Failed)?;
        Ok(guard)
    }

    /// 휴지통 호출 직전(`deletee`: 지울 파일 ID)과 마지막 호출 뒤(`None`)의 확인(설계 3장 3, 4).
    /// 기록 경로가 아직 쥔 파일을 가리키고, 자격이 그대로이고, 쥔 핸들의 정보가 확인 창 시점 그대로인지.
    pub fn verify(
        &self,
        ctx: &Context,
        spec: &KeepSpec,
        deletee: Option<FileId>,
    ) -> Result<(), KeepReason> {
        if deletee == Some(self.id) {
            return Err(KeepReason::Moved);
        }
        // 경로로 다시 연 파일이 확인 창 시점 스냅샷(파일 ID 포함)과 같으면 쥔 핸들과 같은 파일이다.
        policy(ctx, spec)?;
        self.unchanged(spec)
    }

    /// 쥔 핸들의 정보와 실제 경로가 확인 창 시점 스냅샷과 같은지.
    fn unchanged(&self, spec: &KeepSpec) -> Result<(), KeepReason> {
        let (facts, real) = fileinfo::inspect_handle(&self.file).map_err(|e| match e {
            OpenError::Missing => KeepReason::Moved,
            OpenError::Failed(code) => KeepReason::Unreadable(code),
        })?;
        let real_path = match real {
            RealDir::Found(path) => path,
            _ => return Err(KeepReason::Moved),
        };
        let now = Snapshot { facts, real_path };
        snapshot::compare_snapshot(&spec.snapshot, &now).map_err(changed)?;
        if now.facts.id != self.id {
            return Err(KeepReason::Moved);
        }
        Ok(())
    }

    fn hash(&mut self, spec: &KeepSpec, cancel: &AtomicBool) -> Result<(), Begin> {
        let unreadable = |e: std::io::Error| {
            Begin::Failed(KeepReason::Unreadable(e.raw_os_error().unwrap_or(0) as u32))
        };
        self.file.seek(SeekFrom::Start(0)).map_err(unreadable)?;
        let mut hasher = blake3::Hasher::new();
        let mut buffer = vec![0u8; CHUNK];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Begin::Cancelled);
            }
            let n = match self.file.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(unreadable(e)),
            };
            hasher.update(&buffer[..n]);
            total += n as u64;
        }
        if total != spec.snapshot.facts.size || hasher.finalize().as_bytes() != &spec.hash {
            return Err(Begin::Failed(KeepReason::ContentDiffers));
        }
        Ok(())
    }
}

/// 남길 파일 자격을 경로로 다시 본다(`check::assess_keep`, 확인 창 시점 스냅샷과 비교).
fn policy(ctx: &Context, spec: &KeepSpec) -> Result<(), KeepReason> {
    check::assess_keep(ctx, &spec.path, Expect::Approved(&spec.snapshot))
        .map(|_| ())
        .map_err(|verdict| match verdict {
            Verdict::Changed(reason) => changed(reason),
            Verdict::Blocked(
                BlockReason::LinkInPath
                | BlockReason::LinkOrReparsePoint
                | BlockReason::PathMismatch
                | BlockReason::PathUnverified,
            ) => KeepReason::Moved,
            Verdict::Blocked(reason) => KeepReason::NotEligible(reason),
            // 실행 때 없어진 파일은 "재확인할 수 없음"(2)으로 온다.
            Verdict::Unreadable(2 | 3) => KeepReason::Moved,
            Verdict::Unreadable(code) => KeepReason::Unreadable(code),
        })
}

/// 경로·파일이 달라진 경우는 "옮겨짐"으로, 나머지는 바뀐 값 그대로.
fn changed(reason: ChangeReason) -> KeepReason {
    match reason {
        ChangeReason::Missing | ChangeReason::Identity | ChangeReason::Path => KeepReason::Moved,
        other => KeepReason::Changed(other),
    }
}

/// 2층: 임시 폴더의 실제 파일. 휴지통을 쓰지 않는다.
#[cfg(all(test, windows))]
mod tests;
