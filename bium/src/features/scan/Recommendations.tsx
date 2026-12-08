import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatBytes, formatNumber } from "../../lib/format";
import {
  AGE_PERIODS,
  getLargeFiles,
  getOldFiles,
  measureLocations,
  openLocation,
  revealItem,
  revealTempFile,
  toErrorInfo,
  type AgePeriod,
  type Caution,
  type FileCategory,
  type LocationKind,
  type LocationReport,
  type LocationSummary,
  type RecList,
  type ScanId,
} from "./api";
import { listErrorKey, revealErrorKey } from "./messages";

/** 목록마다 보여 줄 최대 개수. Rust 상한(500)보다 작게, 한 번 훑어볼 만큼. */
const LIST_LIMIT = 100;
/** "오래 수정되지 않은 파일"의 최소 크기. 작은 파일은 오래됐어도 공간에 거의 영향이 없다. */
const OLD_MIN_SIZE = 50 * 1024 * 1024;

type ListKind = "large" | "old" | "temp";
const LIST_KINDS: ListKind[] = ["large", "old", "temp"];

/** 목록 한 행. 세 목록(큰 파일, 오래된 파일, 임시 파일)과 중복 파일 목록이 같은 모양으로 그린다. */
export interface Row {
  key: string;
  name: string;
  folder: string;
  size: number;
  modified: number | null;
  category: FileCategory;
  caution: Caution | null;
  /** 탐색기에서 위치 보기. 경로가 아니라 ID(또는 측정 번호와 순번)를 보낸다. */
  reveal: () => Promise<void>;
  /** 주의 표시 외에 더 붙일 배지(예: 하드 링크). */
  badges?: { key: string; label: string; title: string }[];
}

/**
 * 정리 추천 탭(F-REC-1 ~ 4). 위에는 임시 폴더·다운로드·휴지통 요약, 아래에는 고른 목록 하나.
 * 읽기 전용이다. 선택은 "탐색기에서 위치 보기"를 위한 것이고 삭제용 선택(체크)은 없다.
 */
export function RecommendView({ scanId }: { scanId: ScanId }) {
  const { t } = useTranslation();
  const locations = useLocations(scanId);
  const [kind, setKind] = useState<ListKind>("large");
  const [period, setPeriod] = useState<AgePeriod>("oneYear");

  return (
    <div className="rec-view">
      <LocationsSection state={locations.state} onRemeasure={locations.measure} />
      <section className="card rec-card" aria-labelledby="rec-list-title">
        <div className="rec-head">
          <div className="segmented" role="tablist" aria-label={t("tabs.recommend")} id="rec-list-title">
            {LIST_KINDS.map((k) => (
              <button
                key={k}
                type="button"
                role="tab"
                aria-selected={kind === k}
                className={kind === k ? "is-active" : undefined}
                onClick={() => setKind(k)}
              >
                {t(`rec.lists.${k}`)}
              </button>
            ))}
          </div>
          {kind === "old" && (
            <label className="header-select">
              <span>{t("rec.period")}</span>
              <select value={period} onChange={(e) => setPeriod(e.target.value as AgePeriod)}>
                {AGE_PERIODS.map((p) => (
                  <option key={p} value={p}>
                    {t(`rec.periods.${p}`)}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
        {kind === "temp" ? (
          <TempFileList state={locations.state} />
        ) : (
          <ScanFileList key={kind} scanId={scanId} kind={kind} period={period} />
        )}
      </section>
      <p className="note rec-note">{t("rec.readOnlyNote")}</p>
    </div>
  );
}

// ---------- 위치 요약 ----------

type LocationsState =
  | { status: "measuring"; previous: LocationReport | null }
  | { status: "done"; report: LocationReport }
  | { status: "failed"; kind: string; previous: LocationReport | null };

function reportOf(state: LocationsState): LocationReport | null {
  return state.status === "done" ? state.report : state.previous;
}

/** "이미 측정 중"이면 이만큼 기다렸다 다시 묻는다. 새 스캔 직후 이전 측정이 멈추는 데 잠깐 걸린다. */
const BUSY_RETRY_MS = 400;
const BUSY_RETRIES = 10;

/** 탭을 처음 열 때 한 번 측정하고, "다시 측정"을 누르면 다시 한다. 늦게 온 이전 응답은 버린다. */
function useLocations(scanId: ScanId) {
  const [state, setState] = useState<LocationsState>({ status: "measuring", previous: null });
  const requestRef = useRef(0);

  const measure = useCallback(() => {
    const request = ++requestRef.current;
    setState((prev) => ({ status: "measuring", previous: reportOf(prev) }));
    const attempt = (left: number) => {
      measureLocations(scanId)
        .then((report) => request === requestRef.current && setState({ status: "done", report }))
        .catch((reason) => {
          if (request !== requestRef.current) return;
          const kind = toErrorInfo(reason).kind;
          if (kind === "alreadyRunning" && left > 0) {
            setTimeout(() => request === requestRef.current && attempt(left - 1), BUSY_RETRY_MS);
            return;
          }
          setState((prev) => ({ status: "failed", kind, previous: reportOf(prev) }));
        });
    };
    attempt(BUSY_RETRIES);
  }, [scanId]);

  useEffect(() => {
    measure();
    return () => {
      // 화면이 사라진 뒤 온 응답은 반영하지 않는다. 측정 자체는 새 스캔이 시작되면 Rust가 멈춘다.
      requestRef.current += 1;
    };
  }, [measure]);

  return { state, measure };
}

function LocationsSection({ state, onRemeasure }: { state: LocationsState; onRemeasure: () => void }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const report = reportOf(state);
  const measuring = state.status === "measuring";

  return (
    <section className="rec-locations" aria-labelledby="rec-locations-title" aria-busy={measuring}>
      <div className="rec-section-head">
        <h3 id="rec-locations-title">{t("rec.locations.title")}</h3>
        <span className="muted" role="status">
          {measuring
            ? t("rec.locations.measuring")
            : report &&
              t("rec.locations.measuredAt", {
                time: new Intl.DateTimeFormat(locale, { timeStyle: "short" }).format(report.measuredAt),
              })}
        </span>
        {state.status === "failed" && (
          <span role="alert" className="selection-error">
            {t(measureErrorKey(state.kind))}
          </span>
        )}
        <button type="button" className="btn btn-sm" onClick={onRemeasure} disabled={measuring}>
          {t("rec.locations.remeasure")}
        </button>
      </div>
      <div className="loc-grid">
        {(report?.locations ?? []).map((location) => (
          <LocationCard key={location.kind} location={location} dimmed={measuring} />
        ))}
        {!report &&
          (["userTemp", "windowsTemp", "downloads", "recycleBin"] as const).map((kind) => (
            <div key={kind} className="loc-card is-placeholder" aria-hidden="true">
              <strong>{t(`rec.locations.names.${kind}`)}</strong>
              <span className="loc-size">—</span>
            </div>
          ))}
      </div>
    </section>
  );
}

type ActionState = { status: "idle" } | { status: "pending" } | { status: "failed"; kind: string };

function LocationCard({ location, dimmed }: { location: LocationSummary; dimmed: boolean }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [action, setAction] = useState<ActionState>({ status: "idle" });
  const measured = location.status === "ok" || location.status === "partial" || location.status === "cancelled";
  // 측정한 위치만 연다. 접근 권한이 없는 폴더를 탐색기로 열면 "계속"을 눌러 권한을 영구히 바꾸게 할 수 있어 열지 않는다.
  const canOpen = measured && (location.kind === "recycleBin" || location.path !== null);

  async function handleOpen(kind: LocationKind) {
    setAction({ status: "pending" });
    try {
      await openLocation(kind);
      setAction({ status: "idle" });
    } catch (reason) {
      setAction({ status: "failed", kind: toErrorInfo(reason).kind });
    }
  }

  return (
    <div className={`loc-card${dimmed ? " is-dimmed" : ""}`}>
      <div className="loc-title">
        {/* 경로는 이름에 마우스를 올리면 보인다(카드를 낮게 유지). */}
        <strong title={location.path ?? undefined}>{t(`rec.locations.names.${location.kind}`)}</strong>
        {canOpen && (
          <button
            type="button"
            className="link-button loc-open"
            disabled={action.status === "pending"}
            title={location.path ?? undefined}
            onClick={() => handleOpen(location.kind)}
          >
            {location.kind === "recycleBin" ? t("rec.locations.openRecycleBin") : t("rec.locations.open")}
          </button>
        )}
      </div>
      <div className="loc-numbers">
        <span className="loc-size">{measured ? formatBytes(location.size, locale) : "—"}</span>
        {measured && (
          <span className="muted">
            {location.kind === "recycleBin"
              ? t("rec.locations.items", { n: formatNumber(location.count, locale) })
              : t("rec.locations.files", { n: formatNumber(location.count, locale) })}
          </span>
        )}
        {location.status !== "ok" && (
          <span className="badge badge-warning" title={statusHelp(location, t, locale)}>
            {t(`rec.locations.status.${location.status}`)}
          </span>
        )}
      </div>
      <p className="loc-explain">{t(`rec.locations.explain.${location.kind}`)}</p>
      {action.status === "failed" && (
        <p role="alert" className="selection-error">
          {t(revealErrorKey(action.kind))}
        </p>
      )}
    </div>
  );
}

function statusHelp(location: LocationSummary, t: ReturnType<typeof useTranslation>["t"], locale: string) {
  switch (location.status) {
    case "partial":
      return t("rec.locations.statusHelp.partial", { n: formatNumber(location.skipped, locale) });
    case "unavailable":
      return t("rec.locations.statusHelp.unavailable");
    case "accessDenied":
      return t("rec.locations.statusHelp.accessDenied");
    case "sameAsUserTemp":
      return t("rec.locations.statusHelp.sameAsUserTemp");
    default:
      return undefined;
  }
}

const MEASURE_ERROR_KEYS = {
  alreadyRunning: "rec.locations.errors.alreadyRunning",
  staleScan: "rec.locations.errors.staleScan",
  cancelled: "rec.locations.errors.cancelled",
} as const;
type MeasureErrorKey = (typeof MEASURE_ERROR_KEYS)[keyof typeof MEASURE_ERROR_KEYS] | "rec.locations.errors.failed";

function measureErrorKey(kind: string): MeasureErrorKey {
  return (MEASURE_ERROR_KEYS as Record<string, MeasureErrorKey>)[kind] ?? "rec.locations.errors.failed";
}

// ---------- 목록 ----------

type ListState = { status: "loading" } | { status: "done"; list: RecList } | { status: "failed"; kind: string };

/** 스캔 결과에서 고르는 두 목록(큰 파일, 오래 수정되지 않은 파일). */
function ScanFileList({ scanId, kind, period }: { scanId: ScanId; kind: "large" | "old"; period: AgePeriod }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [state, setState] = useState<ListState>({ status: "loading" });

  useEffect(() => {
    let active = true;
    setState({ status: "loading" });
    const request =
      kind === "large"
        ? getLargeFiles(scanId, LIST_LIMIT)
        : getOldFiles(scanId, period, OLD_MIN_SIZE, LIST_LIMIT);
    request
      .then((list) => active && setState({ status: "done", list }))
      .catch((reason) => active && setState({ status: "failed", kind: toErrorInfo(reason).kind }));
    return () => {
      active = false;
    };
  }, [scanId, kind, period]);

  const explain =
    kind === "large" ? t("rec.explain.large") : t("rec.explain.old", { size: formatBytes(OLD_MIN_SIZE, locale) });

  if (state.status !== "done") {
    return (
      <>
        <p className="rec-explain">{explain}</p>
        {state.status === "loading" ? (
          <p className="rec-message muted">{t("rec.loading")}</p>
        ) : (
          <p role="alert" className="rec-message">
            {t(listErrorKey(state.kind))}
          </p>
        )}
      </>
    );
  }

  const { list } = state;
  const rows: Row[] = list.items.map((file) => ({
    ...file,
    key: String(file.id),
    reveal: () => revealItem(scanId, file.id),
  }));
  const summary = (
    <>
      {t("rec.matched", {
        count: formatNumber(list.matchedCount, locale),
        size: formatBytes(list.matchedSize, locale),
      })}
      {list.matchedCount > list.items.length && ` · ${t("rec.showingTop", { n: list.items.length })}`}
      {list.partial && (
        <span className="badge badge-warning" title={t("rec.partialNotice")}>
          {t("rec.partialBadge")}
        </span>
      )}
    </>
  );

  return <FileRows key={`${kind}-${period}`} explain={explain} summary={summary} rows={rows} emptyText={t("rec.empty")} />;
}

/** 임시 폴더의 큰 파일. 위치 측정 결과에 함께 들어 있다. */
function TempFileList({ state }: { state: LocationsState }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const report = reportOf(state);
  const explain = t("rec.explain.temp");

  if (!report) {
    return (
      <>
        <p className="rec-explain">{explain}</p>
        {state.status === "failed" ? (
          <p role="alert" className="rec-message">
            {t("rec.tempFailed")}
          </p>
        ) : (
          <p className="rec-message muted">{t("rec.locations.measuring")}</p>
        )}
      </>
    );
  }
  const rows: Row[] = report.tempFiles.map((file) => ({
    ...file,
    key: `${report.measureId}-${file.index}`,
    reveal: () => revealTempFile(report.measureId, file.index),
  }));
  // 다시 측정이 실패해 이전 결과를 보여 줄 때는 언제 측정한 목록인지 밝힌다.
  const summary =
    state.status === "failed" ? (
      <span className="selection-error">
        {t("rec.tempPrevious", {
          time: new Intl.DateTimeFormat(locale, { timeStyle: "short" }).format(report.measuredAt),
        })}
      </span>
    ) : null;
  return <FileRows key={report.measureId} explain={explain} summary={summary} rows={rows} emptyText={t("rec.tempEmpty")} />;
}

/** 선택 정보 줄 + 머리 줄 + 행들. 행을 고르고 "탐색기에서 위치 보기"를 누른다(두 번 눌러도 된다). */
export function FileRows({
  explain,
  summary,
  rows,
  emptyText,
}: {
  explain: string;
  summary: React.ReactNode;
  rows: Row[];
  emptyText: string;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [reveal, setReveal] = useState<ActionState>({ status: "idle" });
  const requestRef = useRef(0);
  const selected = rows.find((row) => row.key === selectedKey) ?? null;
  const dateFormat = new Intl.DateTimeFormat(locale, { dateStyle: "medium" });

  const rowRefs = useRef(new Map<string, HTMLDivElement>());

  function select(key: string) {
    requestRef.current += 1;
    setSelectedKey(key);
    setReveal({ status: "idle" });
  }

  /** 목록 안에서는 위·아래 화살표, Home·End로 옮긴다. Tab은 목록 전체에서 한 번만 멈춘다. */
  function onRowKeyDown(e: React.KeyboardEvent, index: number) {
    const moves: Record<string, number> = { ArrowDown: index + 1, ArrowUp: index - 1, Home: 0, End: rows.length - 1 };
    if (e.key in moves) {
      e.preventDefault();
      const next = rows[Math.max(0, Math.min(rows.length - 1, moves[e.key]))];
      select(next.key);
      rowRefs.current.get(next.key)?.focus();
    } else if (e.key === "Enter") {
      e.preventDefault();
      void handleReveal(rows[index]);
    } else if (e.key === " ") {
      e.preventDefault();
      select(rows[index].key);
    }
  }
  const focusKey = selected?.key ?? rows[0]?.key;

  async function handleReveal(row: Row) {
    const request = ++requestRef.current;
    setReveal({ status: "pending" });
    try {
      await row.reveal();
      if (request === requestRef.current) setReveal({ status: "idle" });
    } catch (reason) {
      if (request === requestRef.current) setReveal({ status: "failed", kind: toErrorInfo(reason).kind });
    }
  }

  return (
    <>
      <p className="rec-explain">{explain}</p>
      {summary && <p className="rec-summary">{summary}</p>}
      <div className="selection-bar" role="region" aria-label={t("selection.label")}>
        <div className="selection-info">
          {selected ? (
            <>
              <span className={`swatch cat-${selected.category}`} aria-hidden="true" />
              <strong className="selection-name" title={selected.name}>
                {selected.name}
              </strong>
              <span className="muted">{formatBytes(selected.size, locale)}</span>
              {selected.caution && (
                <span className="selection-caution">{t(`rec.cautionHelp.${selected.caution}`)}</span>
              )}
              {!selected.caution && selected.badges?.[0] && (
                <span className="selection-caution">{selected.badges[0].title}</span>
              )}
            </>
          ) : (
            <span className="muted">{t("selection.label")}: —</span>
          )}
        </div>
        <div className="selection-actions">
          {reveal.status === "failed" && (
            <span role="alert" className="selection-error">
              {t(revealErrorKey(reveal.kind))}
            </span>
          )}
          <button
            type="button"
            className="btn"
            disabled={!selected || reveal.status === "pending"}
            onClick={() => selected && handleReveal(selected)}
          >
            {reveal.status === "pending" ? t("selection.revealing") : t("selection.reveal")}
          </button>
        </div>
      </div>
      {rows.length === 0 ? (
        <p className="rec-message muted">{emptyText}</p>
      ) : (
        <div className="rec-table">
          <div className="rec-row rec-row-head" aria-hidden="true">
            <span>{t("rec.columns.name")}</span>
            <span>{t("rec.columns.modified")}</span>
            <span>{t("rec.columns.size")}</span>
          </div>
          <div className="rec-rows" role="listbox" aria-label={t("rec.columns.name")}>
            {rows.map((row, index) => (
              <div
                key={row.key}
                ref={(el) => {
                  if (el) rowRefs.current.set(row.key, el);
                  else rowRefs.current.delete(row.key);
                }}
                role="option"
                tabIndex={row.key === focusKey ? 0 : -1}
                aria-selected={row.key === selectedKey}
                className={`rec-row${row.key === selectedKey ? " is-selected" : ""}`}
                onClick={() => select(row.key)}
                onDoubleClick={() => handleReveal(row)}
                onKeyDown={(e) => onRowKeyDown(e, index)}
              >
                <span className="rec-name">
                  <span className="rec-name-line">
                    <span className={`swatch cat-${row.category}`} aria-hidden="true" />
                    <span className="rec-file" title={row.name}>
                      {row.name}
                    </span>
                    {row.caution && (
                      <span className="badge badge-warning" title={t(`rec.cautionHelp.${row.caution}`)}>
                        {t(`rec.cautions.${row.caution}`)}
                      </span>
                    )}
                    {row.badges?.map((badge) => (
                      <span key={badge.key} className="badge" title={badge.title}>
                        {badge.label}
                      </span>
                    ))}
                  </span>
                  <span className="rec-folder" title={row.folder}>
                    {row.folder}
                  </span>
                </span>
                <span className="cell-number muted">
                  {row.modified !== null ? dateFormat.format(row.modified) : "—"}
                </span>
                <span className="cell-number">{formatBytes(row.size, locale)}</span>
              </div>
            ))}
          </div>
        </div>
      )}
    </>
  );
}
