import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { onSaveFailed } from "../settings/api";

/** 설정을 파일에 저장하지 못했을 때 헤더 아래에 뜨는 알림. */
export function SettingsSaveNotice() {
  const { t } = useTranslation();
  const [failed, setFailed] = useState(false);

  useEffect(() => onSaveFailed(() => setFailed(true)), []);

  if (!failed) return null;
  return (
    <div className="app-banner is-warning" role="alert">
      <span className="banner-text">{t("settings.saveFailed")}</span>
      <div className="banner-actions">
        <button type="button" className="btn" onClick={() => setFailed(false)}>
          {t("common.close")}
        </button>
      </div>
    </div>
  );
}
