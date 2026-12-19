// 제거 기록 화면(v0.8 설계 7장). 비움이 실행한 제거 작업과, 그 작업의 잔여물을 찾을 수 있는지를 보여 준다.
// 기록은 Rust가 읽기만 한다.
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { getUninstallHistory, type Eligibility, type UninstallHistory as History } from "./api";
import { viewText } from "./UninstallDialog";

/** `active`가 true가 될 때마다 기록을 다시 읽는다(그 사이 제거를 했을 수 있다). */
export function UninstallHistory({ active }: { active: boolean }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [history, setHistory] = useState<History | null>(null);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);

  // 조회가 겹치면(탭을 오가거나 새로 고침) 마지막 조회의 결과만 쓴다. 늦게 끝난 앞 조회가 덮지 않게.
  const latest = useRef(0);
  const load = useCallback(async () => {
    const id = ++latest.current;
    setLoading(true);
    setFailed(false);
    try {
      const next = await getUninstallHistory();
      if (id === latest.current) setHistory(next);
    } catch {
      if (id === latest.current) setFailed(true);
    } finally {
      if (id === latest.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (active) void load();
  }, [active, load]);

  const jobs = history?.jobs ?? [];

  return (
    <section className="card rec-card" aria-labelledby="history-title" aria-busy={loading}>
      <div className="rec-head">
        <h2 id="history-title" className="programs-title">
          {t("programs.history.title")}
        </h2>
        <button type="button" className="btn btn-sm history-refresh" onClick={() => void load()} disabled={loading}>
          {t("programs.refresh")}
        </button>
      </div>
      <p className="rec-explain">{t("programs.history.explain")}</p>
      {failed || history?.status === "unreadable" ? (
        <p role="alert" className="rec-message">
          {t("programs.history.unreadable")}
        </p>
      ) : !history ? (
        <p className="rec-message muted">{t("programs.loading")}</p>
      ) : jobs.length === 0 ? (
        <p className="rec-message muted">{t("programs.history.empty")}</p>
      ) : (
        <div className="rec-table history-table" role="table" aria-label={t("programs.history.title")}>
          <div className="rec-row rec-row-head" role="row">
            <span role="columnheader">{t("programs.history.columns.time")}</span>
            <span role="columnheader">{t("programs.history.columns.name")}</span>
            <span role="columnheader">{t("programs.columns.view")}</span>
            <span role="columnheader">{t("programs.history.columns.verdict")}</span>
            <span role="columnheader">{t("programs.history.columns.residue")}</span>
          </div>
          <div className="rec-rows" role="rowgroup">
            {jobs.map((job) => (
              <div key={job.jobId} className="rec-row" role="row">
                <span role="cell" className="programs-num">
                  {job.time !== null ? new Date(job.time).toLocaleString(locale) : ""}
                </span>
                <span className="rec-name" role="cell">
                  <span className="rec-file" title={job.name ?? undefined}>
                    {job.name ?? t("programs.history.noName")}
                  </span>
                  {job.publisher && <span className="rec-folder">{job.publisher}</span>}
                </span>
                <span role="cell">{job.view && <span className="badge">{viewText(t, job.view)}</span>}</span>
                <span role="cell">{verdictText(t, job.verdict)}</span>
                <span role="cell" className={job.eligibility.kind === "ready" ? undefined : "muted"}>
                  {eligibilityText(t, job.eligibility)}
                </span>
              </div>
            ))}
          </div>
        </div>
      )}
    </section>
  );
}

const VERDICTS = ["removed", "rebootPending", "cancelled", "failed", "notConfirmed", "interrupted"] as const;

function verdictText(t: TFunction, verdict: string | null): string {
  if (verdict === null) return t("programs.history.verdicts.none");
  const known = VERDICTS.find((v) => v === verdict);
  return known ? t(`programs.history.verdicts.${known}`) : t("programs.history.verdicts.unknown");
}

function eligibilityText(t: TFunction, eligibility: Eligibility): string {
  return t(`programs.history.eligibility.${eligibility.kind}`);
}
