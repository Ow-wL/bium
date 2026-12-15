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
import type { BlockReason, Target } from "../delete/api";
import { CheckedBar, cannotCheckReason, RowCheck } from "../delete/CheckedBar";
import { useDeleteFlowContext } from "../delete/useDeleteFlow";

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
  /** 탐색기에서 위치 보기. 경로가 아니라 ID(또는 측정 번호와 순번)를 보낸다. 없으면 버튼을 끈다(무효가 된 측정). */
  reveal?: () => Promise<void>;
  /** 주의 표시 외에 더 붙일 배지(예: 하드 링크). */
  badges?: { key: string; label: string; title: string }[];
  /** 휴지통으로 보낼 때 Rust에 보낼 대상 ID. 없으면 체크 상자를 두지 않는다(중복 파일 목록 등). */
  target?: Target;
  /** 지울 수 없는 이유(Rust가 경로 규칙으로 미리 본 것). */
  block?: BlockReason;
}

/**
 * 중복 정리에서 행마다 "남길 파일" 라디오와 "휴지통으로" 체크 상자를 둔다(v0.6 설계 1장).
 * 있으면 일반 체크 상자 칸 대신 이 두 칸을 그린다. 선택 상태는 부르는 쪽(중복 탭)이 가진다.
 */
export interface DupPick {
  keepKey: string | null;
  removeKeys: ReadonlySet<string>;
  /** 남길 파일·지울 파일 어느 쪽으로도 고를 수 없는 이유(없으면 null). */
  reason: (row: Row) => string | null;
  onKeep: (row: Row) => void;
  onToggleRemove: (row: Row) => void;
}

/**
 * 정리 추천 탭(F-REC-1 ~ 4). 위에는 임시 폴더·다운로드·휴지통 요약, 아래에는 고른 목록 하나.
 * 행을 고르면 "탐색기에서 위치 보기", 체크하면 휴지통으로 보낼 수 있다(v0.5, 기본은 선택 없음: F-REC-5).
 */
export function RecommendView({ scanId }: { scanId: ScanId }) {
  const { t } = useTranslation();
  const epoch = useDeleteFlowContext()?.epoch ?? 0;
  const locations = useLocations(scanId, epoch);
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
          <ScanFileList key={kind} scanId={scanId} kind={kind} period={period} epoch={epoch} />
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
  | { status: "failed"; kind: string; previous: LocationReport | null }
  /** 삭제 결과가 반영되어 Rust가 측정 결과를 지웠다(설계 7.2). 다시 측정할 때까지 이전 숫자만 흐리게 보인다. */
  | { status: "stale"; previous: LocationReport | null };

function reportOf(state: LocationsState): LocationReport | null {
  return state.status === "done" ? state.report : state.previous;
}

/** "이미 측정 중"이면 이만큼 기다렸다 다시 묻는다. 새 스캔 직후 이전 측정이 멈추는 데 잠깐 걸린다. */
const BUSY_RETRY_MS = 400;
const BUSY_RETRIES = 10;

/**
 * 탭을 처음 열 때 한 번 측정하고, "다시 측정"을 누르면 다시 한다. 늦게 온 이전 응답은 버린다.
 * 삭제 결과가 반영되면(epoch) 측정 결과도 무효가 되므로(Rust가 지운다) "다시 측정" 안내로 바꾼다.
 * 자동으로 다시 재지 않는다: 확인이 필요한 파일이 목록에서 말없이 사라지지 않게, 다시 재는 때는 사용자가 정한다.
 */
function useLocations(scanId: ScanId, epoch: number) {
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

  const firstEpochRef = useRef(epoch);
  useEffect(() => {
    if (epoch === firstEpochRef.current) return;
    requestRef.current += 1;
    setState((prev) => ({ status: "stale", previous: reportOf(prev) }));
  }, [epoch]);

  return { state, measure };
}

function LocationsSection({ state, onRemeasure }: { state: LocationsState; onRemeasure: () => void }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const report = reportOf(state);
  const measuring = state.status === "measuring";
  const stale = state.status === "stale";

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
        {stale && (
          <span role="status" className="selection-error">
            {t("rec.locations.stale")}
          </span>
        )}
        <button type="button" className="btn btn-sm" onClick={onRemeasure} disabled={measuring}>
          {t("rec.locations.remeasure")}
        </button>
      </div>
      <div className="loc-grid">
        {(report?.locations ?? []).map((location) => (
          <LocationCard key={location.kind} location={location} dimmed={measuring || stale} />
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
function ScanFileList({
  scanId,
  kind,
  period,
  epoch,
}: {
  scanId: ScanId;
  kind: "large" | "old";
  period: AgePeriod;
  epoch: number;
}) {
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
    // epoch: 삭제 결과가 반영되면 다시 받는다.
  }, [scanId, kind, period, epoch]);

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
    target: { kind: "node", nodeId: file.id },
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

  // 체크는 그 목록 안에서만 유지한다(목록 종류·기간이 바뀌거나 삭제 결과가 반영되면 지운다).
  return (
    <FileRows
      key={`${kind}-${period}-${epoch}`}
      explain={explain}
      summary={summary}
      rows={rows}
      emptyText={t("rec.empty")}
    />
  );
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
        ) : state.status === "stale" ? (
          <p className="rec-message">{t("rec.tempStale")}</p>
        ) : (
          <p className="rec-message muted">{t("rec.locations.measuring")}</p>
        )}
      </>
    );
  }
  // 지금 유효한 측정 결과일 때만 체크할 수 있다. 다시 재는 중이거나, 재기에 실패해 이전 목록을 보이거나,
  // 삭제로 무효가 된 목록은 Rust가 그 측정 번호를 받지 않으므로 체크 상자를 두지 않는다.
  const current = state.status === "done";
  const rows: Row[] = report.tempFiles.map((file) => ({
    ...file,
    key: `${report.measureId}-${file.index}`,
    // 삭제로 무효가 된 측정은 Rust가 지웠으므로 위치 보기도 끈다(다시 측정하면 켜진다).
    reveal: state.status === "stale" ? undefined : () => revealTempFile(report.measureId, file.index),
    target: current ? { kind: "tempFile", measureId: report.measureId, index: file.index } : undefined,
  }));
  // 다시 측정이 실패해 이전 결과를 보여 줄 때는 언제 측정한 목록인지 밝힌다.
  const summary =
    state.status === "stale" ? (
      <span className="selection-error">{t("rec.tempStale")}</span>
    ) : state.status === "failed" ? (
      <span className="selection-error">
        {t("rec.tempPrevious", {
          time: new Intl.DateTimeFormat(locale, { timeStyle: "short" }).format(report.measuredAt),
        })}
      </span>
    ) : null;
  return <FileRows key={`${report.measureId}-${current}`} explain={explain} summary={summary} rows={rows} emptyText={t("rec.tempEmpty")} />;
}

/** 선택 정보 줄 + 머리 줄 + 행들. 행을 고르고 "탐색기에서 위치 보기"를 누른다(두 번 눌러도 된다). */
export function FileRows({
  explain,
  summary,
  rows,
  emptyText,
  pick,
  bar,
}: {
  explain: string;
  summary: React.ReactNode;
  rows: Row[];
  emptyText: string;
  /** 중복 정리 모드(남길 파일 + 지울 파일). */
  pick?: DupPick;
  /** 선택 바 아래에 둘 줄(중복 정리의 선택 줄). */
  bar?: React.ReactNode;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [reveal, setReveal] = useState<ActionState>({ status: "idle" });
  const requestRef = useRef(0);
  const selected = rows.find((row) => row.key === selectedKey) ?? null;
  const del = useDeleteFlowContext();
  // 체크 상자는 대상 ID가 있는 목록에서만(삭제 흐름이 있을 때만) 보인다.
  const checkable = !pick && del !== null && rows.some((row) => row.target);
  const [checked, setChecked] = useState<ReadonlySet<string>>(new Set());
  const checkedRows = rows.filter((row) => checked.has(row.key) && row.target);
  const checkedSize = checkedRows.reduce((sum, row) => sum + row.size, 0);

  function checkReason(row: Row) {
    return row.target ? cannotCheckReason(t, "file", row.block) : t("del.block.other");
  }

  function toggleCheck(row: Row) {
    if (checkReason(row) !== null) return;
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(row.key)) next.delete(row.key);
      else next.add(row.key);
      return next;
    });
  }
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
      // 스페이스: 고르고, 체크할 수 있는 목록이면 체크도 바꾼다(중복 정리에서는 "휴지통으로" 체크).
      e.preventDefault();
      select(rows[index].key);
      if (checkable) toggleCheck(rows[index]);
      if (pick && canRemove(rows[index])) pick.onToggleRemove(rows[index]);
    }
  }
  const focusKey = selected?.key ?? rows[0]?.key;

  /** 중복 정리: 남길 파일을 먼저 골라야 하고, 남길 파일 자신은 지울 수 없다. */
  function canRemove(row: Row): boolean {
    return !!pick && pick.reason(row) === null && pick.keepKey !== null && pick.keepKey !== row.key;
  }

  async function handleReveal(row: Row) {
    if (!row.reveal) return;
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
            disabled={!selected?.reveal || reveal.status === "pending"}
            onClick={() => selected && handleReveal(selected)}
          >
            {reveal.status === "pending" ? t("selection.revealing") : t("selection.reveal")}
          </button>
        </div>
      </div>
      {checkable && del && (
        <CheckedBar
          count={checkedRows.length}
          size={checkedSize}
          busy={del.flow.phase !== "idle"}
          onClear={() => setChecked(new Set())}
          onSend={() => del.request(checkedRows.flatMap((row) => (row.target ? [row.target] : [])))}
        />
      )}
      {bar}
      {rows.length === 0 ? (
        <p className="rec-message muted">{emptyText}</p>
      ) : (
        <div className={`rec-table${checkable ? " has-check" : ""}${pick ? " has-pick" : ""}`}>
          <div className="rec-row rec-row-head" aria-hidden="true">
            {checkable && <span />}
            {pick && (
              <>
                <span>{t("dup.pick.keepColumn")}</span>
                <span>{t("dup.pick.removeColumn")}</span>
              </>
            )}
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
                {checkable && (
                  <RowCheck
                    name={row.name}
                    checked={checked.has(row.key)}
                    reason={checkReason(row)}
                    onToggle={() => toggleCheck(row)}
                  />
                )}
                {pick && <PickCells row={row} pick={pick} canRemove={canRemove(row)} />}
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

/** 중복 정리의 두 칸: 남길 파일(라디오)과 휴지통으로(체크 상자). 막힌 행은 둘 다 끄고 이유를 알린다. */
function PickCells({ row, pick, canRemove }: { row: Row; pick: DupPick; canRemove: boolean }) {
  const { t } = useTranslation();
  const reason = pick.reason(row);
  const why = reason ? t("del.cannotSelect", { reason }) : undefined;
  const isKeep = pick.keepKey === row.key;
  const removeWhy = why ?? (isKeep ? t("dup.pick.isKeep") : pick.keepKey === null ? t("dup.pick.keepFirst") : undefined);
  const stop = (e: React.SyntheticEvent) => e.stopPropagation();
  return (
    <>
      <span className="row-check" title={why}>
        <input
          type="radio"
          name="dup-keep"
          checked={isKeep}
          disabled={reason !== null}
          aria-label={why ? `${t("dup.pick.keepLabel", { name: row.name })}. ${why}` : t("dup.pick.keepLabel", { name: row.name })}
          onClick={stop}
          onDoubleClick={stop}
          onChange={() => pick.onKeep(row)}
        />
      </span>
      <span className="row-check" title={removeWhy}>
        <input
          type="checkbox"
          checked={pick.removeKeys.has(row.key)}
          disabled={!canRemove}
          aria-label={
            removeWhy ? `${t("del.checkLabel", { name: row.name })}. ${removeWhy}` : t("del.checkLabel", { name: row.name })
          }
          onClick={stop}
          onDoubleClick={stop}
          onChange={() => pick.onToggleRemove(row)}
        />
      </span>
    </>
  );
}
