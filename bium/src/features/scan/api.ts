// Rust 스캔 명령(src-tauri/src/commands.rs)과 주고받는 타입과 함수.
// 타입 모양은 Rust 쪽 serde 설정(scan/service.rs)과 맞춰야 한다.
import { Channel, invoke } from "@tauri-apps/api/core";

export type ScanId = number;

export interface ScanSummary {
  rootPath: string;
  totalSize: number;
  fileCount: number;
  skippedCount: number;
  cancelled: boolean;
  partial: boolean;
}

/** 오류 종류. 문장은 화면에서 번역한다. */
export interface ErrorInfo {
  kind: string;
  code: number | null;
}

export type ScanEvent =
  | {
      event: "progress";
      data: {
        scanId: ScanId;
        filesScanned: number;
        /** 지금까지 센 파일 크기의 합. */
        bytesScanned: number;
        /** 드라이브 전체 스캔일 때만: 드라이브 사용량(진행률 어림의 분모). */
        estimatedTotalBytes: number | null;
        currentDir: string;
      };
    }
  | { event: "finished"; data: { scanId: ScanId; summary: ScanSummary } }
  | { event: "failed"; data: { scanId: ScanId; error: ErrorInfo } };

export interface ScanStatus {
  runningScanId: ScanId | null;
  lastScanId: ScanId | null;
  lastSummary: ScanSummary | null;
}

/**
 * 스캔을 시작한다. 이벤트는 이 호출만을 위한 새 채널로 온다.
 * 시작에 실패하면 `{ kind: "alreadyRunning" | "spawnFailed" }`로 거부된다.
 */
export function startScan(path: string, onEvent: (event: ScanEvent) => void): Promise<ScanId> {
  const channel = new Channel<ScanEvent>();
  channel.onmessage = onEvent;
  return invoke<ScanId>("start_scan", { path, onEvent: channel });
}

export function cancelScan(scanId: ScanId): Promise<boolean> {
  return invoke<boolean>("cancel_scan", { scanId });
}

export function getScanStatus(): Promise<ScanStatus> {
  return invoke<ScanStatus>("get_scan_status");
}

/** 스캔 결과 안의 항목 번호. 화면은 경로 대신 이 번호로 항목을 가리킨다. */
export type NodeId = number;

export interface NodeInfo {
  id: NodeId;
  /** 표시용 이름. 루트는 스캔 시작 경로. */
  name: string;
  kind: "dir" | "file" | "link";
  size: number;
  fileCount: number;
  incomplete: boolean;
  cloudNotLocal: boolean;
  /** 파일 종류(F-VIZ-4). 파일만 있고 폴더·링크는 null. */
  category: FileCategory | null;
}

/** Rust scan/category.rs의 FileCategory::as_str()와 같은 값. */
export const FILE_CATEGORIES = ["video", "image", "audio", "document", "archive", "program", "other"] as const;
export type FileCategory = (typeof FILE_CATEGORIES)[number];

export interface Crumb {
  id: NodeId;
  name: string;
}

export interface ChildrenPage {
  scanId: ScanId;
  parent: NodeInfo;
  /** 루트부터 현재 폴더까지(현재 폴더가 마지막). */
  breadcrumb: Crumb[];
  total: number;
  offset: number;
  items: NodeInfo[];
}

export interface SkippedItem {
  path: string;
  reason: string;
  code: number | null;
}

export interface SkippedPage {
  scanId: ScanId;
  total: number;
  offset: number;
  items: SkippedItem[];
}

/** 폴더의 바로 아래 항목을 크기순으로 가져온다. Rust가 한 번에 최대 500개까지 준다. */
export function getChildren(
  scanId: ScanId,
  nodeId: NodeId | null,
  offset: number,
  limit: number,
): Promise<ChildrenPage> {
  return invoke<ChildrenPage>("get_children", { scanId, nodeId, offset, limit });
}

export function getSkipped(scanId: ScanId, offset: number, limit: number): Promise<SkippedPage> {
  return invoke<SkippedPage>("get_skipped", { scanId, offset, limit });
}

/** 트리맵 칸 하나. 실제 항목이거나, 폴더 안에서 고르지 않은 항목을 묶은 "나머지"(kind = "rest", id = null). */
export interface TreemapItem {
  id: NodeId | null;
  /** 같은 응답의 items 안에서 부모의 위치. 대상 폴더 바로 아래면 null. 부모는 항상 자식보다 앞에 있다. */
  parent: number | null;
  name: string;
  kind: "dir" | "file" | "link" | "rest";
  category: FileCategory | null;
  size: number;
  fileCount: number;
  incomplete: boolean;
  cloudNotLocal: boolean;
  /** 안의 항목을 하나 이상 골라 펼친 폴더. */
  expanded: boolean;
  /** "나머지" 칸이 묶은 항목 수. */
  restCount: number;
}

export interface Treemap {
  scanId: ScanId;
  folder: NodeInfo;
  breadcrumb: Crumb[];
  /** 스캔 전체 크기(전체 대비 비율용). */
  totalSize: number;
  items: TreemapItem[];
  truncated: boolean;
}

/** 트리맵에 그릴 항목을 가져온다. Rust가 큰 항목부터 최대 maxNodes개(상한 3000)를, maxDepth 단계(상한 6)까지 고른다. */
export function getTreemap(
  scanId: ScanId,
  nodeId: NodeId | null,
  maxNodes: number,
  minShare: number,
  maxDepth: number,
): Promise<Treemap> {
  return invoke<Treemap>("get_treemap", { scanId, nodeId, maxNodes, minShare, maxDepth });
}

export interface RowLocation {
  row: number;
  /** 그 행의 항목(찾는 항목 자신이거나 그 조상). */
  childId: NodeId;
}

/** folderId 목록에서 nodeId(또는 그 조상)가 있는 행. 폴더 아래에 없으면 null. */
export function locateRow(scanId: ScanId, folderId: NodeId | null, nodeId: NodeId): Promise<RowLocation | null> {
  return invoke<RowLocation | null>("locate_row", { scanId, folderId, nodeId });
}

/**
 * 항목을 파일 탐색기에서 보여 준다(부모 폴더를 열고 항목을 선택). 경로가 아니라 ID를 보낸다.
 * 실패: { kind: "staleScan" | "invalidNode" | "notFound" | "changed" | "failed" }
 */
export function revealItem(scanId: ScanId, nodeId: NodeId): Promise<void> {
  return invoke<void>("reveal_item", { scanId, nodeId });
}

/** invoke가 거부한 값을 ErrorInfo로 맞춘다. */
export function toErrorInfo(reason: unknown): ErrorInfo {
  if (typeof reason === "object" && reason !== null && "kind" in reason) {
    return { kind: String((reason as { kind: unknown }).kind), code: null };
  }
  return { kind: "other", code: null };
}
