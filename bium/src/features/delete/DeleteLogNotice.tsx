import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { isTauri } from "@tauri-apps/api/core";
import { formatNumber } from "../../lib/format";
import { getDeleteLogStatus, openDeleteLog, type LogStatus } from "./api";

/**
 * 앱 시작 때 삭제 기록을 확인한다(설계 6장). 지난 삭제 중 앱이 꺼져 결과를 모르는 항목이 있으면
 * 헤더 아래에 알리고 "기록 열기"를 둔다. 자동으로 다시 시도하지 않는다.
 */
export function DeleteLogNotice() {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [status, setStatus] = useState<LogStatus | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [openFailed, setOpenFailed] = useState(false);

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    getDeleteLogStatus()
      .then((result) => active && setStatus(result))
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  if (!status || dismissed) return null;
  const lines: string[] = [];
  if ((status.kind === "ready" || status.kind === "failed") && status.recovered > 0) {
    lines.push(t("del.log.recovered", { n: formatNumber(status.recovered, locale) }));
  }
  if (status.kind === "ready" && status.damagedLines > 0) {
    lines.push(t("del.log.damaged", { n: formatNumber(status.damagedLines, locale) }));
  }
  if (status.kind === "failed") lines.push(t("del.log.failed"));
  // 다른 창이 기록을 잡고 있으면(busy) 이번에는 알리지 않는다. 그 창이 진행 중인 삭제를 끝난 것으로 오인하지 않게.
  if (lines.length === 0) return null;

  async function open() {
    setOpenFailed(false);
    try {
      await openDeleteLog();
    } catch {
      setOpenFailed(true);
    }
  }

  return (
    <div className="app-banner is-warning" role="alert">
      <span className="banner-text">
        {lines.map((line) => (
          <span key={line} className="banner-line">
            {line}
          </span>
        ))}
        {openFailed && <span className="banner-hint">{t("del.result.openFailed")}</span>}
      </span>
      <div className="banner-actions">
        <button type="button" className="btn" onClick={() => setDismissed(true)}>
          {t("common.close")}
        </button>
        {status.kind !== "failed" && (
          <button type="button" className="btn btn-primary" onClick={open}>
            {t("del.log.open")}
          </button>
        )}
      </div>
    </div>
  );
}
