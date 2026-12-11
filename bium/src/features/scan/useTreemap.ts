import { useEffect, useState } from "react";
import { getTreemap, toErrorInfo, type ErrorInfo, type NodeId, type ScanId, type Treemap } from "./api";

/*
 * 트리맵은 "한눈에 무엇이 큰지"를 보는 그림이다. 칸이 많고 작으면 세밀하지만 읽히지 않는다(사용자 의견).
 * 그래서 큰 덩어리만 이름이 읽히는 크기로 그리고, 더 자세한 것은 폴더에 들어가서 본다.
 */
/** 한 번에 고르는 실제 항목 수의 상한. 1% 기준이면 보통 이보다 적게 고른다. */
export const TREEMAP_MAX_NODES = 60;
/**
 * 지금 폴더 크기의 1% 미만인 항목은 따로 그리지 않고 폴더마다 "작은 항목" 칸으로 묶는다.
 * 트리맵이 약 950×200px일 때 1%는 약 1,900px²(약 44×44px)로, 이름 한 줄이 들어가는 크기다.
 */
export const TREEMAP_MIN_SHARE = 0.01;
/** 펼치는 깊이. 지금 폴더의 항목과, 그 안 한 단계까지. */
export const TREEMAP_MAX_DEPTH = 2;

export interface TreemapState {
  data: Treemap | null;
  error: ErrorInfo | null;
}

/**
 * 지금 폴더의 트리맵 데이터. 폴더가 바뀌면 이전 응답을 버리고 새로 요청한다.
 * effect마다 자기 `active` 값을 가지므로 A → B → A로 빨리 옮겨도 첫 A의 늦은 응답이 마지막 화면에 섞이지 않는다.
 */
export function useTreemap(scanId: ScanId, folderId: NodeId | null, epoch = 0): TreemapState {
  const [state, setState] = useState<TreemapState>({ data: null, error: null });

  useEffect(() => {
    let active = true;
    setState({ data: null, error: null });
    getTreemap(scanId, folderId, TREEMAP_MAX_NODES, TREEMAP_MIN_SHARE, TREEMAP_MAX_DEPTH)
      .then((data) => active && setState({ data, error: null }))
      .catch((reason) => active && setState({ data: null, error: toErrorInfo(reason) }));
    return () => {
      active = false;
    };
    // epoch: 삭제 결과가 반영되면 다시 받는다.
  }, [scanId, folderId, epoch]);

  return state;
}
