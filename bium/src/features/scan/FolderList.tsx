import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatBytes, formatNumber, formatPercent } from "../../lib/format";
import type { NodeId, NodeInfo, ScanId } from "./api";
import { listErrorKey } from "./messages";
import { useChildPages } from "./useChildPages";
import { FileIcon, FolderIcon, LinkIcon } from "../../components/icons";

/** 행 높이(px). 모든 행이 같은 높이여야 스크롤 위치로 보이는 행을 계산할 수 있다. CSS의 --row-height와 같다. */
const ROW_HEIGHT = 40;
/** 보이는 범위 위아래로 미리 그려 둘 행 수. 빠르게 스크롤할 때 빈칸이 덜 보인다. */
const OVERSCAN = 10;

interface FolderListProps {
  scanId: ScanId;
  /** 보고 있는 폴더. null이면 루트. */
  folderId: NodeId | null;
  onOpenFolder: (id: NodeId) => void;
}

/**
 * 폴더의 바로 아래 항목을 크기순으로 보여준다(F-SCAN-3).
 * 항목이 수십만 개여도 화면에 보이는 행만 그린다(가상 스크롤).
 */
export function FolderList({ scanId, folderId, onOpenFolder }: FolderListProps) {
  const { t, i18n } = useTranslation();
  const locale = i18n.resolvedLanguage ?? "en";
  const { header, error, ensureRows, rowAt } = useChildPages(scanId, folderId);

  const viewportRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(0);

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
    rows.push(
      <div key={row} className="folder-row" role="row" style={{ top: row * ROW_HEIGHT, height: ROW_HEIGHT }}>
        {item ? (
          <RowContent item={item} parentSize={parent?.size ?? 0} locale={locale} onOpenFolder={onOpenFolder} />
        ) : (
          <span className="muted">{t("list.loading")}</span>
        )}
      </div>,
    );
  }

  return (
    <div className="card folder-list">
      {header && (
        <nav className="breadcrumb" aria-label={t("list.location")}>
          {header.breadcrumb.map((crumb, index) => {
            const isCurrent = index === header.breadcrumb.length - 1;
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
                  <button type="button" className="link-button" onClick={() => onOpenFolder(crumb.id)}>
                    {crumb.name}
                  </button>
                )}
              </span>
            );
          })}
          <span className="breadcrumb-meta">
            {formatBytes(header.parent.size, locale)} · {t("list.itemCount", { n: formatNumber(total, locale) })}
          </span>
        </nav>
      )}
      {parent?.incomplete && total > 0 && <p className="notice">{t("list.incompleteNotice")}</p>}
      {header && total === 0 && (
        <p className="muted empty">{parent?.incomplete ? t("list.emptyIncomplete") : t("list.empty")}</p>
      )}

      <div className="folder-row folder-row-head" role="row">
        <span role="columnheader">{t("list.name")}</span>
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
}: {
  item: NodeInfo;
  parentSize: number;
  locale: string;
  onOpenFolder: (id: NodeId) => void;
}) {
  const { t } = useTranslation();
  const share = parentSize > 0 ? item.size / parentSize : null;

  return (
    <>
      <span className="cell-name" title={item.name}>
        {item.kind === "dir" ? (
          <button type="button" className="link-button" onClick={() => onOpenFolder(item.id)}>
            <FolderIcon />
            <span className="label">{item.name}</span>
          </button>
        ) : (
          <span className="item-name">
            {item.kind === "link" ? <LinkIcon /> : <FileIcon />}
            <span className="label">{item.name}</span>
          </span>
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
