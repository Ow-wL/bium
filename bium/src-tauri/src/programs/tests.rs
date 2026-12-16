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
    let list = service.list(&[key.source(View::Hkcu, "Uninstall")], None);
    assert_eq!(list.generation, 1);
    let names: Vec<_> = list.items.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Expanded", "Test App"]);
    assert_eq!(list.items[1].install_date.as_deref(), Some("2026-12-17"));
    assert_eq!(list.items[1].size, Some(300 * 1024));
    assert_eq!(
        service.entry(1, 1).map(|e| e.key_name),
        Some(OsString::from("{11111111-2222-3333-4444-555555555555}"))
    );
    let again = service.list(&[key.source(View::Hkcu, "Uninstall")], None);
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
    let list =
        ProgramService::default().list(&registry::production_sources(), self_dir().as_deref());
    assert!(list.unreadable.is_empty(), "{:?}", list.unreadable);
    assert!(list.items.iter().all(|r| !r.name.trim().is_empty()));
}
