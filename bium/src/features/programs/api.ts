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
}

export function listPrograms(): Promise<ProgramList> {
  return invoke<ProgramList>("programs_list");
}
