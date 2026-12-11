import { useCallback, useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import {
  cancelScan,
  getScanStatus,
  startScan,
  toErrorInfo,
  type ErrorInfo,
  type ScanEvent,
  type ScanId,
  type ScanSummary,
} from "./api";

export type ScanState =
  | { phase: "idle" }
  | {
      phase: "running";
      rootPath: string | null;
      /** 시작 응답이나 첫 이벤트가 오기 전에는 모른다. */
      scanId: ScanId | null;
      filesScanned: number;
      bytesScanned: number;
      estimatedTotalBytes: number | null;
      currentDir: string | null;
      /** 시작 시각(Date.now). 새로고침으로 다시 붙은 경우에는 모른다. */
      startedAt: number | null;
      cancelling: boolean;
      /** false면 화면이 새로고침되어 진행 이벤트를 받지 못하는 상태(상태 조회로 끝을 확인한다). */
      live: boolean;
    }
  /** scanId: 이 결과의 목록을 조회할 때 쓴다. */
  /**
   * 상태 조회로 되찾았을 때: `generation`은 그 요약의 결과 세대(삭제 흐름이 요약과 같은 시점에서 출발하게),
   * `deleting`은 그때 휴지통 삭제가 돌고 있었는지(새로고침 전에 시작한 삭제의 끝을 알리게).
   */
  | { phase: "finished"; scanId: ScanId; summary: ScanSummary; generation?: number; deleting?: boolean }
  | { phase: "failed"; error: ErrorInfo };

const STATUS_POLL_MS = 1000;

export function useScan() {
  const [state, setState] = useState<ScanState>({ phase: "idle" });
  // 시작할 때마다 1씩 늘린다. 이전 시작의 채널에서 늦게 온 이벤트는 번호가 달라 무시한다.
  const attemptRef = useRef(0);

  const start = useCallback(async (path: string) => {
    const attempt = ++attemptRef.current;
    const isCurrent = () => attempt === attemptRef.current;

    setState({
      phase: "running",
      rootPath: path,
      scanId: null,
      filesScanned: 0,
      bytesScanned: 0,
      estimatedTotalBytes: null,
      currentDir: null,
      startedAt: Date.now(),
      cancelling: false,
      live: true,
    });

    const onEvent = (event: ScanEvent) => {
      if (!isCurrent()) return;
      switch (event.event) {
        case "progress":
          setState((prev) =>
            prev.phase === "running"
              ? {
                  ...prev,
                  scanId: event.data.scanId,
                  filesScanned: event.data.filesScanned,
                  bytesScanned: event.data.bytesScanned,
                  estimatedTotalBytes: event.data.estimatedTotalBytes,
                  currentDir: event.data.currentDir,
                }
              : prev,
          );
          break;
        case "finished":
          setState({ phase: "finished", scanId: event.data.scanId, summary: event.data.summary });
          break;
        case "failed":
          setState({ phase: "failed", error: event.data.error });
          break;
      }
    };

    try {
      const scanId = await startScan(path, onEvent);
      if (!isCurrent()) return;
      // 작은 폴더는 응답보다 완료 이벤트가 먼저 올 수 있다. 아직 진행 중일 때만 번호를 넣는다.
      setState((prev) => (prev.phase === "running" ? { ...prev, scanId } : prev));
    } catch (reason) {
      if (isCurrent()) setState({ phase: "failed", error: toErrorInfo(reason) });
    }
  }, []);

  const cancel = useCallback(() => {
    if (state.phase !== "running" || state.scanId === null || state.cancelling) return;
    const scanId = state.scanId;
    setState({ ...state, cancelling: true });
    // 실제로 멈추면 finished(cancelled) 이벤트가 온다. 그때까지 "취소하는 중"으로 둔다.
    cancelScan(scanId).catch(() => {});
  }, [state]);

  // 화면이 처음 뜰 때: 새로고침 전에 돌던 스캔이나 마지막 결과가 있으면 되찾는다.
  useEffect(() => {
    if (!isTauri()) return;
    const attempt = attemptRef.current;
    getScanStatus()
      .then((status) => {
        if (attempt !== attemptRef.current) return; // 그 사이 사용자가 새 스캔을 시작함
        if (status.runningScanId !== null) {
          setState({
            phase: "running",
            rootPath: null,
            scanId: status.runningScanId,
            filesScanned: 0,
            bytesScanned: 0,
            estimatedTotalBytes: null,
            currentDir: null,
            startedAt: null,
            cancelling: false,
            live: false,
          });
        } else if (status.lastScanId !== null && status.lastSummary) {
          setState({
            phase: "finished",
            scanId: status.lastScanId,
            summary: status.lastSummary,
            generation: status.generation,
            deleting: status.deleting,
          });
        }
      })
      .catch(() => {});
  }, []);

  // 진행 이벤트를 못 받는 상태라면 끝날 때까지 상태를 주기적으로 확인한다.
  const reattachedScanId = state.phase === "running" && !state.live ? state.scanId : null;
  useEffect(() => {
    if (reattachedScanId === null) return;
    const attempt = attemptRef.current;
    const timer = setInterval(() => {
      getScanStatus()
        .then((status) => {
          if (attempt !== attemptRef.current || status.runningScanId === reattachedScanId) return;
          if (status.lastScanId === reattachedScanId && status.lastSummary) {
            setState({
              phase: "finished",
              scanId: reattachedScanId,
              summary: status.lastSummary,
              generation: status.generation,
              deleting: status.deleting,
            });
          } else {
            // 실패로 끝났다. 자세한 이유는 이벤트로만 오므로 알 수 없다.
            setState({ phase: "idle" });
          }
        })
        .catch(() => {});
    }, STATUS_POLL_MS);
    return () => clearInterval(timer);
  }, [reattachedScanId]);

  return { state, start, cancel };
}
