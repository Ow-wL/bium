import { useState } from "react";
import { useTranslation } from "react-i18next";
import { getSettings, THEME_SETTINGS, updateSettings, type ThemeSetting } from "../settings/api";
import { applyTheme } from "../settings/theme";

export function ThemeSelect() {
  const { t } = useTranslation();
  const [theme, setTheme] = useState<ThemeSetting>(() => getSettings().theme);

  function change(value: ThemeSetting) {
    setTheme(value);
    applyTheme(value);
    void updateSettings({ theme: value });
  }

  return (
    <label className="header-select">
      <span>{t("theme.label")}</span>
      <select value={theme} onChange={(e) => change(e.currentTarget.value as ThemeSetting)}>
        {THEME_SETTINGS.map((value) => (
          <option key={value} value={value}>
            {t(`theme.${value}`)}
          </option>
        ))}
      </select>
    </label>
  );
}
