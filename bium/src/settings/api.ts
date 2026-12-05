// 설정(테마, 언어)을 Rust(src-tauri/src/settings.rs)에 읽고 저장한다(F-COM-3).
// 값은 Rust가 %LOCALAPPDATA%\io.github.ow-wl.bium\settings.json 하나에 저장한다. localStorage는 쓰지 않는다.
import { invoke, isTauri } from "@tauri-apps/api/core";

export const THEME_SETTINGS = ["system", "light", "dark"] as const;
export type ThemeSetting = (typeof THEME_SETTINGS)[number];

/** Rust의 `Settings`와 같은 모양. language가 null이면 사용자가 고른 적이 없다. */
export interface Settings {
  theme: ThemeSetting;
  language: "ko" | "en" | null;
}

const DEFAULT_SETTINGS: Settings = { theme: "system", language: null };

let current: Settings = DEFAULT_SETTINGS;
// 저장을 순서대로 하나씩 보낸다. 빠르게 두 번 바꿔도 마지막 값이 파일에 남는다.
let saving: Promise<boolean> = Promise.resolve(true);
const saveFailedListeners = new Set<() => void>();

/** 앱 시작 때 한 번 부른다. 읽지 못하면 기본값으로 시작한다. */
export async function loadSettings(): Promise<Settings> {
  // Tauri 밖(브라우저에서 vite만 실행)에는 Rust가 없다.
  if (!isTauri()) {
    return current;
  }
  try {
    current = await invoke<Settings>("get_settings");
  } catch (err) {
    console.warn("설정을 읽지 못해 기본값으로 시작합니다.", err);
  }
  return current;
}

export function getSettings(): Settings {
  return current;
}

/**
 * 설정 일부를 바꾸고 저장한다. 화면에는 부르는 쪽이 바로 반영한다.
 * 저장에 실패하면 지금 화면은 그대로 두고 알림을 띄운다(다음 실행 때 이전 설정으로 열린다는 안내).
 * 결과: 저장했으면 true.
 */
export function updateSettings(patch: Partial<Settings>): Promise<boolean> {
  current = { ...current, ...patch };
  if (!isTauri()) {
    return Promise.resolve(true);
  }
  const settings = current;
  saving = saving.then(() =>
    invoke<void>("set_settings", { settings }).then(
      () => true,
      (err) => {
        console.warn("설정을 저장하지 못했습니다.", err);
        saveFailedListeners.forEach((listener) => listener());
        return false;
      },
    ),
  );
  return saving;
}

/** 진행 중인 저장이 모두 끝날 때까지 기다린다. 업데이트 설치로 앱이 닫히기 전에 부른다. */
export function flushSettings(): Promise<boolean> {
  return saving;
}

/** 저장 실패를 알림받는다. 돌려받은 함수를 부르면 그만 받는다. */
export function onSaveFailed(listener: () => void): () => void {
  saveFailedListeners.add(listener);
  return () => saveFailedListeners.delete(listener);
}
