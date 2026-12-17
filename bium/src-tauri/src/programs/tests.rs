use super::registry::{self, Root, Source};
use super::*;

fn os(s: &str) -> Option<OsString> {
    Some(OsString::from(s))
}

fn named(name: &str) -> RawValues {
    RawValues {
        display_name: os(name),
        uninstall_string: os(r#""C:\Apps\x\uninstall.exe""#),
        ..RawValues::default()
    }
}

fn entry(view: View, key: &str, values: RawValues) -> RawEntry {
    RawEntry {
        view,
        key_name: OsString::from(key),
        values,
    }
}

#[test]
fn listed_needs_a_name_and_skips_components_and_updates() {
    assert!(is_listed(&named("App")));
    assert!(!is_listed(&RawValues::default()));
    assert!(!is_listed(&named("   ")));

    let mut component = named("App");
    component.system_component = Some(1);
    assert!(!is_listed(&component));
    component.system_component = Some(0);
    assert!(is_listed(&component));

    let mut child = named("App");
    child.parent_key_name = os("Office");
    assert!(!is_listed(&child));
    child.parent_key_name = os("  ");
    assert!(is_listed(&child), "빈 부모 이름은 없는 것과 같다");

    for release in [
        "Update",
        "hotfix",
        "Security Update",
        " Update Rollup ",
        "SERVICE PACK",
    ] {
        let mut update = named("KB1");
        update.release_type = os(release);
        assert!(!is_listed(&update), "{release}");
    }
    let mut other = named("App");
    other.release_type = os("Application");
    assert!(is_listed(&other));
}

#[test]
fn install_dates_accept_two_formats_and_real_days_only() {
    let date = |s: &str| install_date(OsStr::new(s));
    assert_eq!(date("20261217"), Some("2026-12-17".into()));
    assert_eq!(date(" 2025-10-26 "), Some("2025-10-26".into()));
    assert_eq!(date("20240229"), Some("2024-02-29".into()));
    assert_eq!(date("20000229"), Some("2000-02-29".into()));
    for bad in [
        "20230229",   // 윤년 아님
        "19000229",   // 100의 배수
        "20261301",   // 13월
        "20261200",   // 0일
        "20260431",   // 4월 31일
        "1722694511", // 유닉스 시각
        "2026/12/17",
        "2026-1-17",
        "",
        "abcdefgh",
        "18991231",
        "가나다라마바사아",
    ] {
        assert_eq!(date(bad), None, "{bad}");
    }
}

#[test]
fn sizes_and_install_locations_are_cleaned() {
    assert_eq!(size_bytes(Some(9601)), Some(9601 * 1024));
    assert_eq!(size_bytes(Some(0)), None);
    assert_eq!(size_bytes(None), None);
    assert_eq!(
        size_bytes(Some(u32::MAX)),
        Some(u64::from(u32::MAX) * 1024),
        "넘치지 않는다"
    );

    let location = |s: &str| install_location(OsStr::new(s));
    assert_eq!(
        location(r#""C:\Users\me\AppData\Local\Bium""#),
        Some(PathBuf::from(r"C:\Users\me\AppData\Local\Bium"))
    );
    assert_eq!(
        location(r"  C:\Program Files\App\ "),
        Some(PathBuf::from(r"C:\Program Files\App\"))
    );
    assert_eq!(location(r#""  ""#), None);
    assert_eq!(location("   "), None);
    assert_eq!(
        location(r#"""#),
        Some(PathBuf::from("\"")),
        "따옴표 하나는 감싼 것이 아니다"
    );
}

#[test]
fn blocks_self_no_remove_and_missing_command() {
    let dir = Path::new(r"C:\Users\me\AppData\Local\Bium");

    // 설치본: HKCU의 `Bium` 키.
    let installed = entry(View::Hkcu, "bium", named("Bium"));
    assert_eq!(block_of(&installed, None), Some(ProgramBlock::SelfApp));
    // 같은 이름이라도 HKLM이면 이름만으로는 자신이 아니다.
    let other = entry(View::Hklm64, "Bium", named("Bium"));
    assert_eq!(block_of(&other, Some(dir)), None);

    // 설치 위치나 제거 명령이 지금 실행 파일의 폴더를 가리키면 자신이다.
    let mut by_location = named("Something");
    by_location.install_location = os(r#""C:\USERS\me\AppData\Local\Bium\""#);
    assert_eq!(
        block_of(&entry(View::Hklm64, "x", by_location), Some(dir)),
        Some(ProgramBlock::SelfApp)
    );
    let mut by_command = named("Something");
    by_command.uninstall_string = os(r#""c:\users\me\appdata\local\bium\uninstall.exe" /S"#);
    assert_eq!(
        block_of(&entry(View::Hklm32, "x", by_command), Some(dir)),
        Some(ProgramBlock::SelfApp)
    );
    // 이름이 겹치는 옆 폴더는 자신이 아니다.
    let mut sibling = named("Something");
    sibling.uninstall_string = os(r"C:\Users\me\AppData\Local\Bium2\uninstall.exe");
    assert_eq!(
        block_of(&entry(View::Hklm64, "x", sibling), Some(dir)),
        None
    );

    let mut no_remove = named("App");
    no_remove.no_remove = Some(1);
    assert_eq!(
        block_of(&entry(View::Hklm64, "x", no_remove), Some(dir)),
        Some(ProgramBlock::NoRemove)
    );

    let mut no_command = named("App");
    no_command.uninstall_string = os("   ");
    assert_eq!(
        block_of(&entry(View::Hklm64, "x", no_command), Some(dir)),
        Some(ProgramBlock::NoUninstallCommand)
    );
    let mut none = named("App");
    none.uninstall_string = None;
    assert_eq!(
        block_of(&entry(View::Hklm64, "x", none), None),
        Some(ProgramBlock::NoUninstallCommand)
    );
}

#[test]
fn rows_are_filtered_sorted_and_numbered() {
    let mut full = named("beta");
    full.publisher = os(" Ow-wL ");
    full.display_version = os("1.0");
    full.install_date = os("20261217");
    full.estimated_size = Some(2);
    full.windows_installer = Some(1);
    let mut hidden = named("hidden");
    hidden.system_component = Some(1);
    let entries = vec![
        entry(View::Hkcu, "b", full),
        entry(View::Hklm64, "h", hidden),
        entry(View::Hklm32, "a2", named("Alpha")),
        entry(View::Hklm64, "a1", named("alpha")),
    ];
    let (kept, rows) = build_rows(entries, None);
    let names: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.view)).collect();
    assert_eq!(
        names,
        [
            ("alpha", View::Hklm64),
            ("Alpha", View::Hklm32),
            ("beta", View::Hkcu)
        ],
        "이름(대소문자 무시) → 뷰 순서, 숨김 제외"
    );
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!(kept.len(), 3);
    assert_eq!(kept[2].key_name, "b", "ID는 보관한 등록의 순번과 같다");

    let beta = &rows[2];
    assert_eq!(beta.publisher.as_deref(), Some("Ow-wL"));
    assert_eq!(beta.version.as_deref(), Some("1.0"));
    assert_eq!(beta.install_date.as_deref(), Some("2026-12-17"));
    assert_eq!(beta.size, Some(2048));
    assert!(beta.msi);
    assert_eq!(beta.block, None);
    assert!(!rows[0].msi);
}

#[test]
fn rows_serialize_in_the_screen_shape() {
    let mut values = named("App");
    values.no_remove = Some(1);
    let (_, rows) = build_rows(vec![entry(View::Hklm32, "k", values)], None);
    let json = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(json["view"], "hklm32");
    assert_eq!(json["block"]["kind"], "noRemove");
    assert_eq!(json["installDate"], serde_json::Value::Null);

    let (_, rows) = build_rows(vec![entry(View::Hkcu, "k", named("App"))], None);
    let json = serde_json::to_value(&rows[0]).unwrap();
    assert!(json.get("block").is_none(), "막힘이 없으면 필드도 없다");
}

/// 테스트 전용 레지스트리 키 `HKCU\Software\BiumTest\<고유 이름>`. 끝나면 이 키만 지운다.
/// 실제 `Uninstall` 키에 쓰기가 닿지 않도록 모든 쓰기·지우기가 이 접두사를 확인한다.
#[cfg(windows)]
struct TestKey {
    path: String,
}

#[cfg(windows)]
impl TestKey {
    const PREFIX: &'static str = r"Software\BiumTest\";

    fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = format!("{}{label}-{}-{nanos}", Self::PREFIX, std::process::id());
        Self { path }
    }

    fn guard(path: &str) {
        assert!(
            path.starts_with(Self::PREFIX) && path.len() > Self::PREFIX.len(),
            "테스트 전용 키가 아니다: {path}"
        );
    }

    fn wide(s: &str) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    /// `<키>\<sub>`를 만들고 값을 쓴다.
    fn set(&self, sub: &str, values: &[(&str, Value)]) {
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE,
            REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
        };
        let path = format!(r"{}\{sub}", self.path);
        Self::guard(&path);
        let wide_path = Self::wide(&path);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: 0으로 끝나는 키 이름, 출력은 지역 변수.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide_path.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, 0, "테스트 키 만들기");
        for (name, value) in values {
            let name = Self::wide(name);
            let (kind, bytes): (u32, Vec<u8>) = match value {
                Value::Sz(units) | Value::ExpandSz(units) => {
                    let kind = if matches!(value, Value::Sz(_)) {
                        REG_SZ
                    } else {
                        REG_EXPAND_SZ
                    };
                    (kind, units.iter().flat_map(|u| u.to_le_bytes()).collect())
                }
                Value::Dword(v) => (REG_DWORD, v.to_le_bytes().to_vec()),
            };
            // SAFETY: 열린 키, 0으로 끝나는 값 이름, 바이트와 그 길이.
            let status = unsafe {
                RegSetValueExW(
                    key,
                    name.as_ptr(),
                    0,
                    kind,
                    bytes.as_ptr(),
                    bytes.len() as u32,
                )
            };
            assert_eq!(status, 0, "테스트 값 쓰기");
        }
        // SAFETY: 위에서 연 키를 한 번만 닫는다.
        unsafe { RegCloseKey(key) };
    }

    /// `<키>\<sub>`와 그 아래를 지운다.
    fn remove(&self, sub: &str) {
        delete_test_tree(&format!(r"{}\{sub}", self.path));
    }

    fn source(&self, view: View, sub: &str) -> Source {
        Source {
            view,
            root: Root::CurrentUser,
            path: format!(r"{}\{sub}", self.path),
        }
    }
}

#[cfg(windows)]
impl Drop for TestKey {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
        Self::guard(&self.path);
        let path = Self::wide(&self.path);
        // SAFETY: 0으로 끝나는 테스트 전용 키 이름(위에서 접두사를 확인).
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr()) };
        // 비어 있으면 `BiumTest` 자체도 지운다. 다른 테스트의 키가 남아 있으면 실패하고 그대로 둔다
        // (`RegDeleteKeyW`는 하위 키가 있는 키를 지우지 않는다).
        let parent = Self::wide(Self::PREFIX.trim_end_matches('\\'));
        // SAFETY: 0으로 끝나는 테스트 전용 키 이름.
        unsafe {
            windows_sys::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, parent.as_ptr())
        };
    }
}

#[cfg(windows)]
enum Value {
    /// UTF-16 단위(끝의 0 포함 여부는 테스트가 정한다).
    Sz(Vec<u16>),
    ExpandSz(Vec<u16>),
    Dword(u32),
}

#[cfg(windows)]
fn sz(s: &str) -> Value {
    Value::Sz(s.encode_utf16().chain(Some(0)).collect())
}

#[cfg(windows)]
#[test]
fn reads_test_registry_keys() {
    let key = TestKey::new("read");
    key.set(
        r"Uninstall\{11111111-2222-3333-4444-555555555555}",
        &[
            ("DisplayName", sz("Test App")),
            ("DisplayVersion", sz("2.1")),
            ("Publisher", sz("Bium Test")),
            ("InstallDate", sz("20261217")),
            ("EstimatedSize", Value::Dword(300)),
            ("InstallLocation", sz(r#""C:\Test App""#)),
            (
                "UninstallString",
                sz("MsiExec.exe /X{11111111-2222-3333-4444-555555555555}"),
            ),
            ("WindowsInstaller", Value::Dword(1)),
        ],
    );
    key.set(
        r"Uninstall\Expand",
        &[
            ("DisplayName", sz("Expanded")),
            (
                "UninstallString",
                Value::ExpandSz(
                    "%SystemRoot%\\x.exe"
                        .encode_utf16()
                        .chain(Some(0))
                        .collect(),
                ),
            ),
            // 형식이 다른 값은 없는 것으로 본다.
            ("EstimatedSize", sz("300")),
            ("NoRemove", sz("1")),
        ],
    );
    key.set(
        r"Uninstall\Broken",
        &[
            // 표시용 값은 Windows처럼 첫 NUL까지 쓰고, 실행에 쓸 값은 중간 NUL이면 없는 것으로 본다.
            (
                "DisplayName",
                Value::Sz(vec![b'a' as u16, 0, b'b' as u16, 0]),
            ),
            (
                "UninstallString",
                Value::Sz(vec![b'a' as u16, 0, b'b' as u16, 0]),
            ),
            ("SystemComponent", Value::Dword(1)),
        ],
    );

    let result = registry::read(&[key.source(View::Hklm64, "Uninstall")]);
    assert_eq!(result.skipped, 0);
    assert!(result.unreadable.is_empty());
    assert_eq!(result.entries.len(), 3);
    let find = |name: &str| {
        result
            .entries
            .iter()
            .find(|e| e.key_name == name)
            .unwrap_or_else(|| panic!("{name}"))
    };

    let msi = find("{11111111-2222-3333-4444-555555555555}");
    assert_eq!(msi.view, View::Hklm64);
    assert_eq!(msi.values.display_name, os("Test App"));
    assert_eq!(msi.values.estimated_size, Some(300));
    assert_eq!(msi.values.windows_installer, Some(1));
    assert_eq!(msi.values.install_location, os(r#""C:\Test App""#));
    assert_eq!(msi.values.no_remove, None);

    let expanded = find("Expand");
    let root = std::env::var("SystemRoot").unwrap();
    assert_eq!(
        expanded.values.uninstall_string,
        Some(OsString::from(format!(r"{root}\x.exe"))),
        "REG_EXPAND_SZ는 펼쳐서 읽는다"
    );
    assert_eq!(expanded.values.estimated_size, None);
    assert_eq!(expanded.values.no_remove, None);

    let broken = find("Broken");
    assert_eq!(broken.values.display_name, os("a"));
    assert_eq!(broken.values.uninstall_string, None);
    assert_eq!(broken.values.system_component, Some(1));

    // 서비스까지: 숨김·이름 없음은 빠지고, 세대가 바뀌며, 세대와 ID로 등록을 찾는다.
    let service = ProgramService::default();
    let list = service.list(&[key.source(View::Hkcu, "Uninstall")], None, false);
    assert_eq!(list.generation, 1);
    let names: Vec<_> = list.items.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Expanded", "Test App"]);
    assert_eq!(list.items[1].install_date.as_deref(), Some("2026-12-17"));
    assert_eq!(list.items[1].size, Some(300 * 1024));
    assert_eq!(
        service.entry(1, 1).map(|(e, _)| e.key_name),
        Some(OsString::from("{11111111-2222-3333-4444-555555555555}"))
    );
    let again = service.list(&[key.source(View::Hkcu, "Uninstall")], None, false);
    assert_eq!(again.generation, 2);
    assert_eq!(service.entry(1, 1), None, "지난 세대의 ID는 받지 않는다");
    assert!(service.entry(2, 1).is_some());
    assert_eq!(service.entry(2, 9), None);
}

#[cfg(windows)]
#[test]
fn a_missing_uninstall_key_is_an_empty_list_not_an_error() {
    let key = TestKey::new("missing");
    let result = registry::read(&[key.source(View::Hkcu, "Uninstall")]);
    assert_eq!(result, registry::ReadResult::default());
}

#[test]
#[should_panic(expected = "테스트 전용 키가 아니다")]
#[cfg(windows)]
fn the_test_key_guard_refuses_other_paths() {
    TestKey::guard(r"Software\Microsoft\Windows\CurrentVersion\Uninstall");
}

/// 이 PC의 실제 목록을 읽기만 한다(쓰지 않는다). 내용은 PC마다 다르므로 형태만 본다.
#[cfg(windows)]
#[test]
fn this_pc_list_is_readable() {
    let list = ProgramService::default().list(
        &registry::production_sources(),
        self_dir().as_deref(),
        false,
    );
    assert!(list.unreadable.is_empty(), "{:?}", list.unreadable);
    assert!(list.items.iter().all(|r| !r.name.trim().is_empty()));
}

// ---------- ② 명령 해석·MSI 조건·실행 계획 ----------

use super::command::{Fallback, check_exe_path, is_guid, msi_code, parse_exe};
use super::plan::{ExeFacts, Launch, MsiContext, Plan, Probe};
use crate::delete::fileinfo::FileId;
use std::path::PathBuf;

fn parsed(command: &str) -> Result<(String, String), Fallback> {
    parse_exe(OsStr::new(command)).map(|c| (c.exe.to_string_lossy().into_owned(), c.args))
}

fn ok(exe: &str, args: &str) -> Result<(String, String), Fallback> {
    Ok((exe.to_string(), args.to_string()))
}

#[test]
fn quoted_commands_split_at_the_closing_quote() {
    assert_eq!(
        parsed(r#""C:\Program Files\App\unins000.exe" /SILENT"#),
        ok(r"C:\Program Files\App\unins000.exe", "/SILENT")
    );
    assert_eq!(
        parsed(r#"  "C:\Program Files\App\Uninstall.EXE"   "#),
        ok(r"C:\Program Files\App\Uninstall.EXE", "")
    );
    // 인수는 다시 해석하지 않고 앞 공백만 벗겨 그대로 넘긴다.
    assert_eq!(
        parsed(r#""C:\A\u.exe"  /x "a b" %TEMP% & y"#),
        ok(r"C:\A\u.exe", r#"/x "a b" %TEMP% & y"#)
    );
    assert_eq!(parsed(r#""C:\A\u.exe"#), Err(Fallback::UnclosedQuote));
    assert_eq!(
        parsed(r#""C:\A\u.exe"/S"#),
        Err(Fallback::NoSpaceAfterQuote)
    );
    assert_eq!(parsed(r#""" /S"#), Err(Fallback::BadPath));
}

#[test]
fn unquoted_commands_split_only_at_a_single_exe_boundary() {
    // 공백이 있는 따옴표 없는 경로를 `C:\Program`에서 자르지 않는다.
    assert_eq!(
        parsed(r"C:\Program Files\App\uninstall.exe --remove now"),
        ok(r"C:\Program Files\App\uninstall.exe", "--remove now")
    );
    assert_eq!(parsed(r"C:\A\UNINST.EXE"), ok(r"C:\A\UNINST.EXE", ""));
    // `.exe` 뒤에 글자가 붙은 자리는 경계가 아니다.
    assert_eq!(
        parsed(r"C:\Tools.exed\u.exe /q"),
        ok(r"C:\Tools.exed\u.exe", "/q")
    );
    // 경계가 0개·2개 이상이면 설정 화면.
    assert_eq!(parsed(r"C:\A\uninstall.bat"), Err(Fallback::ExeBoundary));
    assert_eq!(
        parsed("winget uninstall --id X"),
        Err(Fallback::ExeBoundary)
    );
    assert_eq!(parsed(r"C:\A\a.exe C:\B\b.exe"), Err(Fallback::ExeBoundary));
    assert_eq!(
        parsed(r"C:\Program.exe Files\u.exe"),
        Err(Fallback::ExeBoundary)
    );
    assert_eq!(parsed(""), Err(Fallback::Empty));
    assert_eq!(parsed("   "), Err(Fallback::Empty));
}

#[test]
fn exe_paths_must_be_plain_drive_paths_to_exe_files() {
    for bad in [
        r#""\\server\share\u.exe""#,
        r#""u.exe" /x"#,
        r"C:u.exe",
        r#""\\?\C:\A\u.exe""#,
        r#""\\.\C:\A\u.exe""#,
        r#""C:\A\x.txt:evil.exe""#,
        r#""C:\A\..\u.exe""#,
        r#""C:\A\.\u.exe""#,
        r#""C:/A/u.exe""#,
        r#""C:\A \u.exe""#,
    ] {
        assert_eq!(parsed(bad), Err(Fallback::BadPath), "{bad}");
    }
    assert_eq!(parsed(r#""C:\A\uninstall.cmd""#), Err(Fallback::NotExe));
    assert_eq!(parsed(r#""C:\A\uninstall""#), Err(Fallback::NotExe));
    assert_eq!(
        check_exe_path(Path::new(r"C:\Windows\System32\msiexec.exe")),
        Ok(())
    );
}

#[test]
fn proxy_launchers_go_to_settings() {
    for launcher in [
        r"C:\Windows\System32\rundll32.exe shell32.dll,Control_RunDLL x",
        r#""C:\Windows\System32\CMD.EXE" /c del x"#,
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe -File u.ps1",
        r"C:\Program Files\PowerShell\7\pwsh.exe -c x",
        r"C:\Windows\System32\msiexec.exe /x {11111111-2222-3333-4444-555555555555}",
        r"C:\Windows\explorer.exe x",
        r"C:\Windows\System32\mshta.exe x",
    ] {
        assert_eq!(parsed(launcher), Err(Fallback::Launcher), "{launcher}");
    }
    // 이름에 실행기 이름이 들어 있을 뿐인 것은 막지 않는다.
    assert!(parsed(r"C:\A\cmdtool.exe").is_ok());
}

#[cfg(windows)]
#[test]
fn commands_that_are_not_unicode_go_to_settings() {
    use std::os::windows::ffi::OsStringExt;
    let mut units: Vec<u16> = r"C:\A\u".encode_utf16().collect();
    units.push(0xD800);
    units.extend(".exe".encode_utf16());
    assert_eq!(
        parse_exe(&OsString::from_wide(&units)),
        Err(Fallback::NotText)
    );
}

const CODE: &str = "{11111111-2222-3333-4444-555555555555}";
const OTHER: &str = "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}";

fn msi(key: &str, installer: Option<u32>, command: &str) -> Option<Result<String, Fallback>> {
    msi_code(OsStr::new(key), installer, Some(OsStr::new(command)))
}

#[test]
fn guids_are_exactly_braced_hex() {
    assert!(is_guid(CODE));
    assert!(is_guid("{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}"));
    assert!(!is_guid("11111111-2222-3333-4444-555555555555"));
    assert!(!is_guid("{11111111-2222-3333-4444-55555555555G}"));
    assert!(!is_guid("{111111112-222-3333-4444-555555555555}"));
    assert!(!is_guid("{11111111-2222-3333-4444-555555555555} "));
}

#[test]
fn msi_entries_need_a_guid_key_and_a_matching_code() {
    let code = Some(Ok(CODE.to_string()));
    // 제거(/X), 수정 화면(/I), REMOVE=ALL 모두 앱이 만든 `/x`로 바꾸므로 코드만 맞으면 된다.
    assert_eq!(msi(CODE, None, &format!("MsiExec.exe /X{CODE}")), code);
    assert_eq!(msi(CODE, None, &format!("MsiExec.exe /I{CODE}")), code);
    assert_eq!(
        msi(CODE, Some(1), &format!("msiexec /i {CODE} REMOVE=ALL")),
        code
    );
    assert_eq!(msi(CODE, None, &format!("MsiExec.exe/X{CODE}")), code);
    assert_eq!(
        msi(
            CODE,
            None,
            &format!(r#""C:\Windows\System32\msiexec.exe" /x{CODE}"#)
        ),
        code
    );
    // `WindowsInstaller=1`이면 명령이 exe여도 MSI로 처리한다(키 이름의 코드를 쓴다).
    assert_eq!(msi(CODE, Some(1), r#""C:\A\setup.exe" /uninstall"#), code);
    // 코드는 대문자로 맞춘다.
    assert_eq!(
        msi(&CODE.to_lowercase(), Some(1), "x"),
        Some(Ok(CODE.to_string()))
    );
    assert_eq!(
        msi("App", Some(1), &format!("MsiExec.exe /X{CODE}")),
        Some(Err(Fallback::MsiKeyNotGuid))
    );
    assert_eq!(
        msi(CODE, None, &format!("MsiExec.exe /X{OTHER}")),
        Some(Err(Fallback::MsiCodeMismatch))
    );
    assert_eq!(
        msi(CODE, None, &format!("MsiExec.exe /X{CODE} /X{OTHER}")),
        Some(Err(Fallback::MsiCodeMismatch))
    );
    // MSI가 아니면 일반 실행 파일로 해석한다.
    assert_eq!(msi(CODE, None, r#""C:\A\unins000.exe""#), None);
    assert_eq!(msi(CODE, Some(0), r"C:\A\msiexecutor.exe"), None);
    assert_eq!(
        msi_code(OsStr::new(CODE), Some(1), None),
        Some(Ok(CODE.to_string()))
    );
}

/// 운영체제 대신 정해진 답을 주는 `Probe`.
struct FakeProbe {
    exe: Result<ExeFacts, Fallback>,
    msi: Result<Vec<MsiContext>, ()>,
    system_dir: Option<PathBuf>,
}

const FACTS: ExeFacts = ExeFacts {
    id: FileId {
        volume: 7,
        id: [3; 16],
    },
    size: 1234,
    last_write: 10,
    change_time: 11,
};

impl FakeProbe {
    fn good() -> Self {
        FakeProbe {
            exe: Ok(FACTS),
            msi: Ok(vec![MsiContext::Machine]),
            system_dir: Some(PathBuf::from(r"C:\Windows\System32")),
        }
    }
}

impl Probe for FakeProbe {
    fn exe_file(&self, _path: &Path) -> Result<ExeFacts, Fallback> {
        self.exe
    }
    fn msi_contexts(&self, _product_code: &str) -> Result<Vec<MsiContext>, ()> {
        self.msi.clone()
    }
    fn system_dir(&self) -> Option<PathBuf> {
        self.system_dir.clone()
    }
    fn current_sid(&self) -> Option<OsString> {
        os("S-1-5-21-1")
    }
}

fn exe_entry(view: View) -> RawEntry {
    let mut values = named("App");
    values.uninstall_string = os(r#""C:\Program Files\App\unins000.exe" /x"#);
    values.publisher = os("Maker");
    values.install_location = os(r#" "C:\Program Files\App\" "#);
    entry(view, "App_is1", values)
}

fn msi_entry(view: View) -> RawEntry {
    let mut values = named("Msi App");
    values.uninstall_string = os(&format!("MsiExec.exe /I{CODE}"));
    values.windows_installer = Some(1);
    entry(view, CODE, values)
}

#[test]
fn exe_plans_launch_by_registration_view() {
    let probe = FakeProbe::good();
    let plan = plan::build(&exe_entry(View::Hklm32), &probe).unwrap();
    assert_eq!(plan.launch, Launch::Shell);
    assert_eq!(
        plan.exe,
        PathBuf::from(r"C:\Program Files\App\unins000.exe")
    );
    assert_eq!(plan.args, "/x");
    assert_eq!(plan.exe_facts, FACTS);
    assert_eq!(plan.msi, None);
    assert_eq!(plan.sid, None);

    let plan = plan::build(&exe_entry(View::Hkcu), &probe).unwrap();
    assert_eq!(plan.launch, Launch::CurrentUser);
    assert_eq!(plan.sid, os("S-1-5-21-1"));

    let view = plan::PlanView::new("t".into(), &plan);
    assert_eq!(view.name, "App");
    assert_eq!(view.publisher.as_deref(), Some("Maker"));
    assert_eq!(
        view.install_location.as_deref(),
        Some(r"C:\Program Files\App\")
    );
    assert!(!view.may_elevate);
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(json["exe"], r"C:\Program Files\App\unins000.exe");
    assert_eq!(json["mayElevate"], false);
    assert_eq!(json["view"], "hkcu");

    // 파일 확인 실패는 그 이유로 설정 화면.
    let probe = FakeProbe {
        exe: Err(Fallback::PathMismatch),
        ..FakeProbe::good()
    };
    assert_eq!(
        plan::build(&exe_entry(View::Hklm64), &probe),
        Err(Fallback::PathMismatch)
    );
    let mut winget = exe_entry(View::Hkcu);
    winget.values.uninstall_string = os("winget uninstall --id X");
    assert_eq!(
        plan::build(&winget, &FakeProbe::good()),
        Err(Fallback::ExeBoundary)
    );
}

#[test]
fn msi_plans_run_the_system_msiexec_with_an_app_built_command() {
    let plan = plan::build(&msi_entry(View::Hklm64), &FakeProbe::good()).unwrap();
    assert_eq!(plan.exe, PathBuf::from(r"C:\Windows\System32\msiexec.exe"));
    assert_eq!(plan.args, format!("/x {CODE} /norestart"));
    assert_eq!(plan.launch, Launch::Shell);
    let msi = plan.msi.clone().unwrap();
    assert_eq!(
        (msi.product_code.as_str(), msi.context),
        (CODE, MsiContext::Machine)
    );
    let view = plan::PlanView::new("t".into(), &plan);
    assert_eq!(view.product_code.as_deref(), Some(CODE));
    assert!(view.may_elevate);

    let with = |msi: Result<Vec<MsiContext>, ()>| FakeProbe {
        msi,
        ..FakeProbe::good()
    };
    let build = |view: View, probe: &FakeProbe| plan::build(&msi_entry(view), probe).map(|p| p.msi);
    assert_eq!(
        build(View::Hklm64, &with(Ok(vec![]))),
        Err(Fallback::MsiNotInstalled)
    );
    assert_eq!(
        build(
            View::Hklm64,
            &with(Ok(vec![MsiContext::Machine, MsiContext::UserUnmanaged]))
        ),
        Err(Fallback::MsiContextMismatch)
    );
    assert_eq!(
        build(View::Hkcu, &with(Ok(vec![MsiContext::Machine]))),
        Err(Fallback::MsiContextMismatch)
    );
    assert_eq!(
        build(View::Hklm32, &with(Ok(vec![MsiContext::UserManaged]))),
        Err(Fallback::MsiContextMismatch)
    );
    assert_eq!(
        build(View::Hklm64, &with(Err(()))),
        Err(Fallback::MsiCheckFailed)
    );
    let user = build(View::Hkcu, &with(Ok(vec![MsiContext::UserUnmanaged])))
        .unwrap()
        .unwrap();
    assert_eq!(user.context, MsiContext::UserUnmanaged);

    let no_dir = FakeProbe {
        system_dir: None,
        ..FakeProbe::good()
    };
    assert_eq!(
        build(View::Hklm64, &no_dir),
        Err(Fallback::MsiexecCheckFailed)
    );
    let bad_file = FakeProbe {
        exe: Err(Fallback::FileMissing),
        ..FakeProbe::good()
    };
    assert_eq!(
        build(View::Hklm64, &bad_file),
        Err(Fallback::MsiexecCheckFailed)
    );
}

#[test]
fn prepared_results_serialize_for_the_screen() {
    let json = |p: &Prepared| serde_json::to_value(p).unwrap();
    assert_eq!(
        json(&Prepared::Stale),
        serde_json::json!({ "kind": "stale" })
    );
    assert_eq!(
        json(&Prepared::Elevated),
        serde_json::json!({ "kind": "elevated" })
    );
    assert_eq!(
        json(&Prepared::Fallback {
            reason: Fallback::MsiNotInstalled
        }),
        serde_json::json!({ "kind": "fallback", "reason": { "kind": "msiNotInstalled" } })
    );
    assert_eq!(
        json(&Prepared::Blocked {
            block: ProgramBlock::NoRemove
        }),
        serde_json::json!({ "kind": "blocked", "block": { "kind": "noRemove" } })
    );
    let plan = plan::build(&exe_entry(View::Hklm64), &FakeProbe::good()).unwrap();
    let value = json(&Prepared::Plan(plan::PlanView::new("tok".into(), &plan)));
    assert_eq!(value["kind"], "plan");
    assert_eq!(value["token"], "tok");
    assert_eq!(value["args"], "/x");
}

#[cfg(windows)]
fn plan_token(prepared: Result<Prepared, ProgramError>) -> String {
    match prepared {
        Ok(Prepared::Plan(view)) => view.token,
        other => panic!("계획이 아니다: {other:?}"),
    }
}

#[cfg(windows)]
#[test]
fn plans_are_prepared_from_a_fresh_read_and_taken_once() {
    let key = TestKey::new("prepare");
    key.set(
        r"Uninstall\App_is1",
        &[
            ("DisplayName", sz("App")),
            (
                "UninstallString",
                sz(r#""C:\Program Files\App\unins000.exe" /x"#),
            ),
        ],
    );
    key.set(
        r"Uninstall\Locked",
        &[
            ("DisplayName", sz("Locked")),
            ("UninstallString", sz(r#""C:\A\u.exe""#)),
            ("NoRemove", Value::Dword(1)),
        ],
    );
    key.set(
        r"Uninstall\Winget",
        &[
            ("DisplayName", sz("Winget")),
            ("UninstallString", sz("winget uninstall --id X")),
        ],
    );
    let sources = [key.source(View::Hkcu, "Uninstall")];
    let probe = FakeProbe::good();
    let service = ProgramService::default();
    let list = service.list(&sources, None, false);
    let names: Vec<_> = list.items.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["App", "Locked", "Winget"]);
    let prepare = |generation: u64, id: u32, window: &str| {
        service.prepare(generation, id, window, &probe, None, false)
    };

    // 막는 항목과 해석 실패는 계획을 만들지 않는다.
    assert_eq!(
        prepare(1, 1, "main"),
        Ok(Prepared::Blocked {
            block: ProgramBlock::NoRemove
        })
    );
    assert_eq!(
        prepare(1, 2, "main"),
        Ok(Prepared::Fallback {
            reason: Fallback::ExeBoundary
        })
    );
    // 관리자 권한이면 무엇도 준비하지 않는다.
    assert_eq!(
        service.prepare(1, 0, "main", &probe, None, true),
        Ok(Prepared::Elevated)
    );
    // 지난 세대, 없는 ID.
    assert_eq!(prepare(0, 0, "main"), Ok(Prepared::Stale));
    assert_eq!(prepare(1, 9, "main"), Ok(Prepared::Stale));

    // 계획은 토큰·창이 맞을 때 한 번만 꺼낸다. 틀린 시도는 보관한 계획을 건드리지 않는다.
    let token = plan_token(prepare(1, 0, "main"));
    assert_eq!(token.len(), 32);
    assert!(service.take_plan("wrong", "main").is_none());
    assert!(service.take_plan(&token, "other").is_none());
    let plan: Plan = service.take_plan(&token, "main").expect("계획");
    assert_eq!(plan.key_name, OsString::from("App_is1"));
    assert_eq!(plan.launch, Launch::CurrentUser);
    assert!(
        service.take_plan(&token, "main").is_none(),
        "두 번째는 없다"
    );

    // 새 계획은 이전 계획을 버린다.
    let first = plan_token(prepare(1, 0, "main"));
    let second = plan_token(prepare(1, 0, "main"));
    assert_ne!(first, second);
    assert!(service.take_plan(&first, "main").is_none());
    assert!(service.take_plan(&second, "main").is_some());

    // 목록을 새로 불러오면 보관한 계획은 쓸 수 없다.
    let token = plan_token(prepare(1, 0, "main"));
    service.list(&sources, None, false);
    assert!(service.take_plan(&token, "main").is_none());

    // 목록 뒤에 등록이 바뀌면(표시 값 하나라도) 다시 불러오게 한다.
    key.set(r"Uninstall\App_is1", &[("DisplayVersion", sz("2.0"))]);
    assert_eq!(prepare(2, 0, "main"), Ok(Prepared::Stale));
    service.list(&sources, None, false);
    assert!(matches!(prepare(3, 0, "main"), Ok(Prepared::Plan(_))));

    // 등록이 없어져도 다시 불러오게 한다.
    drop(key);
    assert_eq!(prepare(3, 0, "main"), Ok(Prepared::Stale));
}

/// 이 PC의 실제 등록 전부에 대해 준비만 해 본다(읽기와 파일 열기만, 실행하지 않음). MSI 조회와 파일 확인이
/// 실제 Windows에서 동작하는지 본다. 결과 분포는 `--nocapture`로 볼 수 있다.
#[cfg(windows)]
#[test]
fn this_pc_entries_can_be_prepared_without_running_anything() {
    use super::plan::SystemProbe;
    let probe = SystemProbe;
    let msiexec = probe.system_dir().expect("시스템 폴더").join("msiexec.exe");
    assert!(probe.exe_file(&msiexec).is_ok(), "msiexec 확인");
    let me = std::env::current_exe().unwrap();
    assert!(probe.exe_file(&me).is_ok() || cfg!(not(target_os = "windows")));
    assert_eq!(
        probe.exe_file(&me.with_file_name("no-such-file.exe")),
        Err(Fallback::FileMissing)
    );
    assert_eq!(
        probe.exe_file(me.parent().unwrap()),
        Err(Fallback::NotPlainFile)
    );

    let service = ProgramService::default();
    let list = service.list(
        &registry::production_sources(),
        self_dir().as_deref(),
        false,
    );
    let mut tally = std::collections::BTreeMap::<String, u32>::new();
    let mut msi_plans = 0;
    for row in &list.items {
        let result = service
            .prepare(
                list.generation,
                row.id,
                "main",
                &probe,
                self_dir().as_deref(),
                false,
            )
            .unwrap();
        let label = match &result {
            Prepared::Plan(view) => {
                if view.product_code.is_some() {
                    msi_plans += 1;
                }
                "plan".to_string()
            }
            other => format!("{other:?}"),
        };
        *tally.entry(label).or_default() += 1;
    }
    println!("{tally:#?}");
    assert!(tally.get("plan").copied().unwrap_or(0) > 0, "{tally:?}");
    // MSI로 설치된 프로그램이 하나라도 있으면 그중 일부는 MSI 계획이 돼야 한다(조회 규칙 확인).
    if list.items.iter().any(|r| r.msi && r.view != View::Hkcu) {
        assert!(msi_plans > 0, "{tally:?}");
    }
    assert!(
        !tally.keys().any(|k| k.contains("MsiCheckFailed")),
        "{tally:?}"
    );
}

// ───────────── ③ 실행·대기·판정·기록 ─────────────

use super::job::{self, RunError, UninstallEvent};
use super::journal::{self as uninstall_journal, Journal};
use super::outcome::{
    Children, JobResult, MsiState, NotStartedReason, Observation, Outcome, RegState, Verdict,
    judge, recheck,
};
use std::sync::Arc;

fn seen(registry: RegState, msi: Option<MsiState>) -> Observation {
    Observation { registry, msi }
}

fn exited(code: u32) -> JobResult {
    JobResult::Exited {
        code: Some(code),
        children: Children::Finished,
    }
}

fn exited_with(code: Option<u32>, children: Children) -> JobResult {
    JobResult::Exited { code, children }
}

#[test]
fn verdicts_follow_the_design_table() {
    let gone = seen(RegState::Absent, None);
    let here = seen(RegState::Present, None);
    let not_started = JobResult::NotStarted {
        reason: NotStartedReason::ExeChanged,
        code: None,
    };
    // 일반 실행 파일: 종료 코드는 판정에 쓰지 않는다. 키가 사라져야 제거됨.
    assert_eq!(judge(false, &exited(0), &gone), Verdict::Removed);
    assert_eq!(judge(false, &exited(5), &gone), Verdict::Removed);
    assert_eq!(judge(false, &exited(0), &here), Verdict::NotConfirmed);
    assert_eq!(
        judge(false, &exited(0), &seen(RegState::Changed, None)),
        Verdict::NotConfirmed
    );
    assert_eq!(
        judge(false, &exited(0), &seen(RegState::Unknown, None)),
        Verdict::NotConfirmed,
        "읽기 오류는 없음으로 치지 않는다"
    );
    // 호출하지 못함·UAC 거절은 키가 사라져도 덮지 않는다.
    assert_eq!(judge(false, &not_started, &gone), Verdict::Failed);
    assert_eq!(
        judge(false, &JobResult::ElevationDeclined, &gone),
        Verdict::Cancelled
    );
    // 끝났는지 모르거나 추적 범위가 끝나지 않았으면 확정하지 않는다.
    for unsure in [
        JobResult::NoHandle,
        JobResult::WaitFailed,
        exited_with(Some(0), Children::NotWaited),
        exited_with(Some(0), Children::Unknown),
    ] {
        assert_eq!(judge(false, &unsure, &gone), Verdict::NotConfirmed);
    }

    // MSI: 종료 코드와 제품 상태를 함께 본다.
    let msi_gone = seen(RegState::Absent, Some(MsiState::NotInstalled));
    assert_eq!(judge(true, &exited(0), &msi_gone), Verdict::Removed);
    assert_eq!(
        judge(
            true,
            &exited(0),
            &seen(RegState::Absent, Some(MsiState::Installed))
        ),
        Verdict::NotConfirmed
    );
    assert_eq!(
        judge(
            true,
            &exited(0),
            &seen(RegState::Absent, Some(MsiState::Unknown))
        ),
        Verdict::NotConfirmed
    );
    assert_eq!(
        judge(true, &exited(3010), &msi_gone),
        Verdict::RebootPending
    );
    assert_eq!(
        judge(true, &exited(1641), &msi_gone),
        Verdict::RebootPending
    );
    assert_eq!(judge(true, &exited(1602), &msi_gone), Verdict::Cancelled);
    assert_eq!(judge(true, &exited(1618), &msi_gone), Verdict::Failed);
    assert_eq!(judge(true, &exited(1603), &msi_gone), Verdict::Failed);
    assert_eq!(
        judge(true, &exited_with(None, Children::Finished), &msi_gone),
        Verdict::NotConfirmed
    );
    // 자식을 끝까지 기다리지 않았어도 이미 얻은 MSI 종료 코드는 판정에 쓴다.
    for children in [Children::NotWaited, Children::Unknown] {
        let code = |c| exited_with(Some(c), children);
        assert_eq!(judge(true, &code(1602), &msi_gone), Verdict::Cancelled);
        assert_eq!(judge(true, &code(3010), &msi_gone), Verdict::RebootPending);
        assert_eq!(judge(true, &code(1618), &msi_gone), Verdict::Failed);
        assert_eq!(judge(true, &code(0), &msi_gone), Verdict::NotConfirmed);
    }
}

#[test]
fn recheck_only_promotes_with_the_missing_evidence() {
    let gone = seen(RegState::Absent, None);
    let here = seen(RegState::Present, None);
    let done = Children::Finished;
    // 취소·실패·다시 시작 필요·제거됨은 바꾸지 않는다.
    assert_eq!(
        recheck(
            Verdict::Cancelled,
            false,
            &JobResult::ElevationDeclined,
            done,
            &gone
        ),
        Verdict::Cancelled
    );
    assert_eq!(
        recheck(Verdict::Failed, true, &exited(1603), done, &gone),
        Verdict::Failed
    );
    let msi_gone = seen(RegState::Absent, Some(MsiState::NotInstalled));
    assert_eq!(
        recheck(Verdict::RebootPending, true, &exited(3010), done, &msi_gone),
        Verdict::RebootPending,
        "다시 시작이 빠진 증거다"
    );
    assert_eq!(
        recheck(Verdict::Removed, false, &exited(0), done, &here),
        Verdict::Removed
    );
    // 확인 필요 → 프로세스가 끝난 것을 봤고 등록이 사라졌으면 제거됨.
    assert_eq!(
        recheck(Verdict::NotConfirmed, false, &exited(0), done, &here),
        Verdict::NotConfirmed
    );
    assert_eq!(
        recheck(Verdict::NotConfirmed, false, &exited(0), done, &gone),
        Verdict::Removed
    );
    // 기다리지 않았던 자식은 지금 끝났을 때만.
    let not_waited = exited_with(Some(0), Children::NotWaited);
    assert_eq!(
        recheck(
            Verdict::NotConfirmed,
            false,
            &not_waited,
            Children::NotWaited,
            &gone
        ),
        Verdict::NotConfirmed
    );
    assert_eq!(
        recheck(
            Verdict::NotConfirmed,
            false,
            &not_waited,
            Children::Finished,
            &gone
        ),
        Verdict::Removed
    );
    // 프로세스가 끝난 것을 보지 못한 결과는 클릭만으로 올리지 않는다.
    for unseen in [JobResult::NoHandle, JobResult::WaitFailed] {
        assert_eq!(
            recheck(Verdict::NotConfirmed, false, &unseen, done, &gone),
            Verdict::NotConfirmed
        );
    }
    assert_eq!(
        recheck(
            Verdict::NotConfirmed,
            true,
            &exited_with(None, done),
            done,
            &msi_gone
        ),
        Verdict::NotConfirmed,
        "MSI 종료 코드를 모르면 올리지 않는다"
    );
    // MSI는 제품도 설치 안 됨이어야 한다.
    assert_eq!(
        recheck(
            Verdict::NotConfirmed,
            true,
            &exited(0),
            done,
            &seen(RegState::Absent, Some(MsiState::Installed))
        ),
        Verdict::NotConfirmed
    );
    assert_eq!(
        recheck(Verdict::NotConfirmed, true, &exited(0), done, &msi_gone),
        Verdict::Removed
    );
}

#[test]
fn outcomes_serialize_for_the_screen() {
    let outcome = Outcome {
        verdict: Verdict::NotConfirmed,
        result: exited_with(Some(0), Children::NotWaited),
        observation: seen(RegState::Present, None),
    };
    assert_eq!(
        serde_json::to_value(outcome).unwrap(),
        serde_json::json!({
            "verdict": "notConfirmed",
            "result": { "kind": "exited", "code": 0, "children": "notWaited" },
            "observation": { "registry": "present" },
        })
    );
    let not_started = JobResult::NotStarted {
        reason: NotStartedReason::ElevationRequired,
        code: Some(740),
    };
    assert_eq!(
        serde_json::to_value(not_started).unwrap(),
        serde_json::json!({ "kind": "notStarted", "reason": "elevationRequired", "code": 740 })
    );
    assert_eq!(
        serde_json::to_value(RunError::JournalBusy).unwrap(),
        serde_json::json!({ "kind": "journalBusy" })
    );
}

fn log_lines(dir: &Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join(uninstall_journal::LOG_FILE)).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str(line).expect("한 줄에 JSON 하나"))
        .collect()
}

fn phases(lines: &[serde_json::Value]) -> Vec<&str> {
    lines.iter().map(|l| l["phase"].as_str().unwrap()).collect()
}

#[test]
fn the_journal_marks_jobs_without_a_verdict_as_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    let calls = std::cell::Cell::new(0);
    let mut observe = |_: &serde_json::Value| -> &'static str {
        calls.set(calls.get() + 1);
        "absent"
    };
    {
        let (mut journal, recovered) = Journal::open(dir.path(), &mut observe).unwrap();
        assert_eq!(recovered, 0);
        // 호출 전에 꺼짐: invoked 없음.
        journal
            .intent("a", serde_json::json!({ "view": "hkcu", "keyName": "A" }))
            .unwrap();
        // 호출 뒤 판정 전에 꺼짐.
        journal
            .intent("b", serde_json::json!({ "view": "hkcu", "keyName": "B" }))
            .unwrap();
        journal
            .invoked("b", true, serde_json::json!({ "pid": 1 }))
            .unwrap();
        // 호출하지 않음(started:false) 뒤 판정 전에 꺼짐.
        journal.intent("c", serde_json::json!({})).unwrap();
        journal.invoked("c", false, serde_json::json!({})).unwrap();
        // 끝까지 간 작업.
        journal.intent("d", serde_json::json!({})).unwrap();
        journal.invoked("d", true, serde_json::json!({})).unwrap();
        journal
            .observed("d", serde_json::json!({ "verdict": "removed" }))
            .unwrap();
        // 판정이 빠진 observed는 끝남으로 치지 않는다.
        journal.intent("e", serde_json::json!({})).unwrap();
        journal.observed("e", serde_json::json!({})).unwrap();
        // 다른 비움 창은 잠금 때문에 열지 못한다.
        let mut never = |_: &serde_json::Value| -> &'static str { unreachable!() };
        assert!(matches!(
            Journal::open(dir.path(), &mut never),
            Err(uninstall_journal::OpenError::Busy)
        ));
    }
    let (_, recovered) = Journal::open(dir.path(), &mut observe).unwrap();
    assert_eq!(recovered, 4, "a, b, c, e");
    assert_eq!(calls.get(), 1, "호출한 작업(b)만 등록을 다시 본다");
    let lines = log_lines(dir.path());
    let interrupted: Vec<_> = lines
        .iter()
        .filter(|l| l["phase"] == "interrupted")
        .collect();
    let jobs: Vec<_> = interrupted
        .iter()
        .map(|l| l["job"].as_str().unwrap())
        .collect();
    assert_eq!(jobs, ["a", "b", "c", "e"]);
    assert_eq!(interrupted[0]["invokedStarted"], serde_json::Value::Null);
    assert!(interrupted[0].get("registry").is_none());
    assert_eq!(interrupted[1]["invokedStarted"], true);
    assert_eq!(interrupted[1]["registry"], "absent");
    assert_eq!(interrupted[2]["invokedStarted"], false);
    // 한 번 붙이면 다시 붙이지 않는다(중단된 작업을 다시 실행하거나 판정을 올리지 않는다).
    let mut quiet = |_: &serde_json::Value| -> &'static str { "present" };
    let (_, again) = Journal::open(dir.path(), &mut quiet).unwrap();
    assert_eq!(again, 0);
}

#[test]
fn the_journal_repairs_a_cut_tail_and_refuses_odd_files() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join(uninstall_journal::LOG_FILE);
    std::fs::write(
        &log,
        "{\"phase\":\"intent\",\"job\":\"x\"}\n{\"phase\":\"inv",
    )
    .unwrap();
    let mut observe = |_: &serde_json::Value| -> &'static str { "unknown" };
    let (_, recovered) = Journal::open(dir.path(), &mut observe).unwrap();
    assert_eq!(recovered, 1, "끊긴 줄을 잘라 낸 뒤 x는 판정이 없다");
    let lines = log_lines(dir.path());
    assert_eq!(phases(&lines), ["intent", "repaired", "interrupted"]);
    assert_eq!(lines[1]["removedBytes"], 13);

    // 기록 이름이 폴더면 열지 않는다.
    let odd = tempfile::tempdir().unwrap();
    std::fs::create_dir(odd.path().join(uninstall_journal::LOG_FILE)).unwrap();
    std::fs::write(odd.path().join("x"), "").unwrap();
    assert!(matches!(
        Journal::open(odd.path(), &mut observe),
        Err(uninstall_journal::OpenError::Io { recovered: 0 })
    ));
}

/// 레지스트리 키 하나를 지운다(테스트 전용 접두사만).
#[cfg(windows)]
fn delete_test_tree(path: &str) {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
    TestKey::guard(path);
    let wide = TestKey::wide(path);
    // SAFETY: 0으로 끝나는 테스트 전용 키 이름(위에서 접두사를 확인).
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide.as_ptr()) };
}

const FAKE: &str = "programs::tests::fake_uninstaller";

/// 제거 실행 테스트가 띄우는 **가짜 제거 프로그램**(설계 7장 2층). 테스트 실행 파일을 복사해
/// `<복사본> programs::tests::fake_uninstaller --exact --ignored -q bium-fake:...`로 실행하면 이 함수만 돈다.
/// `bium-fake:` 인수를 차례로 처리한다.
///
/// - `sleep=<ms>`: 기다린다.
/// - `delete=<키>`: 테스트 전용 키(`HKCU\Software\BiumTest\...`)만 지운다.
/// - `spawn`: 남은 인수를 가진 자식(같은 가짜 제거 프로그램)을 띄우고 바로 끝난다.
/// - `exit=<코드>`: 그 코드로 끝난다.
///
/// 인수가 없으면(사람이 `--ignored`로 돌렸을 때) 아무것도 하지 않는다.
#[cfg(windows)]
#[test]
#[ignore = "제거 실행 테스트가 띄우는 가짜 제거 프로그램이다. 직접 실행하지 않는다"]
fn fake_uninstaller() {
    let steps: Vec<String> = std::env::args()
        .filter(|a| a.starts_with("bium-fake:"))
        .collect();
    for (i, step) in steps.iter().enumerate() {
        let step = step.trim_start_matches("bium-fake:");
        let (name, value) = step.split_once('=').unwrap_or((step, ""));
        match name {
            "sleep" => std::thread::sleep(std::time::Duration::from_millis(value.parse().unwrap())),
            // 이 테스트가 등록한 키(`...\Uninstall\App`)만 지운다.
            "delete" => {
                assert!(
                    value.ends_with(r"\Uninstall\App"),
                    "등록 키가 아니다: {value}"
                );
                delete_test_tree(value)
            }
            "spawn" => {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([FAKE, "--exact", "--ignored", "-q"])
                    .args(&steps[i + 1..])
                    .spawn()
                    .expect("자식 띄우기");
                std::process::exit(0);
            }
            "exit" => std::process::exit(value.parse().unwrap()),
            other => panic!("모르는 동작: {other}"),
        }
    }
}

/// 가짜 제거 프로그램 하나를 테스트 키에 등록하고 확인 창까지(토큰 발급) 진행한다.
#[cfg(windows)]
struct Rig {
    key: TestKey,
    /// 가짜 제거 프로그램 복사본이 있는 폴더.
    bin: tempfile::TempDir,
    exe: PathBuf,
    /// 제거 기록 폴더.
    log: tempfile::TempDir,
    sources: Vec<Source>,
    service: Arc<ProgramService>,
    app_key: String,
}

#[cfg(windows)]
impl Rig {
    /// `steps`의 `{key}`는 등록 키 경로로 바꾼다.
    fn new(label: &str, view: View, steps: &[&str]) -> Self {
        let key = TestKey::new(label);
        let bin = tempfile::tempdir().unwrap();
        // 임시 폴더가 8.3 짧은 이름(예: GitHub 러너의 `C:\Users\RUNNER~1\...`)이면 제품의 실제 경로 검사가
        // 막는다(의도된 동작). 그래서 실제 경로로 바꿔 등록한다.
        let exe = crate::delete::policy::real_path(bin.path())
            .expect("임시 폴더의 실제 경로")
            .join("fake-remover.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let app_key = format!(r"{}\Uninstall\App", key.path);
        let mut command = format!(r#""{}" {FAKE} --exact --ignored -q"#, exe.display());
        for step in steps {
            command.push_str(" bium-fake:");
            command.push_str(&step.replace("{key}", &app_key));
        }
        key.set(
            r"Uninstall\App",
            &[
                ("DisplayName", sz("App")),
                ("UninstallString", sz(&command)),
            ],
        );
        let sources = vec![key.source(view, "Uninstall")];
        let service = Arc::new(ProgramService::default());
        let list = service.list(&sources, None, false);
        assert_eq!(list.items.len(), 1);
        Rig {
            key,
            bin,
            exe,
            log: tempfile::tempdir().unwrap(),
            sources,
            service,
            app_key,
        }
    }

    fn token(&self) -> String {
        plan_token(
            self.service
                .prepare(1, 0, "main", &plan::SystemProbe, None, false),
        )
    }

    fn begin(&self, token: &str) -> Result<job::Ticket, RunError> {
        job::begin(&self.service, token, "main", false)
    }

    fn prepare(&self, ticket: &job::Ticket) -> Result<Journal, RunError> {
        job::prepare(
            ticket,
            self.log.path(),
            &plan::SystemProbe,
            None,
            &self.sources,
        )
    }

    /// 토큰 발급부터 판정까지 한 번에. 알림도 모아 돌려준다.
    fn run(&self) -> (Outcome, Vec<UninstallEvent>) {
        let ticket = self.begin(&self.token()).expect("슬롯");
        let journal = self.prepare(&ticket).expect("기록");
        let mut events = Vec::new();
        let outcome = job::run(ticket, journal, &plan::SystemProbe, |e| events.push(e));
        (outcome, events)
    }

    fn registered(&self) -> bool {
        matches!(
            registry::read_key(&self.sources[0], OsStr::new("App")),
            registry::KeyRead::Present(_)
        )
    }

    fn lines(&self) -> Vec<serde_json::Value> {
        log_lines(self.log.path())
    }
}

#[cfg(windows)]
#[test]
fn an_uninstaller_that_removes_its_key_is_removed() {
    let rig = Rig::new("run-removed", View::Hkcu, &["delete={key}"]);
    let (outcome, events) = rig.run();
    assert_eq!(outcome.verdict, Verdict::Removed);
    assert_eq!(outcome.result, exited(0));
    assert_eq!(outcome.observation.registry, RegState::Absent);
    assert!(!rig.registered());
    assert!(matches!(events[0], UninstallEvent::Started { .. }));
    assert!(matches!(events.last(), Some(UninstallEvent::Done { .. })));
    assert!(!rig.service.is_running(), "판정을 기록하면 슬롯을 놓는다");

    // 기록: 호출 전 intent(등록 원문·실행 파일·설치 폴더 증거) → invoked(PID) → observed(판정).
    let lines = rig.lines();
    assert_eq!(phases(&lines), ["intent", "invoked", "observed"]);
    let intent = &lines[0];
    assert_eq!(intent["view"], "hkcu");
    assert_eq!(intent["keyName"], "App");
    assert_eq!(intent["launch"], "currentUser");
    assert_eq!(intent["exe"], rig.exe.to_string_lossy().as_ref());
    assert!(
        intent["values"]["uninstallString"]
            .as_str()
            .unwrap()
            .contains(FAKE)
    );
    assert_eq!(intent["installFolder"]["status"], "empty");
    assert!(intent["exeFileId"].is_string());
    assert!(intent["sid"].is_string(), "HKCU 등록은 SID를 남긴다");
    assert_eq!(lines[1]["started"], true);
    assert!(lines[1]["pid"].as_u64().is_some());
    assert_eq!(
        lines[1]["tracksChildren"], true,
        "작업 개체를 만들고 넣었다"
    );
    assert_eq!(lines[2]["verdict"], "removed");
    assert_eq!(lines[2]["registry"], "absent");
    assert_eq!(lines[2]["recheck"], false);
    let job = lines[0]["job"].as_str().unwrap();
    assert!(lines.iter().all(|l| l["job"] == job));
}

/// 제거 프로그램이 자식을 띄우고 먼저 끝나도(NSIS·Inno의 임시 복사본처럼) 작업 개체로 자식까지 기다린다.
#[cfg(windows)]
#[test]
fn the_job_object_waits_for_spawned_children() {
    let rig = Rig::new(
        "run-child",
        View::Hkcu,
        &["spawn", "sleep=1500", "delete={key}"],
    );
    let (outcome, events) = rig.run();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, UninstallEvent::ChildrenRunning { .. })),
        "첫 프로세스가 끝난 뒤 자식이 남아 있다고 알린다: {events:?}"
    );
    assert_eq!(
        outcome.verdict,
        Verdict::Removed,
        "자식이 키를 지울 때까지 기다렸다"
    );
    assert_eq!(outcome.result, exited(0));
}

/// 기다리지 않고 확인하면 제거 프로그램은 그대로 두고 "확인 필요"로 끝난다.
#[cfg(windows)]
#[test]
fn stop_waiting_leaves_the_result_unconfirmed() {
    let rig = Rig::new(
        "run-stop",
        View::Hkcu,
        &["spawn", "sleep=2000", "delete={key}"],
    );
    let ticket = rig.begin(&rig.token()).unwrap();
    let journal = rig.prepare(&ticket).unwrap();
    let service = Arc::clone(&rig.service);
    let mut job_id = String::new();
    let outcome = job::run(ticket, journal, &plan::SystemProbe, |event| match event {
        UninstallEvent::Started { job } => job_id = job,
        UninstallEvent::ChildrenRunning { job } => {
            assert_eq!(job, job_id);
            assert!(
                !job::stop_waiting(&service, "other"),
                "다른 작업은 멈추지 않는다"
            );
            assert!(job::stop_waiting(&service, &job));
        }
        UninstallEvent::Done { .. } => {}
    });
    assert_eq!(outcome.result, exited_with(Some(0), Children::NotWaited));
    assert_eq!(outcome.verdict, Verdict::NotConfirmed);
    // 자식이 키를 지우고 끝난 뒤 다시 확인하면, 남겨 둔 작업 개체로 자식이 끝난 것을 보고 제거됨으로 바꾼다.
    std::thread::sleep(std::time::Duration::from_millis(3000));
    let after = job::recheck(
        &rig.service,
        &job_id,
        rig.log.path(),
        &plan::SystemProbe,
        &rig.sources,
    )
    .unwrap();
    assert_eq!(after.verdict, Verdict::Removed);
    let last = rig.lines().pop().unwrap();
    assert_eq!(last["childrenNow"], "finished");
}

/// 키가 남으면 "확인 필요". 나중에 사라지면 "다시 확인"이 제거됨으로 바꾸고, 볼 때마다 기록에 한 줄 남긴다.
#[cfg(windows)]
#[test]
fn a_key_left_behind_is_unconfirmed_until_rechecked() {
    let rig = Rig::new("run-left", View::Hkcu, &["exit=7"]);
    let (outcome, _) = rig.run();
    assert_eq!(outcome.result, exited(7));
    assert_eq!(
        outcome.verdict,
        Verdict::NotConfirmed,
        "종료 코드는 판정에 쓰지 않는다"
    );
    let job = rig.lines()[0]["job"].as_str().unwrap().to_string();
    let again = || {
        job::recheck(
            &rig.service,
            &job,
            rig.log.path(),
            &plan::SystemProbe,
            &rig.sources,
        )
    };
    assert_eq!(again().unwrap().verdict, Verdict::NotConfirmed);
    assert!(rig.service.reserve_update());
    assert_eq!(
        again().err(),
        Some(RunError::Busy),
        "업데이트 설치와 겹치지 않는다"
    );
    rig.service.release_update();
    assert_eq!(
        job::recheck(
            &rig.service,
            "other",
            rig.log.path(),
            &plan::SystemProbe,
            &rig.sources
        ),
        Err(RunError::Stale)
    );
    rig.key.remove(r"Uninstall\App");
    let after = again().unwrap();
    assert_eq!(after.verdict, Verdict::Removed);
    assert_eq!(after.result, exited(7), "작업 결과는 바뀌지 않는다");
    let lines = rig.lines();
    assert_eq!(
        phases(&lines),
        ["intent", "invoked", "observed", "observed", "observed"]
    );
    assert_eq!(lines[3]["recheck"], true);
    assert_eq!(lines[4]["verdict"], "removed");
}

/// HKLM 등록은 셸 실행(`ShellExecuteExW`, 동사 open)으로 실행한다. 테스트는 HKCU 아래 테스트 키를 HKLM 뷰로 읽는다.
#[cfg(windows)]
#[test]
fn machine_registrations_launch_through_the_shell() {
    let rig = Rig::new("run-shell", View::Hklm64, &["delete={key}"]);
    let (outcome, _) = rig.run();
    assert_eq!(outcome.verdict, Verdict::Removed);
    assert_eq!(outcome.result, exited(0));
    let lines = rig.lines();
    assert_eq!(lines[0]["launch"], "shell");
    assert_eq!(
        lines[1]["tracksChildren"], false,
        "셸 실행은 받은 핸들만 기다린다"
    );
    assert_eq!(lines[0]["sid"], serde_json::Value::Null);
}

/// 확인 창 뒤 실행 파일이 바뀌면 실행하지 않는다: 준비 전이면 다시 불러오게, intent 뒤 호출 직전이면 `failed`.
#[cfg(windows)]
#[test]
fn a_changed_uninstaller_is_not_run() {
    use std::io::Write;
    let touch = |exe: &Path| {
        let mut file = std::fs::OpenOptions::new().append(true).open(exe).unwrap();
        file.write_all(b"x").unwrap();
    };
    // 확인 창과 실행 사이.
    let rig = Rig::new("run-changed", View::Hkcu, &["delete={key}"]);
    let token = rig.token();
    touch(&rig.exe);
    let ticket = rig.begin(&token).unwrap();
    assert_eq!(rig.prepare(&ticket).err(), Some(RunError::Stale));
    drop(ticket);
    assert!(rig.lines().is_empty(), "intent도 쓰지 않았다");

    // intent를 쓴 뒤 호출 직전.
    let ticket = rig.begin(&rig.token()).unwrap();
    let journal = rig.prepare(&ticket).unwrap();
    touch(&rig.exe);
    let outcome = job::run(ticket, journal, &plan::SystemProbe, |_| {});
    assert_eq!(
        outcome.result,
        JobResult::NotStarted {
            reason: NotStartedReason::ExeChanged,
            code: None
        }
    );
    assert_eq!(outcome.verdict, Verdict::Failed);
    assert!(rig.registered(), "실행하지 않았다");
    let lines = rig.lines();
    assert_eq!(phases(&lines), ["intent", "invoked", "observed"]);
    assert_eq!(lines[1]["started"], false);
    assert_eq!(lines[2]["verdict"], "failed");
}

/// 기록을 쓸 수 없으면 실행하지 않는다(설계 2.3-2).
#[cfg(windows)]
#[test]
fn nothing_runs_without_a_journal() {
    let rig = Rig::new("run-nolog", View::Hkcu, &["delete={key}"]);
    let ticket = rig.begin(&rig.token()).unwrap();
    let file = rig.log.path().join("not-a-folder");
    std::fs::write(&file, "").unwrap();
    assert_eq!(
        job::prepare(&ticket, &file, &plan::SystemProbe, None, &rig.sources).err(),
        Some(RunError::Failed)
    );
    drop(ticket);
    assert!(rig.registered());
    assert!(!rig.service.is_running());
    let _ = &rig.bin;
    let _ = &rig.app_key;
}

/// 슬롯: 한 번에 하나, 업데이트 설치와 겹치지 않음, 관리자 권한이면 거절, 토큰은 한 번만.
#[cfg(windows)]
#[test]
fn one_job_at_a_time_and_never_during_an_update() {
    let rig = Rig::new("run-slot", View::Hkcu, &["delete={key}"]);
    assert_eq!(
        job::begin(&rig.service, &rig.token(), "main", true).err(),
        Some(RunError::Elevated)
    );
    assert_eq!(rig.begin("wrong").err(), Some(RunError::Stale));
    assert!(!rig.service.is_running(), "실패하면 슬롯을 놓는다");

    assert!(
        !rig.service.hold_close(),
        "제거 중이 아니면 닫기를 멈추지 않는다"
    );
    let token = rig.token();
    let ticket = rig.begin(&token).unwrap();
    assert!(rig.service.is_running());
    assert!(
        rig.service.hold_close(),
        "제거 중 첫 닫기는 멈추고 안내한다"
    );
    assert!(!rig.service.hold_close(), "두 번째 닫기는 닫힌다");
    assert_eq!(rig.begin(&rig.token()).err(), Some(RunError::Busy));
    assert!(
        !rig.service.reserve_update(),
        "제거 중에는 업데이트를 미룬다"
    );
    drop(ticket);
    assert!(!rig.service.is_running());
    assert_eq!(
        rig.begin(&token).err(),
        Some(RunError::Stale),
        "토큰은 한 번만"
    );

    assert!(rig.service.reserve_update());
    assert_eq!(rig.begin(&rig.token()).err(), Some(RunError::Busy));
    rig.service.release_update();
    assert!(rig.begin(&rig.token()).is_ok());
}

/// `intent`를 디스크에 쓰지 못하면 실행하지 않는다(설계 2.3-2).
#[cfg(windows)]
#[test]
fn nothing_runs_when_the_intent_cannot_be_written() {
    let rig = Rig::new("run-nointent", View::Hkcu, &["delete={key}"]);
    let ticket = rig.begin(&rig.token()).unwrap();
    uninstall_journal::fail_writes_after(Some(0));
    let prepared = rig.prepare(&ticket);
    uninstall_journal::fail_writes_after(None);
    assert_eq!(prepared.err(), Some(RunError::Failed));
    drop(ticket);
    assert!(rig.registered(), "실행하지 않았다");
    assert!(rig.lines().is_empty());
    assert!(!rig.service.is_running());
}

/// 실행 뒤 기록을 쓰지 못하면 화면에 알리고, 다시 확인하지 않으며, 다음 시작 때 "중단됨"으로 남는다.
#[cfg(windows)]
#[test]
fn a_log_failure_after_launch_is_reported() {
    let rig = Rig::new("run-logfail", View::Hkcu, &["delete={key}"]);
    let ticket = rig.begin(&rig.token()).unwrap();
    let journal = rig.prepare(&ticket).unwrap();
    // intent는 이미 썼다. invoked부터 실패.
    uninstall_journal::fail_writes_after(Some(0));
    let mut done = None;
    let outcome = job::run(ticket, journal, &plan::SystemProbe, |event| {
        if let UninstallEvent::Done {
            job, log_failed, ..
        } = event
        {
            done = Some((job, log_failed));
        }
    });
    uninstall_journal::fail_writes_after(None);
    let (job_id, log_failed) = done.expect("끝 알림");
    assert!(log_failed);
    assert_eq!(outcome.verdict, Verdict::Removed, "판정 자체는 한다");
    assert_eq!(
        job::recheck(
            &rig.service,
            &job_id,
            rig.log.path(),
            &plan::SystemProbe,
            &rig.sources
        )
        .err(),
        Some(RunError::Failed),
        "기록이 온전하지 않은 작업은 다시 확인하지 않는다"
    );
    // 다른 명령(예: 뒤에서 실패한 실행 준비)이 기록을 열며 붙인 "중단됨"도 시작 안내가 가져간다.
    drop(job::open_journal(&rig.service, rig.log.path(), &rig.sources).unwrap());
    let status = job::log_status(&rig.service, rig.log.path(), &rig.sources);
    assert_eq!(status, job::LogStatus::Ready { recovered: 1 });
    assert_eq!(
        job::log_status(&rig.service, rig.log.path(), &rig.sources),
        job::LogStatus::Ready { recovered: 0 },
        "한 번 알린 수는 다시 알리지 않는다"
    );
    let lines = rig.lines();
    assert_eq!(phases(&lines), ["intent", "interrupted"]);
}

/// 복구 중 일부 `interrupted`만 쓰고 실패해도, 이미 쓴 것은 알림 수에 들어간다(다음 열기는 다시 세지 않는다).
#[test]
fn recovered_count_survives_a_partial_recovery_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mut never = |_: &serde_json::Value| -> &'static str {
        unreachable!("호출 전 작업은 관찰하지 않는다")
    };
    {
        let (mut journal, _) = Journal::open(dir.path(), &mut never).unwrap();
        journal.intent("a", serde_json::json!({})).unwrap();
        journal.intent("b", serde_json::json!({})).unwrap();
    }
    let service = ProgramService::default();
    uninstall_journal::fail_writes_after(Some(1));
    let opened = job::open_journal(&service, dir.path(), &[]);
    uninstall_journal::fail_writes_after(None);
    assert_eq!(opened.err(), Some(RunError::Failed));
    assert_eq!(
        job::log_status(&service, dir.path(), &[]),
        job::LogStatus::Ready { recovered: 2 },
        "실패 전에 쓴 1개 + 이번에 쓴 1개"
    );
}
