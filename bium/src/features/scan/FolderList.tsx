import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatBytes, formatNumber, formatPercent } from "../../lib/format";
import type { NodeId, NodeInfo, ScanId } from "./api";
import { listErrorKey } from "./messages";
import { useChildPages } from "./useChildPages";
import { FileIcon, FolderIcon, LinkIcon } from "../../components/icons";
import { cannotCheckReason, RowCheck } from "../delete/CheckedBar";

/** 행 높이(px). 모든 행이 같은 높이여야 스크롤 위치로 보이는 행을 계산할 수 있다. CSS의 --row-height와 같다. */
const ROW_HEIGHT = 40;
/** 보이는 범위 위아래로 미리 그려 둘 행 수. 빠르게 스크롤할 때 빈칸이 덜 보인다. */
const OVERSCAN = 10;

/** 목록에서 강조할 행. `exact`가 거짓이면 선택한 항목이 이 행(폴더) 안쪽 깊은 곳에 있다는 뜻이다. */
export interface RowHighlight {
  row: number;
  exact: boolean;
}

/** 이 행이 보이도록 스크롤해 달라는 요청. 같은 행을 다시 요청할 수 있게 번호(nonce)를 붙인다. */
export interface ScrollRequest {
  row: number;
  nonce: number;
}

interface FolderListProps {
  scanId: ScanId;
  /** 보고 있는 폴더. null이면 루트. */
  folderId: NodeId | null;
  highlight: RowHighlight | null;
  scrollRequest: ScrollRequest | null;
  /** 카드 맨 위에 둘 내용(선택 정보 줄). */
  toolbar?: React.ReactNode;
  /** 삭제 결과가 반영될 때마다 바뀐다. 바뀌면 목록을 다시 받는다. */
  epoch: number;
  /** 휴지통으로 보낼 파일로 체크한 항목. */
  checked: ReadonlyMap<NodeId, number>;
  onToggleCheck: (item: NodeInfo) => void;
  onOpenFolder: (id: NodeId) => void;
  onSelect: (item: NodeInfo) => void;
}

/**
 * 폴더의 바로 아래 항목을 크기순으로 보여준다(F-SCAN-3).
 * 항목이 수십만 개여도 화면에 보이는 행만 그린다(가상 스크롤).
 * 행을 누르면 선택하고(F-VIZ-5), 폴더 이름을 누르거나 행을 두 번 누르면 그 폴더로 들어간다.
 */
export function FolderList({
  scanId,
  folderId,
  highlight,
  scrollRequest,
  toolbar,
  epoch,
  checked,
  onToggleCheck,
  onOpenFolder,
  onSelect,
}: FolderListProps) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const { header, error, ensureRows, rowAt } = useChildPages(scanId, folderId, epoch);

  const viewportRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(0);
  const appliedScrollRef = useRef<number | null>(null);

  // 창 크기가 바뀌면 목록 영역 높이도 바뀐다.
  useEffect(() => {
    const element = viewportRef.current;
    if (!element) return;
    const observer = new ResizeObserver(() => setViewportHeight(element.clientHeight));
    observer.observe(element);
    setViewportHeight(element.clientHeight);
    return () => observer.disconnect();
  }, []);

  const total = header?.total ?? 0;

  // 트리맵이나 위치 표시줄에서 고른 항목의 행이 안 보이면 그 행으로 스크롤한다. 요청마다 한 번만 한다.
  useEffect(() => {
    const element = viewportRef.current;
    if (!element || !scrollRequest || viewportHeight === 0 || total === 0) return;
    if (appliedScrollRef.current === scrollRequest.nonce) return;
    appliedScrollRef.current = scrollRequest.nonce;
    const top = scrollRequest.row * ROW_HEIGHT;
    const visible = top >= element.scrollTop && top + ROW_HEIGHT <= element.scrollTop + viewportHeight;
    if (!visible) {
      element.scrollTop = Math.max(0, top - viewportHeight / 2 + ROW_HEIGHT / 2);
    }
  }, [scrollRequest, viewportHeight, total]);

  const first = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
  const last = Math.min(total - 1, Math.ceil((scrollTop + viewportHeight) / ROW_HEIGHT) + OVERSCAN);

  useEffect(() => {
    ensureRows(first, last);
  }, [ensureRows, first, last]);

  if (error) {
    return (
      <p role="alert" className="notice">
        {t(listErrorKey(error.kind))}
      </p>
    );
  }

  const parent = header?.parent;
  const rows: React.ReactNode[] = [];
  for (let row = first; row <= last; row++) {
    const item = rowAt(row);
    const marked = highlight?.row === row ? (highlight.exact ? " is-selected" : " is-ancestor") : "";
    rows.push(
      <div
        key={row}
        className={`folder-row${marked}`}
        role="row"
        aria-selected={highlight?.row === row && highlight.exact}
        style={{ top: row * ROW_HEIGHT, height: ROW_HEIGHT }}
        onClick={() => item && onSelect(item)}
        onDoubleClick={() => item?.kind === "dir" && onOpenFolder(item.id)}
      >
        {item ? (
          <>
            <RowCheck
              name={item.name}
              checked={checked.has(item.id)}
              reason={cannotCheckReason(t, item.kind, item.block)}
              onToggle={() => onToggleCheck(item)}
            />
            <RowContent
              item={item}
              parentSize={parent?.size ?? 0}
              locale={locale}
              onOpenFolder={onOpenFolder}
              onSelect={onSelect}
            />
          </>
        ) : (
          <>
            <span />
            <span className="muted">{t("list.loading")}</span>
          </>
        )}
      </div>,
    );
  }

  return (
    <div className="card folder-list">
      {toolbar}
      {/* 지금 폴더를 끝까지 읽지 못했다는 안내는 위치 표시줄의 배지로 옮겼다(목록 높이를 아끼려고). */}
      {header && total === 0 && (
        <p className="muted empty">{parent?.incomplete ? t("list.emptyIncomplete") : t("list.empty")}</p>
      )}

      <div className="folder-row folder-row-head" role="row">
        <span aria-hidden="true" />
        <span role="columnheader">
          {t("list.name")}
          {header && <span className="head-count"> · {t("list.itemCount", { n: formatNumber(total, locale) })}</span>}
        </span>
        <span role="columnheader">{t("list.size")}</span>
        <span role="columnheader">{t("list.share")}</span>
        <span role="columnheader">{t("list.files")}</span>
      </div>
      <div
        ref={viewportRef}
        className="folder-viewport"
        role="table"
        aria-rowcount={total}
        onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
      >
        {/* 전체 행 높이만큼의 빈 공간을 만들어 스크롤바가 실제 목록 길이를 나타내게 한다. */}
        <div style={{ height: total * ROW_HEIGHT, position: "relative" }}>{rows}</div>
      </div>
    </div>
  );
}

function RowContent({
  item,
  parentSize,
  locale,
  onOpenFolder,
  onSelect,
}: {
  item: NodeInfo;
  parentSize: number;
  locale: string;
  onOpenFolder: (id: NodeId) => void;
  onSelect: (item: NodeInfo) => void;
}) {
  const { t } = useTranslation();
  const share = parentSize > 0 ? item.size / parentSize : null;

  return (
    <>
      <span className="cell-name" title={item.name}>
        {item.kind === "dir" ? (
          // 폴더 이름: 들어가기. 행의 선택 처리까지 가지 않게 막는다.
          <button
            type="button"
            className="link-button"
            onClick={(e) => {
              e.stopPropagation();
              onOpenFolder(item.id);
            }}
          >
            <FolderIcon />
            <span className="label">{item.name}</span>
          </button>
        ) : (
          // 파일·링크 이름: 선택. 키보드(Tab, Enter)로도 고를 수 있게 버튼으로 둔다.
          <button
            type="button"
            className="link-button item-name"
            onClick={(e) => {
              e.stopPropagation();
              onSelect(item);
            }}
          >
            {item.kind === "link" ? <LinkIcon /> : <FileIcon />}
            {item.category && <span className={`swatch cat-${item.category}`} aria-hidden="true" />}
            <span className="label">{item.name}</span>
          </button>
        )}
        {item.incomplete && <span className="badge">{t("list.badgeIncomplete")}</span>}
        {item.kind === "link" && <span className="badge">{t("list.badgeLink")}</span>}
        {item.cloudNotLocal && <span className="badge">{t("list.badgeCloud")}</span>}
      </span>
      <span className="cell-number">{item.kind === "link" ? "—" : formatBytes(item.size, locale)}</span>
      <span className="cell-share">
        {share !== null && item.kind !== "link" && (
          <>
            <span className="share-bar" aria-hidden="true">
              <span style={{ width: `${Math.min(100, share * 100)}%` }} />
            </span>
            <span className="cell-number">{formatPercent(share, locale)}</span>
          </>
        )}
      </span>
      <span className="cell-number">{item.kind === "dir" ? formatNumber(item.fileCount, locale) : ""}</span>
    </>
  );
}
