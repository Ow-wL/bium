// 테마 설정(시스템/밝게/어둡게)을 화면과 창에 적용한다(F-COM-2).
// CSS(styles/tokens.css)는 <html data-theme="light|dark">만 본다. "시스템"을 실제 색으로 바꾸는 일은 여기서 한다.
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ThemeSetting } from "./api";

const systemDark = window.matchMedia("(prefers-color-scheme: dark)");
let setting: ThemeSetting = "system";

function resolve(value: ThemeSetting): "light" | "dark" {
  if (value === "system") {
    return systemDark.matches ? "dark" : "light";
  }
  return value;
}

export function applyTheme(value: ThemeSetting) {
  setting = value;
  document.documentElement.dataset.theme = resolve(value);
  if (isTauri()) {
    // 창 제목 표시줄도 같은 테마로 그린다. null이면 Windows 설정을 따른다.
    getCurrentWindow()
      .setTheme(value === "system" ? null : value)
      .catch((err) => console.warn("창 테마를 바꾸지 못했습니다.", err));
  }
}

// "시스템"일 때 Windows에서 밝게/어둡게를 바꾸면 바로 따라간다.
systemDark.addEventListener("change", () => {
  if (setting === "system") {
    document.documentElement.dataset.theme = resolve(setting);
  }
});
