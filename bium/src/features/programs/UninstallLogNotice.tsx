import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { isTauri } from "@tauri-apps/api/core";
import { formatNumber } from "../../lib/format";
import { getUninstallLogStatus, openUninstallLog, type UninstallLogStatus } from "./api";

/**
 * 앱 시작 때 제거 기록을 확인한다(v0.7 설계 4장). 지난 제거 중 앱이 꺼져 판정하지 못한 작업이 있으면
 * "확인 필요"로 알리고 "기록 열기"를 둔다. 다시 실행하거나 "제거됨"으로 올리지 않는다.
 */
export function UninstallLogNotice() {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [status, setStatus] = useState<UninstallLogStatus | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [openFailed, setOpenFailed] = useState(false);

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    getUninstallLogStatus()
      .then((result) => active && setStatus(result))
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  if (!status || dismissed) return null;
  // 다른 창이 제거 중이면(busy) 알리지 않는다. 그 창의 진행 중인 제거를 중단된 것으로 오인하지 않게.
  if (status.kind === "busy" || (status.kind === "ready" && status.recovered === 0)) return null;
  const text =
    status.kind === "ready"
      ? t("programs.log.recovered", { n: formatNumber(status.recovered, locale) })
      : t("programs.log.failed");

  async function open() {
    setOpenFailed(false);
    try {
      await openUninstallLog();
    } catch {
      setOpenFailed(true);
    }
  }

  return (
    <div className="app-banner is-warning" role="alert">
      <span className="banner-text">
        <span className="banner-line">{text}</span>
        {openFailed && <span className="banner-hint">{t("programs.log.openFailed")}</span>}
      </span>
      <div className="banner-actions">
        <button type="button" className="btn" onClick={() => setDismissed(true)}>
          {t("common.close")}
        </button>
        {status.kind === "ready" && (
          <button type="button" className="btn btn-primary" onClick={open}>
            {t("programs.log.open")}
          </button>
        )}
      </div>
    </div>
  );
}
