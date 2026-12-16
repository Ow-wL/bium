// 제거 창(v0.7 설계 2.3, 6장). 준비 결과에 따라 확인 창·설정 안내·막힘·다시 불러오기 안내를 보인다.
// 브라우저의 모달 대화 상자(`<dialog>`)라 떠 있는 동안 뒤 화면은 누를 수 없다.
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { openInstalledApps, type Prepared, type ProgramBlock, type ProgramView, type UninstallPlan } from "./api";

export type UninstallFlow =
  | { phase: "idle" }
  | { phase: "preparing"; name: string }
  | { phase: "prepared"; name: string; result: Prepared }
  | { phase: "error"; name: string };

export function UninstallDialog({
  flow,
  onClose,
  onReload,
}: {
  flow: UninstallFlow;
  onClose: () => void;
  onReload: () => void;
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
        // Esc: 준비 중에는 닫지 않는다(결과가 오면 닫을 수 있다).
        e.preventDefault();
        if (flow.phase !== "preparing") onClose();
      }}
    >
      {open && <Body flow={flow} onClose={onClose} onReload={onReload} />}
    </dialog>
  );
}

function Body({
  flow,
  onClose,
  onReload,
}: {
  flow: Exclude<UninstallFlow, { phase: "idle" }>;
  onClose: () => void;
  onReload: () => void;
}) {
  const { t } = useTranslation();
  const title = <h2 id="uninstall-dialog-title">{t("programs.dialog.title")}</h2>;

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
      return <Confirm title={title} plan={result} onCancel={onClose} />;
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
function Confirm({ title, plan, onCancel }: { title: React.ReactNode; plan: UninstallPlan; onCancel: () => void }) {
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
        {/* 실행·대기·판정은 다음 단계(③)에서 연결한다. 그 전까지는 누를 수 없다. */}
        <button type="button" className="btn btn-primary" disabled>
          {t("programs.dialog.run")}
        </button>
      </div>
    </>
  );
}

export function viewText(t: TFunction, view: ProgramView): string {
  return t(`programs.views.${view}`);
}

export function blockText(t: TFunction, block: ProgramBlock): string {
  return t(`programs.blocks.${block.kind}`);
}
