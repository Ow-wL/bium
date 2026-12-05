import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { open } from "@tauri-apps/plugin-dialog";
import { formatBytes, formatDuration, formatNumber, formatPercent } from "../../lib/format";
import { useScan } from "./useScan";
import { FolderList } from "./FolderList";
import { SkippedList } from "./SkippedList";
import { scanErrorKey } from "./messages";
import type { ErrorInfo, NodeId, ScanId, ScanSummary } from "./api";
import logoUrl from "../../assets/logo.svg";

type ScanState = ReturnType<typeof useScan>["state"];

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

  // 처음 화면은 소개와 큰 시작 버튼, 스캔을 시작한 뒤에는 제목과 버튼 한 줄로 바뀐다.
  if (state.phase === "idle") {
    return (
      <section className="scan-panel is-idle">
        <div className="hero">
          <img src={logoUrl} alt="" width={64} height={64} />
          <h2 className="hero-title">{t("app.tagline")}</h2>
          <p className="muted">{t("scan.idleHint")}</p>
          <button type="button" className="btn btn-primary btn-lg" onClick={pickAndScan}>
            {t("scan.pick")}
          </button>
        </div>
      </section>
    );
  }

  return (
    <section className="scan-panel">
      <div className="toolbar">
        <div className="toolbar-title">
          <ToolbarTitle state={state} />
        </div>
        <div className="toolbar-actions">
          {running && (
            <button
              type="button"
              className="btn"
              onClick={cancel}
              disabled={state.scanId === null || state.cancelling}
            >
              {state.cancelling ? t("scan.cancelling") : t("scan.cancel")}
            </button>
          )}
          <button type="button" className="btn btn-primary" onClick={pickAndScan} disabled={running}>
            {t("scan.pick")}
          </button>
        </div>
      </div>

      {state.phase === "running" && <RunningView state={state} />}
      {state.phase === "finished" && (
        // 스캔이 바뀌면 key가 바뀌어 보고 있던 폴더 위치도 처음(루트)으로 돌아간다.
        <ScanResult key={state.scanId} scanId={state.scanId} summary={state.summary} />
      )}
      {state.phase === "failed" && <ErrorView error={state.error} />}
    </section>
  );
}

/** 도구 줄 왼쪽: 스캔 중이면 대상 경로, 끝났으면 "스캔 결과"와 경로. */
function ToolbarTitle({ state }: { state: ScanState }) {
  const { t } = useTranslation();
  if (state.phase === "running" && state.rootPath) {
    return (
      <h2 className="running" title={state.rootPath}>
        {t("scan.running", { path: state.rootPath })}
      </h2>
    );
  }
  if (state.phase === "finished") {
    return (
      <>
        <h2>{t("scan.resultTitle")}</h2>
        <span className="path" title={state.summary.rootPath}>
          {state.summary.rootPath}
        </span>
      </>
    );
  }
  return null;
}

function RunningView({ state }: { state: Extract<ScanState, { phase: "running" }> }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";

  if (!state.live) {
    return (
      <p role="status" className="card">
        {t("scan.runningDetached")}
      </p>
    );
  }
  const total = state.estimatedTotalBytes;
  // 어림값이라 실제 합계가 사용량을 넘을 수 있다. 끝나기 전에는 99%에서 멈춘다.
  const ratio = total !== null && total > 0 ? Math.min(state.bytesScanned / total, MAX_RUNNING_RATIO) : null;

  return (
    <div role="status" className="card scan-running">
      {ratio !== null && total !== null && (
        <div className="scan-progress">
          <progress value={ratio} max={1} aria-label={t("scan.progressLabel")} />
          <p>
            {t("scan.estimatedProgress", {
              percent: formatPercent(Math.floor(ratio * 100) / 100, locale),
              size: formatBytes(state.bytesScanned, locale),
              total: formatBytes(total, locale),
            })}
          </p>
        </div>
      )}
      <div className="running-meta">
        <p>{t("scan.filesScanned", { n: formatNumber(state.filesScanned, locale) })}</p>
        {state.startedAt !== null && <Elapsed since={state.startedAt} />}
      </div>
      {state.currentDir && (
        <p className="current-dir" title={state.currentDir}>
          {state.currentDir}
        </p>
      )}
    </div>
  );
}

/** 진행 중 진행률의 상한. 100%는 실제로 끝났을 때만 보인다. */
const MAX_RUNNING_RATIO = 0.99;

/** 경과 시간. 1초마다 다시 그린다. */
function Elapsed({ since }: { since: number }) {
  const { t } = useTranslation();
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return <p>{t("scan.elapsed", { time: formatDuration(now - since) })}</p>;
}

function ScanResult({ scanId, summary }: { scanId: ScanId; summary: ScanSummary }) {
  // 지금 보고 있는 폴더. 목록 밖에 두어 v0.2 트리맵과 함께 쓸 수 있게 한다(F-VIZ-5).
  const [folderId, setFolderId] = useState<NodeId | null>(null);

  return (
    <>
      <SummaryView scanId={scanId} summary={summary} />
      {/* 폴더를 바꾸면 key가 바뀌어 목록이 새로 만들어지고 스크롤도 맨 위로 간다. */}
      <FolderList key={folderId ?? "root"} scanId={scanId} folderId={folderId} onOpenFolder={setFolderId} />
    </>
  );
}

function SummaryView({ scanId, summary }: { scanId: ScanId; summary: ScanSummary }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";

  return (
    <div className="card scan-summary">
      <dl className="stats">
        <div className="stat">
          <dt>{t("scan.totalSize")}</dt>
          <dd>{formatBytes(summary.totalSize, locale)}</dd>
        </div>
        <div className="stat">
          <dt>{t("scan.fileCount")}</dt>
          <dd>{formatNumber(summary.fileCount, locale)}</dd>
        </div>
      </dl>
      {summary.cancelled ? (
        <p className="notice">{t("scan.partialCancelled")}</p>
      ) : summary.partial ? (
        <p className="notice">{t("scan.partialSkipped", { n: formatNumber(summary.skippedCount, locale) })}</p>
      ) : null}
      {summary.skippedCount > 0 && <SkippedList scanId={scanId} count={summary.skippedCount} />}
      <p className="note">{t("scan.logicalSizeNote")}</p>
    </div>
  );
}

function ErrorView({ error }: { error: ErrorInfo }) {
  const { t } = useTranslation();
  return (
    <div role="alert" className="notice">
      <p>{t(scanErrorKey(error.kind))}</p>
      {error.code !== null && <p className="muted">{t("scan.errorCode", { code: String(error.code) })}</p>}
    </div>
  );
}
