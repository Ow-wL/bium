// Rust가 보내는 종류(kind) 문자열 → 번역 키. 모르는 종류는 공통 문구로 보여준다.
// 번역 키를 상수로 두어, 키 이름이 틀리면 컴파일 오류가 나게 한다.

const SCAN_ERROR_KEYS = {
  cancelled: "scan.errors.cancelled",
  notFound: "scan.errors.notFound",
  notADirectory: "scan.errors.notADirectory",
  rootIsLink: "scan.errors.rootIsLink",
  rootIsCloudOnly: "scan.errors.rootIsCloudOnly",
  accessDenied: "scan.errors.accessDenied",
  alreadyRunning: "scan.errors.alreadyRunning",
} as const;
type ScanErrorKey = (typeof SCAN_ERROR_KEYS)[keyof typeof SCAN_ERROR_KEYS] | "scan.errors.other";

export function scanErrorKey(kind: string): ScanErrorKey {
  return (SCAN_ERROR_KEYS as Record<string, ScanErrorKey>)[kind] ?? "scan.errors.other";
}

const LIST_ERROR_KEYS = {
  staleScan: "list.errors.staleScan",
  invalidNode: "list.errors.invalidNode",
} as const;
type ListErrorKey = (typeof LIST_ERROR_KEYS)[keyof typeof LIST_ERROR_KEYS] | "list.errors.other";

export function listErrorKey(kind: string): ListErrorKey {
  return (LIST_ERROR_KEYS as Record<string, ListErrorKey>)[kind] ?? "list.errors.other";
}

const SKIP_REASON_KEYS = {
  accessDenied: "skipped.reasons.accessDenied",
  notFound: "skipped.reasons.notFound",
  cloudNotLocal: "skipped.reasons.cloudNotLocal",
} as const;
type SkipReasonKey = (typeof SKIP_REASON_KEYS)[keyof typeof SKIP_REASON_KEYS] | "skipped.reasons.other";

export function skipReasonKey(reason: string): SkipReasonKey {
  return (SKIP_REASON_KEYS as Record<string, SkipReasonKey>)[reason] ?? "skipped.reasons.other";
}

const REVEAL_ERROR_KEYS = {
  staleScan: "list.errors.staleScan",
  invalidNode: "list.errors.invalidNode",
  notFound: "selection.errors.notFound",
  changed: "selection.errors.changed",
  accessDenied: "selection.errors.accessDenied",
} as const;
type RevealErrorKey = (typeof REVEAL_ERROR_KEYS)[keyof typeof REVEAL_ERROR_KEYS] | "selection.errors.failed";

/** 탐색기에서 보기(reveal_item) 실패 종류 → 번역 키. */
export function revealErrorKey(kind: string): RevealErrorKey {
  return (REVEAL_ERROR_KEYS as Record<string, RevealErrorKey>)[kind] ?? "selection.errors.failed";
}
