// 설치된 프로그램 화면(v0.7 설계 6장, F-UNI-1). 목록은 레지스트리를 읽기만 해서 만든다.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatBytes, formatNumber } from "../../lib/format";
import { listPrograms, prepareUninstall, type ProgramList, type ProgramRow } from "./api";
import { UninstallDialog, blockText, viewText, type UninstallFlow } from "./UninstallDialog";

/** `active`가 처음 true가 될 때 목록을 읽는다(앱 시작 때 레지스트리를 읽지 않게). */
export function ProgramsPanel({ active }: { active: boolean }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [list, setList] = useState<ProgramList | null>(null);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const [query, setQuery] = useState("");
  const [flow, setFlow] = useState<UninstallFlow>({ phase: "idle" });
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
    if (active && list === null && !loading && !failed) {
      void load();
    }
  }, [active, list, loading, failed, load]);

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

  function closeDialog() {
    setFlow({ phase: "idle" });
    const target = opener.current;
    opener.current = null;
    // 목록을 다시 불러와 버튼이 없어졌으면 초점을 옮기지 않는다.
    if (target?.isConnected) target.focus();
  }

  function reloadFromDialog() {
    closeDialog();
    void load();
  }

  return (
    <div className="programs-view">
      <section className="card rec-card" aria-labelledby="programs-title" aria-busy={loading}>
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
      <UninstallDialog flow={flow} onClose={closeDialog} onReload={reloadFromDialog} />
    </div>
  );
}

/** YYYY-MM-DD를 지역 형식 날짜로. 달력 계산은 Rust가 이미 확인했다. */
function formatDate(value: string, locale: string): string {
  const [year, month, day] = value.split("-").map(Number);
  return new Date(year, month - 1, day).toLocaleDateString(locale);
}
