import { useTranslation } from "react-i18next";
import { LANGUAGE_NAMES, SUPPORTED_LANGUAGES, type Language } from "../i18n";
import { updateSettings } from "../settings/api";

export function LanguageSelect() {
  const { t, i18n } = useTranslation();

  return (
    <label className="header-select">
      <span>{t("language.label")}</span>
      <select
        value={i18n.resolvedLanguage}
        onChange={(e) => {
          const lang = e.currentTarget.value as Language;
          void i18n.changeLanguage(lang);
          void updateSettings({ language: lang });
        }}
      >
        {SUPPORTED_LANGUAGES.map((lang) => (
          // lang 속성: 화면 읽기 프로그램이 "English"를 영어로 읽게 한다.
          <option key={lang} value={lang} lang={lang}>
            {LANGUAGE_NAMES[lang]}
          </option>
        ))}
      </select>
    </label>
  );
}
