import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { initI18n } from "./i18n";
import { loadSettings } from "./settings/api";
import { applyTheme } from "./settings/theme";
import "./styles/fonts.css";

// 설정을 읽기 전에도 Windows 설정대로 칠해 둔다(어두운 테마 사용자에게 흰 화면이 번쩍이지 않게).
applyTheme("system");

/**
 * 창은 숨긴 채로 시작한다(tauri.conf.json의 visible: false). 저장된 테마로 첫 화면을 그린 뒤에 보여야
 * 흰 화면이 잠깐 보였다가 어두워지는 깜빡임이 없다. 여기까지 오지 못해도 Rust가 몇 초 뒤 창을 보여 준다(lib.rs).
 */
function showWindow() {
  if (!isTauri()) return;
  // 두 프레임을 기다린다. 첫 프레임에 그리고, 그 그림이 화면에 넘어간 뒤 보여 준다.
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      getCurrentWindow()
        .show()
        .catch((err) => console.warn("창을 보여 주지 못했습니다.", err));
    }),
  );
}

// 설정 읽기와 다국어 초기화(시스템 언어 감지 포함)가 끝난 뒤에 첫 화면을 그린다.
loadSettings()
  .then(async (settings) => {
    applyTheme(settings.theme);
    await initI18n(settings.language);
  })
  .then(() => {
    ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
      <React.StrictMode>
        <App />
      </React.StrictMode>,
    );
  })
  .finally(showWindow);
