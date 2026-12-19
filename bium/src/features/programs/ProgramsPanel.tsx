// 설치된 프로그램 화면(v0.7 설계 6장, F-UNI-1). 목록은 레지스트리를 읽기만 해서 만든다.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "@tauri-apps/api/core";
import { formatBytes, formatNumber } from "../../lib/format";
import {
  listPrograms,
  prepareUninstall,
  recheckUninstall,
  runUninstall,
  stopWaiting,
  takeRecoveredCount,
  type ProgramList,
  type ProgramRow,
  type RunError,
  type UninstallEvent,
  type UninstallPlan,
} from "./api";
import { UninstallDialog, blockText, viewText, type UninstallFlow } from "./UninstallDialog";
import { UninstallHistory } from "./UninstallHistory";

type ProgramsTab = "installed" | "history";
const PROGRAMS_TABS: ProgramsTab[] = ["installed", "history"];

/** `active`가 처음 true가 될 때 목록을 읽는다(앱 시작 때 레지스트리를 읽지 않게). */
export function ProgramsPanel({ active }: { active: boolean }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [list, setList] = useState<ProgramList | null>(null);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const [query, setQuery] = useState("");
  const [tab, setTab] = useState<ProgramsTab>("installed");
  const [flow, setFlow] = useState<UninstallFlow>({ phase: "idle" });
  const [closeWarned, setCloseWarned] = useState(false);
  // 실행하며 기록을 열 때 "중단됨"을 붙인 지난 작업 수(시작 알림이 그때 건너뛰었던 경우를 위해).
  const [recovered, setRecovered] = useState(0);
  // 창을 닫으면 초점을 누른 버튼으로 돌려준다(설계 6장).
  const opener = useRef<HTMLElement | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setFailed(false);
    try {
      setList(await listPrograms());
    } catch {
      setFailed(true);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (active && tab === "installed" && list === null && !loading && !failed) {
      void load();
    }
  }, [active, tab, list, loading, failed, load]);

  const rows = useMemo(() => {
    const items = list?.items ?? [];
    const needle = query.trim().toLocaleLowerCase(locale);
    if (!needle) return items;
    return items.filter(
      (row) =>
        row.name.toLocaleLowerCase(locale).includes(needle) ||
        (row.publisher ?? "").toLocaleLowerCase(locale).includes(needle),
    );
  }, [list, query, locale]);

  const total = list?.items.length ?? 0;

  // 제거 중 창 닫기를 Rust가 한 번 멈추면 진행 창에 안내를 보인다(설계 6장).
  useEffect(() => {
    if (!isTauri()) return;
    const unlisten = listen("uninstall-close-blocked", () => setCloseWarned(true));
    return () => {
      unlisten.then((stop) => stop()).catch(() => {});
    };
  }, []);

  async function startUninstall(row: ProgramRow, button: HTMLElement) {
    if (!list) return;
    opener.current = button;
    setFlow({ phase: "preparing", name: row.name });
    try {
      const result = await prepareUninstall(list.generation, row.id);
      setFlow({ phase: "prepared", name: row.name, result });
    } catch {
      setFlow({ phase: "error", name: row.name });
    }
  }

  function onEvent(event: UninstallEvent) {
    setFlow((current) => {
      if (current.phase !== "starting" && current.phase !== "running") return current;
      if (current.phase === "running" && current.job !== null && current.job !== event.job) return current;
      switch (event.kind) {
        case "started":
          return { phase: "running", name: current.name, job: event.job, children: false, stopping: false };
        case "childrenRunning":
          return {
            phase: "running",
            name: current.name,
            job: event.job,
            children: true,
            stopping: current.phase === "running" && current.stopping,
          };
        case "done":
          return {
            phase: "done",
            name: current.name,
            job: event.job,
            outcome: event.outcome,
            logFailed: event.logFailed,
            rechecking: false,
            recheckFailed: false,
          };
      }
    });
  }

  async function run(plan: UninstallPlan) {
    setCloseWarned(false);
    setFlow({ phase: "starting", name: plan.name });
    try {
      const started = await runUninstall(plan.token, onEvent);
      // 실행 알림이 응답보다 먼저 올 수 있다. 아직 시작 단계일 때만 바꾼다.
      setFlow((current) =>
        current.phase === "starting"
          ? { phase: "running", name: current.name, job: started.job, children: false, stopping: false }
          : current,
      );
    } catch (error) {
      setFlow({ phase: "runError", name: plan.name, error: toRunError(error) });
    }
    void collectRecovered();
  }

  /** 기록을 연 명령이 붙인 "중단됨" 수를 가져와 안내에 더한다(그 명령이 실패했어도). */
  async function collectRecovered() {
    try {
      const n = await takeRecoveredCount();
      if (n > 0) setRecovered((total) => total + n);
    } catch {
      // 안내만 놓친다. 기록 파일에는 남아 있다.
    }
  }

  async function stopWaitingForChildren() {
    if (flow.phase !== "running" || flow.job === null) return;
    const job = flow.job;
    setFlow((current) => (current.phase === "running" ? { ...current, stopping: true } : current));
    try {
      await stopWaiting(job);
    } catch {
      setFlow((current) => (current.phase === "running" ? { ...current, stopping: false } : current));
    }
  }

  async function recheck() {
    if (flow.phase !== "done") return;
    const job = flow.job;
    setFlow((current) => (current.phase === "done" ? { ...current, rechecking: true, recheckFailed: false } : current));
    try {
      const outcome = await recheckUninstall(job);
      setFlow((current) =>
        current.phase === "done" && current.job === job ? { ...current, outcome, rechecking: false } : current,
      );
    } catch {
      setFlow((current) =>
        current.phase === "done" && current.job === job
          ? { ...current, rechecking: false, recheckFailed: true }
          : current,
      );
    }
    void collectRecovered();
  }

  function closeDialog() {
    // 실행을 시도했으면 등록이 바뀌었을 수 있으므로 목록을 다시 읽는다.
    const ran = flow.phase === "done" || flow.phase === "runError";
    setFlow({ phase: "idle" });
    setCloseWarned(false);
    if (ran) void load();
    const target = opener.current;
    opener.current = null;
    // 목록을 다시 불러와 버튼이 없어졌으면 초점을 옮기지 않는다.
    if (target?.isConnected) target.focus();
  }

  function reloadFromDialog() {
    const ran = flow.phase === "done" || flow.phase === "runError";
    closeDialog();
    if (!ran) void load();
  }

  return (
    <div className="programs-view">
      <ProgramsTabs tab={tab} onChange={setTab} />
      <div
        id="programs-panel-history"
        role="tabpanel"
        aria-labelledby="programs-tab-history"
        tabIndex={0}
        hidden={tab !== "history"}
      >
        <UninstallHistory active={active && tab === "history"} />
      </div>
      <section
        className="card rec-card"
        id="programs-panel-installed"
        role="tabpanel"
        aria-labelledby="programs-tab-installed"
        tabIndex={0}
        aria-busy={loading}
        hidden={tab !== "installed"}
      >
        <div className="rec-head">
          <h2 id="programs-title" className="programs-title">
            {t("programs.title")}
          </h2>
          <span className="muted programs-count" role="status">
            {list
              ? query.trim()
                ? t("programs.countFiltered", {
                    shown: formatNumber(rows.length, locale),
                    total: formatNumber(total, locale),
                  })
                : t("programs.count", { n: formatNumber(total, locale) })
              : loading
                ? t("programs.loading")
                : ""}
          </span>
          <input
            type="search"
            className="search-input"
            placeholder={t("programs.search")}
            aria-label={t("programs.search")}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
          <button type="button" className="btn btn-sm" onClick={() => void load()} disabled={loading}>
            {t("programs.refresh")}
          </button>
        </div>
        <p className="rec-explain">{t("programs.explain")}</p>
        {list && (list.unreadable.length > 0 || list.skipped > 0) && (
          <p className="notice programs-notice" role="alert">
            {[
              list.unreadable.length > 0 &&
                t("programs.unreadable", {
                  views: list.unreadable.map((view) => viewText(t, view)).join(", "),
                }),
              list.skipped > 0 && t("programs.skipped", { n: formatNumber(list.skipped, locale) }),
            ]
              .filter(Boolean)
              .join(" ")}
          </p>
        )}
        {recovered > 0 && (
          <p className="notice programs-notice" role="alert">
            {t("programs.log.recovered", { n: formatNumber(recovered, locale) })}
          </p>
        )}
        {list?.elevated && (
          <p className="notice programs-notice" role="alert">
            {t("programs.elevatedNotice")}
          </p>
        )}
        {failed ? (
          <p role="alert" className="rec-message">
            {t("programs.failed")}
          </p>
        ) : !list ? null : rows.length === 0 ? (
          <p className="rec-message muted">{query.trim() ? t("programs.noMatch") : t("programs.empty")}</p>
        ) : (
          <div className="rec-table programs-table" role="table" aria-label={t("programs.title")}>
            <div className="rec-row rec-row-head" role="row">
              <span role="columnheader">{t("programs.columns.name")}</span>
              <span role="columnheader">{t("programs.columns.publisher")}</span>
              <span role="columnheader">{t("programs.columns.installed")}</span>
              <span role="columnheader">{t("programs.columns.size")}</span>
              <span role="columnheader">{t("programs.columns.view")}</span>
              <span role="columnheader" className="visually-hidden">
                {t("programs.columns.action")}
              </span>
            </div>
            <div className="rec-rows" role="rowgroup">
              {rows.map((row) => (
                <div key={row.id} className="rec-row" role="row">
                  <span className="rec-name" role="cell">
                    <span className="rec-file" title={row.name}>
                      {row.name}
                    </span>
                    {(row.version || row.block) && (
                      <span className="rec-folder">
                        {[row.version && t("programs.version", { version: row.version }), row.block && blockText(t, row.block)]
                          .filter(Boolean)
                          .join(" · ")}
                      </span>
                    )}
                  </span>
                  <span role="cell" className="programs-cell" title={row.publisher ?? undefined}>
                    {row.publisher ?? ""}
                  </span>
                  <span role="cell" className="programs-num">
                    {row.installDate ? formatDate(row.installDate, locale) : ""}
                  </span>
                  <span role="cell" className="programs-num">
                    {row.size !== null ? formatBytes(row.size, locale) : ""}
                  </span>
                  <span role="cell">
                    <span className="badge">{viewText(t, row.view)}</span>
                  </span>
                  <span role="cell" className="programs-action">
                    <button
                      type="button"
                      className="btn btn-sm"
                      aria-label={t("programs.uninstallLabel", { name: row.name, view: viewText(t, row.view) })}
                      disabled={!!row.block || list.elevated || flow.phase !== "idle" || loading}
                      onClick={(event) => void startUninstall(row, event.currentTarget)}
                    >
                      {t("programs.uninstall")}
                    </button>
                  </span>
                </div>
              ))}
            </div>
          </div>
        )}
      </section>
      <UninstallDialog
        flow={flow}
        closeWarned={closeWarned}
        onClose={closeDialog}
        onReload={reloadFromDialog}
        onRun={(plan) => void run(plan)}
        onStopWaiting={() => void stopWaitingForChildren()}
        onRecheck={() => void recheck()}
      />
    </div>
  );
}

/** 프로그램 화면의 두 보기: 설치된 프로그램 | 제거 기록(v0.8 설계 7장). 좌우 화살표로 옮긴다. */
function ProgramsTabs({ tab, onChange }: { tab: ProgramsTab; onChange: (tab: ProgramsTab) => void }) {
  const { t } = useTranslation();
  const refs = useRef<Record<ProgramsTab, HTMLButtonElement | null>>({ installed: null, history: null });

  function onKeyDown(event: React.KeyboardEvent) {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    const next = tab === "installed" ? "history" : "installed";
    onChange(next);
    refs.current[next]?.focus();
  }

  return (
    <div className="result-tabs programs-tabs" role="tablist" aria-label={t("programs.tabs.label")} onKeyDown={onKeyDown}>
      {PROGRAMS_TABS.map((id) => (
        <button
          key={id}
          ref={(el) => {
            refs.current[id] = el;
          }}
          id={`programs-tab-${id}`}
          type="button"
          role="tab"
          aria-selected={tab === id}
          aria-controls={`programs-panel-${id}`}
          tabIndex={tab === id ? 0 : -1}
          className={tab === id ? "is-active" : undefined}
          onClick={() => onChange(id)}
        >
          {t(`programs.tabs.${id}`)}
        </button>
      ))}
    </div>
  );
}

/** Rust `RunError`가 아닌 실패(명령 호출 자체의 실패 등)는 "failed"로 본다. */
function toRunError(error: unknown): RunError {
  const kind = (error as { kind?: unknown } | null)?.kind;
  return kind === "stale" || kind === "busy" || kind === "journalBusy" || kind === "elevated" || kind === "failed"
    ? { kind }
    : { kind: "failed" };
}

/** YYYY-MM-DD를 지역 형식 날짜로. 달력 계산은 Rust가 이미 확인했다. */
function formatDate(value: string, locale: string): string {
  const [year, month, day] = value.split("-").map(Number);
  return new Date(year, month - 1, day).toLocaleDateString(locale);
}
