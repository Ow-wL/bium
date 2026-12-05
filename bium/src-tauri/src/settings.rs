//! 앱 설정(테마 F-COM-2, 언어 F-COM-1)을 로컬 JSON 파일 하나에 저장한다(F-COM-3).
//!
//! 파일 위치는 `%LOCALAPPDATA%\io.github.ow-wl.bium\settings.json`이다(화면 데이터와 같은 폴더). 설치·업데이트에서는 남고,
//! 사용자가 직접 제거하면서 "앱 데이터 삭제"를 켜 두면 함께 지워진다.
//!
//! 화면이 `localStorage`나 범용 저장 플러그인 대신 이 모듈을 쓰는 이유: 값의 종류를 Rust 타입(enum)으로
//! 정해 두어서, 화면이 잘못된 값이나 모르는 키를 저장할 수 없다.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 화면 테마. JSON에는 `"system"`, `"light"`, `"dark"`로 저장된다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Windows 설정(밝게/어둡게)을 따른다.
    #[default]
    System,
    Light,
    Dark,
}

/// 화면 언어. JSON에는 `"ko"`, `"en"`으로 저장된다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Ko,
    En,
}

/// 저장되는 설정 전체.
///
/// `#[serde(default)]`: 파일에 빠진 항목은 기본값으로 채운다. 나중 버전에서 항목을 늘려도
/// 예전 파일을 그대로 읽을 수 있다. 모르는 항목은 무시한다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub theme: Theme,
    /// `None`이면 사용자가 고른 적이 없다. 화면은 Windows 표시 언어를 쓴다.
    pub language: Option<Language>,
}

/// 설정을 저장하지 못한 이유. JSON 모양: `{ "kind": "writeFailed" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SaveError {
    /// 설정 폴더 위치를 알아내지 못했다.
    NoConfigDir,
    /// 파일을 쓰지 못했다(권한, 디스크 가득 참 등).
    WriteFailed,
}

/// 설정 파일과 메모리의 현재 값을 함께 관리한다. 앱 시작 때 한 번 만들어 Tauri가 공유한다.
pub struct SettingsStore {
    /// `None`이면 설정 폴더를 찾지 못한 것이다. 기본값으로 동작하고 저장만 못 한다.
    path: Option<PathBuf>,
    /// `Mutex`: 여러 명령이 동시에 저장해도 한 번에 하나씩 쓰게 한다.
    current: Mutex<Settings>,
}

impl SettingsStore {
    /// 파일에서 설정을 읽는다. 파일이 없거나 읽지 못하거나 내용이 깨졌으면 기본값으로 시작한다.
    /// 깨진 파일은 여기서 고치지 않는다. 사용자가 설정을 바꿀 때 새 내용으로 덮어쓴다.
    pub fn load(path: Option<PathBuf>) -> Self {
        let current = path.as_deref().map(read_settings).unwrap_or_default();
        Self {
            path,
            current: Mutex::new(current),
        }
    }

    pub fn get(&self) -> Settings {
        self.lock().clone()
    }

    /// 새 설정을 파일에 쓰고, 성공하면 메모리 값도 바꾼다.
    pub fn set(&self, new: Settings) -> Result<(), SaveError> {
        let path = self.path.as_deref().ok_or(SaveError::NoConfigDir)?;
        // 잠금을 쥔 채로 써야 두 저장이 엇갈려 옛 값이 마지막에 남는 일이 없다.
        let mut current = self.lock();
        let json = serde_json::to_vec_pretty(&new).map_err(|_| SaveError::WriteFailed)?;
        write_atomic(path, &json).map_err(|err| {
            eprintln!("설정을 저장하지 못했습니다: {err}");
            SaveError::WriteFailed
        })?;
        *current = new;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Settings> {
        // 다른 스레드가 잠금을 쥔 채 패닉해도(poisoned) 설정 값 자체는 멀쩡하므로 그대로 쓴다.
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn read_settings(path: &Path) -> Settings {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
            eprintln!("설정 파일이 올바르지 않아 기본값으로 시작합니다: {err}");
            Settings::default()
        }),
        // 처음 실행하면 파일이 없다.
        Err(err) if err.kind() == io::ErrorKind::NotFound => Settings::default(),
        Err(err) => {
            eprintln!("설정 파일을 읽지 못해 기본값으로 시작합니다: {err}");
            Settings::default()
        }
    }
}

/// 같은 폴더의 임시 파일에 다 쓴 뒤 이름을 바꿔 교체한다.
/// 쓰는 도중 앱이 꺼져도 원래 파일은 그대로이고, 반쯤 쓴 파일이 settings.json이 되지 않는다.
/// Windows에서 `fs::rename`은 대상 파일이 있으면 바꿔치기한다(MoveFileExW, MOVEFILE_REPLACE_EXISTING).
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // 프로세스 번호를 넣어 앱 창이 둘 떠 있어도 서로의 임시 파일에 섞여 쓰지 않게 한다.
    // 실패하면 원래 settings.json은 그대로다. 임시 파일은 지우지 않는다(v0.5 전에는 파일을 지우는
    // 코드를 쓰지 않는다는 규칙). 같은 번호로 다시 저장하면 그 파일을 덮어쓴다.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    write_synced(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

/// 파일에 내용을 쓰고 디스크에 반영(sync_all)한 뒤 닫는다.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
    // 여기서 `file`이 범위를 벗어나며 닫힌다(Drop). 닫힌 뒤에 이름을 바꿔야 Windows에서 실패하지 않는다.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("config").join("settings.json")
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::load(Some(settings_path(&dir)));
        assert_eq!(store.get(), Settings::default());
        assert_eq!(store.get().theme, Theme::System);
        assert_eq!(store.get().language, None);
    }

    #[test]
    fn saved_settings_are_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_path(&dir);
        let saved = Settings {
            theme: Theme::Dark,
            language: Some(Language::Ko),
        };
        SettingsStore::load(Some(path.clone()))
            .set(saved.clone())
            .unwrap();

        assert_eq!(SettingsStore::load(Some(path.clone())).get(), saved);
        // 임시 파일은 남지 않는다.
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|name| name != "settings.json")
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"theme\": \"dark\""), "{text}");
        assert!(text.contains("\"language\": \"ko\""), "{text}");
    }

    #[test]
    fn overwrite_replaces_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_path(&dir);
        let store = SettingsStore::load(Some(path.clone()));
        store
            .set(Settings {
                theme: Theme::Dark,
                language: None,
            })
            .unwrap();
        store
            .set(Settings {
                theme: Theme::Light,
                language: Some(Language::En),
            })
            .unwrap();

        let reread = SettingsStore::load(Some(path)).get();
        assert_eq!(reread.theme, Theme::Light);
        assert_eq!(reread.language, Some(Language::En));
    }

    #[test]
    fn broken_file_gives_defaults_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_path(&dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"{ not json").unwrap();

        let store = SettingsStore::load(Some(path.clone()));
        assert_eq!(store.get(), Settings::default());
        // 읽기만 해서는 고치지 않는다.
        assert_eq!(fs::read(&path).unwrap(), b"{ not json");
    }

    #[test]
    fn unknown_values_are_rejected_and_missing_fields_default() {
        // 모르는 테마 값은 받지 않는다.
        assert!(serde_json::from_str::<Settings>(r#"{"theme":"blue"}"#).is_err());
        // 빠진 항목은 기본값, 모르는 항목은 무시한다.
        let partial: Settings = serde_json::from_str(r#"{"language":"en","future":1}"#).unwrap();
        assert_eq!(partial.theme, Theme::System);
        assert_eq!(partial.language, Some(Language::En));
    }

    #[test]
    fn without_config_dir_uses_defaults_and_cannot_save() {
        let store = SettingsStore::load(None);
        assert_eq!(store.get(), Settings::default());
        assert_eq!(store.set(Settings::default()), Err(SaveError::NoConfigDir));
    }
}
