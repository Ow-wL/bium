// 제거 창(v0.7 설계 2.3, 6장). 준비 결과에 따라 확인 창·설정 안내·막힘·다시 불러오기 안내를 보이고,
// 실행하면 진행 창(취소 버튼 없음) → 결과 창(다시 확인)으로 바뀐다.
// 브라우저의 모달 대화 상자(`<dialog>`)라 떠 있는 동안 뒤 화면은 누를 수 없다.
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  openInstalledApps,
  type Outcome,
  type Prepared,
  type ProgramBlock,
  type ProgramView,
  type RunError,
  type UninstallPlan,
} from "./api";

export type UninstallFlow =
  | { phase: "idle" }
  | { phase: "preparing"; name: string }
  | { phase: "prepared"; name: string; result: Prepared }
  | { phase: "error"; name: string }
  /** 실행 요청을 보냈다(기록을 열고 계획을 다시 확인하는 중). */
  | { phase: "starting"; name: string }
  /** 제거 프로그램이 실행 중이다. `children`: 첫 프로세스는 끝났지만 그 프로세스가 띄운 프로세스가 남아 있다. */
  | { phase: "running"; name: string; job: string | null; children: boolean; stopping: boolean }
  | {
      phase: "done";
      name: string;
      job: string;
      outcome: Outcome;
      /** 실행 뒤 기록을 쓰지 못했다. 다시 확인하지 않는다. */
      logFailed: boolean;
      rechecking: boolean;
      recheckFailed: boolean;
    }
  | { phase: "runError"; name: string; error: RunError };

/** 닫으면 안 되는(Esc로도) 단계. */
function busy(flow: UninstallFlow): boolean {
  return flow.phase === "preparing" || flow.phase === "starting" || flow.phase === "running";
}

export function UninstallDialog({
  flow,
  closeWarned,
  onClose,
  onReload,
  onRun,
  onStopWaiting,
  onRecheck,
}: {
  flow: UninstallFlow;
  /** 제거 중 창 닫기를 Rust가 한 번 멈췄다. */
  closeWarned: boolean;
  onClose: () => void;
  onReload: () => void;
  onRun: (plan: UninstallPlan) => void;
  onStopWaiting: () => void;
  onRecheck: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const open = flow.phase !== "idle";

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  }, [open]);

  return (
    <dialog
      ref={ref}
      className="delete-dialog uninstall-dialog"
      aria-labelledby="uninstall-dialog-title"
      onCancel={(e) => {
        // Esc: 준비·실행 중에는 닫지 않는다(결과가 오면 닫을 수 있다).
        e.preventDefault();
        if (!busy(flow)) onClose();
      }}
    >
      {open && (
        <Body
          flow={flow}
          closeWarned={closeWarned}
          onClose={onClose}
          onReload={onReload}
          onRun={onRun}
          onStopWaiting={onStopWaiting}
          onRecheck={onRecheck}
        />
      )}
    </dialog>
  );
}

function Body({
  flow,
  closeWarned,
  onClose,
  onReload,
  onRun,
  onStopWaiting,
  onRecheck,
}: {
  flow: Exclude<UninstallFlow, { phase: "idle" }>;
  closeWarned: boolean;
  onClose: () => void;
  onReload: () => void;
  onRun: (plan: UninstallPlan) => void;
  onStopWaiting: () => void;
  onRecheck: () => void;
}) {
  const { t } = useTranslation();
  const title = <h2 id="uninstall-dialog-title">{t("programs.dialog.title")}</h2>;

  if (flow.phase === "starting" || flow.phase === "running") {
    const running = flow.phase === "running";
    return (
      <>
        {title}
        <p role="status" className="muted">
          {running ? t("programs.run.running", { name: flow.name }) : t("programs.run.starting")}
        </p>
        <progress className="dialog-progress" />
        {running && flow.children && (
          <div className="notice">
            <p>{t("programs.run.children")}</p>
            <button type="button" className="btn btn-sm" onClick={onStopWaiting} disabled={flow.stopping}>
              {t("programs.run.stopWaiting")}
            </button>
          </div>
        )}
        {closeWarned && <CloseWarning />}
      </>
    );
  }
  if (flow.phase === "done") {
    return <Result title={title} flow={flow} onClose={onClose} onRecheck={onRecheck} />;
  }
  if (flow.phase === "runError") {
    const error = flow.error;
    if (error.kind === "stale") {
      return (
        <>
          {title}
          <p role="alert" className="notice">
            {t("programs.run.stale")}
          </p>
          <div className="dialog-actions">
            <button type="button" className="btn" onClick={onClose}>
              {t("common.close")}
            </button>
            <button type="button" className="btn btn-primary" onClick={onReload} autoFocus>
              {t("programs.dialog.reload")}
            </button>
          </div>
        </>
      );
    }
    const text = error.kind === "elevated" ? t("programs.elevatedNotice") : t(`programs.run.errors.${error.kind}`);
    return <Message title={title} text={text} onClose={onClose} />;
  }

  if (flow.phase === "preparing") {
    return (
      <>
        {title}
        <p role="status" className="muted">
          {t("programs.dialog.preparing")}
        </p>
        <progress className="dialog-progress" />
      </>
    );
  }
  if (flow.phase === "error") {
    return (
      <Message title={title} text={t("programs.dialog.failed")} onClose={onClose} />
    );
  }
  const result = flow.result;
  switch (result.kind) {
    case "plan":
      return <Confirm title={title} plan={result} onCancel={onClose} onRun={() => onRun(result)} />;
    case "fallback":
      return (
        <Message
          title={title}
          text={t("programs.dialog.fallback", { reason: t(`programs.fallbacks.${result.reason.kind}`) })}
          onClose={onClose}
          settings
        />
      );
    case "blocked":
      return (
        <Message
          title={title}
          text={blockText(t, result.block)}
          onClose={onClose}
          settings={result.block.kind === "selfApp"}
        />
      );
    case "elevated":
      return <Message title={title} text={t("programs.elevatedNotice")} onClose={onClose} />;
    case "stale":
      return (
        <>
          {title}
          <p role="alert" className="notice">
            {t("programs.dialog.stale")}
          </p>
          <div className="dialog-actions">
            <button type="button" className="btn" onClick={onClose}>
              {t("common.close")}
            </button>
            <button type="button" className="btn btn-primary" onClick={onReload} autoFocus>
              {t("programs.dialog.reload")}
            </button>
          </div>
        </>
      );
  }
}

/** 안내 한 줄과 닫기(필요하면 "설치된 앱 열기"). */
function Message({
  title,
  text,
  onClose,
  settings = false,
}: {
  title: React.ReactNode;
  text: string;
  onClose: () => void;
  settings?: boolean;
}) {
  const { t } = useTranslation();
  const [openFailed, setOpenFailed] = useState(false);

  function openSettings() {
    setOpenFailed(false);
    openInstalledApps().then(onClose, () => setOpenFailed(true));
  }

  return (
    <>
      {title}
      <p role="alert" className="notice">
        {text}
      </p>
      {openFailed && <p className="selection-error">{t("programs.dialog.openFailed")}</p>}
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={onClose} autoFocus>
          {t("common.close")}
        </button>
        {settings && (
          <button type="button" className="btn btn-primary" onClick={openSettings}>
            {t("programs.dialog.openSettings")}
          </button>
        )}
      </div>
    </>
  );
}

/** 확인 창(설계 2.3). 처음 초점은 취소. 실행할 명령 전문을 그대로 보인다(선택해 복사할 수 있다). */
function Confirm({
  title,
  plan,
  onCancel,
  onRun,
}: {
  title: React.ReactNode;
  plan: UninstallPlan;
  onCancel: () => void;
  onRun: () => void;
}) {
  const { t } = useTranslation();
  const none = t("programs.dialog.none");
  const command = plan.args ? `"${plan.exe}" ${plan.args}` : `"${plan.exe}"`;

  return (
    <>
      {title}
      <p className="dialog-lead">{t("programs.dialog.lead", { name: plan.name })}</p>
      <dl className="plan-fields">
        <dt>{t("programs.dialog.publisher")}</dt>
        <dd>
          {plan.publisher ?? none}
          {plan.publisher && <span className="muted plan-note">{t("programs.dialog.publisherNote")}</span>}
        </dd>
        <dt>{t("programs.dialog.version")}</dt>
        <dd>{plan.version ?? none}</dd>
        <dt>{t("programs.dialog.view")}</dt>
        <dd>{viewText(t, plan.view)}</dd>
        <dt>{t("programs.dialog.location")}</dt>
        <dd className="plan-path">{plan.installLocation ?? none}</dd>
        {plan.productCode && (
          <>
            <dt>{t("programs.dialog.productCode")}</dt>
            <dd className="plan-path">{plan.productCode}</dd>
          </>
        )}
        <dt>{t("programs.dialog.command")}</dt>
        <dd>
          <pre className="plan-command">{command}</pre>
        </dd>
      </dl>
      {plan.mayElevate && <p className="note">{t("programs.dialog.uac")}</p>}
      <p className="note">{t("programs.dialog.notice")}</p>
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={onCancel} autoFocus>
          {t("programs.dialog.cancel")}
        </button>
        <button type="button" className="btn btn-primary" onClick={onRun}>
          {t("programs.dialog.run")}
        </button>
      </div>
    </>
  );
}

/** 결과 창(설계 3.2, 6장). 판정과 그 근거를 보이고, 확정하지 못한 결과는 "다시 확인"할 수 있다. */
function Result({
  title,
  flow,
  onClose,
  onRecheck,
}: {
  title: React.ReactNode;
  flow: Extract<UninstallFlow, { phase: "done" }>;
  onClose: () => void;
  onRecheck: () => void;
}) {
  const { t } = useTranslation();
  const { outcome } = flow;
  const msi = outcome.observation.msi !== undefined;
  const result = outcome.result;
  // Rust `outcome::recheck`가 올릴 수 있는 결과에만 보인다: 프로세스가 끝난 것을 봤고(MSI는 종료 코드 0까지).
  // 다시 시작 필요는 다시 시작이 빠진 증거라 이번 실행 안에서는 다시 확인으로 바꾸지 않는다.
  const canRecheck =
    outcome.verdict === "notConfirmed" &&
    !flow.logFailed &&
    result.kind === "exited" &&
    // 자식 상태를 모르면(작업 개체 없음·조회 실패) 다시 봐도 알 수 없다.
    result.children !== "unknown" &&
    (!msi || result.code === 0);
  const needsSettings = result.kind === "notStarted" && result.reason === "elevationRequired";
  const [openFailed, setOpenFailed] = useState(false);

  function openSettings() {
    setOpenFailed(false);
    openInstalledApps().then(onClose, () => setOpenFailed(true));
  }

  return (
    <>
      {title}
      <p role={outcome.verdict === "removed" ? "status" : "alert"} className={outcome.verdict === "removed" ? "dialog-lead" : "notice"}>
        {verdictText(t, flow.name, outcome)}
      </p>
      {canRecheck && <p className="note">{t("programs.result.recheckHint")}</p>}
      {!msi && result.kind === "exited" && result.code !== null && (
        <p className="muted">{t("programs.result.exitCode", { code: result.code })}</p>
      )}
      {flow.logFailed && <p className="selection-error">{t("programs.result.logFailed")}</p>}
      {flow.recheckFailed && <p className="selection-error">{t("programs.result.recheckFailed")}</p>}
      {openFailed && <p className="selection-error">{t("programs.dialog.openFailed")}</p>}
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={onClose} autoFocus>
          {t("common.close")}
        </button>
        {needsSettings && (
          <button type="button" className="btn btn-primary" onClick={openSettings}>
            {t("programs.dialog.openSettings")}
          </button>
        )}
        {canRecheck && (
          <button type="button" className="btn btn-primary" onClick={onRecheck} disabled={flow.rechecking}>
            {t("programs.result.recheck")}
          </button>
        )}
      </div>
    </>
  );
}

/** 판정 문장. 등록이 사라진 것만으로 "제거됨"이라 하지 않는 경우(취소·실패)를 구분해 보인다. */
function verdictText(t: TFunction, name: string, outcome: Outcome): string {
  const result = outcome.result;
  switch (outcome.verdict) {
    case "removed":
      return t("programs.result.removed", { name });
    case "rebootPending":
      return t("programs.result.rebootPending", { name });
    case "cancelled":
      return result.kind === "elevationDeclined"
        ? t("programs.result.elevationDeclined")
        : t("programs.result.cancelled");
    case "failed":
      if (result.kind === "notStarted") {
        return t(`programs.result.notStarted.${result.reason}`, { code: result.code ?? "?" });
      }
      if (result.kind === "exited" && result.code === 1618) return t("programs.result.msiBusy");
      return t("programs.result.msiFailed", { code: result.kind === "exited" ? (result.code ?? "?") : "?" });
    case "notConfirmed": {
      const { registry, msi: product } = outcome.observation;
      if (result.kind === "noHandle" || result.kind === "waitFailed") {
        return t("programs.result.unknownEnd");
      }
      // MSI 종료 코드를 얻지 못했거나 자식 상태를 모르면 끝난 결과를 모른다(다시 확인으로도 알 수 없다).
      if (result.kind === "exited" && ((product !== undefined && result.code === null) || result.children === "unknown")) {
        return t("programs.result.unknownEnd");
      }
      if (result.kind === "exited" && result.children === "notWaited") {
        return t("programs.result.childrenLeft");
      }
      if (registry === "absent") {
        return product === "installed" ? t("programs.result.msiStillInstalled") : t("programs.result.msiUnknown");
      }
      return t(`programs.result.${registry}`);
    }
  }
}

/** 제거 중 창 닫기를 Rust가 한 번 멈췄을 때의 안내. "지금 닫기"나 닫기를 한 번 더 누르면 닫힌다. */
function CloseWarning() {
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
        <p>{t("programs.run.closeNotice")}</p>
        {failed && <p className="selection-error">{t("del.progress.closeNowFailed")}</p>}
        <button type="button" className="btn btn-sm" onClick={closeNow}>
          {t("del.progress.closeNow")}
        </button>
      </div>
    </div>
  );
}

export function viewText(t: TFunction, view: ProgramView): string {
  return t(`programs.views.${view}`);
}

export function blockText(t: TFunction, block: ProgramBlock): string {
  return t(`programs.blocks.${block.kind}`);
}
