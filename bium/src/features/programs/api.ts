// 설치된 프로그램 목록(v0.7 설계 docs/design/v0.7-uninstall.md). Rust 명령의 JSON 모양과 맞춘다.
import { Channel, invoke } from "@tauri-apps/api/core";

/** 등록 뷰. 앱 바이너리의 아키텍처가 아니라 어느 레지스트리 위치에 등록됐는지다. */
export type ProgramView = "hklm64" | "hklm32" | "hkcu";

/** 제거 버튼을 끄는 이유. */
export type ProgramBlock =
  | { kind: "selfApp" }
  | { kind: "noRemove" }
  | { kind: "noUninstallCommand" };

export interface ProgramRow {
  id: number;
  name: string;
  /** 등록 키에 적힌 게시자(서명으로 확인한 값이 아니다). */
  publisher: string | null;
  version: string | null;
  /** YYYY-MM-DD. 알 수 없으면 null. */
  installDate: string | null;
  /** 바이트. 등록의 예상 크기이고, 없으면 null. */
  size: number | null;
  view: ProgramView;
  msi: boolean;
  block?: ProgramBlock;
}

export interface ProgramList {
  /** 목록 세대. 이후 요청은 이 세대와 행 ID만 보낸다. */
  generation: number;
  items: ProgramRow[];
  /** 읽지 못하고 건너뛴 등록 수. */
  skipped: number;
  /** 열지 못한 등록 위치. */
  unreadable: ProgramView[];
  /** 비움이 관리자 권한으로 실행 중이다. 제거 실행을 모두 끈다. */
  elevated: boolean;
}

/** 비움이 실행하지 않고 Windows 설정으로 넘기는 이유(Rust `command::Fallback`). */
export type FallbackKind =
  | "notText"
  | "empty"
  | "unclosedQuote"
  | "noSpaceAfterQuote"
  | "exeBoundary"
  | "badPath"
  | "notExe"
  | "launcher"
  | "fileMissing"
  | "notPlainFile"
  | "pathMismatch"
  | "notLocalDrive"
  | "fileCheckFailed"
  | "msiKeyNotGuid"
  | "msiCodeMismatch"
  | "msiNotInstalled"
  | "msiContextMismatch"
  | "msiCheckFailed"
  | "msiexecCheckFailed";

/** 확인 창에 보일 실행 계획. 실행할 때는 `token`만 돌려보낸다. */
export interface UninstallPlan {
  kind: "plan";
  token: string;
  name: string;
  publisher: string | null;
  version: string | null;
  view: ProgramView;
  installLocation: string | null;
  exe: string;
  args: string;
  productCode: string | null;
  /** 관리자 권한 확인 창(UAC)이 뜰 수 있는지(시스템 전체 등록). */
  mayElevate: boolean;
}

export type Prepared =
  | UninstallPlan
  | { kind: "fallback"; reason: { kind: FallbackKind } }
  | { kind: "blocked"; block: ProgramBlock }
  | { kind: "elevated" }
  | { kind: "stale" };

export function listPrograms(): Promise<ProgramList> {
  return invoke<ProgramList>("programs_list");
}

/** 제거 준비. 화면은 목록 세대와 행 ID만 보낸다. 아무것도 실행하지 않는다. */
export function prepareUninstall(generation: number, id: number): Promise<Prepared> {
  return invoke<Prepared>("programs_prepare", { generation, id });
}

/** Windows 설정의 "설치된 앱"을 연다. */
export function openInstalledApps(): Promise<void> {
  return invoke<void>("programs_open_settings");
}

// ---------- 실행·판정(설계 3장, 5장) ----------

/** 실행하지 못한 이유. */
export type NotStartedReason = "exeChanged" | "exeCheckFailed" | "elevationRequired" | "launchFailed";

/** 첫 프로세스가 띄운 프로세스를 끝까지 기다렸는지. */
export type Children = "finished" | "notWaited" | "unknown";

/** 작업 결과: 프로세스에서 얻은 것. */
export type JobResult =
  | { kind: "notStarted"; reason: NotStartedReason; code: number | null }
  | { kind: "elevationDeclined" }
  | { kind: "exited"; code: number | null; children: Children }
  | { kind: "noHandle" }
  | { kind: "waitFailed" };

/** 등록 관찰: 같은 뷰·키 이름을 다시 읽은 결과. */
export type RegState = "present" | "changed" | "absent" | "unknown";
export type MsiState = "installed" | "notInstalled" | "unknown";

export type Verdict = "removed" | "rebootPending" | "cancelled" | "failed" | "notConfirmed";

export interface Outcome {
  verdict: Verdict;
  result: JobResult;
  observation: { registry: RegState; msi?: MsiState };
}

/** 실행을 시작하지 못한 이유(Rust `job::RunError`). */
export type RunError =
  | { kind: "stale" }
  | { kind: "busy" }
  | { kind: "journalBusy" }
  | { kind: "elevated" }
  | { kind: "failed" };

export type UninstallEvent =
  | { kind: "started"; job: string }
  | { kind: "childrenRunning"; job: string }
  /** `logFailed`: 실행 뒤 기록을 디스크에 쓰지 못했다(다음 시작 때 "중단됨"으로 남을 수 있다). */
  | { kind: "done"; job: string; outcome: Outcome; logFailed: boolean };

export interface RunStarted {
  job: string;
}

/** 확인 창의 일회용 토큰으로 제거 프로그램을 실행한다. 진행·결과는 `onEvent`로 온다. */
export function runUninstall(token: string, onEvent: (event: UninstallEvent) => void): Promise<RunStarted> {
  const channel = new Channel<UninstallEvent>();
  channel.onmessage = onEvent;
  return invoke<RunStarted>("programs_run", { token, onEvent: channel });
}

/**
 * 실행·다시 확인이 기록을 열며 "중단됨"을 붙였지만 아직 알리지 않은 지난 작업 수를 가져간다(그 명령이 실패했어도).
 * 가져가면 0이 된다.
 */
export function takeRecoveredCount(): Promise<number> {
  return invoke<number>("programs_take_recovered");
}

/** 마지막 작업의 등록을 다시 보고 판정을 갱신한다. */
export function recheckUninstall(jobId: string): Promise<Outcome> {
  return invoke<Outcome>("programs_recheck", { jobId });
}

/** 제거 프로그램이 띄운 프로세스를 더 기다리지 않는다(제거 프로그램은 끝내지 않는다). */
export function stopWaiting(jobId: string): Promise<boolean> {
  return invoke<boolean>("programs_stop_waiting", { jobId });
}

export type UninstallLogStatus = { kind: "ready"; recovered: number } | { kind: "busy" } | { kind: "failed" };

let logStatus: Promise<UninstallLogStatus> | null = null;

/**
 * 앱 시작 때 제거 기록을 열어 지난 제거 중 앱이 꺼졌던 작업을 확인한다. 복구는 한 번만 일어나므로(두 번째는 0건)
 * 페이지가 살아 있는 동안 첫 결과를 함께 쓴다(개발 모드에서 효과가 두 번 돌아도 안내를 잃지 않게).
 */
export function getUninstallLogStatus(): Promise<UninstallLogStatus> {
  logStatus ??= invoke<UninstallLogStatus>("programs_log_status");
  return logStatus;
}

/** 제거 기록 파일을 탐색기에서 보여 준다. */
export function openUninstallLog(): Promise<void> {
  return invoke<void>("programs_open_log");
}

/** 업데이트 설치 전에 제거 슬롯을 잡는다. 제거 중이면 false. */
export function reserveUpdateSlot(): Promise<boolean> {
  return invoke<boolean>("programs_reserve_update");
}

/** 업데이트 설치가 실패했을 때 잡은 슬롯을 놓는다. */
export function releaseUpdateSlot(): Promise<void> {
  return invoke<void>("programs_release_update");
}

/** 제거 기록에서 잔여물을 찾을 수 있는지(v0.8 설계 R1·R10). */
export type Eligibility =
  | { kind: "ready"; removedTime: number }
  | { kind: "notRemoved" }
  | { kind: "interrupted" }
  | { kind: "notStarted" }
  | { kind: "noVerdict" }
  | { kind: "otherUser" }
  | { kind: "badRecord" };

export interface HistoryJob {
  jobId: string;
  name: string | null;
  publisher: string | null;
  view: ProgramView | null;
  /** 제거를 시작한 시각(밀리초). */
  time: number | null;
  /** 마지막 판정 또는 "interrupted". */
  verdict: string | null;
  eligibility: Eligibility;
}

export interface UninstallHistory {
  status: "ok" | "missing" | "unreadable";
  /** 최근 작업이 먼저. */
  jobs: HistoryJob[];
}

/** 제거 기록을 읽는다. Rust는 기록을 읽기만 한다(파일을 만들거나 고치지 않는다). */
export function getUninstallHistory(): Promise<UninstallHistory> {
  return invoke<UninstallHistory>("residue_jobs");
}
