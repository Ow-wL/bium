// Rust 스캔 명령(src-tauri/src/commands.rs)과 주고받는 타입과 함수.
// 타입 모양은 Rust 쪽 serde 설정(scan/service.rs)과 맞춰야 한다.
import { Channel, invoke } from "@tauri-apps/api/core";
import type { BlockReason } from "../delete/api";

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
  /** 결과 세대. 스캔이 끝나거나 삭제 결과를 반영할 때마다 늘어난다. 바뀌면 목록을 다시 받는다. */
  generation: number;
  /** 본 결과에 반영하지 못한 삭제가 있었다(다시 스캔 안내). */
  outdated: boolean;
  /** 삭제를 준비하거나 실행하는 중이다. */
  deleting: boolean;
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
  /** 파일 종류(F-VIZ-4). 파일만 있고 폴더·링크는 null. */
  category: FileCategory | null;
  /** 크기순 목록의 파일 행에만: 지울 수 없는 이유(경로 규칙으로 미리 본 것, 최종 판정은 준비 때). */
  block?: BlockReason;
}

/** Rust scan/category.rs의 FileCategory::as_str()와 같은 값. */
export const FILE_CATEGORIES = ["video", "image", "audio", "document", "archive", "program", "other"] as const;
export type FileCategory = (typeof FILE_CATEGORIES)[number];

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

/** 트리맵 칸 하나. 실제 항목이거나, 폴더 안에서 고르지 않은 항목을 묶은 "나머지"(kind = "rest", id = null). */
export interface TreemapItem {
  id: NodeId | null;
  /** 같은 응답의 items 안에서 부모의 위치. 대상 폴더 바로 아래면 null. 부모는 항상 자식보다 앞에 있다. */
  parent: number | null;
  name: string;
  kind: "dir" | "file" | "link" | "rest";
  category: FileCategory | null;
  size: number;
  fileCount: number;
  incomplete: boolean;
  cloudNotLocal: boolean;
  /** 안의 항목을 하나 이상 골라 펼친 폴더. */
  expanded: boolean;
  /** "나머지" 칸이 묶은 항목 수. */
  restCount: number;
}

export interface Treemap {
  scanId: ScanId;
  folder: NodeInfo;
  breadcrumb: Crumb[];
  /** 스캔 전체 크기(전체 대비 비율용). */
  totalSize: number;
  items: TreemapItem[];
  truncated: boolean;
}

/** 트리맵에 그릴 항목을 가져온다. Rust가 큰 항목부터 최대 maxNodes개(상한 3000)를, maxDepth 단계(상한 6)까지 고른다. */
export function getTreemap(
  scanId: ScanId,
  nodeId: NodeId | null,
  maxNodes: number,
  minShare: number,
  maxDepth: number,
): Promise<Treemap> {
  return invoke<Treemap>("get_treemap", { scanId, nodeId, maxNodes, minShare, maxDepth });
}

export interface RowLocation {
  row: number;
  /** 그 행의 항목(찾는 항목 자신이거나 그 조상). */
  childId: NodeId;
}

/** folderId 목록에서 nodeId(또는 그 조상)가 있는 행. 폴더 아래에 없으면 null. */
export function locateRow(scanId: ScanId, folderId: NodeId | null, nodeId: NodeId): Promise<RowLocation | null> {
  return invoke<RowLocation | null>("locate_row", { scanId, folderId, nodeId });
}

/**
 * 항목을 파일 탐색기에서 보여 준다(부모 폴더를 열고 항목을 선택). 경로가 아니라 ID를 보낸다.
 * 실패: { kind: "staleScan" | "invalidNode" | "notFound" | "changed" | "failed" }
 */
export function revealItem(scanId: ScanId, nodeId: NodeId): Promise<void> {
  return invoke<void>("reveal_item", { scanId, nodeId });
}

// ---------- 정리 추천(v0.3, F-REC-1 ~ 4). Rust scan/recommend.rs, scan/locations.rs와 모양을 맞춘다. ----------

/** 지우기 전에 다시 생각해야 하는 위치나 파일. 표시가 없다고 안전하다는 뜻은 아니다. */
export type Caution = "windows" | "programFiles" | "programData" | "systemFile";

export interface RecFile {
  id: NodeId;
  name: string;
  /** 표시용 폴더 경로. 이 경로로는 어떤 작업도 요청하지 않는다. */
  folder: string;
  /** 논리 크기. */
  size: number;
  /** 수정 날짜(밀리초). 읽지 못했으면 null. */
  modified: number | null;
  category: FileCategory;
  caution: Caution | null;
  /** 지울 수 없는 이유(경로 규칙으로 미리 본 것). */
  block?: BlockReason;
}

export interface RecList {
  scanId: ScanId;
  /** 조건에 맞는 파일 전체 수와 크기 합. items는 그중 큰 것부터 최대 limit개. */
  matchedCount: number;
  matchedSize: number;
  /** 스캔이 취소됐거나 건너뛴 항목이 있어 일부만 본 결과. */
  partial: boolean;
  items: RecFile[];
}

/** 오래 수정되지 않음의 기준. Rust가 고정 일수(183/365/730/1095일)로 센다. */
export const AGE_PERIODS = ["sixMonths", "oneYear", "twoYears", "threeYears"] as const;
export type AgePeriod = (typeof AGE_PERIODS)[number];

export function getLargeFiles(scanId: ScanId, limit: number): Promise<RecList> {
  return invoke<RecList>("get_large_files", { scanId, limit });
}

export function getOldFiles(scanId: ScanId, period: AgePeriod, minSize: number, limit: number): Promise<RecList> {
  return invoke<RecList>("get_old_files", { scanId, period, minSize, limit });
}

export const LOCATION_KINDS = ["userTemp", "windowsTemp", "downloads", "recycleBin"] as const;
export type LocationKind = (typeof LOCATION_KINDS)[number];

export type LocationStatus =
  | "ok"
  | "partial"
  | "cancelled"
  | "notFound"
  | "accessDenied"
  | "unavailable"
  | "sameAsUserTemp"
  | "failed";

export interface LocationSummary {
  kind: LocationKind;
  /** 표시용 경로. 휴지통이나 위치를 구하지 못한 경우 null. */
  path: string | null;
  status: LocationStatus;
  size: number;
  /** 파일 수(휴지통은 항목 수). */
  count: number;
  skipped: number;
}

export interface TempFile {
  index: number;
  location: LocationKind;
  name: string;
  folder: string;
  size: number;
  modified: number | null;
  category: FileCategory;
  caution: Caution | null;
  /** 지울 수 없는 이유(경로 규칙으로 미리 본 것). */
  block?: BlockReason;
}

export interface LocationReport {
  measureId: number;
  measuredAt: number;
  locations: LocationSummary[];
  /** 두 임시 폴더를 합쳐 큰 것부터 최대 100개. */
  tempFiles: TempFile[];
}

let inflightMeasure: { scanId: ScanId; promise: Promise<LocationReport> } | null = null;

/**
 * 임시 폴더·다운로드·휴지통을 측정한다. 경로는 Rust가 정하고 화면은 보내지 않는다.
 * 같은 스캔 결과 화면에서 이미 측정 중이면 그 요청을 함께 기다린다(개발 모드의 effect 두 번 실행 등).
 * 다른 스캔의 측정은 함께 쓰지 않는다(새 스캔이 시작되면 이전 측정은 취소되기 때문).
 * 실패: { kind: "alreadyRunning" | "staleScan" | "cancelled" | "failed" }
 */
export function measureLocations(scanId: ScanId): Promise<LocationReport> {
  if (inflightMeasure?.scanId === scanId) return inflightMeasure.promise;
  const promise = invoke<LocationReport>("measure_locations", { scanId }).finally(() => {
    if (inflightMeasure?.promise === promise) inflightMeasure = null;
  });
  inflightMeasure = { scanId, promise };
  return promise;
}

/** 임시 폴더의 큰 파일을 탐색기에서 보여 준다. (측정 번호, 순번)만 보낸다. */
export function revealTempFile(measureId: number, index: number): Promise<void> {
  return invoke<void>("reveal_temp_file", { measureId, index });
}

/** 위치 폴더(또는 휴지통 창)를 탐색기로 연다. 위치 종류만 보낸다. */
export function openLocation(kind: LocationKind): Promise<void> {
  return invoke<void>("open_location", { kind });
}

// ---------- 중복 파일(v0.4, F-DUP-1 ~ 5). Rust scan/duplicates.rs, scan/service.rs와 모양을 맞춘다. ----------

/** 이보다 작은 파일은 비교하지 않는다. Rust MinSize와 같은 값(1 KB = 1024바이트). */
export const MIN_SIZES = ["kb100", "mb1", "mb10", "mb100"] as const;
export type MinSize = (typeof MIN_SIZES)[number];
export const MIN_SIZE_BYTES: Record<MinSize, number> = {
  kb100: 100 * 1024,
  mb1: 1024 * 1024,
  mb10: 10 * 1024 * 1024,
  mb100: 100 * 1024 * 1024,
};

export type DupStage = "head" | "full";

export interface DupSkipCounts {
  changed: number;
  pathChanged: number;
  special: number;
  accessDenied: number;
  inUse: number;
  readFailed: number;
}

export interface DupSummary {
  dupId: number;
  scanId: ScanId;
  minSize: number;
  groupCount: number;
  /** 그룹에 든 서로 다른 파일 수. */
  fileCount: number;
  /** 낭비 용량 합(논리 크기). */
  wasted: number;
  candidateFiles: number;
  bytesRead: number;
  skipped: DupSkipCounts;
  /** Windows·Program Files 안끼리만이라 찾지 않은 크기 묶음 수. */
  protectedGroups: number;
  /** 재분석 지점(클라우드·압축 등)이라 읽지 않은 파일 수. */
  specialFiles: number;
  partial: boolean;
  finishedAt: number;
}

export type DupEvent =
  | {
      event: "progress";
      data: {
        dupId: number;
        stage: DupStage;
        filesDone: number;
        filesTotal: number;
        bytesDone: number;
        bytesTotal: number;
      };
    }
  | { event: "finished"; data: { dupId: number; summary: DupSummary } }
  | { event: "cancelled"; data: { dupId: number } };

export interface DupGroupRow {
  index: number;
  size: number;
  fileCount: number;
  wasted: number;
  name: string;
  category: FileCategory;
}

export interface DupGroupPage {
  dupId: number;
  total: number;
  items: DupGroupRow[];
}

export interface DupFileRow {
  /** 스캔 결과의 항목 ID. 탐색기에서 보기는 revealItem(scanId, id). */
  id: NodeId;
  name: string;
  folder: string;
  modified: number | null;
  caution: Caution | null;
  /** 다른 곳에 하드 링크가 더 있는 파일. 지워도 공간이 늘지 않을 수 있다. */
  hardLink: boolean;
  /** 같은 파일을 가리키는 이 스캔 안의 다른 경로 수. */
  otherPaths: number;
  /** 지울 수 없는 이유(경로 규칙). 남길 파일도 같은 규칙을 따른다(v0.6 D6). */
  block?: BlockReason;
}

export interface DupFilePage {
  dupId: number;
  group: number;
  total: number;
  items: DupFileRow[];
}

/**
 * 중복 찾기를 시작한다. 이벤트는 이 호출만을 위한 새 채널로 온다(지난 호출의 이벤트와 섞이지 않는다).
 * 실패: { kind: "alreadyRunning" | "staleScan" | "remotePath" | "spawnFailed" }
 */
export function startDuplicates(scanId: ScanId, minSize: MinSize, onEvent: (event: DupEvent) => void): Promise<number> {
  const channel = new Channel<DupEvent>();
  channel.onmessage = onEvent;
  return invoke<number>("start_duplicates", { scanId, minSize, onEvent: channel });
}

export function cancelDuplicates(dupId: number): Promise<boolean> {
  return invoke<boolean>("cancel_duplicates", { dupId });
}

/** 중복 그룹(낭비 용량 순). Rust가 한 번에 최대 500개까지 준다. 실패: { kind: "staleScan" } */
export function getDuplicateGroups(dupId: number, offset: number, limit: number): Promise<DupGroupPage> {
  return invoke<DupGroupPage>("get_duplicate_groups", { dupId, offset, limit });
}

/** 한 그룹의 파일. 실패: { kind: "staleScan" | "invalidGroup" } */
/** 화면이 이어 보일 중복 찾기 결과. `cleared`: 삭제 결과를 확인할 수 없어 Rust가 결과를 지웠다(다시 찾아야 함). */
export type DupStatus = { kind: "none" } | { kind: "done"; summary: DupSummary } | { kind: "cleared" };

export function getDuplicateStatus(scanId: ScanId): Promise<DupStatus> {
  return invoke<DupStatus>("get_duplicate_status", { scanId });
}

export function getDuplicateFiles(dupId: number, group: number, offset: number, limit: number): Promise<DupFilePage> {
  return invoke<DupFilePage>("get_duplicate_files", { dupId, group, offset, limit });
}

/** invoke가 거부한 값을 ErrorInfo로 맞춘다. */
export function toErrorInfo(reason: unknown): ErrorInfo {
  if (typeof reason === "object" && reason !== null && "kind" in reason) {
    return { kind: String((reason as { kind: unknown }).kind), code: null };
  }
  return { kind: "other", code: null };
}
