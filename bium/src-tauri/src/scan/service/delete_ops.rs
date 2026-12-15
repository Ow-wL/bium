//! 삭제 준비·실행을 스캔 서비스에 잇는다(설계 2장, 7장).
//!
//! - 준비: 잠금 안에서 ID를 경로·스캔 값으로 바꾸고, 잠금 밖에서 판정(`delete::check`)한 뒤, 다시 잠금 안에서
//!   결과 세대가 그대로인지 보고 계획 하나를 저장한다. 준비하는 동안 작업 슬롯을 잡는다.
//! - 실행: 잠금 안에서 슬롯·세대·계획을 한 번에 확인하고 계획을 꺼낸다(1회 소비). 휴지통 이동은
//!   `delete::recycle::execute`만 하고, 끝나면 한 잠금 안에서 트리에 반영한다.
//!
//! 화면은 경로를 보내지 않는다. 대상은 항상 ID(`Target`)다.

use super::super::duplicates::{self, Removal};
use super::super::{NodeId, NodeKind, ScanTree};
use super::{Inner, ScanId, ScanService, ScanSummary};
use crate::delete::BlockReason;
use crate::delete::check::{self, Context, Expect, Verdict};
use crate::delete::fileinfo::FileId;
use crate::delete::journal::{self, Journal};
use crate::delete::outcome::Status;
use crate::delete::path;
use crate::delete::recycle::{self, Approved, BatchResult, ItemResult};
use crate::delete::snapshot::{ChangeReason, ScanValues, Snapshot};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 한 번에 준비할 수 있는 최대 대상 수.
pub const MAX_TARGETS: usize = 10_000;

/// 화면이 고른 대상. JSON 모양: `{ "kind": "node", "nodeId": 3 }`, `{ "kind": "tempFile", "measureId": 2, "index": 0 }`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Target {
    /// 지금 스캔 결과의 파일.
    Node { node_id: NodeId },
    /// 위치 측정의 임시 폴더 큰 파일.
    TempFile { measure_id: u64, index: u32 },
}

/// 중복 그룹 하나의 정리 요청(v0.6 설계 2장). 파일은 화면 순번이 아니라 노드 ID로 가리킨다.
/// JSON 모양: `{ "dupId": 3, "keep": 10, "remove": [11, 12] }`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupRequest {
    pub dup_id: u64,
    pub keep: NodeId,
    pub remove: Vec<NodeId>,
}

/// 준비·실행을 시작하지 못한 이유. JSON 모양: `{ "kind": "busy" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum DeleteError {
    /// 스캔·측정·중복 찾기·다른 삭제가 돌고 있다.
    Busy,
    /// 화면이 본 결과(스캔 번호·세대)가 이제 현재 결과가 아니다. 목록을 다시 받아야 한다.
    StaleScan,
    /// 계획이 없거나 이미 실행했거나 다른 계획으로 바뀌었다. 다시 준비해야 한다.
    StalePlan,
    /// 대상 ID가 없거나(이미 뺀 파일 포함) 측정 번호가 지난 것이다.
    InvalidTarget,
    TooManyTargets,
    NoTargets,
    /// 다른 비움 창이 삭제 기록을 잡고 있다.
    LogBusy,
    /// 삭제 기록을 열거나 쓰지 못했다. `recovered`는 그 전에 "확인 필요"로 표시한 항목 수다.
    LogFailed {
        recovered: usize,
        /// Windows 오류 코드(있으면).
        code: Option<i32>,
    },
    /// 보호 경로·동기화 폴더 규칙을 읽지 못해 아무것도 하지 않았다.
    Blocked(BlockReason),
    /// 휴지통 호출을 준비하지 못했다(COM 등). 어떤 항목도 시도하지 않았다.
    CannotStart,
    SpawnFailed,
}

/// 준비 결과의 항목 하나. 확인 창은 이 목록을 전부 보여 준다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItemView {
    /// 화면이 보낸 대상 목록에서의 순서.
    pub index: u32,
    /// 표시용 경로. 화면은 이 경로로 어떤 작업도 요청하지 않는다.
    pub path: String,
    pub size: u64,
    /// 수정 시각(1970-01-01 UTC부터 밀리초).
    pub modified: Option<i64>,
    #[serde(flatten)]
    pub verdict: PlanVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "verdict", rename_all = "camelCase")]
pub enum PlanVerdict {
    /// 실행 대상.
    Ready {
        seq: u32,
    },
    Blocked {
        reason: BlockReason,
    },
    Changed {
        reason: ChangeReason,
    },
    /// 같은 파일을 가리키는 다른 대상과 합쳤다(예: 용량 지도의 파일과 임시 폴더 목록의 같은 파일).
    Duplicate {
        seq: u32,
    },
    /// 이 파일은 옮길 수 있지만 남길 파일을 쓸 수 없어 그룹 전체를 옮기지 않는다(v0.6 설계 2장).
    KeepBlocked,
}

/// 확인 창의 남길 파일(중복 정리).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepView {
    /// 표시용 경로.
    pub path: String,
    pub size: u64,
    pub modified: Option<i64>,
    #[serde(flatten)]
    pub verdict: KeepVerdict,
}

/// 남길 파일 판정. `ready`가 아니면 그룹 전체를 옮기지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "verdict", rename_all = "camelCase")]
pub enum KeepVerdict {
    Ready,
    Blocked { reason: BlockReason },
    Changed { reason: ChangeReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanView {
    pub plan_id: u64,
    pub items: Vec<PlanItemView>,
    pub ready_count: u32,
    /// 옮길 파일의 논리 크기 합계.
    pub ready_size: u64,
    /// 중복 정리의 남길 파일. 다른 탭의 삭제는 `None`.
    pub keep: Option<KeepView>,
}

/// 실행을 시작했을 때 돌려준다. 진행·끝은 채널로 온다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecStarted {
    pub total: u32,
    /// 기록을 열면서 "확인 필요"로 표시한 지난 항목 수(앱이 중간에 꺼졌던 삭제).
    pub recovered: usize,
}

/// 실행 이벤트. JSON 모양: `{ "event": "progress", "data": { ... } }`
#[derive(Debug, Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "event",
    content = "data"
)]
pub enum DeleteEvent {
    Progress {
        done: u32,
        total: u32,
        item: ItemResult,
    },
    /// 트리에 반영한 뒤에 보낸다. 화면은 `generation`이 바뀌었으면 목록을 다시 받는다.
    Finished {
        result: BatchResult,
        generation: u64,
        summary: Option<ScanSummary>,
    },
    /// 시작하지 못했다(어떤 항목도 시도하지 않음).
    Failed { error: DeleteError },
}

/// 작업 슬롯(설계 7.1).
pub(in crate::scan) enum Slot {
    Preparing,
    Executing {
        plan_id: u64,
        cancel: Arc<AtomicBool>,
    },
}

/// 저장된 계획.
pub(in crate::scan) struct StoredPlan {
    plan_id: u64,
    scan_id: ScanId,
    generation: u64,
    entries: Vec<PlanEntry>,
    /// 중복 정리면 남길 파일. 실행은 이 조건을 지키며 옮긴다(v0.6 설계 3장).
    keep: Option<KeepPlan>,
}

/// 남길 파일 조건. 실행 시작 때 `dup_id`가 지금 중복 결과의 번호인지 다시 본다.
pub(in crate::scan) struct KeepPlan {
    dup_id: u64,
    #[cfg_attr(not(test), expect(dead_code, reason = "v0.6 ③ 실행에서 읽는다"))]
    path: PathBuf,
    /// 확인 창 시점의 스냅샷.
    #[cfg_attr(not(test), expect(dead_code, reason = "v0.6 ③ 실행에서 읽는다"))]
    snapshot: Snapshot,
    /// 그룹의 전체 해시.
    #[cfg_attr(not(test), expect(dead_code, reason = "v0.6 ③ 실행에서 읽는다"))]
    hash: [u8; 32],
}

struct PlanEntry {
    seq: u32,
    path: PathBuf,
    /// 같은 파일 ID로 확인한 용량 지도 노드(있으면). 휴지통으로 보내면 이 노드를 결과에서 뺀다.
    node: Option<NodeId>,
    snapshot: Snapshot,
}

/// 결과를 확인할 수 없었던 항목(설계 7.2 마지막 줄).
pub(in crate::scan) struct Pending {
    id: FileId,
    path: PathBuf,
}

/// 목록 행의 "지울 수 없음" 표시를 계산한다(설계 8장). 준비·실행과 같은 정책의 **경로 규칙**만 쓴다:
/// 보호 경로, 동기화 폴더 경로, 클라우드 속성, 확인 필요 항목. 파일을 열지 않으므로 표시가 없어도
/// 준비·실행 때 다시 막힐 수 있다(최종 판정은 그때다).
/// 목록 표시에 쓰는 규칙(준비·실행과 같은 `Context`, 스캔 시작 폴더 없이).
pub type MarkRules = Context;

pub(in crate::scan) struct Marker<'a> {
    /// 규칙을 읽지 못했으면 `None`. 그때는 준비도 막히므로 모든 파일을 같은 이유로 표시한다.
    pub(in crate::scan) rules: Option<&'a Context>,
    pub(in crate::scan) pending: &'a [Pending],
}

impl Marker<'_> {
    pub(in crate::scan) fn path(&self, target: &Path, cloud: bool) -> Option<BlockReason> {
        let Some(rules) = self.rules else {
            return Some(BlockReason::ProtectedRootsUnavailable);
        };
        if let Err(reason) = rules.roots.check_one(target) {
            return Some(reason);
        }
        // 실제 경로를 열지 않고 기록 경로만 본다(`CfGetSyncRootInfoByPath`는 준비 때 부른다).
        if let Err(reason) = rules
            .sync
            .check(target, crate::delete::sync::CfState::NotUnder)
        {
            return Some(reason);
        }
        if cloud {
            return Some(BlockReason::CloudFile);
        }
        // 이름 비교가 실패하면(알 수 없음) 막는 쪽으로 본다.
        if self
            .pending
            .iter()
            .any(|p| path::same_path(&p.path, target) != Some(false))
        {
            return Some(BlockReason::PendingCheck);
        }
        None
    }

    /// 트리의 파일 하나. 파일이 아니면 표시하지 않는다(화면이 종류로 막는다).
    pub(in crate::scan) fn node(&self, tree: &ScanTree, id: NodeId) -> Option<BlockReason> {
        let node = tree.node(id)?;
        if node.kind != NodeKind::File {
            return None;
        }
        let target = tree.path_of(id)?;
        self.path(&target, crate::scan::is_cloud_not_local(node.attributes))
    }
}

/// 실행 표. 실행 슬롯을 쥐고 있다: 어떤 길로 버려지든(시작 오류, 명령 취소, 스레드 생성 실패, 패닉)
/// 버려질 때 슬롯을 푼다. 휴지통 호출을 시작한 뒤 결과를 반영하지 못하고 버려지면, 무엇을 옮겼는지 모르므로
/// 결과를 "오래됨"으로 표시한다(다시 스캔 안내).
pub struct ExecTicket {
    service: Arc<ScanService>,
    plan: StoredPlan,
    cancel: Arc<AtomicBool>,
    /// 스캔 시작 경로(보호 규칙에 쓴다).
    root: PathBuf,
    /// 작업 스레드에 들어가 휴지통 호출을 시작했을 수 있다.
    started: bool,
    /// 결과를 반영했다.
    finished: bool,
}

impl ExecTicket {
    pub fn total(&self) -> u32 {
        self.plan.entries.len() as u32
    }

    /// 실행이 끝나면 한 잠금 안에서 결과를 반영하고 슬롯을 푼다(설계 7.2).
    fn finish(&mut self, result: &BatchResult) -> (u64, Option<ScanSummary>) {
        let mut inner = self.service.lock();
        let applied = apply(&mut inner, &self.plan, &result.items);
        release_if_mine(&mut inner, &self.cancel);
        self.finished = true;
        applied
    }
}

impl Drop for ExecTicket {
    fn drop(&mut self) {
        let mut inner = self.service.lock();
        release_if_mine(&mut inner, &self.cancel);
        if self.started && !self.finished {
            // 무엇을 옮겼는지 모른다: 정상 반영 때처럼 중복·측정 결과도 무효로 한다.
            inner.outdated = true;
            inner.generation += 1;
            inner.dup_last = None;
            inner.temp_entries = None;
        }
    }
}

/// 슬롯이 이 실행의 것일 때만 푼다(다른 실행의 슬롯을 지우지 않는다).
fn release_if_mine(inner: &mut Inner, cancel: &Arc<AtomicBool>) {
    if matches!(&inner.delete, Some(Slot::Executing { cancel: c, .. }) if Arc::ptr_eq(c, cancel)) {
        inner.delete = None;
    }
}

/// 잠금 안에서 ID를 바꾼 결과.
struct Resolved {
    path: PathBuf,
    node: Option<NodeId>,
    scan: ScanValues,
    /// 열어 보기 전에 정해진 판정(폴더·링크 행).
    early: Option<BlockReason>,
    /// 중복 찾기가 해시할 때의 파일 ID·변경 시각. 있으면 지금 파일이 그대로여야 한다(v0.6 설계 D3).
    hashed: Option<Hashed>,
}

#[derive(Debug, Clone, Copy)]
struct Hashed {
    file_id: FileId,
    change_time: i64,
}

impl Hashed {
    /// 지금 파일이 해시 때 그 파일 그대로인지.
    fn check(&self, snapshot: &Snapshot) -> Result<(), ChangeReason> {
        if snapshot.facts.id != self.file_id {
            Err(ChangeReason::Identity)
        } else if snapshot.facts.change_time != self.change_time {
            Err(ChangeReason::ChangeTime)
        } else {
            Ok(())
        }
    }
}

/// 중복 정리 준비에 더 넘기는 것.
struct DupPrep {
    dup_id: u64,
    keep: Resolved,
    hash: [u8; 32],
}

impl ScanService {
    /// 삭제를 준비한다(설계 2.1). 디스크를 읽으므로 작업 스레드에서 부른다.
    pub fn prepare_delete(
        &self,
        app_dir: &Path,
        scan_id: ScanId,
        generation: u64,
        targets: &[Target],
    ) -> Result<PlanView, DeleteError> {
        if targets.is_empty() {
            return Err(DeleteError::NoTargets);
        }
        if targets.len() > MAX_TARGETS {
            return Err(DeleteError::TooManyTargets);
        }
        let (resolved, root) = {
            let mut inner = self.lock();
            if inner.disk_busy() {
                return Err(DeleteError::Busy);
            }
            let tree = current_tree(&inner, scan_id, generation)?;
            let root = tree.root_path.clone();
            let resolved = targets
                .iter()
                .map(|t| resolve(&inner, tree, *t))
                .collect::<Result<Vec<_>, _>>()?;
            inner.delete = Some(Slot::Preparing);
            (resolved, root)
        };
        // 여기서부터 슬롯을 잡고 있다. 어떻게 끝나든(패닉 포함) 푼다.
        let _slot = ReleaseSlot(self);
        self.judge(app_dir, scan_id, generation, &root, resolved, None)
    }

    /// 중복 그룹 하나의 정리를 준비한다(v0.6 설계 2장). 남길 파일 하나와 지울 파일들을 노드 ID로 받는다.
    pub fn prepare_dup_delete(
        &self,
        app_dir: &Path,
        scan_id: ScanId,
        generation: u64,
        request: &DupRequest,
    ) -> Result<PlanView, DeleteError> {
        if request.remove.is_empty() {
            return Err(DeleteError::NoTargets);
        }
        let (dup, resolved, root) = {
            let mut inner = self.lock();
            if inner.disk_busy() {
                return Err(DeleteError::Busy);
            }
            let tree = current_tree(&inner, scan_id, generation)?;
            let root = tree.root_path.clone();
            // 같은 트리에서 새로 찾았으면 예전 번호는 무효다.
            let done = inner
                .dup_last
                .as_ref()
                .filter(|d| d.dup_id == request.dup_id && d.scan_id == scan_id)
                .ok_or(DeleteError::StaleScan)?;
            let group = done
                .groups
                .iter()
                .find(|g| g.files.iter().any(|f| f.id == request.keep))
                .ok_or(DeleteError::InvalidTarget)?;
            let mut ids = request.remove.clone();
            ids.sort_unstable();
            ids.dedup();
            // 중복 없이, 남길 파일 없이, 그룹 안에서만. 그러면 지울 파일은 그룹 크기보다 적다.
            if ids.len() != request.remove.len() || ids.contains(&request.keep) {
                return Err(DeleteError::InvalidTarget);
            }
            let resolve_file = |node_id: NodeId| -> Result<Resolved, DeleteError> {
                let found = group
                    .files
                    .iter()
                    .find(|f| f.id == node_id)
                    .ok_or(DeleteError::InvalidTarget)?;
                let mut r = resolve(&inner, tree, Target::Node { node_id })?;
                r.hashed = Some(Hashed {
                    file_id: found.file_id,
                    change_time: found.change_time,
                });
                Ok(r)
            };
            let keep = resolve_file(request.keep)?;
            let resolved = request
                .remove
                .iter()
                .map(|&id| resolve_file(id))
                .collect::<Result<Vec<_>, _>>()?;
            let dup = DupPrep {
                dup_id: request.dup_id,
                keep,
                hash: group.hash,
            };
            inner.delete = Some(Slot::Preparing);
            (dup, resolved, root)
        };
        let _slot = ReleaseSlot(self);
        self.judge(app_dir, scan_id, generation, &root, resolved, Some(dup))
    }

    /// 잠금 밖에서 파일을 열어 판정하고 계획을 저장한다(준비 슬롯을 잡은 채로 부른다).
    fn judge(
        &self,
        app_dir: &Path,
        scan_id: ScanId,
        generation: u64,
        root: &Path,
        resolved: Vec<Resolved>,
        dup: Option<DupPrep>,
    ) -> Result<PlanView, DeleteError> {
        let pending: Vec<(FileId, PathBuf)> = self
            .lock()
            .pending
            .iter()
            .map(|p| (p.id, p.path.clone()))
            .collect();
        let ctx = Context::load(app_dir, Some(root));
        // 남길 파일을 먼저 판정한다(D6). 쓸 수 없으면 그룹 전체를 옮기지 않는다.
        let keep = dup.map(|d| {
            let (view, snapshot) = judge_keep(&ctx, &pending, &d.keep);
            (d.dup_id, d.keep.path, d.hash, view, snapshot)
        });
        let keep_id = keep
            .as_ref()
            .and_then(|(_, _, _, _, snapshot)| snapshot.as_ref().map(|s| s.facts.id));
        let mut items = Vec::with_capacity(resolved.len());
        let mut entries: Vec<PlanEntry> = Vec::new();
        for (index, r) in resolved.into_iter().enumerate() {
            let mut view = PlanItemView {
                index: index as u32,
                path: r.path.to_string_lossy().into_owned(),
                size: r.scan.size,
                modified: r.scan.modified.and_then(unix_ms),
                verdict: PlanVerdict::Blocked {
                    reason: BlockReason::CannotOpen,
                },
            };
            let ctx = match &ctx {
                Ok(ctx) => ctx,
                Err(reason) => {
                    view.verdict = PlanVerdict::Blocked { reason: *reason };
                    items.push(view);
                    continue;
                }
            };
            if let Some(reason) = r.early {
                view.verdict = PlanVerdict::Blocked { reason };
                items.push(view);
                continue;
            }
            if pending
                .iter()
                .any(|(_, p)| path::same_path(p, &r.path) != Some(false))
            {
                view.verdict = PlanVerdict::Blocked {
                    reason: BlockReason::PendingCheck,
                };
                items.push(view);
                continue;
            }
            match check::assess(ctx, &r.path, Expect::Scan(r.scan)) {
                Err(verdict) => {
                    view.verdict = match verdict {
                        Verdict::Blocked(reason) => PlanVerdict::Blocked { reason },
                        Verdict::Changed(reason) => PlanVerdict::Changed { reason },
                        Verdict::Unreadable(_) => PlanVerdict::Blocked {
                            reason: BlockReason::CannotOpen,
                        },
                    };
                }
                Ok(cleared) => {
                    let snapshot = cleared.snapshot;
                    view.size = snapshot.facts.size;
                    view.modified = filetime_ms(snapshot.facts.last_write);
                    let id = snapshot.facts.id;
                    if let Some(Err(reason)) = r.hashed.map(|h| h.check(&snapshot)) {
                        view.verdict = PlanVerdict::Changed { reason };
                    } else if keep_id == Some(id) {
                        // 남길 파일과 같은 파일(해시 때 값이 맞으면 생길 수 없지만 한 번 더 막는다).
                        view.verdict = PlanVerdict::Changed {
                            reason: ChangeReason::Identity,
                        };
                    } else if pending.iter().any(|(p, _)| *p == id) {
                        view.verdict = PlanVerdict::Blocked {
                            reason: BlockReason::PendingCheck,
                        };
                    } else if let Some(same) =
                        entries.iter_mut().find(|e| e.snapshot.facts.id == id)
                    {
                        // 같은 파일: 하나로 합친다. 용량 지도 노드는 보존한다(트리 반영에 쓴다).
                        same.node = same.node.or(r.node);
                        view.verdict = PlanVerdict::Duplicate { seq: same.seq };
                    } else {
                        let seq = entries.len() as u32;
                        entries.push(PlanEntry {
                            seq,
                            path: r.path,
                            node: r.node,
                            snapshot,
                        });
                        view.verdict = PlanVerdict::Ready { seq };
                    }
                }
            }
            items.push(view);
        }

        // 남길 파일을 쓸 수 없으면 옮길 수 있던 파일도 옮기지 않는다.
        let (keep_view, keep_plan) = match keep {
            None => (None, None),
            Some((dup_id, path, hash, view, Some(snapshot))) => (
                Some(view),
                Some(KeepPlan {
                    dup_id,
                    path,
                    snapshot,
                    hash,
                }),
            ),
            Some((_, _, _, view, None)) => {
                for item in &mut items {
                    if matches!(
                        item.verdict,
                        PlanVerdict::Ready { .. } | PlanVerdict::Duplicate { .. }
                    ) {
                        item.verdict = PlanVerdict::KeepBlocked;
                    }
                }
                entries.clear();
                (Some(view), None)
            }
        };

        let mut inner = self.lock();
        // 판정하는 동안 결과가 바뀌었으면 이 계획은 쓸 수 없다.
        current_tree(&inner, scan_id, generation)?;
        if let Some(k) = &keep_plan
            && !inner
                .dup_last
                .as_ref()
                .is_some_and(|d| d.dup_id == k.dup_id && d.scan_id == scan_id)
        {
            return Err(DeleteError::StaleScan);
        }
        inner.next_plan_id += 1;
        let plan_id = inner.next_plan_id;
        let ready_count = entries.len() as u32;
        let ready_size = entries.iter().map(|e| e.snapshot.facts.size).sum();
        // 새 준비는 이전 계획을 대체한다. 실행할 항목이 없어도 확인 창은 막힌 이유를 보여 준다.
        inner.plan = (!entries.is_empty()).then_some(StoredPlan {
            plan_id,
            scan_id,
            generation,
            entries,
            keep: keep_plan,
        });
        Ok(PlanView {
            plan_id,
            items,
            ready_count,
            ready_size,
            keep: keep_view,
        })
    }

    /// 남은 항목 취소(사용자만). 그 계획을 실행 중일 때만 된다. 지금 항목은 끝까지 간다.
    pub fn cancel_delete(&self, plan_id: u64) -> bool {
        match &self.lock().delete {
            Some(Slot::Executing {
                plan_id: id,
                cancel,
            }) if *id == plan_id => {
                cancel.store(true, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }

    /// 창을 닫으려 할 때 막을지 정한다. 휴지통으로 옮기는 중이면 막는다(`true`).
    /// 화면은 이유를 보이고, 그래도 닫으려면 진행 창의 "지금 닫기"(창을 바로 없앤다)를 누른다.
    /// 닫기 요청만으로는 통과시키지 않는다: 경고를 보기 전에 두 번 눌러 닫히지 않게(사용자가 고른 경우만 닫는다).
    /// 준비 중에는 아무것도 옮기지 않으므로 막지 않는다.
    pub fn hold_close(&self) -> bool {
        matches!(self.lock().delete, Some(Slot::Executing { .. }))
    }
}

/// 실행을 시작한다(설계 2.2의 1): 슬롯 잡기, 세대 확인, 계획 꺼내기를 한 잠금 안에서.
pub fn begin_delete(
    service: &Arc<ScanService>,
    scan_id: ScanId,
    generation: u64,
    plan_id: u64,
) -> Result<ExecTicket, DeleteError> {
    let mut inner = service.lock();
    if inner.disk_busy() {
        return Err(DeleteError::Busy);
    }
    let root = current_tree(&inner, scan_id, generation)?.root_path.clone();
    let fits = inner.plan.as_ref().is_some_and(|p| {
        p.plan_id == plan_id
            && p.scan_id == scan_id
            && p.generation == generation
            // 중복 정리면 준비 뒤 같은 트리에서 새로 찾지 않았어야 한다(v0.6 설계 2장).
            && p.keep.as_ref().is_none_or(|k| {
                inner
                    .dup_last
                    .as_ref()
                    .is_some_and(|d| d.dup_id == k.dup_id && d.scan_id == scan_id)
            })
    });
    if !fits {
        return Err(DeleteError::StalePlan);
    }
    let plan = inner.plan.take().expect("방금 확인");
    let cancel = Arc::new(AtomicBool::new(false));
    inner.delete = Some(Slot::Executing {
        plan_id,
        cancel: Arc::clone(&cancel),
    });
    Ok(ExecTicket {
        service: Arc::clone(service),
        plan,
        cancel,
        root,
        started: false,
        finished: false,
    })
}

/// 실행 작업 스레드의 본체. 이 스레드에서 COM을 초기화하므로 전용 스레드에서 부른다.
pub fn run_delete_worker(
    mut ticket: ExecTicket,
    ctx: Context,
    mut journal: Journal,
    send: impl Fn(DeleteEvent),
) {
    if ticket.plan.keep.is_some() {
        // 남길 파일 조건(v0.6 설계 3장)을 지키는 실행은 ③에서 붙는다. 그 전에는 남길 파일을 확인하지 않고
        // 옮기는 일이 없게 시작하지 않는다(어떤 항목도 시도하지 않음).
        drop(journal);
        drop(ticket);
        send(DeleteEvent::Failed {
            error: DeleteError::CannotStart,
        });
        return;
    }
    ticket.started = true;
    let items: Vec<Approved> = ticket
        .plan
        .entries
        .iter()
        .map(|e| Approved {
            seq: e.seq,
            path: e.path.clone(),
            snapshot: e.snapshot.clone(),
        })
        .collect();
    let total = items.len() as u32;
    let result = recycle::execute(&items, &ctx, &mut journal, &ticket.cancel, |index, item| {
        send(DeleteEvent::Progress {
            done: index as u32 + 1,
            total,
            item: item.clone(),
        });
    });
    // 기록 잠금을 먼저 푼다.
    drop(journal);
    let event = match result {
        Ok(result) => {
            let (generation, summary) = ticket.finish(&result);
            DeleteEvent::Finished {
                result,
                generation,
                summary,
            }
        }
        Err(_) => {
            // 어떤 항목도 시도하지 않았다(시작 전 실패). 결과는 그대로다.
            ticket.started = false;
            DeleteEvent::Failed {
                error: DeleteError::CannotStart,
            }
        }
    };
    // 이벤트를 보내기 전에 슬롯을 푼다(화면이 받자마자 다음 작업을 요청해도 된다).
    drop(ticket);
    send(event);
}

/// 기록을 열고 보호 규칙을 읽는다. 실패하면 이유를 돌려준다(표를 버리면 슬롯이 풀린다).
pub fn open_for_delete(
    app_dir: &Path,
    ticket: &ExecTicket,
) -> Result<(Journal, Context, usize), DeleteError> {
    let (journal, report) = Journal::open(app_dir).map_err(|err| match err {
        journal::OpenError::Busy => DeleteError::LogBusy,
        journal::OpenError::Io { report, error } => DeleteError::LogFailed {
            recovered: report.recovered,
            code: error.raw_os_error(),
        },
    })?;
    let ctx = Context::load(app_dir, Some(&ticket.root)).map_err(DeleteError::Blocked)?;
    Ok((journal, ctx, report.recovered))
}

/// 앱 시작 때 화면이 묻는 삭제 기록 상태. 기록을 열면서 끝나지 않은 지난 항목을 "확인 필요"로 표시한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LogStatus {
    Ready {
        /// 이번에 "확인 필요"로 표시한 항목 수(앱이 삭제 중에 꺼졌던 경우).
        recovered: usize,
        damaged_lines: usize,
        repaired_tail: bool,
    },
    /// 다른 비움 창(또는 이 창의 삭제)이 기록을 잡고 있어 이번에는 건너뛰었다.
    Busy,
    Failed {
        recovered: usize,
        code: Option<i32>,
    },
}

pub fn log_status(app_dir: &Path) -> LogStatus {
    match Journal::open(app_dir) {
        Ok((_journal, report)) => LogStatus::Ready {
            recovered: report.recovered,
            damaged_lines: report.damaged_lines,
            repaired_tail: report.repaired_tail,
        },
        Err(journal::OpenError::Busy) => LogStatus::Busy,
        Err(journal::OpenError::Io { report, error }) => LogStatus::Failed {
            recovered: report.recovered,
            code: error.raw_os_error(),
        },
    }
}

/// 삭제 기록 파일 경로(탐색기에서 위치 보기용).
pub fn log_file(app_dir: &Path) -> PathBuf {
    app_dir.join(journal::LOG_FILE)
}

/// 준비 슬롯을 푼다(준비가 어떻게 끝나든).
struct ReleaseSlot<'a>(&'a ScanService);

impl Drop for ReleaseSlot<'_> {
    fn drop(&mut self) {
        let mut inner = self.0.lock();
        if matches!(inner.delete, Some(Slot::Preparing)) {
            inner.delete = None;
        }
    }
}

/// 남길 파일을 판정한다(v0.6 설계 D6): 지울 수 있는 파일과 같은 조건(휴지통 설정 제외), 확인 필요
/// 목록에 없음, 해시 때 그 파일 그대로. 통과하면 확인 창 시점 스냅샷을 함께 돌려준다.
fn judge_keep(
    ctx: &Result<Context, BlockReason>,
    pending: &[(FileId, PathBuf)],
    r: &Resolved,
) -> (KeepView, Option<Snapshot>) {
    let mut view = KeepView {
        path: r.path.to_string_lossy().into_owned(),
        size: r.scan.size,
        modified: r.scan.modified.and_then(unix_ms),
        verdict: KeepVerdict::Ready,
    };
    let blocked = |reason| KeepVerdict::Blocked { reason };
    let ctx = match ctx {
        Ok(ctx) => ctx,
        Err(reason) => {
            view.verdict = blocked(*reason);
            return (view, None);
        }
    };
    if let Some(reason) = r.early {
        view.verdict = blocked(reason);
        return (view, None);
    }
    if pending
        .iter()
        .any(|(_, p)| path::same_path(p, &r.path) != Some(false))
    {
        view.verdict = blocked(BlockReason::PendingCheck);
        return (view, None);
    }
    match check::assess_keep(ctx, &r.path, Expect::Scan(r.scan)) {
        Err(Verdict::Blocked(reason)) => view.verdict = blocked(reason),
        Err(Verdict::Changed(reason)) => view.verdict = KeepVerdict::Changed { reason },
        Err(Verdict::Unreadable(_)) => view.verdict = blocked(BlockReason::CannotOpen),
        Ok(kept) => {
            let snapshot = kept.snapshot;
            view.size = snapshot.facts.size;
            view.modified = filetime_ms(snapshot.facts.last_write);
            if let Some(Err(reason)) = r.hashed.map(|h| h.check(&snapshot)) {
                view.verdict = KeepVerdict::Changed { reason };
            } else if pending.iter().any(|(id, _)| *id == snapshot.facts.id) {
                view.verdict = blocked(BlockReason::PendingCheck);
            } else {
                return (view, Some(snapshot));
            }
        }
    }
    (view, None)
}

/// 지금 결과가 화면이 본 그것(스캔 번호·세대)일 때만 트리를 준다.
fn current_tree(inner: &Inner, scan_id: ScanId, generation: u64) -> Result<&ScanTree, DeleteError> {
    if inner.running.is_some() || inner.generation != generation {
        return Err(DeleteError::StaleScan);
    }
    match &inner.last {
        Some(c) if c.scan_id == scan_id => Ok(&c.tree),
        _ => Err(DeleteError::StaleScan),
    }
}

fn resolve(inner: &Inner, tree: &ScanTree, target: Target) -> Result<Resolved, DeleteError> {
    match target {
        Target::Node { node_id } => {
            let node = tree.node(node_id).ok_or(DeleteError::InvalidTarget)?;
            if node.parent.is_none() {
                return Err(DeleteError::InvalidTarget);
            }
            let path = tree.path_of(node_id).ok_or(DeleteError::InvalidTarget)?;
            let early = match node.kind {
                NodeKind::File => None,
                NodeKind::Dir => Some(BlockReason::NotAFile),
                NodeKind::Link => Some(BlockReason::LinkOrReparsePoint),
            };
            Ok(Resolved {
                path,
                node: Some(node_id),
                scan: ScanValues {
                    size: node.size,
                    modified: node.modified,
                },
                early,
                hashed: None,
            })
        }
        Target::TempFile { measure_id, index } => match &inner.temp_entries {
            Some((id, entries)) if *id == measure_id => {
                let entry = entries
                    .get(index as usize)
                    .ok_or(DeleteError::InvalidTarget)?;
                Ok(Resolved {
                    path: entry.path.clone(),
                    node: None,
                    scan: ScanValues {
                        size: entry.size,
                        modified: entry.modified,
                    },
                    early: None,
                    hashed: None,
                })
            }
            _ => Err(DeleteError::InvalidTarget),
        },
    }
}

/// 실행 결과를 서비스 상태에 반영한다. 새 세대와(본 결과가 그대로면) 새 요약을 돌려준다.
fn apply(inner: &mut Inner, plan: &StoredPlan, items: &[ItemResult]) -> (u64, Option<ScanSummary>) {
    let mut removed_nodes = Vec::new();
    // 옮긴 노드와 승인한 파일 ID. 중복 결과에서 같은 파일만 뺀다.
    let mut recycled: Vec<(NodeId, FileId)> = Vec::new();
    // 중복 결과를 믿을 수 없게 됐다(v0.6 설계 4장 1): 결과를 모름, 기록 실패, 노드와 대응을 입증하지 못한 이동.
    let mut dup_invalid = false;
    let mut changed = false;
    for item in items {
        dup_invalid |= item.log_failed;
        // `seq`는 준비 때 0부터 차례로 붙였다(잠금 안이므로 선형 검색을 피한다).
        let Some(entry) = plan
            .entries
            .get(item.seq as usize)
            .filter(|e| e.seq == item.seq)
        else {
            continue;
        };
        match &item.status {
            Status::Recycled { .. } => {
                changed = true;
                match entry.node {
                    Some(node) => {
                        removed_nodes.push(node);
                        recycled.push((node, entry.snapshot.facts.id));
                    }
                    // 임시 폴더 목록으로만 지운 파일: 본 결과의 어느 노드인지 입증되지 않았다.
                    None => {
                        inner.outdated = true;
                        dup_invalid = true;
                    }
                }
            }
            Status::NeedsCheck { .. } => {
                changed = true;
                dup_invalid = true;
                inner.pending.push(Pending {
                    id: entry.snapshot.facts.id,
                    path: entry.path.clone(),
                });
            }
            _ => {}
        }
    }
    apply_to_duplicates(inner, plan.scan_id, dup_invalid, &recycled);
    if !changed {
        return (
            inner.generation,
            inner.last.as_ref().map(|c| c.summary.clone()),
        );
    }
    // 측정 결과는 통째로 무효다(임시 폴더 목록은 파일 ID로 노드와 맞춰 두지 않았다).
    inner.temp_entries = None;
    inner.generation += 1;
    let summary = match &mut inner.last {
        Some(completed) if completed.scan_id == plan.scan_id => {
            completed.tree.exclude_files(&removed_nodes);
            completed.summary = ScanSummary::of(&completed.tree);
            Some(completed.summary.clone())
        }
        _ => None,
    };
    (inner.generation, summary)
}

/// 중복 결과에 삭제를 반영한다(v0.6 설계 4장). 순서: 무효화 → 갱신(새 번호) → 그대로.
fn apply_to_duplicates(
    inner: &mut Inner,
    scan_id: ScanId,
    invalid: bool,
    recycled: &[(NodeId, FileId)],
) {
    let Some(done) = inner.dup_last.as_mut().filter(|d| d.scan_id == scan_id) else {
        return;
    };
    let removal = if invalid {
        Removal::Mismatch
    } else if recycled.is_empty() {
        Removal::Unchanged
    } else {
        duplicates::remove_recycled(&mut done.groups, recycled)
    };
    match removal {
        Removal::Unchanged => {}
        Removal::Updated => {
            // 그룹 순서가 바뀌었으므로 새 번호를 준다. 화면은 번호가 바뀌면 목록을 다시 받고 선택을 지운다.
            inner.next_dup_id += 1;
            done.dup_id = inner.next_dup_id;
            done.summary = done.summary.after_removal(done.dup_id, &done.groups);
        }
        Removal::Mismatch => {
            inner.dup_last = None;
            inner.dup_cleared = true;
        }
    }
}

fn unix_ms(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).ok(),
        Err(e) => i64::try_from(e.duration().as_millis()).ok().map(|ms| -ms),
    }
}

/// FILETIME(1601년부터 100ns) → 1970년부터 밀리초.
fn filetime_ms(ft: i64) -> Option<i64> {
    const UNIX_EPOCH_AS_FILETIME: i64 = 116_444_736_000_000_000;
    ft.checked_sub(UNIX_EPOCH_AS_FILETIME)
        .map(|t| t.div_euclid(10_000))
}

#[cfg(test)]
mod tests;
