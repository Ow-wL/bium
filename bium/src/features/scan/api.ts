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
}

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

/** invoke가 거부한 값을 ErrorInfo로 맞춘다. */
export function toErrorInfo(reason: unknown): ErrorInfo {
  if (typeof reason === "object" && reason !== null && "kind" in reason) {
    return { kind: String((reason as { kind: unknown }).kind), code: null };
  }
  return { kind: "other", code: null };
}
