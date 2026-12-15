import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatBytes, formatNumber, formatPercent } from "../../lib/format";
import { locateRow, revealItem, toErrorInfo, type NodeId, type NodeInfo, type ScanId, type ScanSummary, type Treemap } from "./api";
import { FolderList, type RowHighlight, type ScrollRequest } from "./FolderList";
import { kindLabel, TreemapView } from "./Treemap";
import { SkippedList } from "./SkippedList";
import { RecommendView } from "./Recommendations";
import { DupView } from "./Duplicates";
import { revealErrorKey } from "./messages";
import { selectionFromItem, selectionFromNode, type Selection } from "./selection";
import { useTreemap } from "./useTreemap";
import { CheckedBar } from "../delete/CheckedBar";
import { DeleteDialog } from "../delete/DeleteDialog";
import { DeleteFlowContext, useDeleteFlow } from "../delete/useDeleteFlow";

/** 루트 노드의 ID(Rust scan/tree.rs의 ROOT_ID). 화면에서는 루트를 null로 다룬다. */
const ROOT_ID = 0;

/**
 * 스캔 결과 화면: 요약 아래에 세 탭.
 * - 용량 지도: 트리맵 카드(위치 표시줄 + 트리맵 + 범례), 목록 카드(선택 정보 줄 + 크기순 목록).
 *   지금 폴더와 선택을 여기서 들고 트리맵과 목록에 함께 내려 준다(F-VIZ-5).
 * - 정리 추천(v0.3), 중복 파일(v0.4): 처음 열 때 만들고, 그 뒤에는 숨겼다 보였다만 해서
 *   측정·찾기 결과와 고른 목록을 유지한다. 중복 찾기는 탭을 연다고 시작하지 않고 버튼으로 시작한다.
 */
export function ScanResult({
  scanId,
  summary: scannedSummary,
  generation,
  deleting = false,
}: {
  scanId: ScanId;
  summary: ScanSummary;
  /** 상태 조회로 되찾은 결과면 그 요약의 결과 세대. 방금 끝난 스캔이면 없다. */
  generation?: number;
  /** 그 상태를 읽을 때 휴지통 삭제가 돌고 있었다. */
  deleting?: boolean;
}) {
  const [folderId, setFolderId] = useState<NodeId | null>(null);
  const [selection, setSelection] = useState<Selection | null>(null);
  const [tab, setTab] = useState<Tab>("map");
  const [recOpened, setRecOpened] = useState(false);
  const [dupOpened, setDupOpened] = useState(false);
  // 삭제 결과를 반영하면 Rust가 새 요약(총 용량·파일 수)을 보낸다.
  const [summary, setSummary] = useState(scannedSummary);
  const del = useDeleteFlow(scanId, generation ?? null, deleting, setSummary);
  const treemap = useTreemap(scanId, folderId, del.epoch);
  const location = useRowLocation(scanId, folderId, selection, del.epoch);
  // 용량 지도 목록에서 휴지통으로 보낼 파일로 체크한 것(ID → 크기). 다른 폴더로 가면 지운다.
  const [checked, setChecked] = useState<ReadonlyMap<NodeId, number>>(new Map());

  // 삭제 결과가 반영되면 체크와 선택을 지운다(보낸 파일은 목록에서 사라진다).
  useEffect(() => {
    setChecked(new Map());
    setSelection(null);
  }, [del.epoch]);

  function openFolder(id: NodeId) {
    setFolderId(id === ROOT_ID ? null : id);
    setSelection(null);
    setChecked(new Map());
  }

  function toggleCheck(item: NodeInfo) {
    setChecked((prev) => {
      const next = new Map(prev);
      if (next.has(item.id)) next.delete(item.id);
      else next.set(item.id, item.size);
      return next;
    });
  }

  let checkedSize = 0;
  for (const size of checked.values()) checkedSize += size;

  /** 위치 표시줄로 상위 폴더에 갈 때는 방금 있던 폴더를 선택해 두어, 목록에서 어디서 왔는지 보이게 한다. */
  function goUp(id: NodeId, current: Treemap) {
    setFolderId(id === ROOT_ID ? null : id);
    setSelection(selectionFromNode(current.folder, "nav"));
    setChecked(new Map());
  }

  function showTab(next: Tab) {
    setTab(next);
    if (next === "recommend") setRecOpened(true);
    if (next === "duplicates") setDupOpened(true);
  }

  return (
    <DeleteFlowContext.Provider value={del}>
      <SummaryView scanId={scanId} summary={summary} outdated={del.outdated} />
      <ResultTabs tab={tab} onChange={showTab} />
      <div id="panel-map" role="tabpanel" aria-labelledby="tab-map" className="result-panel" hidden={tab !== "map"}>
        <TreemapView
          header={<FolderNav data={treemap.data} onGoUp={goUp} />}
          state={treemap}
          selectedId={selection?.id ?? null}
          onOpenFolder={openFolder}
          onSelect={(item) => setSelection(selectionFromItem(item, "map"))}
        />
        {/* 폴더를 바꾸면 key가 바뀌어 목록이 새로 만들어지고 스크롤도 맨 위로 간다. */}
        <FolderList
          key={folderId ?? "root"}
          scanId={scanId}
          folderId={folderId}
          highlight={location.highlight}
          scrollRequest={location.scrollRequest}
          toolbar={
            <>
              <SelectionBar scanId={scanId} selection={selection} data={treemap.data} />
              <CheckedBar
                count={checked.size}
                size={checkedSize}
                busy={del.flow.phase !== "idle"}
                onClear={() => setChecked(new Map())}
                onSend={() => del.request([...checked.keys()].map((nodeId) => ({ kind: "node", nodeId })))}
              />
            </>
          }
          epoch={del.epoch}
          checked={checked}
          onToggleCheck={toggleCheck}
          onOpenFolder={openFolder}
          onSelect={(item: NodeInfo) => setSelection(selectionFromNode(item, "list"))}
        />
      </div>
      {recOpened && (
        <div
          id="panel-recommend"
          role="tabpanel"
          aria-labelledby="tab-recommend"
          className="result-panel"
          hidden={tab !== "recommend"}
        >
          <RecommendView scanId={scanId} />
        </div>
      )}
      {dupOpened && (
        <div
          id="panel-duplicates"
          role="tabpanel"
          aria-labelledby="tab-duplicates"
          className="result-panel"
          hidden={tab !== "duplicates"}
        >
          {/* 삭제가 끝날 때마다 Rust의 중복 결과를 다시 읽는다(옮긴 파일만 빠진 새 결과, 또는 지워짐). */}
          <DupView scanId={scanId} runs={del.runs} />
        </div>
      )}
      <DeleteDialog api={del} />
    </DeleteFlowContext.Provider>
  );
}

type Tab = "map" | "recommend" | "duplicates";
const TABS: Tab[] = ["map", "recommend", "duplicates"];

/** 결과 보기 탭. 왼쪽·오른쪽 화살표로도 옮길 수 있다(탭 목록의 일반적인 키보드 동작). */
function ResultTabs({ tab, onChange }: { tab: Tab; onChange: (tab: Tab) => void }) {
  const { t } = useTranslation();
  const refs = useRef<Record<Tab, HTMLButtonElement | null>>({ map: null, recommend: null, duplicates: null });

  function onKeyDown(e: React.KeyboardEvent) {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    const index = TABS.indexOf(tab);
    const next = TABS[(index + (e.key === "ArrowRight" ? 1 : TABS.length - 1)) % TABS.length];
    onChange(next);
    refs.current[next]?.focus();
  }

  return (
    <div className="result-tabs" role="tablist" aria-label={t("tabs.label")} onKeyDown={onKeyDown}>
      {TABS.map((id) => (
        <button
          key={id}
          ref={(el) => {
            refs.current[id] = el;
          }}
          id={`tab-${id}`}
          type="button"
          role="tab"
          aria-selected={tab === id}
          aria-controls={`panel-${id}`}
          tabIndex={tab === id ? 0 : -1}
          className={tab === id ? "is-active" : undefined}
          onClick={() => onChange(id)}
        >
          {t(`tabs.${id}`)}
        </button>
      ))}
    </div>
  );
}

/**
 * 선택한 항목이 지금 폴더의 목록에서 몇 번째 행인지 Rust에 묻는다.
 * 깊은 곳의 항목이면 그 항목을 품은 바로 아래 폴더의 행을 "조상"으로 강조한다.
 * 목록에서 직접 고른 것은 이미 보이므로 스크롤하지 않는다.
 */
function useRowLocation(scanId: ScanId, folderId: NodeId | null, selection: Selection | null, epoch: number) {
  const [result, setResult] = useState<{ highlight: RowHighlight | null; scrollRequest: ScrollRequest | null }>({
    highlight: null,
    scrollRequest: null,
  });
  const nonceRef = useRef(0);

  useEffect(() => {
    if (!selection) {
      setResult({ highlight: null, scrollRequest: null });
      return;
    }
    let active = true; // 폴더나 선택이 바뀐 뒤 늦게 온 응답은 버린다.
    locateRow(scanId, folderId, selection.id)
      .then((location) => {
        if (!active) return;
        if (!location) {
          setResult({ highlight: null, scrollRequest: null });
          return;
        }
        const highlight = { row: location.row, exact: location.childId === selection.id };
        nonceRef.current += 1;
        const scrollRequest = selection.origin === "list" ? null : { row: location.row, nonce: nonceRef.current };
        setResult({ highlight, scrollRequest });
      })
      .catch(() => active && setResult({ highlight: null, scrollRequest: null }));
    return () => {
      active = false;
    };
    // epoch: 삭제 결과가 반영되면 행 위치가 바뀔 수 있다.
  }, [scanId, folderId, selection, epoch]);

  return result;
}

/** 요약 한 줄: 총 용량, 파일 수, 부분 결과 안내, 읽지 못한 항목. */
function SummaryView({ scanId, summary, outdated }: { scanId: ScanId; summary: ScanSummary; outdated: boolean }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";

  return (
    <div className="scan-summary">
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
      {outdated && <p className="notice">{t("del.outdated")}</p>}
      {summary.skippedCount > 0 && <SkippedList scanId={scanId} count={summary.skippedCount} />}
      <p className="note">{t("scan.logicalSizeNote")}</p>
    </div>
  );
}

/** 위치 표시줄. 트리맵과 목록이 함께 쓰므로 하나만 둔다(트리맵 카드 맨 위). */
function FolderNav({ data, onGoUp }: { data: Treemap | null; onGoUp: (id: NodeId, current: Treemap) => void }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";

  return (
    <nav className="breadcrumb" aria-label={t("list.location")}>
      {data?.breadcrumb.map((crumb, index) => {
        const isCurrent = index === data.breadcrumb.length - 1;
        return (
          <span key={crumb.id}>
            {index > 0 && (
              <span className="separator" aria-hidden="true">
                {" › "}
              </span>
            )}
            {isCurrent ? (
              <strong aria-current="location">{crumb.name}</strong>
            ) : (
              <button type="button" className="link-button" onClick={() => onGoUp(crumb.id, data)}>
                {crumb.name}
              </button>
            )}
          </span>
        );
      })}
      {data && (
        <span className="breadcrumb-meta">
          {/* 지금 폴더를 끝까지 읽지 못했으면 배지로 알린다. 설명 문장은 배지에 마우스를 올리면 보인다. */}
          {data.folder.incomplete && (
            <span className="badge badge-warning" title={t("list.incompleteNotice")}>
              {t("list.badgeIncomplete")}
            </span>
          )}
          <span>
            {formatBytes(data.folder.size, locale)} · {t("scan.fileCount")} {formatNumber(data.folder.fileCount, locale)}
          </span>
        </span>
      )}
    </nav>
  );
}

type RevealState = { status: "idle" } | { status: "pending" } | { status: "failed"; kind: string };

/**
 * 선택 정보 줄: 선택한 항목(없으면 지금 폴더)의 이름, 종류, 크기, 비율과 "탐색기에서 위치 보기".
 * 트리맵을 쓰지 않아도(키보드, 화면 읽기 프로그램) 같은 정보를 얻을 수 있다.
 */
function SelectionBar({ scanId, selection, data }: { scanId: ScanId; selection: Selection | null; data: Treemap | null }) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const [reveal, setReveal] = useState<RevealState>({ status: "idle" });
  const requestRef = useRef(0);

  const target = selection ?? (data ? selectionFromNode(data.folder, "nav") : null);
  const targetId = target?.id ?? null;

  // 대상이 바뀌면 이전 요청의 결과(실패 문구)를 지운다.
  useEffect(() => {
    requestRef.current += 1;
    setReveal({ status: "idle" });
  }, [targetId, scanId]);

  if (!target) return <div className="selection-bar" />;

  async function handleReveal(id: NodeId) {
    const request = ++requestRef.current;
    setReveal({ status: "pending" });
    try {
      await revealItem(scanId, id);
      if (request === requestRef.current) setReveal({ status: "idle" });
    } catch (reason) {
      if (request === requestRef.current) setReveal({ status: "failed", kind: toErrorInfo(reason).kind });
    }
  }

  const share = (denominator: number | undefined) =>
    denominator && denominator > 0 ? formatPercent(target.size / denominator, locale) : "—";

  return (
    <div className="selection-bar" role="region" aria-label={t("selection.label")}>
      <div className="selection-info">
        <span className="muted">{selection ? t("selection.label") : t("selection.current")}</span>
        {target.category && <span className={`swatch cat-${target.category}`} aria-hidden="true" />}
        <strong className="selection-name" title={target.name}>
          {target.name}
        </strong>
        <span className="muted">
          {kindLabel(target, t)} · {formatBytes(target.size, locale)}
          {selection && data && ` · ${t("viz.ofFolder", { percent: share(data.folder.size) })}`}
          {data && ` · ${t("viz.ofTotal", { percent: share(data.totalSize) })}`}
        </span>
        {/* 지금 폴더의 배지는 위치 표시줄에 있으니, 여기서는 고른 항목에만 붙인다. */}
        {selection?.incomplete && (
          <span className="badge badge-warning" title={t("list.incompleteNotice")}>
            {t("list.badgeIncomplete")}
          </span>
        )}
      </div>
      <div className="selection-actions">
        {reveal.status === "failed" && (
          <span role="alert" className="selection-error">
            {t(revealErrorKey(reveal.kind))}
          </span>
        )}
        <button type="button" className="btn" disabled={reveal.status === "pending"} onClick={() => handleReveal(target.id)}>
          {reveal.status === "pending" ? t("selection.revealing") : t("selection.reveal")}
        </button>
      </div>
    </div>
  );
}
