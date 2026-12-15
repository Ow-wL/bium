import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatBytes, formatDuration, formatNumber } from "../../lib/format";
import {
  MIN_SIZES,
  cancelDuplicates,
  getDuplicateFiles,
  getDuplicateGroups,
  getDuplicateStatus,
  revealItem,
  startDuplicates,
  toErrorInfo,
  type DupEvent,
  type DupFileRow,
  type DupGroupRow,
  type DupSkipCounts,
  type DupSummary,
  type MinSize,
  type ScanId,
} from "./api";
import { FileRows, type DupPick, type Row } from "./Recommendations";
import { useDeleteFlowContext } from "../delete/useDeleteFlow";
import { blockText } from "../delete/messages";

/** 그룹 목록을 한 번에 가져오는 수. "더 보기"로 이어서 가져온다. */
const GROUP_PAGE = 200;
/** 그룹의 파일을 한 번에 가져오는 수(Rust 상한과 같다). "파일 더 보기"로 이어서 가져온다. */
const FILE_PAGE = 500;

type Progress = Extract<DupEvent, { event: "progress" }>["data"];

type SearchState =
  | { status: "idle" }
  | { status: "running"; dupId: number | null; progress: Progress | null; cancelling: boolean; startedAt: number }
  | { status: "done"; summary: DupSummary }
  | { status: "cancelled" }
  | { status: "failed"; kind: string }
  /** 삭제 결과를 확인할 수 없어 Rust가 결과를 지웠다. */
  | { status: "cleared" };

/**
 * 중복 파일 탭(F-DUP-1 ~ 5, v0.4). 사용자가 "중복 찾기"를 눌러야 시작한다(파일 내용을 읽어 오래 걸릴 수 있다).
 * 읽기 전용이다. 남길 파일 고르기와 삭제는 v0.6에서 붙는다.
 */
export function DupView({ scanId, runs }: { scanId: ScanId; runs: number }) {
  const { t } = useTranslation();
  const [minSize, setMinSize] = useState<MinSize>("mb1");
  const search = useDuplicateSearch(scanId, runs);
  const { state } = search;
  const running = state.status === "running";

  return (
    <div className="dup-view">
      <section className="card dup-control" aria-labelledby="dup-title" aria-busy={running}>
        <div className="rec-section-head">
          <h3 id="dup-title">{t("dup.title")}</h3>
        </div>
        <p className="rec-explain">{t("dup.explain")}</p>
        <div className="dup-actions">
          <label className="header-select">
            <span>{t("dup.minSize")}</span>
            <select value={minSize} disabled={running} onChange={(e) => setMinSize(e.target.value as MinSize)}>
              {MIN_SIZES.map((m) => (
                <option key={m} value={m}>
                  {t(`dup.minSizes.${m}`)}
                </option>
              ))}
            </select>
          </label>
          {running ? (
            <button
              type="button"
              className="btn"
              disabled={state.dupId === null || state.cancelling}
              onClick={search.cancel}
            >
              {state.cancelling ? t("dup.cancelling") : t("dup.cancel")}
            </button>
          ) : (
            <button type="button" className="btn btn-primary" onClick={() => search.start(minSize)}>
              {state.status === "idle" ? t("dup.start") : t("dup.again")}
            </button>
          )}
        </div>
        <SearchStatus state={state} />
      </section>
      {state.status === "done" && state.summary.groupCount > 0 && (
        <DupResults key={state.summary.dupId} scanId={scanId} summary={state.summary} />
      )}
      <p className="note rec-note">{t("dup.readOnlyNote")}</p>
    </div>
  );
}

/** 시작·진행·취소. 이벤트는 호출마다 새 채널로 오므로, 지난 호출의 이벤트는 요청 번호로 걸러 버린다. */
function useDuplicateSearch(scanId: ScanId, runs: number) {
  const [state, setState] = useState<SearchState>({ status: "idle" });
  const requestRef = useRef(0);
  const runningIdRef = useRef<number | null>(null);

  // 처음 그릴 때와 삭제가 끝날 때마다 Rust의 중복 결과를 다시 읽는다. 번호가 바뀌었으면 새 결과로
  // 바꾼다(목록을 다시 받고 선택이 지워진다). 그사이 새 찾기를 시작했으면 이 응답은 버린다.
  useEffect(() => {
    const request = requestRef.current;
    let live = true;
    getDuplicateStatus(scanId)
      .then((status) => {
        if (!live || request !== requestRef.current) return;
        setState((prev) => {
          if (prev.status === "running") return prev;
          switch (status.kind) {
            case "done":
              return prev.status === "done" && prev.summary.dupId === status.summary.dupId
                ? prev
                : { status: "done", summary: status.summary };
            case "cleared":
              return { status: "cleared" };
            case "none":
              // 결과가 없는데 화면이 결과를 보이고 있으면(다른 이유로 지워짐) 처음 상태로.
              return prev.status === "done" ? { status: "idle" } : prev;
          }
        });
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [scanId, runs]);

  function start(minSize: MinSize) {
    const request = ++requestRef.current;
    runningIdRef.current = null;
    setState({ status: "running", dupId: null, progress: null, cancelling: false, startedAt: Date.now() });
    const mine = () => request === requestRef.current;
    const onEvent = (event: DupEvent) => {
      if (!mine()) {
        // 화면이 사라졌거나 지난 요청이다. 아직 돌고 있으면 멈춘다(작업 번호를 받기 전에 사라진 경우).
        if (event.event === "progress") void cancelDuplicates(event.data.dupId);
        return;
      }
      switch (event.event) {
        case "progress":
          runningIdRef.current = event.data.dupId;
          setState((prev) =>
            prev.status === "running" ? { ...prev, dupId: event.data.dupId, progress: event.data } : prev,
          );
          break;
        case "finished":
          runningIdRef.current = null;
          setState({ status: "done", summary: event.data.summary });
          break;
        case "cancelled":
          runningIdRef.current = null;
          setState({ status: "cancelled" });
          break;
      }
    };
    startDuplicates(scanId, minSize, onEvent)
      .then((dupId) => {
        if (!mine()) {
          void cancelDuplicates(dupId);
          return;
        }
        // 끝남 이벤트가 이 응답보다 먼저 왔을 수 있다. 진행 중일 때만 번호를 채운다.
        if (runningIdRef.current === null) runningIdRef.current = dupId;
        setState((prev) => (prev.status === "running" ? { ...prev, dupId } : prev));
      })
      .catch((reason) => mine() && setState({ status: "failed", kind: toErrorInfo(reason).kind }));
  }

  function cancel() {
    if (state.status !== "running" || state.dupId === null) return;
    void cancelDuplicates(state.dupId);
    setState((prev) => (prev.status === "running" ? { ...prev, cancelling: true } : prev));
  }

  useEffect(
    () => () => {
      // 화면이 사라지면(새 스캔 등) 늦게 온 이벤트는 반영하지 않고, 진행 중이면 멈춘다.
      requestRef.current += 1;
      if (runningIdRef.current !== null) void cancelDuplicates(runningIdRef.current);
    },
    [],
  );

  return { state, start, cancel };
}

function SearchStatus({ state }: { state: SearchState }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";

  switch (state.status) {
    case "idle":
      return null;
    case "running": {
      const p = state.progress;
      return (
        <div className="dup-progress" role="status">
          <p>
            <strong>{p ? t(`dup.stages.${p.stage}`) : t("dup.starting")}</strong>
            {p && (
              <span className="muted">
                {" · "}
                {t("dup.progress", {
                  done: formatNumber(p.filesDone, locale),
                  total: formatNumber(p.filesTotal, locale),
                  bytesDone: formatBytes(p.bytesDone, locale),
                  bytesTotal: formatBytes(p.bytesTotal, locale),
                })}
                {" · "}
                {formatDuration(Date.now() - state.startedAt)}
              </span>
            )}
          </p>
          <progress
            max={1}
            value={p && p.bytesTotal > 0 ? Math.min(1, p.bytesDone / p.bytesTotal) : undefined}
            aria-label={t("dup.title")}
          />
        </div>
      );
    }
    case "cancelled":
      return (
        <p className="dup-message muted" role="status">
          {t("dup.cancelled")}
        </p>
      );
    case "failed":
      return (
        <p className="dup-message selection-error" role="alert">
          {t(dupErrorKey(state.kind))}
        </p>
      );
    case "done":
      return <SummaryLines summary={state.summary} />;
    case "cleared":
      return (
        <p className="dup-message muted" role="status">
          {t("dup.cleared")}
        </p>
      );
  }
}

function SummaryLines({ summary }: { summary: DupSummary }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const skippedTotal = Object.values(summary.skipped).reduce((a, b) => a + b, 0);
  const reasons = (Object.keys(summary.skipped) as (keyof DupSkipCounts)[])
    .filter((k) => summary.skipped[k] > 0)
    .map((k) => t(`dup.skipReasons.${k}`, { n: formatNumber(summary.skipped[k], locale) }))
    .join(", ");

  return (
    <div className="dup-summary" role="status">
      <p className="dup-summary-main">
        {summary.groupCount > 0 ? (
          <strong>
            {t("dup.summary", {
              groups: formatNumber(summary.groupCount, locale),
              files: formatNumber(summary.fileCount, locale),
              wasted: formatBytes(summary.wasted, locale),
            })}
          </strong>
        ) : (
          <strong>{t("dup.noDuplicates")}</strong>
        )}
        {summary.partial && (
          <span className="badge badge-warning" title={t("dup.partialHelp")}>
            {t("dup.partialBadge")}
          </span>
        )}
      </p>
      <p className="muted">
        {t("dup.checked", {
          time: new Intl.DateTimeFormat(locale, { timeStyle: "short" }).format(summary.finishedAt),
          minSize: formatBytes(summary.minSize, locale),
          files: formatNumber(summary.candidateFiles, locale),
          bytes: formatBytes(summary.bytesRead, locale),
        })}
      </p>
      <ul className="dup-notes muted">
        {skippedTotal > 0 && <li>{t("dup.notes.skipped", { n: formatNumber(skippedTotal, locale), reasons })}</li>}
        {summary.protectedGroups > 0 && (
          <li>{t("dup.notes.protectedGroups", { n: formatNumber(summary.protectedGroups, locale) })}</li>
        )}
        {summary.specialFiles > 0 && (
          <li>{t("dup.notes.specialFiles", { n: formatNumber(summary.specialFiles, locale) })}</li>
        )}
      </ul>
    </div>
  );
}

// ---------- 결과: 그룹 목록 + 고른 그룹의 파일 ----------

type GroupsState =
  | { status: "loading"; items: DupGroupRow[] }
  | { status: "done"; items: DupGroupRow[]; total: number }
  | { status: "failed"; kind: string; items: DupGroupRow[] };

function DupResults({ scanId, summary }: { scanId: ScanId; summary: DupSummary }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const dupId = summary.dupId;
  const [groups, setGroups] = useState<GroupsState>({ status: "loading", items: [] });
  const [selected, setSelected] = useState(0);
  const rowRefs = useRef(new Map<number, HTMLDivElement>());
  const aliveRef = useRef(true);

  function load(offset: number, previous: DupGroupRow[]) {
    setGroups({ status: "loading", items: previous });
    getDuplicateGroups(dupId, offset, GROUP_PAGE)
      .then((page) => aliveRef.current && setGroups({ status: "done", items: [...previous, ...page.items], total: page.total }))
      .catch(
        (reason) => aliveRef.current && setGroups({ status: "failed", kind: toErrorInfo(reason).kind, items: previous }),
      );
  }

  useEffect(() => {
    aliveRef.current = true;
    load(0, []);
    return () => {
      aliveRef.current = false;
    };
    // dupId마다 한 번만 처음부터 읽는다(load는 매번 새로 만들어지는 함수라 의존성에 넣지 않는다).
  }, [dupId]);

  const items = groups.items;
  const total = groups.status === "done" ? groups.total : summary.groupCount;

  function onRowKeyDown(e: React.KeyboardEvent, index: number) {
    const moves: Record<string, number> = { ArrowDown: index + 1, ArrowUp: index - 1, Home: 0, End: items.length - 1 };
    if (!(e.key in moves)) return;
    e.preventDefault();
    const next = Math.max(0, Math.min(items.length - 1, moves[e.key]));
    setSelected(next);
    rowRefs.current.get(next)?.focus();
  }

  const group = items[selected];

  return (
    <>
      <section className="card dup-groups" aria-labelledby="dup-groups-title">
        <div className="rec-section-head">
          <h3 id="dup-groups-title">{t("dup.groupsTitle")}</h3>
          <span className="muted">
            {t("dup.groupsShown", { shown: formatNumber(items.length, locale), total: formatNumber(total, locale) })}
          </span>
        </div>
        <div className="rec-table">
          <div className="dup-row rec-row-head" aria-hidden="true">
            <span>{t("dup.columns.name")}</span>
            <span>{t("dup.columns.size")}</span>
            <span>{t("dup.columns.count")}</span>
            <span>{t("dup.columns.wasted")}</span>
          </div>
          <div className="rec-rows dup-group-rows" role="listbox" aria-label={t("dup.groupsTitle")}>
            {items.map((g, index) => (
              <div
                key={g.index}
                ref={(el) => {
                  if (el) rowRefs.current.set(index, el);
                  else rowRefs.current.delete(index);
                }}
                role="option"
                aria-label={[
                  t("dup.groupName", { name: g.name, n: formatNumber(g.fileCount - 1, locale) }),
                  `${t("dup.columns.size")} ${formatBytes(g.size, locale)}`,
                  `${t("dup.columns.count")} ${formatNumber(g.fileCount, locale)}`,
                  `${t("dup.columns.wasted")} ${formatBytes(g.wasted, locale)}`,
                ].join(", ")}
                tabIndex={index === selected ? 0 : -1}
                aria-selected={index === selected}
                className={`dup-row${index === selected ? " is-selected" : ""}`}
                onClick={() => setSelected(index)}
                onKeyDown={(e) => onRowKeyDown(e, index)}
              >
                <span className="rec-name-line">
                  <span className={`swatch cat-${g.category}`} aria-hidden="true" />
                  <span className="rec-file" title={g.name}>
                    {t("dup.groupName", { name: g.name, n: formatNumber(g.fileCount - 1, locale) })}
                  </span>
                </span>
                <span className="cell-number">{formatBytes(g.size, locale)}</span>
                <span className="cell-number">{formatNumber(g.fileCount, locale)}</span>
                <span className="cell-number">{formatBytes(g.wasted, locale)}</span>
              </div>
            ))}
          </div>
        </div>
        {groups.status === "failed" && (
          <p role="alert" className="dup-message selection-error">
            {t(dupErrorKey(groups.kind))}
          </p>
        )}
        {groups.status === "done" && items.length < groups.total && (
          <div className="dup-more">
            <button type="button" className="btn btn-sm" onClick={() => load(items.length, items)}>
              {t("dup.loadMore")}
            </button>
          </div>
        )}
      </section>
      {group && (
        <section className="card rec-card dup-files" aria-labelledby="dup-files-title">
          <div className="rec-head">
            <h3 id="dup-files-title" className="dup-files-title">
              {t("dup.filesTitle")}
            </h3>
          </div>
          {/* 선택(남길 파일·체크)은 그룹이나 결과(dupId)가 바뀌면 새로 시작한다(v0.6 설계 1장). */}
          <DupFiles key={`${dupId}:${group.index}`} scanId={scanId} dupId={dupId} group={group} />
        </section>
      )}
    </>
  );
}

type FilesState =
  | { status: "loading"; rows: Row[] }
  | { status: "done"; rows: Row[]; total: number }
  | { status: "failed"; kind: string; rows: Row[] };

function DupFiles({ scanId, dupId, group }: { scanId: ScanId; dupId: number; group: DupGroupRow }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [state, setState] = useState<FilesState>({ status: "loading", rows: [] });
  const aliveRef = useRef(true);

  const del = useDeleteFlowContext();
  const [keepKey, setKeepKey] = useState<string | null>(null);
  const [removeKeys, setRemoveKeys] = useState<ReadonlySet<string>>(new Set());

  function toRow(f: DupFileRow): Row {
    return {
      key: String(f.id),
      block: f.hardLink ? { kind: "hardLinked" } : f.block,
      name: f.name,
      folder: f.folder,
      size: group.size,
      modified: f.modified,
      category: group.category,
      caution: f.caution,
      reveal: () => revealItem(scanId, f.id),
      badges: [
        ...(f.hardLink ? [{ key: "hardLink", label: t("dup.hardLink"), title: t("dup.hardLinkHelp") }] : []),
        ...(f.otherPaths > 0
          ? [
              {
                key: "otherPaths",
                label: t("dup.otherPaths", { n: f.otherPaths }),
                title: t("dup.otherPathsHelp", { n: f.otherPaths }),
              },
            ]
          : []),
      ],
    };
  }

  function load(previous: Row[]) {
    setState({ status: "loading", rows: previous });
    getDuplicateFiles(dupId, group.index, previous.length, FILE_PAGE)
      .then(
        (page) =>
          aliveRef.current &&
          setState({ status: "done", rows: [...previous, ...page.items.map(toRow)], total: page.total }),
      )
      .catch(
        (reason) => aliveRef.current && setState({ status: "failed", kind: toErrorInfo(reason).kind, rows: previous }),
      );
  }

  useEffect(() => {
    aliveRef.current = true;
    load([]);
    return () => {
      aliveRef.current = false;
    };
    // 그룹마다 한 번 처음부터 읽는다(이 컴포넌트는 그룹 번호를 key로 새로 만들어진다).
  }, [dupId, group.index]);

  const explain = t("dup.filesExplain");
  const rows = state.rows;
  if (rows.length === 0) {
    return (
      <>
        <p className="rec-explain">{explain}</p>
        {state.status === "failed" ? (
          <p role="alert" className="rec-message">
            {t(dupErrorKey(state.kind))}
          </p>
        ) : (
          <p className="rec-message muted">{state.status === "loading" ? t("rec.loading") : t("rec.empty")}</p>
        )}
      </>
    );
  }
  const total = state.status === "done" ? state.total : rows.length;
  const more = state.status !== "done" || rows.length < state.total;
  const summary = more ? (
    <>
      {state.status === "done" && (
        <span>
          {t("dup.filesTruncated", { n: formatNumber(rows.length, locale), total: formatNumber(total, locale) })}
        </span>
      )}
      {state.status === "failed" && (
        <span role="alert" className="selection-error">
          {t(dupErrorKey(state.kind))}
        </span>
      )}
      {/* 불러오는 동안에도 버튼을 그대로 두어 키보드 포커스를 잃지 않게 한다. */}
      <button
        type="button"
        className="btn btn-sm"
        aria-disabled={state.status === "loading"}
        onClick={() => state.status !== "loading" && load(rows)}
      >
        {state.status === "loading" ? t("rec.loading") : t("dup.loadMoreFiles")}
      </button>
    </>
  ) : null;
  const pick: DupPick | undefined = del
    ? {
        keepKey,
        removeKeys,
        reason: (row) => (row.block ? blockText(t, row.block) : null),
        onKeep: (row) => {
          // 남길 파일을 바꾸면 체크를 모두 푼다(설계 D1).
          setKeepKey(row.key);
          setRemoveKeys(new Set());
        },
        onToggleRemove: (row) =>
          setRemoveKeys((prev) => {
            const next = new Set(prev);
            if (next.has(row.key)) next.delete(row.key);
            else next.add(row.key);
            return next;
          }),
      }
    : undefined;
  const keepRow = rows.find((row) => row.key === keepKey) ?? null;
  const bar = del && (
    <DupBar
      keepName={keepRow?.name ?? null}
      count={removeKeys.size}
      size={removeKeys.size * group.size}
      busy={del.flow.phase !== "idle"}
      onClear={() => {
        setKeepKey(null);
        setRemoveKeys(new Set());
      }}
      onSend={() =>
        keepKey !== null &&
        del.requestDup({ dupId, keep: Number(keepKey), remove: [...removeKeys].map(Number) })
      }
    />
  );
  return (
    <FileRows explain={explain} summary={summary} rows={rows} emptyText={t("rec.empty")} pick={pick} bar={bar} />
  );
}

/** 중복 정리의 선택 줄: "남길 파일: 이름 · 지울 파일 M개 · 크기" + 선택 해제 + 휴지통으로 보내기. */
function DupBar({
  keepName,
  count,
  size,
  busy,
  onClear,
  onSend,
}: {
  keepName: string | null;
  count: number;
  size: number;
  busy: boolean;
  onClear: () => void;
  onSend: () => void;
}) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  return (
    <div className="checked-bar" role="region" aria-label={t("dup.pick.barLabel")}>
      <span className="checked-count">
        {keepName === null
          ? t("dup.pick.keepFirst")
          : t("dup.pick.summary", {
              name: keepName,
              n: formatNumber(count, locale),
              size: formatBytes(size, locale),
            })}
      </span>
      <div className="checked-actions">
        <button type="button" className="btn" onClick={onClear} disabled={busy || keepName === null}>
          {t("del.bar.clear")}
        </button>
        <button type="button" className="btn btn-primary" onClick={onSend} disabled={busy || keepName === null || count === 0}>
          {t("del.bar.send")}
        </button>
      </div>
    </div>
  );
}

const DUP_ERROR_KEYS = {
  alreadyRunning: "dup.errors.alreadyRunning",
  staleScan: "dup.errors.staleScan",
  remotePath: "dup.errors.remotePath",
} as const;
type DupErrorKey = (typeof DUP_ERROR_KEYS)[keyof typeof DUP_ERROR_KEYS] | "dup.errors.failed";

function dupErrorKey(kind: string): DupErrorKey {
  return (DUP_ERROR_KEYS as Record<string, DupErrorKey>)[kind] ?? "dup.errors.failed";
}
