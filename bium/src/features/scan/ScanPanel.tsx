import { useTranslation } from "react-i18next";
import { open } from "@tauri-apps/plugin-dialog";
import { formatBytes, formatNumber } from "../../lib/format";
import { useScan } from "./useScan";
import type { ErrorInfo, ScanSummary } from "./api";

// Rust가 보내는 오류 종류 → 번역 키. 모르는 종류는 공통 문구로 보여준다.
const ERROR_KEYS = {
  cancelled: "scan.errors.cancelled",
  notFound: "scan.errors.notFound",
  notADirectory: "scan.errors.notADirectory",
  rootIsLink: "scan.errors.rootIsLink",
  rootIsCloudOnly: "scan.errors.rootIsCloudOnly",
  accessDenied: "scan.errors.accessDenied",
  alreadyRunning: "scan.errors.alreadyRunning",
} as const;
type ErrorKey = (typeof ERROR_KEYS)[keyof typeof ERROR_KEYS] | "scan.errors.other";

function errorKey(kind: string): ErrorKey {
  return (ERROR_KEYS as Record<string, ErrorKey>)[kind] ?? "scan.errors.other";
}

export function ScanPanel() {
  const { t } = useTranslation();
  const { state, start, cancel } = useScan();
  const running = state.phase === "running";

  async function pickAndScan() {
    const selected = await open({ directory: true, multiple: false, title: t("scan.pickTitle") });
    if (typeof selected === "string") {
      void start(selected);
    }
  }

  return (
    <section className="scan-panel">
      <div className="scan-actions">
        <button type="button" onClick={pickAndScan} disabled={running}>
          {t("scan.pick")}
        </button>
        {running && (
          <button
            type="button"
            onClick={cancel}
            disabled={state.scanId === null || state.cancelling}
          >
            {state.cancelling ? t("scan.cancelling") : t("scan.cancel")}
          </button>
        )}
      </div>

      {state.phase === "idle" && <p className="muted">{t("scan.idleHint")}</p>}
      {state.phase === "running" && <RunningView state={state} />}
      {state.phase === "finished" && <SummaryView summary={state.summary} />}
      {state.phase === "failed" && <ErrorView error={state.error} />}
    </section>
  );
}

function RunningView({
  state,
}: {
  state: Extract<ReturnType<typeof useScan>["state"], { phase: "running" }>;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";

  if (!state.live) {
    return <p role="status">{t("scan.runningDetached")}</p>;
  }
  return (
    <div role="status" className="scan-running">
      {state.rootPath && <p className="path">{t("scan.running", { path: state.rootPath })}</p>}
      <p>{t("scan.filesScanned", { n: formatNumber(state.filesScanned, locale) })}</p>
      {state.currentDir && <p className="path muted">{state.currentDir}</p>}
    </div>
  );
}

function SummaryView({ summary }: { summary: ScanSummary }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";

  return (
    <div className="scan-summary">
      <h2>{t("scan.resultTitle")}</h2>
      <p className="path">{summary.rootPath}</p>
      <dl>
        <dt>{t("scan.totalSize")}</dt>
        <dd>{formatBytes(summary.totalSize, locale)}</dd>
        <dt>{t("scan.fileCount")}</dt>
        <dd>{formatNumber(summary.fileCount, locale)}</dd>
      </dl>
      {summary.cancelled ? (
        <p className="notice">{t("scan.partialCancelled")}</p>
      ) : summary.partial ? (
        <p className="notice">
          {t("scan.partialSkipped", { n: formatNumber(summary.skippedCount, locale) })}
        </p>
      ) : null}
      <p className="muted">{t("scan.logicalSizeNote")}</p>
    </div>
  );
}

function ErrorView({ error }: { error: ErrorInfo }) {
  const { t } = useTranslation();
  return (
    <div role="alert" className="notice">
      <p>{t(errorKey(error.kind))}</p>
      {error.code !== null && <p className="muted">{t("scan.errorCode", { code: String(error.code) })}</p>}
    </div>
  );
}
