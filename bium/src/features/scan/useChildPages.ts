import { useCallback, useEffect, useRef, useState } from "react";
import { getChildren, toErrorInfo, type Crumb, type ErrorInfo, type NodeId, type NodeInfo, type ScanId } from "./api";

/** 한 번에 요청하는 항목 수. */
export const PAGE_SIZE = 200;
/** 메모리에 들고 있는 최대 페이지 수. 넘으면 지금 보는 곳에서 먼 페이지부터 버린다. */
const MAX_CACHED_PAGES = 10;

export interface FolderHeader {
  parent: NodeInfo;
  breadcrumb: Crumb[];
  total: number;
}

interface PagesState {
  header: FolderHeader | null;
  /** 페이지 번호 → 그 페이지의 항목. */
  pages: Map<number, NodeInfo[]>;
  error: ErrorInfo | null;
}

const EMPTY: PagesState = { header: null, pages: new Map(), error: null };

/**
 * 한 폴더의 자식 목록을 페이지 단위로 필요할 때 가져와 들고 있는다.
 *
 * - 화면이 `ensureRows(first, last)`로 보이는 행 범위를 알려주면, 비어 있는 페이지만 요청한다.
 * - 폴더가 바뀌면(scanId, folderId) 방문 번호를 올리고 캐시를 비운다. 이전 방문의 늦은 응답은 버린다.
 *   같은 방문 안에서는 페이지 응답이 순서와 상관없이 모두 유효하다.
 * - 삭제 결과가 반영되면(epoch) 같은 폴더를 다시 받는다. 이때는 머리 정보(전체 수)를 남겨 둬서
 *   목록 높이가 0이 되었다가 스크롤이 맨 위로 튀지 않게 한다.
 */
export function useChildPages(scanId: ScanId, folderId: NodeId | null, epoch = 0) {
  const [state, setState] = useState<PagesState>(EMPTY);
  const visitRef = useRef(0);
  // 지금 방문에서 요청 중인 페이지 번호. 같은 페이지를 두 번 요청하지 않게 한다.
  const inFlightRef = useRef(new Set<number>());
  // 캐시에 있는 페이지 번호(렌더 없이 확인하기 위해 state와 따로 둔다).
  const cachedRef = useRef(new Set<number>());

  const requestPage = useCallback(
    (pageIndex: number) => {
      if (cachedRef.current.has(pageIndex) || inFlightRef.current.has(pageIndex)) return;
      const visit = visitRef.current;
      inFlightRef.current.add(pageIndex);

      getChildren(scanId, folderId, pageIndex * PAGE_SIZE, PAGE_SIZE)
        .then((page) => {
          if (visit !== visitRef.current) return; // 다른 폴더로 옮긴 뒤 도착한 응답
          inFlightRef.current.delete(pageIndex);
          setState((prev) => {
            const pages = new Map(prev.pages);
            pages.set(pageIndex, page.items);
            evictFarPages(pages, pageIndex);
            cachedRef.current = new Set(pages.keys());
            return {
              header: { parent: page.parent, breadcrumb: page.breadcrumb, total: page.total },
              pages,
              error: null,
            };
          });
        })
        .catch((reason) => {
          if (visit !== visitRef.current) return;
          // 실패한 페이지는 진행 중 표시를 지워 다시 요청할 수 있게 한다.
          inFlightRef.current.delete(pageIndex);
          setState((prev) => ({ ...prev, error: toErrorInfo(reason) }));
        });
    },
    // epoch는 본문에서 쓰지 않지만, 바뀌면 새 함수가 되어 아래 effect가 다시 받게 한다.
    [scanId, folderId, epoch],
  );
  const folderKeyRef = useRef<string | null>(null);

  // 폴더가 바뀌면 새 방문을 시작하고 첫 페이지를 요청한다.
  // React 개발 모드(StrictMode)에서는 이 effect가 두 번 실행되지만, 두 번째 방문이 첫 번째를 덮어쓰므로 결과는 같다.
  useEffect(() => {
    visitRef.current += 1;
    inFlightRef.current = new Set();
    cachedRef.current = new Set();
    const folderKey = `${scanId}:${folderId ?? "root"}`;
    const sameFolder = folderKeyRef.current === folderKey;
    folderKeyRef.current = folderKey;
    setState((prev) => (sameFolder ? { header: prev.header, pages: new Map(), error: null } : EMPTY));
    requestPage(0);
  }, [requestPage, scanId, folderId]);

  /** 화면에 보이는(여유분 포함) 행 범위 [first, last]의 페이지를 확보한다. */
  const ensureRows = useCallback(
    (first: number, last: number) => {
      if (last < first) return;
      for (let page = Math.floor(first / PAGE_SIZE); page <= Math.floor(last / PAGE_SIZE); page++) {
        requestPage(page);
      }
    },
    [requestPage],
  );

  /** 행 번호의 항목. 아직 받지 못했으면 undefined. */
  const rowAt = useCallback(
    (row: number): NodeInfo | undefined => state.pages.get(Math.floor(row / PAGE_SIZE))?.[row % PAGE_SIZE],
    [state.pages],
  );

  return { header: state.header, error: state.error, ensureRows, rowAt };
}

function evictFarPages(pages: Map<number, NodeInfo[]>, around: number) {
  while (pages.size > MAX_CACHED_PAGES) {
    let farthest = around;
    for (const key of pages.keys()) {
      if (Math.abs(key - around) > Math.abs(farthest - around)) farthest = key;
    }
    pages.delete(farthest);
  }
}
