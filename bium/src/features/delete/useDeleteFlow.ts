import { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getScanStatus, type ScanId, type ScanSummary } from "../scan/api";
import {
  cancelDelete,
  executeDelete,
  prepareDelete,
  prepareDupDelete,
  toDeleteError,
  type BatchResult,
  type DeleteError,
  type DeleteEvent,
  type DupRequest,
  type ItemResult,
  type PlanView,
  type Target,
} from "./api";

/**
 * 삭제 한 번의 흐름(설계 2장, 8장): 준비 → 확인 창 → 실행(진행) → 결과.
 * 확인 창이 떠 있는 동안 화면의 다른 곳은 누를 수 없다(모달).
 */
export type Flow =
  | { phase: "idle" }
  | { phase: "preparing" }
  | { phase: "confirm"; plan: PlanView }
  /** 실행을 요청했고 아직 시작 응답이나 첫 진행 이벤트가 오지 않았다. */
  | { phase: "starting"; plan: PlanView }
  | {
      phase: "running";
      plan: PlanView;
      done: number;
      total: number;
      /** 방금 끝난 항목. */
      current: ItemResult | null;
      cancelling: boolean;
      /** 취소 요청이 받아들여지지 않았다(다시 누를 수 있다). */
      cancelFailed: boolean;
    }
  | { phase: "result"; plan: PlanView; result: BatchResult }
  | { phase: "error"; error: DeleteError }
  /** 화면이 새로고침되어 진행 이벤트를 받지 못하는 삭제가 돌고 있다(상태 조회로 끝을 확인한다). */
  | { phase: "detached" }
  /** 그 삭제가 끝났다. 항목별 결과는 화면에 없으므로 삭제 기록에서 본다. */
  | { phase: "detachedDone" };

export interface DeleteFlowApi {
  flow: Flow;
  /**
   * 삭제 결과를 반영해 목록이 바뀔 때마다 1씩 는다. 목록은 이 값이 바뀌면 다시 받고 체크를 지운다.
   * (Rust의 결과 세대를 그대로 쓰지 않는 이유: 화면이 처음 세대를 알기 전후로 두 번 받지 않으려고.)
   */
  epoch: number;
  /**
   * 삭제 실행이 끝날 때마다 1씩 는다(세대가 그대로여도). 중복 탭은 이때 Rust의 중복 결과를 다시 읽는다:
   * 옮긴 파일이 없어도 기록 실패 등으로 결과가 지워질 수 있다(v0.6 설계 4장).
   */
  runs: number;
  /** 본 결과에 반영하지 못한 삭제가 있었다(다시 스캔 안내). */
  outdated: boolean;
  /** 실행을 시작할 때 기록에서 "확인 필요"로 표시한 지난 항목 수. */
  recovered: number;
  /** 옮기는 중에 창을 닫으려 해서 Rust가 한 번 막았다(다시 닫으면 닫힌다). */
  closeWarned: boolean;
  request: (targets: Target[]) => void;
  /** 중복 그룹 하나의 정리(v0.6). 확인 창부터는 같은 흐름이다. */
  requestDup: (request: DupRequest) => void;
  execute: () => void;
  cancel: () => void;
  close: () => void;
}

const STATUS_POLL_MS = 1000;

/**
 * `initialGeneration`: 화면이 받은 요약의 결과 세대(상태 조회로 되찾았을 때). 처음 상태를 읽었을 때 이와 다르면
 * 그 사이 삭제가 끝난 것이므로 요약과 목록을 다시 받는다. 방금 끝난 스캔이면 `null`(그 사이 삭제가 있을 수 없다).
 */
export function useDeleteFlow(
  scanId: ScanId,
  initialGeneration: number | null,
  /** 화면이 받은 상태에서 삭제가 돌고 있었다(새로고침). 그 삭제의 끝을 기다리고 알린다. */
  initialDeleting: boolean,
  onSummary: (summary: ScanSummary) => void,
): DeleteFlowApi {
  const [flow, setFlow] = useState<Flow>(initialDeleting ? { phase: "detached" } : { phase: "idle" });
  const [epoch, setEpoch] = useState(0);
  const [runs, setRuns] = useState(0);
  const [outdated, setOutdated] = useState(false);
  const [recovered, setRecovered] = useState(0);
  const [closeWarned, setCloseWarned] = useState(false);
  // 화면이 아는 결과 세대. 준비·실행 요청에 함께 보내 Rust가 같은 결과인지 확인한다.
  const generationRef = useRef<number | null>(initialGeneration);
  // 상태 조회가 겹치면 마지막 요청의 응답만 반영한다(늦게 온 이전 응답이 새 세대를 덮지 않게).
  const syncSeqRef = useRef(0);
  const onSummaryRef = useRef(onSummary);
  onSummaryRef.current = onSummary;

  /**
   * Rust의 현재 상태를 읽어 세대·오래됨 표시를 맞춘다. 세대가 바뀌었으면 목록을 다시 받게 한다.
   * 그 사이 더 새 조회를 보냈으면 `null`(호출한 쪽도 이 응답으로 화면을 바꾸지 않는다).
   */
  const syncStatus = useCallback(async () => {
    const seq = ++syncSeqRef.current;
    const status = await getScanStatus();
    if (seq !== syncSeqRef.current) return null;
    if (status.lastScanId !== scanId) return status;
    const known = generationRef.current;
    generationRef.current = status.generation;
    if (known !== null && known !== status.generation) {
      setEpoch((e) => e + 1);
      setRuns((r) => r + 1);
      if (status.lastSummary) onSummaryRef.current(status.lastSummary);
    }
    setOutdated(status.outdated);
    return status;
  }, [scanId]);

  // 처음: 세대를 알아 두고, 새로고침 전에 시작한 삭제가 돌고 있으면 끝날 때까지 기다린다.
  useEffect(() => {
    if (!isTauri()) return;
    syncStatus()
      .then((status) => {
        if (status?.deleting) setFlow((prev) => (prev.phase === "idle" ? { phase: "detached" } : prev));
      })
      .catch(() => {});
  }, [syncStatus]);

  // 옮기는 중 창 닫기를 Rust가 막으면 진행 창에 이유와 "지금 닫기"를 보인다.
  // 실행 단계가 아닐 때 온(늦은) 알림은 버리고, 실행을 시작하거나 끝내면 지운다.
  const executing = flow.phase === "starting" || flow.phase === "running" || flow.phase === "detached";
  const executingRef = useRef(executing);
  executingRef.current = executing;
  useEffect(() => {
    if (!isTauri()) return;
    const unlisten = listen("delete-close-blocked", () => {
      if (executingRef.current) setCloseWarned(true);
    });
    return () => {
      unlisten.then((stop) => stop()).catch(() => {});
    };
  }, []);
  useEffect(() => {
    setCloseWarned(false);
  }, [executing]);

  const detached = flow.phase === "detached";
  useEffect(() => {
    if (!detached) return;
    const timer = setInterval(() => {
      syncStatus()
        .then((status) => {
          if (status && !status.deleting) {
            setFlow((prev) => (prev.phase === "detached" ? { phase: "detachedDone" } : prev));
          }
        })
        .catch(() => {});
    }, STATUS_POLL_MS);
    return () => clearInterval(timer);
  }, [detached, syncStatus]);

  const fail = useCallback(
    (reason: unknown) => {
      const error = toDeleteError(reason);
      setFlow({ phase: "error", error });
      // 결과가 바뀌었다는 거절이면 새 세대를 받아 목록을 다시 그린다.
      if (error.kind === "staleScan" || error.kind === "stalePlan") syncStatus().catch(() => {});
    },
    [syncStatus],
  );

  const prepareWith = useCallback(
    (call: (generation: number) => Promise<PlanView>) => {
      setFlow({ phase: "preparing" });
      const prepare = async () => {
        // 아직 세대를 모르면(첫 조회 전) 지금 세대를 처음 아는 값으로 쓴다.
        const generation = generationRef.current ?? (await getScanStatus()).generation;
        generationRef.current ??= generation;
        return call(generation);
      };
      prepare()
        .then((plan) => setFlow({ phase: "confirm", plan }))
        .catch(fail);
    },
    [fail],
  );

  const request = useCallback(
    (targets: Target[]) => prepareWith((generation) => prepareDelete(scanId, generation, targets)),
    [scanId, prepareWith],
  );

  const requestDup = useCallback(
    (dup: DupRequest) => prepareWith((generation) => prepareDupDelete(scanId, generation, dup)),
    [scanId, prepareWith],
  );

  const execute = useCallback(() => {
    if (flow.phase !== "confirm" || generationRef.current === null) return;
    const plan = flow.plan;
    setFlow({ phase: "starting", plan });

    const onEvent = (event: DeleteEvent) => {
      switch (event.event) {
        case "progress": {
          const { done, total, item } = event.data;
          setFlow((prev) =>
            prev.phase === "starting" || prev.phase === "running"
              ? {
                  phase: "running",
                  plan,
                  done,
                  total,
                  current: item,
                  cancelling: prev.phase === "running" && prev.cancelling,
                  cancelFailed: prev.phase === "running" && prev.cancelFailed,
                }
              : prev,
          );
          break;
        }
        case "finished": {
          const { result, generation, summary } = event.data;
          if (generation !== generationRef.current) {
            generationRef.current = generation;
            setEpoch((e) => e + 1);
          }
          setRuns((r) => r + 1);
          if (summary) onSummaryRef.current(summary);
          setFlow({ phase: "result", plan, result });
          // "일부 오래됨" 표시는 상태에만 있다.
          syncStatus().catch(() => {});
          break;
        }
        case "failed":
          setFlow({ phase: "error", error: event.data.error });
          break;
      }
    };

    executeDelete(scanId, generationRef.current, plan.planId, onEvent)
      .then((started) => {
        setRecovered(started.recovered);
        // 시작했으면 첫 항목이 끝나기 전이라도 진행 창(과 취소 버튼)을 보인다.
        setFlow((prev) =>
          prev.phase === "starting" && prev.plan.planId === plan.planId
            ? { phase: "running", plan, done: 0, total: started.total, current: null, cancelling: false, cancelFailed: false }
            : prev,
        );
      })
      .catch(fail);
  }, [flow, scanId, syncStatus, fail]);

  const cancel = useCallback(() => {
    if (flow.phase !== "running" || flow.cancelling) return;
    const planId = flow.plan.planId;
    setFlow({ ...flow, cancelling: true, cancelFailed: false });
    // 실제로 멈추면 finished(stopped: cancelled) 이벤트가 온다. 요청이 거절되거나 실패하면 다시 누를 수 있게 한다.
    const refused = () =>
      setFlow((prev) =>
        prev.phase === "running" && prev.plan.planId === planId
          ? { ...prev, cancelling: false, cancelFailed: true }
          : prev,
      );
    cancelDelete(planId)
      .then((accepted) => !accepted && refused())
      .catch(refused);
  }, [flow]);

  const close = useCallback(() => {
    setFlow((prev) =>
      prev.phase === "confirm" || prev.phase === "result" || prev.phase === "error" || prev.phase === "detachedDone"
        ? { phase: "idle" }
        : prev,
    );
    setRecovered(0);
  }, []);

  return { flow, epoch, runs, outdated, recovered, closeWarned, request, requestDup, execute, cancel, close };
}

/** 스캔 결과 화면 안의 목록들이 삭제 흐름을 함께 쓴다. */
export const DeleteFlowContext = createContext<DeleteFlowApi | null>(null);

export function useDeleteFlowContext(): DeleteFlowApi | null {
  return useContext(DeleteFlowContext);
}
