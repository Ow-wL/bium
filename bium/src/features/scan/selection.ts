import type { FileCategory, NodeId, NodeInfo, TreemapItem } from "./api";

/**
 * 트리맵과 목록이 함께 쓰는 선택(F-VIZ-5). 선택 정보 줄에 바로 보여 줄 수 있게 이름·크기도 함께 들고 있다.
 * `origin`은 선택을 만든 곳이다. 목록에서 고른 것은 목록을 스크롤하지 않고, 트리맵·위치 표시줄에서 고른 것은
 * 목록을 그 행으로 스크롤한다.
 */
export interface Selection {
  id: NodeId;
  name: string;
  kind: "dir" | "file" | "link";
  size: number;
  category: FileCategory | null;
  /** 끝까지 읽지 못한 폴더(크기가 실제보다 작을 수 있다). */
  incomplete: boolean;
  origin: "list" | "map" | "nav";
}

export function selectionFromNode(node: NodeInfo, origin: Selection["origin"]): Selection {
  const { id, name, kind, size, category, incomplete } = node;
  return { id, name, kind, size, category, incomplete, origin };
}

/** "나머지" 칸(id 없음)은 선택할 수 없다. */
export function selectionFromItem(item: TreemapItem, origin: Selection["origin"]): Selection | null {
  if (item.id === null || item.kind === "rest") return null;
  const { id, name, kind, size, category, incomplete } = item;
  return { id, name, kind, size, category, incomplete, origin };
}
