import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { locale } from "@tauri-apps/plugin-os";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ko } from "./locales/ko";
import { en } from "./locales/en";

export const SUPPORTED_LANGUAGES = ["ko", "en"] as const;
export type Language = (typeof SUPPORTED_LANGUAGES)[number];

// 언어 선택 목록에 보이는 이름. 어느 언어 화면에서든 각 언어의 원래 이름으로 보여준다.
export const LANGUAGE_NAMES: Record<Language, string> = {
  ko: "한국어",
  en: "English",
};

// 지원하지 않는 언어이거나 감지에 실패하면 쓰는 언어.
const DEFAULT_LANGUAGE: Language = "en";

/**
 * Windows 로캘 태그(예: "ko-KR", "en-US")를 앱이 지원하는 언어로 바꾼다.
 * 첫 언어 부분만 본다. 지원하지 않거나 값이 없으면 영어.
 */
export function resolveLanguage(tag: string | null | undefined): Language {
  const primary = tag?.split(/[-_]/)[0]?.toLowerCase();
  return SUPPORTED_LANGUAGES.find((lang) => lang === primary) ?? DEFAULT_LANGUAGE;
}

/**
 * Windows 사용자 표시 언어를 읽는다(F-COM-1).
 * WebView의 navigator.languages 대신 Tauri OS 플러그인을 쓰는 이유:
 * 플러그인은 Windows API(GetUserPreferredUILanguages)로 표시 언어를 직접 읽는다.
 */
async function detectSystemLanguage(): Promise<Language> {
  if (!isTauri()) {
    return DEFAULT_LANGUAGE;
  }
  try {
    return resolveLanguage(await locale());
  } catch (err) {
    console.warn("시스템 언어를 읽지 못해 영어로 시작합니다.", err);
    return DEFAULT_LANGUAGE;
  }
}

// 언어가 바뀔 때 html lang 속성과 창 제목을 맞춘다.
function applyLanguageToDocument(lng: string) {
  const name = i18n.t("app.name");
  document.documentElement.lang = lng;
  document.title = name;
  // Tauri 밖(브라우저에서 vite만 실행)에는 창 객체가 없다.
  if (isTauri()) {
    getCurrentWindow()
      .setTitle(name)
      .catch((err) => console.warn("창 제목을 바꾸지 못했습니다.", err));
  }
}

/**
 * 다국어를 초기화한다. 첫 화면을 그리기 전에 끝나야
 * 영어가 잠깐 보였다가 한국어로 바뀌는 현상이 없다.
 *
 * 언어는 "저장된 값(사용자가 고른 언어) → Windows 표시 언어 → 영어" 순서로 정한다.
 */
export async function initI18n(saved: Language | null) {
  const lng = saved ?? (await detectSystemLanguage());

  i18n.on("languageChanged", applyLanguageToDocument);

  await i18n.use(initReactI18next).init({
    resources: {
      ko: { translation: ko },
      en: { translation: en },
    },
    lng,
    fallbackLng: DEFAULT_LANGUAGE,
    supportedLngs: SUPPORTED_LANGUAGES,
    interpolation: {
      // React가 이미 XSS를 막아 주므로 i18next의 이스케이프는 끈다.
      escapeValue: false,
    },
  });
}

export default i18n;
