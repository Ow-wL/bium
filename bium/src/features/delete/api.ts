// Rust 삭제 명령(src-tauri/src/commands.rs의 delete_*)과 주고받는 타입과 함수.
// 타입 모양은 Rust 쪽 serde 설정(scan/service/delete_ops.rs, delete/outcome.rs, delete/recycle.rs)과 맞춰야 한다.
// 화면은 경로를 보내지 않는다. 대상은 항상 ID(Target)다(SPEC 5장, 설계 2장).
import { Channel, invoke } from "@tauri-apps/api/core";
import type { NodeId, ScanId, ScanSummary } from "../scan/api";

/** 지울 대상. 용량 지도·추천 목록의 파일은 node, 임시 폴더 목록의 파일은 tempFile. */
export type Target = { kind: "node"; nodeId: NodeId } | { kind: "tempFile"; measureId: number; index: number };

/** 어떤 보호 규칙에 걸렸는지(Rust delete::Protect). */
export type Protect =
  | "windows"
  | "programFiles"
  | "programData"
  | "userPrograms"
  | "biumApp"
  | "otherUserProfile"
  | "volumeSystem"
  | "driveRoot"
  | "usersFolder"
  | "publicProfile"
  | "profile"
  | "knownFolder"
  | "scanRoot";

/** 지울 수 없는 이유(Rust delete::BlockReason). 종류는 messages.ts의 BLOCK_KINDS. protected만 detail(규칙 종류)이 있다. */
export interface BlockReason {
  kind: string;
  detail?: Protect;
}

/** 확인 창 뒤에 무엇이 달라졌는지(Rust delete::snapshot::ChangeReason). */
export type ChangeReason =
  | "missing"
  | "kind"
  | "size"
  | "modified"
  | "identity"
  | "changeTime"
  | "attributes"
  | "links"
  | "path";

export type FailReason = { kind: string; code?: number };

/** 중복 정리에서 남길 파일을 확인하지 못한 이유(Rust delete::keep::KeepReason). */
export type KeepReason =
  | { kind: "changed"; detail: ChangeReason }
  | { kind: "contentDiffers" | "inUse" | "moved" }
  | { kind: "unreadable"; detail: number }
  | { kind: "notEligible"; detail: BlockReason };
export type CheckReason = "wrongFileRecycled" | "resultUnknown" | "failedButGone";

/** 항목 하나의 최종 상태(Rust delete::outcome::Status). */
export type ItemStatus =
  | { status: "recycled"; binPath: string }
  | { status: "blocked"; reason: BlockReason }
  | { status: "changed"; reason: ChangeReason }
  | { status: "failed"; reason: FailReason }
  | { status: "needsCheck"; reason: CheckReason; binPath: string | null }
  | { status: "notAttempted" }
  /** 중복 정리에서 남길 파일을 확인하지 못해 부르지 않았다(파일은 그대로). */
  | { status: "keepFailed"; reason: KeepReason };

export type ItemResult = ItemStatus & {
  /** 계획 안의 순번(PlanVerdict ready의 seq와 같다). */
  seq: number;
  /** 결과를 삭제 기록에 남기지 못했다. */
  logFailed: boolean;
};

export type Stopped = "needsCheck" | "logFailed" | "cancelled" | "keepFailed";

export interface BatchResult {
  items: ItemResult[];
  stopped: Stopped | null;
  /** 중복 정리: 마지막으로 옮긴 뒤 남길 파일을 확인하지 못했다(사용자가 직접 확인해야 한다). */
  keepAfter: KeepReason | null;
}

export type PlanVerdict =
  | { verdict: "ready"; seq: number }
  | { verdict: "blocked"; reason: BlockReason }
  | { verdict: "changed"; reason: ChangeReason }
  /** 같은 파일을 가리키는 다른 대상과 합쳤다. */
  | { verdict: "duplicate"; seq: number }
  /** 옮길 수 있지만 남길 파일을 쓸 수 없어 그룹 전체를 옮기지 않는다. */
  | { verdict: "keepBlocked" };

export type PlanItem = PlanVerdict & {
  /** 보낸 대상 목록에서의 순서. */
  index: number;
  /** 표시용 경로. 이 경로로는 어떤 작업도 요청하지 않는다. */
  path: string;
  size: number;
  modified: number | null;
};

/** 중복 정리의 남길 파일. ready가 아니면 그룹 전체를 옮기지 않는다. */
export type KeepView = (
  | { verdict: "ready" }
  | { verdict: "blocked"; reason: BlockReason }
  | { verdict: "changed"; reason: ChangeReason }
) & { path: string; size: number; modified: number | null };

export interface PlanView {
  planId: number;
  items: PlanItem[];
  readyCount: number;
  /** 옮길 파일의 논리 크기 합계. */
  readySize: number;
  /** 중복 정리의 남길 파일. 다른 목록의 삭제는 null. */
  keep: KeepView | null;
}

/** 중복 그룹 하나의 정리 요청(v0.6 설계 2장). 파일은 화면 순번이 아니라 항목 ID로 가리킨다. */
export interface DupRequest {
  dupId: number;
  keep: NodeId;
  remove: NodeId[];
}

/** 준비·실행을 시작하지 못한 이유(Rust DeleteError). */
export type DeleteError =
  | { kind: "busy" | "staleScan" | "stalePlan" | "invalidTarget" | "tooManyTargets" | "noTargets" }
  | { kind: "logBusy" | "cannotStart" | "spawnFailed" }
  | { kind: "logFailed"; detail: { recovered: number; code: number | null } }
  | { kind: "blocked"; detail: BlockReason };

export interface ExecStarted {
  total: number;
  /** 기록을 열면서 "확인 필요"로 표시한 지난 항목 수. */
  recovered: number;
}

export type DeleteEvent =
  | { event: "progress"; data: { done: number; total: number; item: ItemResult } }
  | { event: "finished"; data: { result: BatchResult; generation: number; summary: ScanSummary | null } }
  | { event: "failed"; data: { error: DeleteError } };

export type LogStatus =
  | { kind: "ready"; recovered: number; damagedLines: number; repairedTail: boolean }
  | { kind: "busy" }
  | { kind: "failed"; recovered: number; code: number | null };

/** 한 번에 준비할 수 있는 최대 대상 수(Rust MAX_TARGETS). */
export const MAX_TARGETS = 10_000;

/** 대상을 판정하고 계획 하나를 저장한다(설계 2.1). 디스크를 읽어 시간이 걸릴 수 있다. */
export function prepareDelete(scanId: ScanId, generation: number, targets: Target[]): Promise<PlanView> {
  return invoke<PlanView>("delete_prepare", { scanId, generation, targets });
}

/** 중복 그룹 하나의 정리를 준비한다. 남길 파일을 쓸 수 없으면 계획을 저장하지 않는다(keep에 이유). */
export function prepareDupDelete(scanId: ScanId, generation: number, request: DupRequest): Promise<PlanView> {
  return invoke<PlanView>("delete_prepare_duplicates", { scanId, generation, request });
}

/** 계획을 실행한다(설계 2.2). 진행·끝은 이 호출만을 위한 새 채널로 온다. */
export function executeDelete(
  scanId: ScanId,
  generation: number,
  planId: number,
  onEvent: (event: DeleteEvent) => void,
): Promise<ExecStarted> {
  const channel = new Channel<DeleteEvent>();
  channel.onmessage = onEvent;
  return invoke<ExecStarted>("delete_execute", { scanId, generation, planId, onEvent: channel });
}

/** 남은 항목을 취소한다. 지금 옮기는 항목은 끝까지 간다. 그 계획을 실행 중일 때만 된다. */
export function cancelDelete(planId: number): Promise<boolean> {
  return invoke<boolean>("delete_cancel", { planId });
}

/** 앱 시작 때: 지난 삭제 중 앱이 꺼졌던 항목이 있는지. */
export function getDeleteLogStatus(): Promise<LogStatus> {
  return invoke<LogStatus>("get_delete_log_status");
}

/** 삭제 기록 파일을 탐색기에서 보여 준다. */
export function openDeleteLog(): Promise<void> {
  return invoke<void>("open_delete_log");
}

/** invoke가 거부한 값을 DeleteError로 맞춘다. */
export function toDeleteError(reason: unknown): DeleteError {
  if (typeof reason === "object" && reason !== null && "kind" in reason) {
    return reason as DeleteError;
  }
  return { kind: "cannotStart" };
}
