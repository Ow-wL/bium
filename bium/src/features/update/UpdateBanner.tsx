import { useTranslation } from "react-i18next";
import { useUpdate } from "./useUpdate";

/** 새 버전이 있을 때 헤더 아래에 뜨는 알림. 사용자가 누르기 전에는 아무것도 받지 않는다. */
export function UpdateBanner() {
  const { t } = useTranslation();
  const { state, install, dismiss } = useUpdate();

  if (state.phase === "none") return null;

  const actions = (primary: string) => (
    <div className="banner-actions">
      <button type="button" className="btn" onClick={dismiss}>
        {state.phase === "failed" ? t("common.close") : t("update.later")}
      </button>
      <button type="button" className="btn btn-primary" onClick={install}>
        {primary}
      </button>
    </div>
  );

  switch (state.phase) {
    case "available":
      return (
        <div className="app-banner" role="status">
          <span className="banner-text">
            {t("update.available", { version: state.version })}
            {state.scanRunning && <span className="banner-hint">{t("update.scanRunning")}</span>}
          </span>
          {actions(t("update.install"))}
        </div>
      );
    case "downloading":
      return (
        <div className="app-banner" role="status">
          <span className="banner-text">{t("update.downloading", { version: state.version })}</span>
          {/* 크기를 모르면 value 없이 그려 진행 중임만 보여 준다 */}
          {state.total ? <progress value={state.downloaded} max={state.total} /> : <progress />}
        </div>
      );
    case "waitingDelete":
      return (
        <div className="app-banner" role="status">
          <span className="banner-text">{t("update.waitingDelete", { version: state.version })}</span>
          <progress />
        </div>
      );
    case "waitingUninstall":
      return (
        <div className="app-banner" role="status">
          <span className="banner-text">{t("update.waitingUninstall", { version: state.version })}</span>
          <progress />
        </div>
      );
    case "installing":
      return (
        <div className="app-banner" role="status">
          <span className="banner-text">{t("update.installing")}</span>
          <progress />
        </div>
      );
    case "failed":
      return (
        <div className="app-banner is-warning" role="alert">
          <span className="banner-text">{t("update.failed")}</span>
          {actions(t("update.retry"))}
        </div>
      );
  }
}
