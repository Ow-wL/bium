import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { TFunction } from "i18next";
import { formatBytes, formatNumber } from "../../lib/format";
import { openLocation } from "../scan/api";
import {
  openDeleteLog,
  type BatchResult,
  type ItemResult,
  type ItemStatus,
  type KeepView,
  type PlanItem,
  type PlanView,
} from "./api";
import { blockText, changeText, deleteErrorText, keepText, statusText } from "./messages";
import type { DeleteFlowApi, Flow } from "./useDeleteFlow";

/**
 * 삭제 창(설계 8장): 확인 → 진행 → 결과. 브라우저의 모달 대화 상자(`<dialog>`)라 떠 있는 동안
 * 뒤 화면은 누를 수 없다. 준비·실행 중에는 Esc로 닫히지 않는다.
 */
export function DeleteDialog({ api }: { api: DeleteFlowApi }) {
  const { flow } = api;
  const ref = useRef<HTMLDialogElement>(null);
  const open = flow.phase !== "idle";
  const closable =
    flow.phase === "confirm" || flow.phase === "result" || flow.phase === "error" || flow.phase === "detachedDone";

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  }, [open]);

  return (
    <dialog
      ref={ref}
      className="delete-dialog"
      aria-labelledby="delete-dialog-title"
      onCancel={(e) => {
        // Esc: 닫을 수 있을 때만 닫는다(실행 중에는 막는다).
        e.preventDefault();
        if (closable) api.close();
      }}
    >
      {open && <DialogBody api={api} flow={flow} />}
    </dialog>
  );
}

function DialogBody({ api, flow }: { api: DeleteFlowApi; flow: Exclude<Flow, { phase: "idle" }> }) {
  const { t } = useTranslation();
  switch (flow.phase) {
    case "preparing":
      return <Waiting title={t("del.confirm.title")} text={t("del.preparing")} />;
    case "detached":
      return <Waiting title={t("del.progress.title")} text={t("del.detached")} closeWarned={api.closeWarned} />;
    case "detachedDone":
      return <DetachedDone onClose={api.close} />;
    case "confirm":
      return <Confirm plan={flow.plan} onSend={api.execute} onCancel={api.close} />;
    case "starting":
      return <Waiting title={t("del.progress.title")} text={t("del.progress.starting")} closeWarned={api.closeWarned} />;
    case "running":
      return <Progress flow={flow} recovered={api.recovered} closeWarned={api.closeWarned} onCancel={api.cancel} />;
    case "result":
      return <Result plan={flow.plan} result={flow.result} recovered={api.recovered} onClose={api.close} />;
    case "error":
      return (
        <>
          <h2 id="delete-dialog-title">{t("del.confirm.title")}</h2>
          <p role="alert" className="notice">
            {deleteErrorText(t, flow.error)}
          </p>
          <div className="dialog-actions">
            <button type="button" className="btn" onClick={api.close} autoFocus>
              {t("common.close")}
            </button>
          </div>
        </>
      );
  }
}

function Waiting({ title, text, closeWarned = false }: { title: string; text: string; closeWarned?: boolean }) {
  return (
    <>
      <h2 id="delete-dialog-title">{title}</h2>
      <p role="status" className="muted">
        {text}
      </p>
      <progress className="dialog-progress" />
      {closeWarned && <CloseWarning canCancel={false} />}
    </>
  );
}

/**
 * 옮기는 중 창 닫기를 Rust가 막았을 때의 안내. 그래도 닫으려면 "지금 닫기"를 누른다: 창을 바로 없애므로
 * 닫기 요청(막힘)을 거치지 않는다. 닫기 요청을 여러 번 하는 것만으로는 닫히지 않게 해, 경고를 본 뒤에만 닫힌다.
 */
function CloseWarning({ canCancel }: { canCancel: boolean }) {
  const { t } = useTranslation();
  const [failed, setFailed] = useState(false);

  function closeNow() {
    setFailed(false);
    getCurrentWindow()
      .destroy()
      .catch(() => setFailed(true));
  }

  return (
    <div role="alert" className="notice">
      <div className="close-warning">
        <p>
          {t("del.progress.closeBlocked")} {canCancel && t("del.progress.closeBlockedCancel")}
        </p>
        <p>{t("del.progress.closeNowNote")}</p>
        {failed && <p className="selection-error">{t("del.progress.closeNowFailed")}</p>}
        <button type="button" className="btn btn-sm" onClick={closeNow}>
          {t("del.progress.closeNow")}
        </button>
      </div>
    </div>
  );
}

// ---------- 확인 ----------

function Confirm({ plan, onSend, onCancel }: { plan: PlanView; onSend: () => void; onCancel: () => void }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const excluded = plan.items.filter(isExcluded).length;
  const dateFormat = new Intl.DateTimeFormat(locale, { dateStyle: "medium" });

  return (
    <>
      <h2 id="delete-dialog-title">{t("del.confirm.title")}</h2>
      <p className="dialog-lead">
        {plan.readyCount > 0
          ? t("del.confirm.ready", {
              n: formatNumber(plan.readyCount, locale),
              size: formatBytes(plan.readySize, locale),
            })
          : t("del.confirm.none")}
      </p>
      {excluded > 0 && <p className="muted">{t("del.confirm.excluded", { n: formatNumber(excluded, locale) })}</p>}
      {plan.keep && <KeepBox keep={plan.keep} locale={locale} dateFormat={dateFormat} />}
      <div className="dialog-table" role="table" aria-label={t("del.confirm.title")}>
        <div className="dialog-row dialog-row-head" role="row">
          <span role="columnheader">{t("del.confirm.columns.path")}</span>
          <span role="columnheader">{t("del.confirm.columns.modified")}</span>
          <span role="columnheader">{t("del.confirm.columns.size")}</span>
        </div>
        <div className="dialog-rows">
          {plan.items.map((item) => (
            <PlanRow key={item.index} item={item} locale={locale} dateFormat={dateFormat} />
          ))}
        </div>
      </div>
      {plan.keep?.verdict === "ready" && <p className="note">{t("del.keep.notice")}</p>}
      <p className="note">{t("del.confirm.notice")}</p>
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={onCancel} autoFocus>
          {t("del.confirm.cancel")}
        </button>
        <button type="button" className="btn btn-primary" onClick={onSend} disabled={plan.readyCount === 0}>
          {t("del.confirm.send")}
        </button>
      </div>
    </>
  );
}

/** 중복 정리의 남길 파일(확인 창 맨 위). 쓸 수 없으면 이유와 함께 아무것도 옮기지 않는다고 알린다. */
function KeepBox({ keep, locale, dateFormat }: { keep: KeepView; locale: string; dateFormat: Intl.DateTimeFormat }) {
  const { t } = useTranslation();
  const reason =
    keep.verdict === "blocked"
      ? blockText(t, keep.reason)
      : keep.verdict === "changed"
        ? `${changeText(t, keep.reason)} ${t("del.change.rescan")}`
        : null;
  return (
    <div className={`keep-box${reason ? " is-alert" : ""}`} role="group" aria-label={t("del.keep.title")}>
      <p className="keep-box-head">
        <span className="badge">{t("del.keep.title")}</span>
        <span className="dialog-path-text" title={keep.path}>
          {keep.path}
        </span>
      </p>
      <p className="muted">
        {keep.modified !== null ? dateFormat.format(keep.modified) : "—"} · {formatBytes(keep.size, locale)}
      </p>
      {reason && (
        <p role="alert" className="notice">
          {t("del.keep.blocked", { reason })}
        </p>
      )}
    </div>
  );
}

/** 확인 창에서 보내지 않기로 한 항목의 이유(보냄이면 `null`). */
function planReason(t: TFunction, item: PlanItem): string | null {
  return item.verdict === "blocked"
    ? blockText(t, item.reason)
    : item.verdict === "changed"
      ? `${changeText(t, item.reason)} ${t("del.change.rescan")}`
      : item.verdict === "keepBlocked"
        ? t("del.keep.itemBlocked")
        : null;
}

function isExcluded(item: PlanItem): boolean {
  return item.verdict === "blocked" || item.verdict === "changed" || item.verdict === "keepBlocked";
}

function PlanRow({ item, locale, dateFormat }: { item: PlanItem; locale: string; dateFormat: Intl.DateTimeFormat }) {
  const { t } = useTranslation();
  const reason = planReason(t, item);
  const excluded = isExcluded(item);

  return (
    <div className={`dialog-row${excluded ? " is-excluded" : ""}`} role="row">
      <span className="dialog-path" role="cell">
        <span className="dialog-path-line">
          <span className={`badge${excluded ? " badge-warning" : ""}`}>{t(`del.confirm.verdicts.${item.verdict}`)}</span>
          <span className="dialog-path-text" title={item.path}>
            {item.path}
          </span>
        </span>
        {reason && <span className="dialog-reason">{reason}</span>}
      </span>
      <span className="cell-number muted" role="cell">
        {item.modified !== null ? dateFormat.format(item.modified) : "—"}
      </span>
      <span className="cell-number" role="cell">
        {formatBytes(item.size, locale)}
      </span>
    </div>
  );
}

// ---------- 진행 ----------

function Progress({
  flow,
  recovered,
  closeWarned,
  onCancel,
}: {
  flow: Extract<Flow, { phase: "running" }>;
  recovered: number;
  closeWarned: boolean;
  onCancel: () => void;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const paths = usePaths(flow.plan);
  const current = flow.current ? (paths.get(flow.current.seq) ?? null) : null;

  return (
    <>
      <h2 id="delete-dialog-title">{t("del.progress.title")}</h2>
      {recovered > 0 && <p className="notice">{t("del.result.recovered", { n: formatNumber(recovered, locale) })}</p>}
      <div role="status" className="dialog-status">
        <progress value={flow.done} max={flow.total} aria-label={t("del.progress.label")} />
        <p>
          {t("del.progress.count", { done: formatNumber(flow.done, locale), total: formatNumber(flow.total, locale) })}
        </p>
        {/* 중복 정리: 첫 항목 전에 남길 파일 전체를 다시 읽는다(큰 파일이면 오래 걸린다, 취소 가능). */}
        {flow.plan.keep && flow.done === 0 && <p className="muted">{t("del.keep.checking")}</p>}
        {current && (
          <p className="current-dir" title={current}>
            {current}
          </p>
        )}
        {flow.cancelling && <p className="muted">{t("del.progress.cancelling")}</p>}
        {closeWarned && <CloseWarning canCancel />}
        {flow.cancelFailed && (
          <p role="alert" className="selection-error">
            {t("del.progress.cancelFailed")}
          </p>
        )}
      </div>
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={onCancel} disabled={flow.cancelling}>
          {t("del.progress.cancel")}
        </button>
      </div>
    </>
  );
}

// ---------- 결과 ----------

const STATUS_ORDER: ItemStatus["status"][] = [
  "recycled",
  "needsCheck",
  "keepFailed",
  "failed",
  "changed",
  "blocked",
  "notAttempted",
];

function Result({
  plan,
  result,
  recovered,
  onClose,
}: {
  plan: PlanView;
  result: BatchResult;
  recovered: number;
  onClose: () => void;
}) {
  const { items, stopped, keepAfter } = result;
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [openError, setOpenError] = useState<string | null>(null);
  const paths = usePaths(plan);
  const counts = new Map<ItemStatus["status"], number>();
  for (const item of items) counts.set(item.status, (counts.get(item.status) ?? 0) + 1);
  const recycled = counts.get("recycled") ?? 0;
  // 확인 창에서 이미 제외한 항목도 결과에 남긴다(체크했지만 보내지 않은 파일을 끝까지 알 수 있게).
  const excluded = plan.items.filter(isExcluded);
  const total = items.length + excluded.length;
  // 보냄이 아닌 항목은 모두 경로와 사유를 보여 준다. 확인 필요가 맨 위.
  const others = items
    .filter((item) => item.status !== "recycled" || item.logFailed)
    .sort((a, b) => STATUS_ORDER.indexOf(a.status) - STATUS_ORDER.indexOf(b.status));

  async function open(action: () => Promise<void>) {
    setOpenError(null);
    try {
      await action();
    } catch {
      setOpenError(t("del.result.openFailed"));
    }
  }

  return (
    <>
      <h2 id="delete-dialog-title">{t("del.result.title")}</h2>
      {recovered > 0 && <p className="notice">{t("del.result.recovered", { n: formatNumber(recovered, locale) })}</p>}
      <p className="dialog-lead">
        {recycled === total
          ? t("del.result.allDone", { n: formatNumber(recycled, locale) })
          : t("del.result.summary", { n: formatNumber(recycled, locale) })}
      </p>
      {recycled !== total && (
        <ul className="dialog-counts">
          {STATUS_ORDER.filter((status) => counts.has(status)).map((status) => (
            <li key={status} className={status === "needsCheck" ? "is-alert" : undefined}>
              {t(`del.result.counts.${status}`)} {formatNumber(counts.get(status) ?? 0, locale)}
            </li>
          ))}
          {excluded.length > 0 && (
            <li>
              {t("del.result.counts.excluded")} {formatNumber(excluded.length, locale)}
            </li>
          )}
        </ul>
      )}
      {plan.keep && (
        <p className="muted">
          {t("del.keep.kept")} <span title={plan.keep.path}>{plan.keep.path}</span>
        </p>
      )}
      {stopped && (
        <p role={stopped === "cancelled" ? "status" : "alert"} className={stopped === "cancelled" ? "muted" : "notice"}>
          {stopped === "keepFailed"
            ? recycled === 0
              ? t("del.keep.stoppedNone")
              : t("del.keep.stoppedAfter", { n: formatNumber(recycled, locale) })
            : t(`del.result.stopped.${stopped}`)}
        </p>
      )}
      {keepAfter && (
        <p role="alert" className="notice">
          {t("del.keep.after", { reason: keepText(t, keepAfter) })}
        </p>
      )}
      {/* 앱은 폴더 변화를 감시하지 않는다. 앱 밖(휴지통)에서 복원한 파일은 다시 스캔해야 목록에 돌아온다. */}
      {recycled > 0 && <p className="muted">{t("del.result.restoreHint")}</p>}
      {others.length + excluded.length > 0 && (
        <div className="dialog-rows dialog-result-rows">
          {others.map((item) => (
            <ResultRow key={item.seq} item={item} path={paths.get(item.seq) ?? "—"} />
          ))}
          {excluded.map((item) => (
            <ExcludedRow key={`x${item.index}`} item={item} />
          ))}
        </div>
      )}
      {openError && (
        <p role="alert" className="selection-error">
          {openError}
        </p>
      )}
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={() => open(() => openLocation("recycleBin"))}>
          {t("del.result.openBin")}
        </button>
        <button type="button" className="btn" onClick={() => open(openDeleteLog)}>
          {t("del.result.openLog")}
        </button>
        <button type="button" className="btn btn-primary" onClick={onClose} autoFocus>
          {t("del.result.close")}
        </button>
      </div>
    </>
  );
}

function ResultRow({ item, path }: { item: ItemResult; path: string }) {
  const { t } = useTranslation();
  const alert = item.status === "needsCheck";
  const binPath = item.status === "recycled" || item.status === "needsCheck" ? item.binPath : null;
  const reason = statusText(t, item);

  return (
    <div className={`dialog-row${alert ? " is-alert" : ""}`}>
      <span className="dialog-path">
        <span className="dialog-path-line">
          <span className={`badge${alert || item.status === "failed" || item.status === "keepFailed" ? " badge-warning" : ""}`}>
            {t(`del.result.counts.${item.status}`)}
          </span>
          {item.logFailed && <span className="badge badge-warning">{t("del.result.logFailed")}</span>}
          <span className="dialog-path-text" title={path}>
            {path}
          </span>
        </span>
        {reason && <span className="dialog-reason">{reason}</span>}
        {binPath && <span className="dialog-reason">{t("del.result.binPath", { path: binPath })}</span>}
      </span>
    </div>
  );
}

/** 확인 창에서 보내지 않기로 한 항목(실행에 넘기지 않았다). */
function ExcludedRow({ item }: { item: PlanItem }) {
  const { t } = useTranslation();
  const reason = planReason(t, item);
  return (
    <div className="dialog-row is-excluded">
      <span className="dialog-path">
        <span className="dialog-path-line">
          <span className="badge badge-warning">{t(`del.confirm.verdicts.${item.verdict}`)}</span>
          <span className="dialog-path-text">{item.path}</span>
        </span>
        {reason && <span className="dialog-reason">{reason}</span>}
      </span>
    </div>
  );
}

// ---------- 새로고침 뒤 끝난 삭제 ----------

function DetachedDone({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const [openFailed, setOpenFailed] = useState(false);

  async function open() {
    setOpenFailed(false);
    try {
      await openDeleteLog();
    } catch {
      setOpenFailed(true);
    }
  }

  return (
    <>
      <h2 id="delete-dialog-title">{t("del.result.title")}</h2>
      <p>{t("del.detachedDone")}</p>
      {openFailed && (
        <p role="alert" className="selection-error">
          {t("del.result.openFailed")}
        </p>
      )}
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={open}>
          {t("del.result.openLog")}
        </button>
        <button type="button" className="btn btn-primary" onClick={onClose} autoFocus>
          {t("del.result.close")}
        </button>
      </div>
    </>
  );
}

/** 계획 안 순번 → 표시용 경로(항목이 최대 1만 개라 한 번 표로 만든다). */
function usePaths(plan: PlanView): Map<number, string> {
  return useMemo(() => {
    const paths = new Map<number, string>();
    for (const item of plan.items) if (item.verdict === "ready") paths.set(item.seq, item.path);
    return paths;
  }, [plan]);
}
