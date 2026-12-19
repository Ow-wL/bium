//! 설치된 프로그램 목록(v0.7 설계 `docs/design/v0.7-uninstall.md`, F-UNI-1).
//!
//! 레지스트리 `Uninstall` 키 3곳(HKLM 64비트 뷰, HKLM 32비트 뷰, HKCU)을 **읽기만** 한다.
//! 값 정리·거르기·막는 항목 판정은 순수 함수라 레지스트리 없이 시험한다(`tests.rs`).
//! 화면은 목록 세대 번호와 순번 ID만 받는다(경로·명령 문자열을 화면에서 받지 않는다).

pub mod command;
pub mod history;
pub mod job;
pub mod journal;
pub mod launch;
pub mod outcome;
pub mod plan;
pub mod registry;

use command::Fallback;
use plan::{Plan, PlanView, Probe};
use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

/// 등록 뷰(설계 2.1). 화면 표시는 "시스템 전체(64비트 등록)" 등이고, 앱 바이너리의 아키텍처를 뜻하지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum View {
    Hklm64,
    Hklm32,
    Hkcu,
}

/// 하위 키 하나에서 읽은 값. 없거나 형식이 맞지 않으면 `None`.
/// 실행에 쓸 수 있는 값(`UninstallString`, `InstallLocation`)은 글자를 잃지 않게 `OsString`으로 둔다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawValues {
    pub display_name: Option<OsString>,
    pub display_version: Option<OsString>,
    pub publisher: Option<OsString>,
    pub install_date: Option<OsString>,
    pub estimated_size: Option<u32>,
    pub install_location: Option<OsString>,
    pub uninstall_string: Option<OsString>,
    pub windows_installer: Option<u32>,
    pub no_remove: Option<u32>,
    pub system_component: Option<u32>,
    pub parent_key_name: Option<OsString>,
    pub release_type: Option<OsString>,
}

/// 등록 하나: 어느 뷰의 어느 하위 키인지와 그 값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEntry {
    pub view: View,
    pub key_name: OsString,
    pub values: RawValues,
}

/// 제거 버튼을 끄는 이유(설계 U1·U10). JSON 모양: `{ "kind": "noRemove" }`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProgramBlock {
    /// 비움 자신. Windows 설정에서 제거한다.
    SelfApp,
    /// 등록이 제거를 허용하지 않는다(`NoRemove=1`).
    NoRemove,
    /// 제거 명령(`UninstallString`)이 없다.
    NoUninstallCommand,
}

/// 화면 목록의 행 하나.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramRow {
    pub id: u32,
    pub name: String,
    /// 등록 키에 적힌 게시자(서명으로 확인한 값이 아니다).
    pub publisher: Option<String>,
    pub version: Option<String>,
    /// `YYYY-MM-DD`. 형식을 알 수 없으면 빈칸(F-UNI-1).
    pub install_date: Option<String>,
    /// 바이트. 등록의 `EstimatedSize`(KB)에서 계산한다. 설치 폴더를 재지 않는다.
    pub size: Option<u64>,
    pub view: View,
    /// Windows Installer(MSI) 등록인지(`WindowsInstaller=1`).
    pub msi: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<ProgramBlock>,
}

/// `programs_list` 결과. `unreadable`은 여는 데 실패한 뷰(없음이 아니라 오류)다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramList {
    pub generation: u64,
    pub items: Vec<ProgramRow>,
    /// 읽지 못하고 건너뛴 하위 키 수.
    pub skipped: u32,
    pub unreadable: Vec<View>,
    /// 비움이 관리자 권한으로 실행 중이다. 제거 실행을 모두 끈다(설계 U6).
    pub elevated: bool,
}

/// 목록을 만들지 못한 이유. JSON 모양: `{ "kind": "failed" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProgramError {
    Failed,
}

/// `programs_prepare` 결과(설계 5장). JSON 모양: `{ "kind": "plan", "token": "...", ... }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Prepared {
    /// 확인 창에 보일 계획. 실행할 때 화면은 `token`만 돌려보낸다.
    Plan(PlanView),
    /// 비움이 실행하지 않는다. Windows 설정의 "설치된 앱"에서 제거하도록 안내한다.
    Fallback { reason: Fallback },
    /// 막는 항목(설계 U10).
    Blocked { block: ProgramBlock },
    /// 비움이 관리자 권한으로 실행 중이다.
    Elevated,
    /// 목록을 만든 뒤 등록이 바뀌었거나 없어졌다(또는 지난 목록). 다시 불러와야 한다.
    Stale,
}

/// 목록에 넣는지(설계 U1). 이름이 있고, 시스템 구성 요소·다른 제품의 업데이트가 아닌 것.
pub fn is_listed(values: &RawValues) -> bool {
    let has = |value: &Option<OsString>| {
        value
            .as_deref()
            .is_some_and(|v| !v.to_string_lossy().trim().is_empty())
    };
    has(&values.display_name)
        && values.system_component != Some(1)
        && !has(&values.parent_key_name)
        && !values
            .release_type
            .as_deref()
            .is_some_and(is_update_release)
}

/// 업데이트류 `ReleaseType`(대소문자 무시).
fn is_update_release(value: &OsStr) -> bool {
    const UPDATES: [&str; 5] = [
        "update",
        "hotfix",
        "security update",
        "update rollup",
        "service pack",
    ];
    let value = value.to_string_lossy().trim().to_lowercase();
    UPDATES.contains(&value.as_str())
}

/// 설치 날짜를 `YYYY-MM-DD`로. `YYYYMMDD`와 `YYYY-MM-DD`만 받고, 달력에 없는 날짜는 빈칸.
pub fn install_date(value: &OsStr) -> Option<String> {
    let text = value.to_string_lossy();
    let text = text.trim();
    let digits: String = match text.len() {
        8 => text.to_string(),
        10 if text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-' => {
            format!("{}{}{}", &text[..4], &text[5..7], &text[8..])
        }
        _ => return None,
    };
    if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: u32 = digits[..4].parse().ok()?;
    let month: u32 = digits[4..6].parse().ok()?;
    let day: u32 = digits[6..].parse().ok()?;
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1900..=2999).contains(&year) || day == 0 || day > days {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

/// `EstimatedSize`(KB)를 바이트로. 0은 모름(빈칸).
pub fn size_bytes(kb: Option<u32>) -> Option<u64> {
    kb.filter(|&kb| kb > 0).map(|kb| u64::from(kb) * 1024)
}

/// `InstallLocation`의 앞뒤 공백과 감싼 따옴표 한 쌍을 벗긴다. 비면 `None`.
pub fn install_location(value: &OsStr) -> Option<PathBuf> {
    let text = value.to_string_lossy();
    let mut text = text.trim();
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        text = text[1..text.len() - 1].trim();
    }
    (!text.is_empty()).then(|| PathBuf::from(text))
}

/// 표시용 문자열: 앞뒤 공백을 벗기고 비면 `None`.
fn display(value: &Option<OsString>) -> Option<String> {
    value
        .as_deref()
        .map(|v| v.to_string_lossy().trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 제거 버튼을 끄는 이유(설계 U10). `self_dir`은 지금 실행 중인 비움의 폴더.
pub fn block_of(entry: &RawEntry, self_dir: Option<&Path>) -> Option<ProgramBlock> {
    if is_self(entry, self_dir) {
        return Some(ProgramBlock::SelfApp);
    }
    if entry.values.no_remove == Some(1) {
        return Some(ProgramBlock::NoRemove);
    }
    let has_command = entry
        .values
        .uninstall_string
        .as_deref()
        .is_some_and(|v| !v.to_string_lossy().trim().is_empty());
    if !has_command {
        return Some(ProgramBlock::NoUninstallCommand);
    }
    None
}

/// 비움 자신의 등록인지. 설치본은 HKCU 키 이름 `Bium`이고, 개발 빌드나 다른 위치 설치는
/// 설치 위치·제거 명령이 지금 실행 파일의 폴더를 가리키는지로 본다(대소문자 무시).
fn is_self(entry: &RawEntry, self_dir: Option<&Path>) -> bool {
    if entry.view == View::Hkcu
        && entry
            .key_name
            .to_string_lossy()
            .eq_ignore_ascii_case("Bium")
    {
        return true;
    }
    let Some(dir) = self_dir else {
        return false;
    };
    let dir = dir.to_string_lossy().trim_end_matches('\\').to_lowercase();
    if dir.is_empty() {
        return false;
    }
    let location = entry
        .values
        .install_location
        .as_deref()
        .and_then(install_location)
        .map(|p| p.to_string_lossy().trim_end_matches('\\').to_lowercase());
    if location.as_deref() == Some(dir.as_str()) {
        return true;
    }
    entry
        .values
        .uninstall_string
        .as_deref()
        .is_some_and(|command| {
            let command = command.to_string_lossy();
            let command = command.trim().trim_start_matches('"').to_lowercase();
            command.starts_with(&format!("{dir}\\"))
        })
}

/// 등록들을 거르고 정렬해 화면 행으로 만든다. 행의 `id`는 돌려준 순서(0부터)다.
pub fn build_rows(
    entries: Vec<RawEntry>,
    self_dir: Option<&Path>,
) -> (Vec<RawEntry>, Vec<ProgramRow>) {
    let mut kept: Vec<(String, RawEntry)> = entries
        .into_iter()
        .filter(|entry| is_listed(&entry.values))
        .map(|entry| {
            (
                display(&entry.values.display_name).unwrap_or_default(),
                entry,
            )
        })
        .collect();
    kept.sort_by(|(a_name, a), (b_name, b)| {
        a_name
            .to_lowercase()
            .cmp(&b_name.to_lowercase())
            .then(a.view.cmp(&b.view))
            .then(a.key_name.cmp(&b.key_name))
    });
    let rows = kept
        .iter()
        .enumerate()
        .map(|(index, (name, entry))| ProgramRow {
            id: index as u32,
            name: name.clone(),
            publisher: display(&entry.values.publisher),
            version: display(&entry.values.display_version),
            install_date: entry.values.install_date.as_deref().and_then(install_date),
            size: size_bytes(entry.values.estimated_size),
            view: entry.view,
            msi: entry.values.windows_installer == Some(1),
            block: block_of(entry, self_dir),
        })
        .collect();
    (kept.into_iter().map(|(_, entry)| entry).collect(), rows)
}

/// 마지막으로 만든 목록과 그때 읽은 곳. 실행 계획은 같은 곳에서 키를 다시 읽는다.
#[derive(Debug, Default)]
struct Listing {
    generation: u64,
    sources: Vec<registry::Source>,
    entries: Vec<RawEntry>,
    /// 확인 창에 보낸 계획 하나. 새 계획·새 목록이 이것을 버린다.
    pending: Option<Pending>,
}

/// 보관한 계획. 발급한 목록 세대와 창에 묶인다(설계 2.3).
#[derive(Debug)]
struct Pending {
    token: String,
    generation: u64,
    window: String,
    plan: Plan,
}

/// 실행 슬롯을 쥔 것.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Slot {
    #[default]
    Free,
    /// 이 ID의 제거 작업이 실행 중이다.
    Job(String),
    /// 이 ID의 작업을 다시 확인하는 중이다(짧다. 창 닫기 안내 대상이 아니다).
    Recheck(String),
    /// 업데이트를 설치하려고 잡았다(설치하면 앱이 곧바로 끝난다).
    Update,
}

/// 프로그램 목록 관리자. 명령들이 함께 쓴다.
#[derive(Default)]
pub struct ProgramService {
    listing: Mutex<Listing>,
    /// 실행 슬롯(설계 U7). 한 번에 작업 하나만, 업데이트 설치와도 겹치지 않는다.
    slot: Mutex<Slot>,
    /// 켜면 실행 중인 작업이 자식 프로세스를 더 기다리지 않는다(제거 프로그램은 끝내지 않는다).
    stop: AtomicBool,
    /// "다시 확인"할 수 있는 마지막 작업.
    last: Mutex<Option<job::LastJob>>,
    /// 이번 작업 동안 창 닫기 안내를 이미 보였는지.
    close_warned: AtomicBool,
    /// 기록을 열며 "중단됨"을 붙였지만 아직 화면에 알리지 않은 지난 작업 수. 어느 명령이 기록을 열었든
    /// (그 명령이 뒤에서 실패했어도) 여기 모아 두고 화면이 가져간다.
    unreported: std::sync::atomic::AtomicUsize,
}

impl ProgramService {
    /// 레지스트리를 읽어 새 목록을 만든다. 부를 때마다 세대가 바뀐다.
    pub fn list(
        &self,
        sources: &[registry::Source],
        self_dir: Option<&Path>,
        elevated: bool,
    ) -> ProgramList {
        let read = registry::read(sources);
        let (entries, items) = build_rows(read.entries, self_dir);
        let mut listing = self.listing.lock().unwrap_or_else(|e| e.into_inner());
        listing.generation += 1;
        listing.sources = sources.to_vec();
        listing.entries = entries;
        listing.pending = None;
        ProgramList {
            generation: listing.generation,
            items,
            skipped: read.skipped,
            unreadable: read.unreadable,
            elevated,
        }
    }

    /// 지금 목록의 등록 하나와 그 등록을 읽은 곳(세대가 다르면 `None`).
    fn entry(&self, generation: u64, id: u32) -> Option<(RawEntry, registry::Source)> {
        let listing = self.listing.lock().unwrap_or_else(|e| e.into_inner());
        if listing.generation != generation {
            return None;
        }
        let entry = listing.entries.get(id as usize)?.clone();
        let source = listing
            .sources
            .iter()
            .find(|s| s.view == entry.view)?
            .clone();
        Some((entry, source))
    }

    /// 제거 준비(설계 2.3). 키를 다시 읽어 목록 때와 같은지 보고, 막는 항목을 다시 판정한 뒤 실행 계획을 만든다.
    /// 계획은 일회용 토큰과 함께 보관하고 화면에는 보일 내용만 돌려준다. 아무것도 실행하지 않는다.
    pub fn prepare(
        &self,
        generation: u64,
        id: u32,
        window: &str,
        probe: &dyn Probe,
        self_dir: Option<&Path>,
        elevated: bool,
    ) -> Result<Prepared, ProgramError> {
        if elevated {
            return Ok(Prepared::Elevated);
        }
        let Some((listed, source)) = self.entry(generation, id) else {
            return Ok(Prepared::Stale);
        };
        match registry::read_key(&source, &listed.key_name) {
            registry::KeyRead::Present(values) if *values == listed.values => {}
            _ => return Ok(Prepared::Stale),
        }
        if let Some(block) = block_of(&listed, self_dir) {
            return Ok(Prepared::Blocked { block });
        }
        let plan = match plan::build(&listed, probe) {
            Ok(plan) => plan,
            Err(reason) => return Ok(Prepared::Fallback { reason }),
        };
        let token = crate::delete::journal::JobId::new()
            .map_err(|_| ProgramError::Failed)?
            .as_str()
            .to_string();
        let view = PlanView::new(token.clone(), &plan);
        let mut listing = self.listing.lock().unwrap_or_else(|e| e.into_inner());
        // 키를 읽는 동안 목록을 새로 불러왔으면 이 계획은 지난 목록의 것이다.
        if listing.generation != generation {
            return Ok(Prepared::Stale);
        }
        listing.pending = Some(Pending {
            token,
            generation,
            window: window.to_string(),
            plan,
        });
        Ok(Prepared::Plan(view))
    }

    /// 제거 프로그램이 실행 중인지(창 닫기 알림·업데이트 설치 대기에 쓴다).
    pub fn is_running(&self) -> bool {
        matches!(
            *self.slot.lock().unwrap_or_else(|e| e.into_inner()),
            Slot::Job(_)
        )
    }

    /// 창 닫기 요청을 이번에 멈출지(설계 6장). 제거 중 **처음 한 번만** 멈추고 화면에 안내한다. 닫기를 다시 누르면
    /// 닫힌다: 제거 프로그램은 비움과 따로 계속 돌기 때문에 막을 이유가 없고, 화면이 안내를 못 그려도 앱을 닫을 수 있다.
    pub fn hold_close(&self) -> bool {
        self.is_running()
            && !self
                .close_warned
                .swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// 업데이트 설치 전에 슬롯을 잡는다. 제거 작업이 실행 중이면 `false`(설치를 미룬다).
    /// 잡은 뒤에는 새 제거를 시작할 수 없다.
    pub fn reserve_update(&self) -> bool {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        match *slot {
            Slot::Job(_) | Slot::Recheck(_) => false,
            Slot::Free | Slot::Update => {
                *slot = Slot::Update;
                true
            }
        }
    }

    /// 기록을 열며 "중단됨"을 붙인 수를 더한다.
    pub fn add_recovered(&self, n: usize) {
        self.unreported
            .fetch_add(n, std::sync::atomic::Ordering::SeqCst);
    }

    /// 아직 알리지 않은 "중단됨" 수를 가져가고 0으로 만든다.
    pub fn take_recovered(&self) -> usize {
        self.unreported.swap(0, std::sync::atomic::Ordering::SeqCst)
    }

    /// 업데이트 설치가 실패했을 때 잡은 슬롯을 놓는다.
    pub fn release_update(&self) {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if *slot == Slot::Update {
            *slot = Slot::Free;
        }
    }

    /// 지금 목록을 읽은 곳(중단된 작업의 등록을 다시 볼 때 쓴다).
    pub fn sources(&self) -> Vec<registry::Source> {
        let listing = self.listing.lock().unwrap_or_else(|e| e.into_inner());
        listing.sources.clone()
    }

    /// 그 뷰를 읽은 곳.
    fn source(&self, view: View) -> Option<registry::Source> {
        let listing = self.listing.lock().unwrap_or_else(|e| e.into_inner());
        listing.sources.iter().find(|s| s.view == view).cloned()
    }

    /// 보관한 계획을 한 번만 꺼낸다(설계 2.3). 토큰·창·목록 세대가 모두 맞아야 하고, 맞으면 비운다.
    /// 틀린 토큰으로는 보관한 계획을 건드리지 않는다.
    pub fn take_plan(&self, token: &str, window: &str) -> Option<Plan> {
        let mut listing = self.listing.lock().unwrap_or_else(|e| e.into_inner());
        let generation = listing.generation;
        let matches = listing
            .pending
            .as_ref()
            .is_some_and(|p| p.token == token && p.window == window && p.generation == generation);
        if !matches {
            return None;
        }
        listing.pending.take().map(|p| p.plan)
    }
}

/// 지금 실행 중인 비움의 폴더(자기 제거 판정용).
pub fn self_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests;

/// 3층: 합성 MSI·NSIS 패키지로 실제 제거 프로그램을 실행하는 통합 테스트. `vm-tests` 기능을 켠 시험 빌드에만
/// 들어가고, 일회용 VM에서만 돈다(`vm_tests.rs` 맨 위 참고).
#[cfg(all(test, windows, feature = "vm-tests"))]
mod vm_tests;
