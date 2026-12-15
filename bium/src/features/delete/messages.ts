// Rust가 보내는 삭제 판정·결과의 종류 → 화면 문장. 모르는 종류는 공통 문구로 보여 준다.
// 종류 목록을 상수로 두어, 번역 키 이름이 틀리면 컴파일 오류가 나게 한다.
import type { TFunction } from "i18next";
import type { BlockReason, ChangeReason, CheckReason, DeleteError, FailReason, ItemStatus, KeepReason, Protect } from "./api";

const BLOCK_KINDS = [
  "protectedRootsUnavailable",
  "unsupportedPath",
  "pathTooLong",
  "pathMismatch",
  "pathUnverified",
  "notFixedDrive",
  "notNtfs",
  "usbDrive",
  "unsupportedDiskBus",
  "aliasDrive",
  "volumeCheckFailed",
  "recycleBinDisabledByPolicy",
  "recycleBinDisabled",
  "tooBigForRecycleBin",
  "recycleBinSettingsUnreadable",
  "syncFolder",
  "syncCheckFailed",
  "cloudFile",
  "notAFile",
  "linkOrReparsePoint",
  "linkInPath",
  "hardLinked",
  "systemFile",
  "cannotOpen",
  "pendingCheck",
] as const;
type BlockKind = (typeof BLOCK_KINDS)[number];

const PROTECTS: readonly Protect[] = [
  "windows",
  "programFiles",
  "programData",
  "userPrograms",
  "biumApp",
  "otherUserProfile",
  "volumeSystem",
  "driveRoot",
  "usersFolder",
  "publicProfile",
  "profile",
  "knownFolder",
  "scanRoot",
];

const CHANGE_REASONS: readonly ChangeReason[] = [
  "missing",
  "kind",
  "size",
  "modified",
  "identity",
  "changeTime",
  "attributes",
  "links",
  "path",
];

const FAIL_KINDS = [
  "noRecycleBin",
  "recycleBinDisabled",
  "tooBig",
  "pathTooLong",
  "inUse",
  "accessDenied",
  "cannotRecheck",
] as const;
type FailKind = (typeof FAIL_KINDS)[number];

const CHECK_REASONS: readonly CheckReason[] = ["wrongFileRecycled", "resultUnknown", "failedButGone"];

function isOneOf<T extends string>(list: readonly T[], value: string): value is T {
  return (list as readonly string[]).includes(value);
}

/** 지울 수 없는 이유. */
export function blockText(t: TFunction, reason: BlockReason): string {
  if (reason.kind === "protected") {
    const what = reason.detail && isOneOf(PROTECTS, reason.detail) ? t(`del.protect.${reason.detail}`) : "—";
    return t("del.block.protected", { what });
  }
  return isOneOf<BlockKind>(BLOCK_KINDS, reason.kind) ? t(`del.block.${reason.kind}`) : t("del.block.other");
}

/** 확인 창 뒤에 무엇이 바뀌었는지. */
export function changeText(t: TFunction, reason: ChangeReason): string {
  return isOneOf(CHANGE_REASONS, reason) ? t(`del.change.${reason}`) : t("del.change.other");
}

export function failText(t: TFunction, reason: FailReason): string {
  const text = isOneOf<FailKind>(FAIL_KINDS, reason.kind) ? t(`del.fail.${reason.kind}`) : t("del.fail.other");
  // 그 밖의 오류는 코드를 함께 보여 준다(사용자가 검색하거나 알려 줄 수 있게).
  const code =
    reason.code !== undefined && (reason.kind === "other" || reason.kind === "cannotRecheck")
      ? ` (${t("del.fail.code", { code: formatCode(reason.code) })})`
      : "";
  // 재확인을 못 한 경우는 파일이 그대로인지도 모르므로(이미 사라졌을 수도 있다) "원본은 그대로"를 붙이지 않는다.
  return reason.kind === "cannotRecheck" ? `${text}${code}` : `${text}${code} ${t("del.fail.kept")}`;
}

export function checkText(t: TFunction, reason: CheckReason): string {
  return isOneOf(CHECK_REASONS, reason) ? t(`del.check.${reason}`) : t("del.check.resultUnknown");
}

/** 남길 파일을 확인하지 못한 이유. */
export function keepText(t: TFunction, reason: KeepReason): string {
  switch (reason.kind) {
    case "changed":
      return t("del.keep.reasons.changed", { what: changeText(t, reason.detail) });
    case "contentDiffers":
      return t("del.keep.reasons.contentDiffers");
    case "inUse":
      return t("del.keep.reasons.inUse");
    case "moved":
      return t("del.keep.reasons.moved");
    case "unreadable":
      return t("del.keep.reasons.unreadable", { code: formatCode(reason.detail) });
    case "notEligible":
      return t("del.keep.reasons.notEligible", { why: blockText(t, reason.detail) });
    default:
      return t("del.keep.reasons.other");
  }
}

/** 결과 창의 항목별 사유(보냄은 빈 문자열). */
export function statusText(t: TFunction, item: ItemStatus): string {
  switch (item.status) {
    case "recycled":
      return "";
    case "blocked":
      return blockText(t, item.reason);
    case "changed":
      return changeText(t, item.reason);
    case "failed":
      return failText(t, item.reason);
    case "needsCheck":
      return checkText(t, item.reason);
    case "notAttempted":
      return t("del.status.notAttempted");
    case "keepFailed":
      return `${keepText(t, item.reason)} ${t("del.fail.kept")}`;
  }
}

const ERROR_KINDS = [
  "busy",
  "staleScan",
  "stalePlan",
  "invalidTarget",
  "tooManyTargets",
  "noTargets",
  "logBusy",
  "logFailed",
  "cannotStart",
  "spawnFailed",
] as const;
type ErrorKind = (typeof ERROR_KINDS)[number];

/** 준비·실행을 시작하지 못한 이유. */
export function deleteErrorText(t: TFunction, error: DeleteError): string {
  if (error.kind === "blocked" && "detail" in error) {
    return t("del.errors.blocked", { reason: blockText(t, error.detail) });
  }
  const text = isOneOf<ErrorKind>(ERROR_KINDS, error.kind) ? t(`del.errors.${error.kind}`) : t("del.errors.cannotStart");
  if (error.kind === "logFailed" && "detail" in error && error.detail.code !== null) {
    return `${text} (${t("del.fail.code", { code: formatCode(error.detail.code) })})`;
  }
  return text;
}

/** HRESULT(음수)는 0x로 시작하는 16진수, Win32 오류 코드는 10진수로. */
function formatCode(code: number): string {
  return code < 0 ? `0x${(code >>> 0).toString(16).toUpperCase().padStart(8, "0")}` : String(code);
}
