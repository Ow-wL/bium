import { useTranslation } from "react-i18next";
import { LANGUAGE_NAMES, SUPPORTED_LANGUAGES } from "../i18n";

export function LanguageSelect() {
  const { t, i18n } = useTranslation();

  return (
    <label className="language-select">
      <span>{t("language.label")}</span>
      <select
        value={i18n.resolvedLanguage}
        onChange={(e) => i18n.changeLanguage(e.currentTarget.value)}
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
