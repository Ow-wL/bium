// 설치된 프로그램 목록(v0.7 설계 docs/design/v0.7-uninstall.md). Rust 명령의 JSON 모양과 맞춘다.
import { invoke } from "@tauri-apps/api/core";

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
