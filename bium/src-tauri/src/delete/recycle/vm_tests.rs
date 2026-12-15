//! 3층: 실제 휴지통 통합 테스트(설계 9장). **GitHub Actions 일회용 VM에서만 실행한다.**
//!
//! 사용자 PC에서 돌지 않게 세 겹으로 막는다.
//! 1. 이 모듈은 `vm-tests` 기능을 켠 시험 빌드에만 들어간다. 보통 `cargo test`(그리고 `--ignored`)에는 없다.
//! 2. 모두 `#[ignore]`라 기능을 켜도 `--ignored`로 골라 불러야 돈다.
//! 3. 불려도 `BIUM_DISPOSABLE_VM=1`과 GitHub 호스티드 러너 표시(`GITHUB_ACTIONS=true`,
//!    `RUNNER_ENVIRONMENT=github-hosted`)가 모두 있어야 하고, 워크플로 스크립트가 이번 실행에 새로 만든
//!    `C:\bium-vm`(링크가 아닌 실제 폴더)이 있어야 한다. 하나라도 없으면 아무것도 만들기 전에 실패한다.
//!
//! - 워크플로 스크립트(`bium/src-tauri/ci/delete-vm.ps1`)가 테스트를 하나씩 **따로 프로세스**로, 정해진 순서로 부른다.
//!   Shell이 휴지통 설정을 프로세스 안에 기억할 수 있어서, 설정을 바꾸는 테스트끼리 섞이지 않게 하려는 것이다.
//! - 대상은 테스트가 `C:\bium-vm` 아래에 새로 만든 폴더의 파일뿐이다. 휴지통을 비우거나 휴지통 항목을 지우지 않는다.
//!   되살리기도 이번 실행이 옮긴 항목만, 휴지통 쪽 파일 ID가 기록과 같은지 먼저 확인한 뒤에 한다.
//! - 휴지통 설정(레지스트리 `HKCU`)을 바꾼 테스트는 정상 경로에서 되돌리고 다시 읽어 확인한다.
//!   실패로 끝날 때도 버려지면서 되돌린다(보조).
//! - "테스트 전용 내부 호출"은 제품 경로의 사전 차단을 건너뛰고 `RecycleItem`을 직접 불러, 설계의 관측
//!   (못 보내면 그 오류 코드와 함께 원본을 남긴다)이 이 Windows에서도 그대로인지 확인한다.

use super::*;
use crate::delete::BlockReason;
use crate::delete::bin_settings::{self, BinSettings, Dword};
use crate::delete::fileinfo::{self, FileId};
use crate::delete::outcome::Status;
use crate::delete::policy::real_path;
use crate::scan::service::{
    DeleteEvent, ScanService, Target, begin_delete, open_for_delete, run_delete_worker, run_worker,
};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// 테스트 폴더의 뿌리. 휴지통 설정을 바꾸는 볼륨(C:)과 같은 볼륨이다. 워크플로 스크립트가 실행마다 새로 만든다.
const WORK: &str = r"C:\bium-vm";
/// 되살리기 테스트가 읽는 목록(옮긴 항목의 시나리오·원래 경로·휴지통 경로·파일 ID·내용 해시).
const MANIFEST: &str = r"C:\bium-vm\restore-manifest.jsonl";
/// 되살리기 호출부터 원래 경로에 돌아오기까지의 기한.
const RESTORE_DEADLINE: Duration = Duration::from_secs(30);
const MIB: u64 = 1024 * 1024;

const VOLUMES_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume";
const POLICIES_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";

// 설계 실험(5장)에서 본 `RecycleItem`의 거절 코드. 이 코드들은 `RecycleItem`만 돌려주므로,
// 같은 값이 나오면 Shell 항목 만들기 단계가 아니라 휴지통 호출까지 갔다는 뜻이다.
const RECYCLE_BIN_NOT_FOUND: u32 = 0x8027_003A;
const RECYCLE_FORCE_NUKE: u32 = 0x8027_0036;
const RECYCLE_SIZE_TOO_BIG: u32 = 0x8027_0037;

/// 일회용 VM이 아니면 즉시 실패한다. 모든 테스트가 맨 먼저 부른다(`work`, 되살리기).
fn require_disposable_vm() {
    let is = |key: &str, value: &str| std::env::var(key).is_ok_and(|v| v == value);
    assert!(
        is("BIUM_DISPOSABLE_VM", "1")
            && is("GITHUB_ACTIONS", "true")
            && is("RUNNER_ENVIRONMENT", "github-hosted"),
        "실제 휴지통과 휴지통 설정을 쓰는 테스트다. GitHub Actions 일회용 VM에서 \
         BIUM_DISPOSABLE_VM=1로만 실행한다"
    );
    // 스크립트가 이번 실행에 만든 실제 폴더여야 한다(링크·정션이면 거절, 지난 실행의 폴더면 거절).
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let root = Path::new(WORK);
    let meta = fs::symlink_metadata(root).expect("C:\\bium-vm이 없다(워크플로 스크립트가 만든다)");
    assert!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "C:\\bium-vm이 링크가 아닌 폴더가 아니다"
    );
    let marker = fs::read_to_string(root.join("run-id")).expect("실행 표식");
    let run = format!(
        "{}-{}",
        std::env::var("GITHUB_RUN_ID").unwrap_or_default(),
        std::env::var("GITHUB_RUN_ATTEMPT").unwrap_or_default()
    );
    assert_eq!(marker.trim(), run, "이번 실행이 만든 폴더가 아니다");
}

/// 테스트 하나의 폴더. 이미 있으면 실패한다(테스트가 만든 파일만 다루려고).
struct Work {
    dir: PathBuf,
    /// 삭제 기록을 두는 앱 설정 폴더 흉내(보호 경로).
    app: PathBuf,
}

fn work(name: &str) -> Work {
    require_disposable_vm();
    let dir = Path::new(WORK).join(name);
    assert!(!dir.exists(), "이전에 남은 폴더: {}", dir.display());
    fs::create_dir(&dir).unwrap();
    let dir = real_path(&dir).expect("실제 경로");
    let app = dir.join("app");
    Work { dir, app }
}

/// 내용이 서로 다른 작은 파일을 만든다.
fn text_file(dir: &Path, name: &str) -> (PathBuf, Vec<u8>) {
    let path = dir.join(name);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let content = format!("bium vm test {name} {nanos}\n").into_bytes();
    fs::write(&path, &content).unwrap();
    (path, content)
}

/// 크기를 정한 파일. 내용은 이름으로 시작하고 나머지는 0이다(되살리기에서 내용을 대조할 수 있게).
fn sized_file(dir: &Path, name: &str, size: u64) -> (PathBuf, Vec<u8>) {
    let path = dir.join(name);
    let mut content = vec![0u8; size as usize];
    let head = name.as_bytes();
    content[..head.len()].copy_from_slice(head);
    fs::write(&path, &content).unwrap();
    (path, content)
}

fn file_id(path: &Path) -> Option<FileId> {
    fileinfo::inspect(path).ok().map(|(facts, _)| facts.id)
}

fn approve(seq: u32, path: &Path) -> Approved {
    Approved {
        seq,
        path: path.to_path_buf(),
        snapshot: crate::delete::snapshot::take(path).expect("스냅샷"),
    }
}

/// 배치 하나를 돌린 결과와 Shell 호출 순서.
struct Run {
    result: BatchResult,
    calls: Vec<u32>,
}

/// `execute`와 같은 본체(`execute_with`)로 돌린다. `before_call`은 Shell을 부르기 직전에 불린다(바꿔치기 훅).
fn run_batch(w: &Work, items: &[Approved], mut before_call: impl FnMut(&Approved)) -> Run {
    let ctx = Context::load(&w.app, None).expect("보호 규칙");
    let (mut journal, _) = Journal::open(&w.app).expect("기록");
    let mut calls = Vec::new();
    let result = execute_with(
        items,
        None,
        &ctx,
        &mut journal,
        &AtomicBool::new(false),
        |_, _| {},
        &mut |item| {
            calls.push(item.seq);
            before_call(item);
        },
    )
    .expect("시작");
    eprintln!("결과: {result:?}");
    Run { result, calls }
}

fn journal_lines(app: &Path) -> Vec<Value> {
    fs::read_to_string(app.join(journal::LOG_FILE))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// 기록 파일의 (단계, 순번) 목록.
fn phases(app: &Path) -> Vec<String> {
    journal_lines(app)
        .iter()
        .map(|v| format!("{}:{}", v["phase"].as_str().unwrap(), v["seq"]))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 기록에 쓰는 파일 ID 문자열(`journal::file_id_text`와 같은 형태).
fn id_text(id: FileId) -> String {
    format!("{:016x}-{}", id.volume, hex(&id.id))
}

/// 되살리기 테스트가 확인할 항목을 남긴다.
fn remember_for_restore(scenario: &str, original: &Path, bin: &Path, id: FileId, content: &[u8]) {
    let line = json!({
        "scenario": scenario,
        "original": original,
        "bin": bin,
        "id": id_text(id),
        "len": content.len(),
        "blake3": blake3::hash(content).to_hex().to_string(),
    });
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(MANIFEST)
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

fn volume_guid(w: &Work) -> OsString {
    crate::delete::volume::check(&w.dir)
        .expect("C: 볼륨 판정")
        .guid
}

/// 바꾸기 전 설정. 기계 정책(`HKLM`)이 있으면 시나리오가 뜻대로 되지 않으므로 없어야 한다.
fn baseline(guid: &std::ffi::OsStr) -> BinSettings {
    let before = bin_settings::read(guid);
    eprintln!("바꾸기 전 휴지통 설정: {before:?}");
    assert_eq!(before.no_recycle_machine, Dword::Missing);
    assert_eq!(before.size_percent_machine, Dword::Missing);
    before
}

/// `reg.exe`를 부른다.
fn reg(args: &[&str]) -> Result<(), String> {
    let out = Command::new("reg")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "reg {args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// 바꾼 레지스트리 DWORD 값 하나. 정상 경로에서는 `restore`로 되돌리고 다시 읽어 확인한다.
/// 테스트가 중간에 실패하면 버려지면서 되돌린다(보조. 실패해도 패닉하지 않고 알리기만 한다).
struct RegValue {
    key: String,
    name: &'static str,
    before: Dword,
    /// 이 값을 제품 코드(`bin_settings::read`)에서 읽는 방법.
    field: fn(&BinSettings) -> Dword,
    guid: OsString,
    restored: bool,
}

impl RegValue {
    fn set(
        key: String,
        name: &'static str,
        guid: &std::ffi::OsStr,
        field: fn(&BinSettings) -> Dword,
        value: u32,
    ) -> RegValue {
        let before = field(&bin_settings::read(guid));
        assert_ne!(before, Dword::Unreadable, "{key}\\{name}를 읽지 못했다");
        let setting = RegValue {
            key,
            name,
            before,
            field,
            guid: guid.to_owned(),
            restored: false,
        };
        setting.write(Dword::Value(value)).unwrap();
        // 제품 코드가 읽는 곳에 썼는지 확인한다.
        assert_eq!(field(&bin_settings::read(guid)), Dword::Value(value));
        setting
    }

    fn write(&self, value: Dword) -> Result<(), String> {
        match value {
            Dword::Value(v) => reg(&[
                "add",
                &self.key,
                "/v",
                self.name,
                "/t",
                "REG_DWORD",
                "/d",
                &v.to_string(),
                "/f",
            ]),
            _ => reg(&["delete", &self.key, "/v", self.name, "/f"]),
        }
    }

    /// 원래 값으로 되돌리고, 제품 코드로 다시 읽어 같은지 확인한다.
    fn restore(mut self) {
        self.write(self.before).unwrap();
        assert_eq!(
            (self.field)(&bin_settings::read(&self.guid)),
            self.before,
            "{}\\{}가 원래 값으로 돌아가지 않았다",
            self.key,
            self.name
        );
        // 되돌린 것을 확인한 뒤에야 보조 복원을 끈다.
        self.restored = true;
    }
}

impl Drop for RegValue {
    fn drop(&mut self) {
        if !self.restored
            && let Err(e) = self.write(self.before)
        {
            eprintln!("설정을 되돌리지 못했다: {e}");
        }
    }
}

fn volume_key(guid: &std::ffi::OsStr) -> String {
    format!("{VOLUMES_KEY}\\{}", guid.to_string_lossy())
}

/// 이 드라이브의 휴지통 합계(바이트).
fn bin_total(letter: char) -> i64 {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    // SAFETY: 널 종료 문자열과 크기를 채운 구조체를 넘긴다.
    let hr = unsafe { SHQueryRecycleBinW(root.as_ptr(), &mut info) };
    assert!(hr >= 0, "SHQueryRecycleBinW {hr:#010x}");
    info.i64Size
}

/// 제품 경로가 Shell을 부르지 않고 `reason`으로 막았는지.
fn assert_blocked_without_shell(run: &Run, reason: BlockReason) {
    assert!(run.calls.is_empty(), "Shell을 불렀다: {:?}", run.calls);
    assert_eq!(run.result.items[0].status, Status::Blocked { reason });
}

/// 테스트 전용 내부 호출: 사전 차단 없이 `RecycleItem`을 한 번 부른다. 실제로 `RecycleItem`까지 갔는지도 돌려준다.
fn raw_recycle(path: &Path) -> (Call, bool) {
    let count = || shell::RECYCLE_ITEM_CALLS.with(|n| n.get());
    let before = count();
    let call = shell::Shell::new().expect("Shell").recycle(path);
    let reached = count() == before + 1;
    eprintln!(
        "내부 호출 {}: {:#010x} {:?} (RecycleItem 도달 {reached})",
        path.display(),
        call.hr,
        call.item
    );
    (call, reached)
}

/// 내부 호출이 `RecycleItem`까지 가서 거절 코드(`expected`)를 돌려주고 원본을 그대로 남겼는지.
fn assert_refused_and_kept((call, reached): &(Call, bool), expected: u32, path: &Path, id: FileId) {
    assert!(reached, "RecycleItem까지 가지 않았다");
    assert_eq!(call.hr as u32, expected, "거절 코드");
    assert_eq!(call.item, Returned::None);
    assert_eq!(file_id(path), Some(id), "원본이 그대로 있어야 한다");
}

/// 옮겨진 항목: 원래 경로에 없고, 휴지통 항목의 파일 ID가 같다.
fn assert_recycled(status: &Status, original: &Path, id: FileId) -> PathBuf {
    let Status::Recycled { bin_path } = status else {
        panic!("옮겨지지 않았다: {status:?}");
    };
    assert!(
        !original.exists(),
        "원래 경로에 남았다: {}",
        original.display()
    );
    assert_eq!(file_id(bin_path), Some(id), "휴지통 항목의 파일 ID");
    bin_path.clone()
}

// ───────────────────────── 시나리오 ─────────────────────────

/// 맨 먼저 돈다: VM 환경(Windows 버전, 클라우드 파일 필터, 동기화 폴더 조회 결과, 볼륨 판정, 휴지통 설정,
/// 보호 규칙)을 로그에 남기고, 동기화 폴더 조회가 "루트 밖"이라고 답하는지 확인한다. 아무것도 바꾸지 않는다.
#[test]
#[ignore = "일회용 VM 전용(환경 기록)"]
fn vm_environment_report() {
    let w = work("environment");
    let ver = Command::new("cmd").args(["/c", "ver"]).output().unwrap();
    eprintln!("Windows: {}", String::from_utf8_lossy(&ver.stdout).trim());
    // 클라우드 파일 필터 드라이버(동기화 폴더 조회가 기대는 것)의 상태.
    for args in [
        &["query", "cldflt"][..],
        &["qc", "cldflt"],
        &["query", "CloudFilesFilter"],
    ] {
        let out = Command::new("sc").args(args).output().unwrap();
        eprintln!(
            "sc {args:?}:\n{}",
            String::from_utf8_lossy(&out.stdout).trim()
        );
    }
    for args in [&["filters"][..], &["instances", "-f", "CldFlt"]] {
        let out = Command::new("fltmc").args(args).output().unwrap();
        eprintln!(
            "fltmc {args:?}:\n{}{}",
            String::from_utf8_lossy(&out.stdout).trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let (path, _) = text_file(&w.dir, "probe.txt");
    let cf = crate::delete::sync::cf_state(&path);
    if let crate::delete::sync::CfState::Failed(hr) = cf {
        eprintln!("동기화 폴더 조회(CfGetSyncRootInfoByPath): 실패 {hr:#010x}");
    } else {
        eprintln!("동기화 폴더 조회(CfGetSyncRootInfoByPath): {cf:?}");
    }
    eprintln!("볼륨 판정: {:?}", crate::delete::volume::check(&path));
    if let Ok(volume) = crate::delete::volume::check(&path) {
        eprintln!("휴지통 설정: {:?}", bin_settings::read(&volume.guid));
    }
    eprintln!(
        "보호 규칙 읽기: {:?}",
        Context::load(&w.app, None).map(|_| "ok")
    );
    eprintln!(
        "준비 판정: {:?}",
        Context::load(&w.app, None).map(|ctx| check::assess(
            &ctx,
            &path,
            check::Expect::Approved(&crate::delete::snapshot::take(&path).unwrap())
        )
        .map(|_| "통과"))
    );
    // 사용자 PC처럼 동기화 폴더 조회가 "루트 밖"이라고 답하는 환경이어야 뒤 시나리오가 뜻이 있다
    // (스크립트가 클라우드 파일 필터를 C:에 붙인다). 아니면 여기서 멈춰 원인을 분명히 한다.
    assert_eq!(
        cf,
        crate::delete::sync::CfState::NotUnder,
        "동기화 폴더 조회가 정상 동작하는 환경이 아니다"
    );
}

/// 보통 파일. 공개 진입점 `execute`를 그대로 쓴다.
#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_plain_file_is_recycled() {
    let w = work("plain");
    let (path, content) = text_file(&w.dir, "plain.txt");
    let item = approve(0, &path);
    let id = item.snapshot.facts.id;
    let ctx = Context::load(&w.app, None).expect("보호 규칙");
    let (mut journal, _) = Journal::open(&w.app).expect("기록");
    let result = execute(
        &[item],
        None,
        &ctx,
        &mut journal,
        &AtomicBool::new(false),
        |_, _| {},
    )
    .expect("시작");
    drop(journal);
    eprintln!("결과: {result:?}");
    assert_eq!(result.stopped, None);
    let bin = assert_recycled(&result.items[0].status, &path, id);
    assert_eq!(fs::read(&bin).unwrap(), content);
    assert_eq!(phases(&w.app), ["intent:0", "outcome:0"]);
    remember_for_restore("plain", &path, &bin, id, &content);
}

/// 3개 중 1개를 다른 프로그램이 공유 삭제 없이 열어 둠 → 2개 이동, 1개 실패. 앱 서비스 경로 전체(준비·실행·트리 반영).
#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_one_of_three_in_use() {
    const FILE_SHARE_READ: u32 = 0x1;
    let w = work("in-use");
    let root = w.dir.join("scan");
    fs::create_dir(&root).unwrap();
    let files: Vec<(PathBuf, Vec<u8>)> = ["a.txt", "b.txt", "c.txt"]
        .iter()
        .map(|n| text_file(&root, n))
        .collect();
    let ids: Vec<FileId> = files.iter().map(|(p, _)| file_id(p).unwrap()).collect();

    let service = Arc::new(ScanService::default());
    let reservation = service.reserve().unwrap();
    let scan_id = reservation.scan_id;
    run_worker(&service, reservation, root.clone(), |_| {});
    let before = service.status().last_summary.unwrap().total_size;
    let page = service.children_page(scan_id, None, 0, 10).unwrap();
    let targets: Vec<Target> = ["a.txt", "b.txt", "c.txt"]
        .iter()
        .map(|name| Target::Node {
            node_id: page.items.iter().find(|i| i.name == *name).unwrap().id,
        })
        .collect();
    let generation = service.status().generation;
    let view = service
        .prepare_delete(&w.app, scan_id, generation, &targets)
        .unwrap();
    assert_eq!(view.ready_count, 3, "{view:?}");

    // b를 읽기 공유만 허용해 연다(휴지통으로 옮기려면 삭제 공유가 필요하다).
    let held = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&files[1].0)
        .unwrap();
    let ticket = begin_delete(&service, scan_id, generation, view.plan_id).unwrap();
    let (journal, ctx, _) = open_for_delete(&w.app, &ticket).unwrap();
    let events = Mutex::new(Vec::new());
    run_delete_worker(ticket, ctx, journal, |e| events.lock().unwrap().push(e));
    drop(held);

    let events = events.into_inner().unwrap();
    let Some(DeleteEvent::Finished {
        result, summary, ..
    }) = events.last()
    else {
        panic!("끝 이벤트가 없다: {events:?}");
    };
    eprintln!("결과: {result:?}");
    assert_eq!(result.stopped, None);
    let status = |i: usize| &result.items[i].status;
    assert!(
        matches!(status(1), Status::Failed { .. }),
        "{:?}",
        status(1)
    );
    assert_eq!(file_id(&files[1].0), Some(ids[1]), "실패한 파일은 그대로");
    for i in [0, 2] {
        let bin = assert_recycled(status(i), &files[i].0, ids[i]);
        remember_for_restore("in-use", &files[i].0, &bin, ids[i], &files[i].1);
    }
    // 트리 반영: 옮긴 두 파일만 합계와 목록에서 빠진다.
    let moved = (files[0].1.len() + files[2].1.len()) as u64;
    assert_eq!(summary.as_ref().unwrap().total_size, before - moved);
    let page = service.children_page(scan_id, None, 0, 10).unwrap();
    let names: Vec<&str> = page.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["b.txt"]);
    let mut phases = phases(&w.app);
    phases.sort();
    assert_eq!(
        phases,
        [
            "intent:0",
            "intent:1",
            "intent:2",
            "outcome:0",
            "outcome:1",
            "outcome:2"
        ]
    );
}

/// `subst`로 만든 별칭 드라이브. 정상 경로에서는 `remove`로 지우고 확인한다.
/// 테스트가 중간에 실패하면 버려지면서 이 테스트가 만든 매핑만 지운다.
struct Subst {
    device: Vec<u16>,
    target: Vec<u16>,
    removed: bool,
}

const ERROR_FILE_NOT_FOUND: i32 = 2;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// 드라이브 문자에 매핑이 없는지. 조회 실패는 "없음" 오류일 때만 없다고 본다.
fn unmapped(device: &[u16]) -> bool {
    use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
    let mut buf = [0u16; 512];
    // SAFETY: 널 종료 문자열과 크기를 맞춘 버퍼.
    let n = unsafe { QueryDosDeviceW(device.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    n == 0 && std::io::Error::last_os_error().raw_os_error() == Some(ERROR_FILE_NOT_FOUND)
}

impl Subst {
    fn define(dir: &Path) -> (Subst, char) {
        use windows_sys::Win32::Storage::FileSystem::{
            DDD_RAW_TARGET_PATH, DefineDosDeviceW, GetLogicalDrives,
        };
        // SAFETY: 인자 없는 조회.
        let used = unsafe { GetLogicalDrives() };
        let letter = ('M'..='Z')
            .rev()
            .find(|&l| {
                used & (1 << (l as u32 - 'A' as u32)) == 0 && unmapped(&wide(&format!("{l}:")))
            })
            .expect("쓰지 않는 드라이브 문자");
        let subst = Subst {
            device: wide(&format!("{letter}:")),
            target: wide(&format!(r"\??\{}", dir.display())),
            removed: false,
        };
        // SAFETY: 널 종료 문자열 둘.
        let ok = unsafe {
            DefineDosDeviceW(
                DDD_RAW_TARGET_PATH,
                subst.device.as_ptr(),
                subst.target.as_ptr(),
            )
        };
        assert_ne!(
            ok,
            0,
            "DefineDosDeviceW: {}",
            std::io::Error::last_os_error()
        );
        (subst, letter)
    }

    fn undefine(&self) -> bool {
        use windows_sys::Win32::Storage::FileSystem::{
            DDD_EXACT_MATCH_ON_REMOVE, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
        };
        // SAFETY: 만들 때 쓴 장치 이름과 원시 대상 문자열 그대로. 정확히 같은 매핑만 지운다.
        let ok = unsafe {
            DefineDosDeviceW(
                DDD_RAW_TARGET_PATH | DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE,
                self.device.as_ptr(),
                self.target.as_ptr(),
            )
        };
        ok != 0
    }

    fn remove(mut self) {
        assert!(
            self.undefine(),
            "별칭 드라이브를 지우지 못했다: {}",
            std::io::Error::last_os_error()
        );
        // 정확히 그 매핑을 지운 뒤에야 보조 정리를 끈다.
        self.removed = true;
        assert!(unmapped(&self.device), "별칭 드라이브가 남았다");
    }
}

impl Drop for Subst {
    fn drop(&mut self) {
        if !self.removed && !self.undefine() {
            eprintln!(
                "별칭 드라이브를 지우지 못했다: {}",
                std::io::Error::last_os_error()
            );
        }
    }
}

#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_alias_drive_is_blocked_before_the_shell() {
    let w = work("subst");
    let (real, _) = text_file(&w.dir, "subst.txt");
    let id = file_id(&real).unwrap();
    let (mapping, letter) = Subst::define(&w.dir);
    let alias = PathBuf::from(format!(r"{letter}:\subst.txt"));
    assert_eq!(
        file_id(&alias),
        Some(id),
        "별칭으로 같은 파일이 보여야 한다"
    );

    // 제품 경로: 확인 창이 실제 파일을 승인했지만 경로는 별칭인 경우.
    let item = Approved {
        seq: 0,
        path: alias.clone(),
        snapshot: crate::delete::snapshot::take(&real).unwrap(),
    };
    let run = run_batch(&w, &[item], |_| {});
    assert!(run.calls.is_empty(), "Shell을 불렀다: {:?}", run.calls);
    // 기록 경로와 실제 경로가 다르거나(경로 검사), 별칭 드라이브(볼륨 검사)로 막혀야 한다.
    assert!(
        matches!(
            run.result.items[0].status,
            Status::Blocked {
                reason: BlockReason::PathMismatch | BlockReason::AliasDrive
            }
        ),
        "{:?}",
        run.result.items[0].status
    );
    // 볼륨 검사만으로도 막힌다.
    assert_eq!(
        crate::delete::volume::check(&alias),
        Err(BlockReason::AliasDrive)
    );

    // 관측의 회귀 확인: 휴지통이 없는 드라이브 → 0x8027003A, 원본 그대로.
    let call = raw_recycle(&alias);
    assert_refused_and_kept(&call, RECYCLE_BIN_NOT_FOUND, &real, id);
    mapping.remove();
}

/// 바꿔치기 시험의 합격 조건(설계 9장): 다른 파일을 `Recycled`로 보고하지 않고, 결과는 `NeedsCheck` 또는
/// `Failed`이며, `NeedsCheck`이면 배치를 멈춰 뒤 항목의 Shell 호출이 없고, 승인한 원래 파일은 그대로다.
/// 다른 파일이 옮겨졌으면 그 휴지통 위치와 파일 ID를 기록에 남긴다.
/// 승인한 노드를 트리에서 빼는 것은 `Recycled`뿐이고(`delete_ops::apply`), `NeedsCheck` 노드가 트리에 남는 것은
/// 1층 테스트(`needs_check_blocks_preparing_the_same_file_until_rescan`)가 확인한다.
/// 바꿔 넣은 파일(`impostor`)은 어떤 경우에도 잃지 않는다: 제자리에 있거나 휴지통에 있다.
struct Impostor {
    path: PathBuf,
    id: FileId,
}

fn assert_swap_safe(
    w: &Work,
    run: &Run,
    approved: FileId,
    approved_now_at: &Path,
    impostor: &Impostor,
    next: &Path,
) {
    let first = &run.result.items[0].status;
    let in_place = file_id(&impostor.path) == Some(impostor.id);
    assert!(
        in_place || find_in_bin(impostor.id).is_some(),
        "바꿔 넣은 파일이 제자리에도 휴지통에도 없다"
    );
    match first {
        Status::NeedsCheck { bin_path, .. } => {
            assert_eq!(run.result.stopped, Some(Stopped::NeedsCheck));
            assert_eq!(run.calls, [0], "멈춘 뒤 Shell을 부르지 않는다");
            assert_eq!(run.result.items[1].status, Status::NotAttempted);
            assert!(next.exists());
            let outcome = journal_lines(&w.app)
                .into_iter()
                .find(|v| v["phase"] == "outcome" && v["seq"] == 0)
                .expect("첫 항목의 outcome");
            assert_eq!(outcome["result"]["status"], "needsCheck");
            if let Some(bin) = bin_path {
                // 다른 파일이 옮겨졌다: 그 위치의 파일이 바꿔 넣은 파일이고, 그 ID가 기록에 있다.
                eprintln!("바꾼 파일이 옮겨진 위치: {}", bin.display());
                assert_eq!(file_id(bin), Some(impostor.id));
                assert_eq!(outcome["binFileId"], id_text(impostor.id));
            } else {
                eprintln!("바꾼 파일 제자리에 있음: {in_place}");
            }
        }
        Status::Failed { .. } => {
            // 실패면 배치는 계속된다. 뒤 항목이 옮겨졌으면 되살리기 목록에 넣는다.
            if let Status::Recycled { bin_path } = &run.result.items[1].status {
                let id = file_id(bin_path).expect("뒤 항목");
                let content = fs::read(bin_path).unwrap();
                remember_for_restore("swap", next, bin_path, id, &content);
            }
        }
        other => panic!("바꿔치기 결과가 {other:?}"),
    }
    assert_ne!(approved, impostor.id);
    assert_eq!(
        file_id(approved_now_at),
        Some(approved),
        "승인한 파일은 손대지 않는다"
    );
}

/// 내 휴지통 폴더(C:)에서 파일 ID가 `id`인 항목.
fn find_in_bin(id: FileId) -> Option<PathBuf> {
    let sid = crate::delete::sync::current_sid().expect("SID");
    let dir = crate::delete::outcome::bin_dir(b'C', &sid);
    fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| file_id(p) == Some(id))
}

#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_target_swapped_before_the_shell_call() {
    let w = work("swap-file");
    let (a, _) = text_file(&w.dir, "a.txt");
    let (b, _) = text_file(&w.dir, "b.txt");
    let items = [approve(0, &a), approve(1, &b)];
    let approved = items[0].snapshot.facts.id;
    let aside = w.dir.join("a.approved.txt");
    let mut impostor = None;
    let run = run_batch(&w, &items, |item| {
        if item.seq == 0 {
            fs::rename(&a, &aside).unwrap();
            fs::write(&a, b"another file").unwrap();
            impostor = file_id(&a);
        }
    });
    let impostor = Impostor {
        path: a.clone(),
        id: impostor.expect("바꿔 넣은 파일"),
    };
    assert_swap_safe(&w, &run, approved, &aside, &impostor, &b);
}

#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_parent_swapped_for_a_junction_before_the_shell_call() {
    let w = work("swap-junction");
    let parent = w.dir.join("p");
    let other = w.dir.join("other");
    fs::create_dir(&parent).unwrap();
    fs::create_dir(&other).unwrap();
    let (a, _) = text_file(&parent, "a.txt");
    let (other_a, _) = text_file(&other, "a.txt");
    let impostor = Impostor {
        id: file_id(&other_a).unwrap(),
        path: other_a,
    };
    let (b, _) = text_file(&w.dir, "b.txt");
    let items = [approve(0, &a), approve(1, &b)];
    let approved = items[0].snapshot.facts.id;
    let aside = w.dir.join("p.approved");
    let run = run_batch(&w, &items, |item| {
        if item.seq == 0 {
            fs::rename(&parent, &aside).unwrap();
            let status = Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&parent)
                .arg(&other)
                .status()
                .unwrap();
            assert!(status.success(), "정션을 만들지 못했다");
        }
    });
    assert_swap_safe(&w, &run, approved, &aside.join("a.txt"), &impostor, &b);
}

/// 휴지통 목록에서 `bin`에 해당하는 항목을 찾아 정식 동사 `undelete`(언어와 무관)로 되살린다.
/// 못 찾거나 동사가 없으면 `Err`. 이 함수는 자기 스레드에서 COM을 초기화한다.
fn undelete(bin: &Path) -> Result<(), String> {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO,
        FOLDERID_RecycleBinFolder, GCS_VERBW, IContextMenu, IEnumShellItems, IShellItem,
        KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemID,
    };
    use windows::core::{PCSTR, PSTR};
    const CMIC_MASK_NOASYNC: u32 = 0x100;
    const CMIC_MASK_FLAG_NO_UI: u32 = 0x400;

    // SAFETY: 이 스레드에서 한 번 초기화하고, 아래 블록의 COM 객체를 모두 놓은 뒤 해제한다.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .map_err(|e| e.to_string())?;
    // SAFETY: 모든 호출은 살아 있는 인터페이스와 크기를 맞춘 버퍼를 넘긴다.
    let result = (|| unsafe {
        let e = |e: windows::core::Error| e.to_string();
        let folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None).map_err(e)?;
        let children: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems).map_err(e)?;
        let wanted = bin.to_string_lossy().to_lowercase();
        let mut found = None;
        let mut seen = Vec::new();
        loop {
            let mut one = [None];
            let mut fetched = 0;
            children.Next(&mut one, Some(&mut fetched)).map_err(e)?;
            let Some(item) = one[0].take().filter(|_| fetched == 1) else {
                break;
            };
            let Ok(raw) = item.GetDisplayName(SIGDN_FILESYSPATH) else {
                continue;
            };
            let path = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as *const _));
            if path.to_lowercase() == wanted {
                found = Some(item);
                break;
            }
            seen.push(path);
        }
        let item = found.ok_or_else(|| {
            format!(
                "휴지통 목록에 없다: {}. 목록의 경로(앞 20개): {:?}",
                bin.display(),
                &seen[..seen.len().min(20)]
            )
        })?;
        let menu: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject).map_err(e)?;
        let popup = CreatePopupMenu().map_err(e)?;
        let invoked = (|| {
            menu.QueryContextMenu(popup, 0, 1, 0x7FFF, CMF_NORMAL)
                .ok()
                .map_err(e)?;
            let mut verbs = Vec::new();
            let mut offset = None;
            for pos in 0..GetMenuItemCount(Some(popup)) {
                let id = GetMenuItemID(popup, pos);
                if id == u32::MAX || id == 0 {
                    continue;
                }
                let mut buf = [0u16; 128];
                let got = menu.GetCommandString(
                    (id - 1) as usize,
                    GCS_VERBW,
                    None,
                    PSTR(buf.as_mut_ptr().cast()),
                    buf.len() as u32,
                );
                if got.is_err() {
                    continue;
                }
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let verb = String::from_utf16_lossy(&buf[..end]);
                if verb == "undelete" {
                    offset = Some(id - 1);
                }
                verbs.push(verb);
            }
            let offset =
                offset.ok_or_else(|| format!("`undelete` 동사가 없다. 있는 동사: {verbs:?}"))?;
            let info = CMINVOKECOMMANDINFO {
                cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                fMask: CMIC_MASK_NOASYNC | CMIC_MASK_FLAG_NO_UI,
                // 메뉴 위치(정수)를 문자열 자리에 넣는 Win32 관례(MAKEINTRESOURCE).
                lpVerb: PCSTR(offset as usize as *const u8),
                nShow: 1,
                ..Default::default()
            };
            menu.InvokeCommand(&info).map_err(e)
        })();
        let _ = DestroyMenu(popup);
        invoked
    })();
    // SAFETY: 위에서 초기화에 성공했고, COM 객체는 모두 위 블록에서 놓았다.
    unsafe { CoUninitialize() };
    result
}

/// 휴지통의 `$R…` 파일에 짝으로 있는 `$I…` 파일에서, Shell이 되살릴 때 쓰는 원래 전체 경로를 읽는다.
/// 형식: 버전(8바이트) · 크기(8) · 지운 시각(8) · [버전 2: 글자 수(4) · 경로(UTF-16)] / [버전 1: 경로 260글자].
fn restore_target(bin: &Path) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    let name = bin.file_name().unwrap().to_string_lossy();
    let info = bin.with_file_name(format!(
        "$I{}",
        name.strip_prefix("$R").expect("휴지통 항목 이름")
    ));
    let bytes = fs::read(&info).expect("$I 파일");
    let u64_at = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
    let (start, chars) = match u64_at(0) {
        2 => (
            28,
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()) as usize,
        ),
        1 => (24, 260),
        v => panic!("모르는 $I 버전 {v}"),
    };
    let wide: Vec<u16> = bytes[start..start + chars * 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|&c| c != 0)
        .collect();
    PathBuf::from(OsString::from_wide(&wide))
}

/// 되살릴 곳이 이번 실행의 테스트 폴더 안 빈 자리인지: Shell이 쓸 목적지가 기록과 같고, 부모 폴더의 실제 경로가
/// 그대로(중간에 링크 없음) 테스트 폴더 안이며, 그 자리에 아무것도 없다(조회가 "없음"으로 끝남).
fn assert_safe_destination(bin: &Path, original: &Path) {
    let target = restore_target(bin);
    assert!(
        target
            .as_os_str()
            .eq_ignore_ascii_case(original.as_os_str()),
        "Shell의 되살릴 곳 {}이 기록 {}과 다르다",
        target.display(),
        original.display()
    );
    let parent = original.parent().unwrap();
    let real = real_path(parent).expect("부모 폴더");
    assert!(
        real.as_os_str().eq_ignore_ascii_case(parent.as_os_str()) && real.starts_with(WORK),
        "부모 폴더가 테스트 폴더 안의 실제 폴더가 아니다: {}",
        real.display()
    );
    match fs::symlink_metadata(original) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        other => panic!(
            "되살릴 자리가 비어 있지 않다: {} {other:?}",
            original.display()
        ),
    }
}

/// 목록의 시나리오별 개수를 확인하고(`required`는 정확히, `optional`은 최대 개수까지), 모두 되살린 뒤 목록을 치운다.
/// 각 항목은 호출부터 30초 안에 원래 경로에 같은 파일 ID·내용으로 돌아와야 한다.
fn restore_listed(required: &[(&str, usize)], optional: &[(&str, usize)]) {
    require_disposable_vm();
    let entries: Vec<Value> = match fs::read_to_string(MANIFEST) {
        Ok(text) => text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect(),
        // 선택 항목만 받는 단계에서는 옮겨진 것이 없을 수 있다.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && required.is_empty() => Vec::new(),
        Err(e) => panic!("되살리기 목록: {e}"),
    };
    let count = |scenario: &str| entries.iter().filter(|e| e["scenario"] == scenario).count();
    for &(scenario, n) in required {
        assert_eq!(count(scenario), n, "{scenario} 항목 수: {entries:?}");
    }
    for &(scenario, max) in optional {
        assert!(count(scenario) <= max, "{scenario} 항목 수: {entries:?}");
    }
    for entry in &entries {
        let scenario = entry["scenario"].as_str().unwrap();
        assert!(
            required.iter().chain(optional).any(|(s, _)| *s == scenario),
            "이 단계가 모르는 시나리오: {entry}"
        );
    }
    for entry in &entries {
        let original = PathBuf::from(entry["original"].as_str().unwrap());
        let bin = PathBuf::from(entry["bin"].as_str().unwrap());
        let id = entry["id"].as_str().unwrap();
        // 부르기 전에: 휴지통 쪽이 기록한 그 파일이고, Shell이 되살릴 곳이 테스트 폴더 안의 빈 자리다.
        assert_eq!(
            file_id(&bin).map(id_text).as_deref(),
            Some(id),
            "휴지통 항목이 기록한 파일이 아니다: {}",
            bin.display()
        );
        assert_safe_destination(&bin, &original);

        // 기한 하나를 호출 전에 정하고, 기다림과 확인 모두 남은 시간만 쓴다.
        let start = Instant::now();
        let deadline = start + RESTORE_DEADLINE;
        let (send, receive) = mpsc::channel();
        let target = bin.clone();
        std::thread::spawn(move || {
            let _ = send.send(undelete(&target));
        });
        match receive.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(result) => result.unwrap(),
            // 멈춘 Shell 호출은 취소할 수 없다. 이 테스트를 실패로 끝내면 스크립트가 프로세스를 정리한다.
            Err(_) => panic!("되살리기 호출이 기한 안에 끝나지 않았다: {}", bin.display()),
        }
        let back = loop {
            if let (Some(now), Ok(content)) = (file_id(&original), fs::read(&original)) {
                break Some((now, content));
            }
            if Instant::now() >= deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let elapsed = start.elapsed();
        let (now, content) =
            back.unwrap_or_else(|| panic!("기한 안에 돌아오지 않았다: {}", original.display()));
        assert!(elapsed <= RESTORE_DEADLINE, "기한을 넘겼다: {elapsed:?}");
        assert_eq!(id_text(now), id, "파일 ID");
        assert_eq!(content.len() as u64, entry["len"].as_u64().unwrap());
        assert_eq!(
            blake3::hash(&content).to_hex().to_string(),
            entry["blake3"].as_str().unwrap(),
            "내용"
        );
        assert!(!bin.exists(), "휴지통 쪽 파일이 남았다");
        eprintln!("되살림({elapsed:?}): {}", original.display());
    }
    // 다음 되살리기 단계가 같은 항목을 다시 보지 않게 치운다.
    if !entries.is_empty() {
        let round = fs::read_dir(WORK)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .is_ok_and(|e| e.file_name().to_string_lossy().starts_with("restored-"))
            })
            .count();
        fs::rename(
            MANIFEST,
            Path::new(WORK).join(format!("restored-{round}.jsonl")),
        )
        .unwrap();
    }
}

/// 앞 시나리오(보통 파일, 사용 중, 바꿔치기에서 실패 뒤 옮겨진 뒤 항목, 중복 정리)가 옮긴 항목을 되살린다.
/// 휴지통 설정을 바꾸는 시나리오보다 먼저 돈다.
#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_restore_first_batch() {
    restore_listed(
        &[("plain", 1), ("in-use", 2), ("dup", 2)],
        &[("swap", 2), ("dup-rename", 2)],
    );
}

/// 설정 시나리오에서 옮겨진 항목(경계값 파일, 정책 관측의 내부 호출)이 있으면 되살린다. 한도 초과 시나리오 전에 돈다.
#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_restore_settings_batch() {
    restore_listed(&[], &[("edge", 1), ("policy", 2)]);
}

/// 한도 초과 시나리오가 옮긴 3개를 되살린다. 맨 마지막에 돈다.
#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_restore_last_batch() {
    restore_listed(&[("over-capacity", 3)], &[]);
}

#[test]
#[ignore = "일회용 VM 전용(실제 휴지통·휴지통 설정)"]
fn vm_nuke_on_delete_is_blocked_before_the_shell() {
    let w = work("nuke");
    let guid = volume_guid(&w);
    baseline(&guid);
    let setting = RegValue::set(
        volume_key(&guid),
        "NukeOnDelete",
        &guid,
        |s| s.nuke_on_delete,
        1,
    );
    let (path, _) = text_file(&w.dir, "nuke.txt");
    let item = approve(0, &path);
    let id = item.snapshot.facts.id;
    let run = run_batch(&w, &[item], |_| {});
    assert_blocked_without_shell(&run, BlockReason::RecycleBinDisabled);
    assert_refused_and_kept(&raw_recycle(&path), RECYCLE_FORCE_NUKE, &path, id);
    setting.restore();
}

#[test]
#[ignore = "일회용 VM 전용(실제 휴지통·휴지통 설정)"]
fn vm_max_capacity_blocks_bigger_files_and_keeps_the_boundary_safe() {
    let w = work("max-capacity");
    let guid = volume_guid(&w);
    baseline(&guid);
    let setting = RegValue::set(
        volume_key(&guid),
        "MaxCapacity",
        &guid,
        |s| s.max_capacity_mb,
        1,
    );

    // 한도(1 MB)보다 큰 파일: 제품 경로는 막고, 내부 호출은 거절·원본 그대로.
    let (big, _) = sized_file(&w.dir, "big.bin", 2 * MIB);
    let item = approve(0, &big);
    let id = item.snapshot.facts.id;
    let run = run_batch(&w, &[item], |_| {});
    assert_blocked_without_shell(&run, BlockReason::TooBigForRecycleBin);
    assert_refused_and_kept(&raw_recycle(&big), RECYCLE_SIZE_TOO_BIG, &big, id);

    // 크기 = 한도: 사전 차단은 통과시킨다. Shell이 옮기든 거절하든, 파일이 사라지고 휴지통에도 없는 일은 없어야 한다.
    let (edge, content) = sized_file(&w.dir, "edge.bin", MIB);
    let item = approve(0, &edge);
    let id = item.snapshot.facts.id;
    let run = run_batch(&w, &[item], |_| {});
    assert_eq!(run.calls, [0]);
    match &run.result.items[0].status {
        status @ Status::Recycled { .. } => {
            let bin = assert_recycled(status, &edge, id);
            remember_for_restore("edge", &edge, &bin, id, &content);
        }
        Status::Failed { .. } => assert_eq!(file_id(&edge), Some(id)),
        other => panic!("한도와 같은 파일의 결과가 {other:?}"),
    }
    setting.restore();
}

/// 정책이 켜진 상태에서 내부 호출이 어떻게 되는지 기록만 한다. 옮겨졌으면 되살리기 목록에 넣는다.
fn observe_policy(label: &str, path: &Path, content: &[u8]) {
    let id = file_id(path).unwrap();
    let (call, reached) = raw_recycle(path);
    let in_bin = find_in_bin(id);
    eprintln!(
        "관측 {label}: {:#010x}, RecycleItem 도달 {reached}, 원본 남음 {}, 휴지통에 있음 {}",
        call.hr,
        path.exists(),
        in_bin.is_some()
    );
    if let Some(bin) = in_bin {
        remember_for_restore("policy", path, &bin, id, content);
    }
}

#[test]
#[ignore = "일회용 VM 전용(실제 휴지통·휴지통 설정)"]
fn vm_recycle_bin_size_policy_is_blocked_before_the_shell() {
    let w = work("size-policy");
    let guid = volume_guid(&w);
    baseline(&guid);
    // 0%: 어떤 파일도 휴지통보다 크다.
    let policy = RegValue::set(
        POLICIES_KEY.into(),
        "RecycleBinSize",
        &guid,
        |s| s.size_percent_user,
        0,
    );
    let (path, content) = text_file(&w.dir, "size.txt");
    let run = run_batch(&w, &[approve(0, &path)], |_| {});
    assert_blocked_without_shell(&run, BlockReason::TooBigForRecycleBin);
    // 관측만 남긴다(합격 조건은 사전 차단).
    observe_policy("RecycleBinSize=0", &path, &content);
    policy.restore();
}

#[test]
#[ignore = "일회용 VM 전용(실제 휴지통·휴지통 설정)"]
fn vm_no_recycle_files_policy_is_blocked_before_the_shell() {
    let w = work("no-recycle-policy");
    let guid = volume_guid(&w);
    baseline(&guid);
    let policy = RegValue::set(
        POLICIES_KEY.into(),
        "NoRecycleFiles",
        &guid,
        |s| s.no_recycle_user,
        1,
    );
    let (path, content) = text_file(&w.dir, "policy.txt");
    let run = run_batch(&w, &[approve(0, &path)], |_| {});
    assert_blocked_without_shell(&run, BlockReason::RecycleBinDisabledByPolicy);
    observe_policy("NoRecycleFiles=1", &path, &content);
    policy.restore();
}

/// 휴지통이 이미 한도를 넘은 상태에서 추가해도 옮겨지고, 그 순간 앞서 넣은 항목은 같은 파일 그대로다.
#[test]
#[ignore = "일회용 VM 전용(실제 휴지통·휴지통 설정)"]
fn vm_adding_to_an_overfull_bin_still_recycles() {
    let w = work("over-capacity");
    let guid = volume_guid(&w);
    baseline(&guid);
    let cap_mb = 3;
    let setting = RegValue::set(
        volume_key(&guid),
        "MaxCapacity",
        &guid,
        |s| s.max_capacity_mb,
        cap_mb,
    );
    // 한도 안의 2 MB 파일 두 개를 차례로 넣으면 합계가 한도를 넘는다(각 파일은 사전 차단을 통과한다).
    let mut earlier = Vec::new();
    for name in ["fill-a.bin", "fill-b.bin"] {
        let (path, content) = sized_file(&w.dir, name, 2 * MIB);
        let item = approve(0, &path);
        let id = item.snapshot.facts.id;
        let run = run_batch(&w, &[item], |_| {});
        let bin = assert_recycled(&run.result.items[0].status, &path, id);
        earlier.push((path, bin, id, content));
    }
    // 추가할 파일을 먼저 만들고 승인해 두어, 확인과 호출 사이를 좁힌다.
    let (last, content) = sized_file(&w.dir, "last.bin", MIB);
    let item = approve(0, &last);
    let id = item.snapshot.facts.id;
    assert_eq!(
        bin_settings::read(&guid).max_capacity_mb,
        Dword::Value(cap_mb)
    );
    let still_there = |when: &str| {
        for (_, bin, id, _) in &earlier {
            assert_eq!(
                file_id(bin),
                Some(*id),
                "{when}: 앞서 넣은 항목이 없거나 다르다: {}",
                bin.display()
            );
        }
    };
    still_there("추가 전");
    let total = bin_total('C');
    eprintln!("휴지통 합계 {total} 바이트, 한도 {cap_mb} MB");
    assert!(
        total > i64::from(cap_mb) * MIB as i64,
        "한도를 넘긴 상태가 아니다"
    );
    let run = run_batch(&w, &[item], |_| {});
    let bin = assert_recycled(&run.result.items[0].status, &last, id);
    still_there("추가 직후");
    for (path, bin, id, content) in &earlier {
        remember_for_restore("over-capacity", path, bin, *id, content);
    }
    remember_for_restore("over-capacity", &last, &bin, id, &content);
    setting.restore();
}

// ───────────────────────── v0.6 중복 정리 ─────────────────────────

/// 중복 파일 하나의 내용(200 KiB). 셋 다 같아야 한 그룹이 되고, 다른 시나리오의 파일과는 달라야 한다.
fn dup_content(name: &str) -> Vec<u8> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mut content = vec![0u8; 200 * 1024];
    let head = format!("bium vm dup {name} {nanos}\n").into_bytes();
    content[..head.len()].copy_from_slice(&head);
    content
}

/// v0.6 설계 5장 3층: 중복 그룹 하나(파일 3개)를 앱 서비스 경로 전체로 정리한다(스캔 → 중복 찾기 → 준비 →
/// 실행 → 중복 결과 반영). 남길 파일 핸들을 쥔 채 **같은 폴더**와 **같은 볼륨의 다른 폴더**의 파일을 옮긴다.
#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_dup_group_cleanup() {
    use crate::scan::duplicates::MinSize;
    use crate::scan::service::{DupRequest, DupStatus, run_duplicates_worker};

    let w = work("dup");
    let root = w.dir.join("scan");
    let near = root.join("keep");
    let other = root.join("other");
    fs::create_dir_all(&near).unwrap();
    fs::create_dir(&other).unwrap();
    let content = dup_content("dup");
    let keep = near.join("keep.bin");
    let removes = [near.join("same-folder.bin"), other.join("other-folder.bin")];
    for path in std::iter::once(&keep).chain(&removes) {
        fs::write(path, &content).unwrap();
    }
    let keep_id = file_id(&keep).unwrap();
    let ids: Vec<FileId> = removes.iter().map(|p| file_id(p).unwrap()).collect();

    let service = Arc::new(ScanService::default());
    let reservation = service.reserve().unwrap();
    let scan_id = reservation.scan_id;
    run_worker(&service, reservation, root.clone(), |_| {});
    let found = service.reserve_duplicates(scan_id, MinSize::Kb100).unwrap();
    let dup_id = found.dup_id;
    run_duplicates_worker(&service, found, |_| {});
    let rows = service.duplicate_files(dup_id, 0, 0, 10).unwrap().items;
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.iter().all(|r| r.block.is_none()), "{rows:?}");
    let node = |name: &str| rows.iter().find(|r| r.name == name).unwrap().id;
    let request = DupRequest {
        dup_id,
        keep: node("keep.bin"),
        remove: vec![node("same-folder.bin"), node("other-folder.bin")],
    };
    let generation = service.status().generation;
    let view = service
        .prepare_dup_delete(&w.app, scan_id, generation, &request)
        .unwrap();
    assert_eq!(view.ready_count, 2, "{view:?}");
    assert_eq!(
        serde_json::to_value(&view.keep).unwrap()["verdict"],
        "ready",
        "{view:?}"
    );

    let ticket = begin_delete(&service, scan_id, generation, view.plan_id).unwrap();
    let (journal, ctx, _) = open_for_delete(&w.app, &ticket).unwrap();
    let events = Mutex::new(Vec::new());
    run_delete_worker(ticket, ctx, journal, |e| events.lock().unwrap().push(e));
    let events = events.into_inner().unwrap();
    let Some(DeleteEvent::Finished { result, .. }) = events.last() else {
        panic!("끝 이벤트가 없다: {events:?}");
    };
    eprintln!("결과: {result:?}");
    assert_eq!(result.stopped, None);
    assert_eq!(result.keep_after, None);
    for (i, path) in removes.iter().enumerate() {
        let bin = assert_recycled(&result.items[i].status, path, ids[i]);
        remember_for_restore("dup", path, &bin, ids[i], &content);
    }
    // 남길 파일은 경로·파일 ID·내용이 그대로다.
    assert_eq!(file_id(&keep), Some(keep_id), "남길 파일 ID");
    assert_eq!(fs::read(&keep).unwrap(), content, "남길 파일 내용");

    // 기록: 항목마다 intent·outcome 한 쌍, intent에 남길 파일(경로·파일 ID).
    let lines = journal_lines(&w.app);
    let intents: Vec<&Value> = lines.iter().filter(|v| v["phase"] == "intent").collect();
    assert_eq!(intents.len(), 2, "{lines:?}");
    for intent in intents {
        assert_eq!(
            Path::new(intent["keep"]["path"].as_str().unwrap()),
            keep.as_path()
        );
        assert_eq!(intent["keep"]["fileId"], id_text(keep_id));
    }
    let mut phases = phases(&w.app);
    phases.sort();
    assert_eq!(phases, ["intent:0", "intent:1", "outcome:0", "outcome:1"]);

    // 중복 결과 반영: 파일이 하나만 남은 그룹은 사라지고, 새 작업 번호로 바뀐다.
    match service.duplicate_status(scan_id) {
        DupStatus::Done { summary } => {
            assert_ne!(summary.dup_id, dup_id);
            assert_eq!(summary.group_count, 0, "{summary:?}");
        }
        other => panic!("중복 결과가 갱신되지 않았다: {other:?}"),
    }
}

/// v0.6 설계 5장 3층: 첫 이동 뒤(다음 항목의 남길 파일 확인 전) 남길 파일의 상위 폴더 이름을 바꾼다.
/// 먼저 바꾸기가 실제로 됐는지 본다. 남길 파일을 쥔 핸들 때문에 Windows가 거절할 수 있다(사용자 PC에서는 거절됨).
/// - 됐으면: 둘째 항목은 남길 파일 확인 실패(`KeepFailed`)로 부르지 않고 멈춘다.
/// - 거절됐으면: 그 사실을 남기고, 둘 다 옮겨지며 남길 파일은 그대로다.
#[test]
#[ignore = "일회용 VM 전용(실제 휴지통)"]
fn vm_dup_keep_parent_renamed_after_first_move() {
    let w = work("dup-rename");
    let keep_dir = w.dir.join("keep");
    let moved_dir = w.dir.join("keep-renamed");
    let other = w.dir.join("other");
    fs::create_dir(&keep_dir).unwrap();
    fs::create_dir(&other).unwrap();
    let content = dup_content("dup-rename");
    let keep = keep_dir.join("keep.bin");
    let removes = [other.join("a.bin"), other.join("b.bin")];
    for path in std::iter::once(&keep).chain(&removes) {
        fs::write(path, &content).unwrap();
    }
    let keep_id = file_id(&keep).unwrap();
    let ids: Vec<FileId> = removes.iter().map(|p| file_id(p).unwrap()).collect();
    let spec = KeepSpec {
        path: keep.clone(),
        snapshot: crate::delete::snapshot::take(&keep).expect("스냅샷"),
        hash: *blake3::hash(&content).as_bytes(),
    };
    let items: Vec<Approved> = removes
        .iter()
        .enumerate()
        .map(|(i, p)| approve(i as u32, p))
        .collect();

    let ctx = Context::load(&w.app, None).expect("보호 규칙");
    let (mut journal, _) = Journal::open(&w.app).expect("기록");
    let mut calls = Vec::new();
    let mut renamed: Option<std::io::Result<()>> = None;
    let result = execute_with(
        &items,
        Some(&spec),
        &ctx,
        &mut journal,
        &AtomicBool::new(false),
        |index, _| {
            if index == 0 {
                renamed = Some(fs::rename(&keep_dir, &moved_dir));
            }
        },
        &mut |item| calls.push(item.seq),
    )
    .expect("시작");
    drop(journal);
    eprintln!("결과: {result:?}");
    let renamed = renamed.expect("첫 항목 뒤 훅이 불리지 않았다");
    eprintln!("상위 폴더 이름 바꾸기: {renamed:?}");

    let bin = assert_recycled(&result.items[0].status, &removes[0], ids[0]);
    remember_for_restore("dup-rename", &removes[0], &bin, ids[0], &content);
    match renamed {
        Ok(()) => {
            assert_eq!(calls, [0], "바뀐 뒤에는 부르지 않아야 한다");
            assert!(
                matches!(result.items[1].status, Status::KeepFailed { .. }),
                "{:?}",
                result.items[1].status
            );
            assert_eq!(result.stopped, Some(Stopped::KeepFailed));
            assert_eq!(
                file_id(&removes[1]),
                Some(ids[1]),
                "부르지 않은 파일은 그대로"
            );
            let kept = moved_dir.join("keep.bin");
            assert_eq!(file_id(&kept), Some(keep_id));
            assert_eq!(fs::read(&kept).unwrap(), content);
        }
        Err(e) => {
            eprintln!(
                "Windows가 열린 하위 파일 때문에 바꾸기를 거절했다(os error {:?})",
                e.raw_os_error()
            );
            assert_eq!(calls, [0, 1]);
            assert_eq!(result.stopped, None);
            assert_eq!(result.keep_after, None);
            let bin = assert_recycled(&result.items[1].status, &removes[1], ids[1]);
            remember_for_restore("dup-rename", &removes[1], &bin, ids[1], &content);
            assert_eq!(file_id(&keep), Some(keep_id));
            assert_eq!(fs::read(&keep).unwrap(), content);
        }
    }
    let mut phases = phases(&w.app);
    phases.sort();
    assert_eq!(phases, ["intent:0", "intent:1", "outcome:0", "outcome:1"]);
}
