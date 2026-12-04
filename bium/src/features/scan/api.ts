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
  | { event: "progress"; data: { scanId: ScanId; filesScanned: number; currentDir: string } }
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

/** invoke가 거부한 값을 ErrorInfo로 맞춘다. */
export function toErrorInfo(reason: unknown): ErrorInfo {
  if (typeof reason === "object" && reason !== null && "kind" in reason) {
    return { kind: String((reason as { kind: unknown }).kind), code: null };
  }
  return { kind: "other", code: null };
}
