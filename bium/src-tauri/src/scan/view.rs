//! 스캔 결과를 화면에 보낼 모양으로 잘라 만든다(페이지 단위).
//!
//! 전체 목록을 한 번에 보내지 않고 화면이 요청한 구간만 만든다(SPEC 2장).
//! 이름은 표시용으로만 문자열로 바꾸며, 화면은 항목을 가리킬 때 항상 ID를 쓴다.

use super::category::FileCategory;
use super::{NodeId, NodeKind, ScanTree, SkipReason, is_cloud_not_local};
use crate::delete::BlockReason;
use serde::Serialize;

/// 한 번에 돌려주는 최대 항목 수. 이보다 크게 요청하면 잘라서 준다.
pub const MAX_PAGE: u32 = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeInfo {
    pub id: NodeId,
    /// 표시용 이름. 루트는 스캔 시작 경로 전체.
    pub name: String,
    pub kind: &'static str,
    pub size: u64,
    pub file_count: u64,
    pub incomplete: bool,
    pub cloud_not_local: bool,
    /// 파일 종류(F-VIZ-4). 파일만 있고 폴더·링크는 `None`.
    pub category: Option<&'static str>,
    /// 목록 행의 "지울 수 없음" 표시(설계 8장). 크기순 목록의 파일 행에만 채운다(최종 판정은 준비·실행 때).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<BlockReason>,
}

impl NodeInfo {
    pub(super) fn of(tree: &ScanTree, id: NodeId) -> Self {
        let node = &tree.nodes[id as usize];
        let name = if node.parent.is_none() {
            tree.root_path.to_string_lossy().into_owned()
        } else {
            node.name.to_string_lossy().into_owned()
        };
        Self {
            id,
            name,
            kind: match node.kind {
                NodeKind::Dir => "dir",
                NodeKind::File => "file",
                NodeKind::Link => "link",
            },
            size: node.size,
            file_count: node.file_count,
            incomplete: node.incomplete,
            cloud_not_local: is_cloud_not_local(node.attributes),
            category: (node.kind == NodeKind::File).then(|| FileCategory::of(&node.name).as_str()),
            block: None,
        }
    }
}

/// 루트부터 `id`까지의 위치 표시줄(마지막이 `id`).
pub(super) fn breadcrumb(tree: &ScanTree, id: NodeId) -> Vec<Crumb> {
    tree.ancestors_and_self(id)
        .into_iter()
        .map(|id| Crumb {
            id,
            name: NodeInfo::of(tree, id).name,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Crumb {
    pub id: NodeId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildrenPage {
    pub scan_id: u64,
    pub parent: NodeInfo,
    /// 루트부터 현재 폴더까지(현재 폴더가 마지막).
    pub breadcrumb: Vec<Crumb>,
    /// 현재 폴더의 바로 아래 항목 전체 개수.
    pub total: u32,
    pub offset: u32,
    pub items: Vec<NodeInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedItem {
    /// 표시용 경로.
    pub path: String,
    pub reason: &'static str,
    pub code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedPage {
    pub scan_id: u64,
    pub total: u32,
    pub offset: u32,
    pub items: Vec<SkippedItem>,
}

/// 조회 실패 이유. JSON 모양: `{ "kind": "staleScan" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum QueryError {
    /// 요청한 스캔 결과가 이제 없다(새 스캔이 예약됐거나 끝남).
    StaleScan,
    /// 없는 항목 ID.
    InvalidNode,
    /// 폴더가 아닌 항목의 자식을 요청했다.
    NotADirectory,
}

/// 목록에서 `node`가 보일 행. `node`가 폴더 바로 아래가 아니면 그 항목을 품은 바로 아래 항목의 행이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowLocation {
    pub row: u32,
    /// 그 행의 항목 ID(`node` 자신이거나 그 조상).
    pub child_id: NodeId,
}

/// `folder`의 목록에서 `node`가 속한 행을 찾는다. `node`가 `folder` 아래에 없으면 `None`.
pub fn locate_row(
    tree: &ScanTree,
    folder: NodeId,
    node: NodeId,
) -> Result<Option<RowLocation>, QueryError> {
    let dir = tree.node(folder).ok_or(QueryError::InvalidNode)?;
    if dir.kind != NodeKind::Dir {
        return Err(QueryError::NotADirectory);
    }
    tree.node(node).ok_or(QueryError::InvalidNode)?;
    Ok(tree
        .child_row(folder, node)
        .map(|(row, child_id)| RowLocation { row, child_id }))
}

/// `[offset, offset + limit)` 구간을 `total` 안으로 잘라 돌려준다. 덧셈 넘침이 없도록 남은 개수로 자른다.
fn page_range(total: usize, offset: u32, limit: u32) -> std::ops::Range<usize> {
    let start = (offset as usize).min(total);
    let len = (limit.min(MAX_PAGE) as usize).min(total - start);
    start..start + len
}

fn to_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

pub fn children_page(
    tree: &ScanTree,
    scan_id: u64,
    parent: NodeId,
    offset: u32,
    limit: u32,
) -> Result<ChildrenPage, QueryError> {
    let node = tree.node(parent).ok_or(QueryError::InvalidNode)?;
    if node.kind != NodeKind::Dir {
        return Err(QueryError::NotADirectory);
    }

    let children = tree.children(parent);
    let items = children[page_range(children.len(), offset, limit)]
        .iter()
        .map(|&id| NodeInfo::of(tree, id))
        .collect();
    let breadcrumb = breadcrumb(tree, parent);

    Ok(ChildrenPage {
        scan_id,
        parent: NodeInfo::of(tree, parent),
        breadcrumb,
        total: to_u32(children.len()),
        offset,
        items,
    })
}

pub fn skipped_page(tree: &ScanTree, scan_id: u64, offset: u32, limit: u32) -> SkippedPage {
    let items = tree.skipped[page_range(tree.skipped.len(), offset, limit)]
        .iter()
        .map(|entry| {
            let (reason, code) = match entry.reason {
                SkipReason::AccessDenied => ("accessDenied", None),
                SkipReason::NotFound => ("notFound", None),
                SkipReason::CloudNotLocal => ("cloudNotLocal", None),
                SkipReason::Other(code) => ("other", code),
            };
            SkippedItem {
                path: entry.path.to_string_lossy().into_owned(),
                reason,
                code,
            }
        })
        .collect();

    SkippedPage {
        scan_id,
        total: to_u32(tree.skipped.len()),
        offset,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{ROOT_ID, scan};
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use tempfile::TempDir;

    fn tree_with_files(count: usize) -> (TempDir, ScanTree) {
        let tmp = TempDir::new().unwrap();
        for i in 0..count {
            fs::write(tmp.path().join(format!("f{i:04}.bin")), vec![0u8; i]).unwrap();
        }
        fs::create_dir(tmp.path().join("sub")).unwrap();
        fs::write(tmp.path().join("sub").join("inner.bin"), [0u8; 1]).unwrap();
        let tree = scan(tmp.path(), &AtomicBool::new(false), |_| {}).unwrap();
        (tmp, tree)
    }

    #[test]
    fn page_range_is_clamped() {
        assert_eq!(page_range(10, 0, 3), 0..3);
        assert_eq!(page_range(10, 8, 5), 8..10);
        assert_eq!(page_range(10, 10, 5), 10..10);
        assert_eq!(page_range(10, 50, 5), 10..10);
        assert_eq!(page_range(10, 2, 0), 2..2);
        assert_eq!(page_range(2000, 0, 10_000), 0..MAX_PAGE as usize);
        assert_eq!(page_range(10, u32::MAX, u32::MAX), 10..10);
    }

    #[test]
    fn children_page_returns_requested_slice_in_size_order() {
        let (_tmp, tree) = tree_with_files(20);
        // 루트 자식: 파일 20개 + sub 폴더 = 21개
        let page = children_page(&tree, 7, ROOT_ID, 0, 3).unwrap();
        assert_eq!(page.scan_id, 7);
        assert_eq!(page.total, 21);
        assert_eq!(page.items.len(), 3);
        assert_eq!(page.items[0].name, "f0019.bin");
        assert!(page.items.windows(2).all(|w| w[0].size >= w[1].size));
        assert_eq!(page.breadcrumb.len(), 1);
        assert_eq!(page.parent.kind, "dir");

        let past_end = children_page(&tree, 7, ROOT_ID, 21, 10).unwrap();
        assert!(past_end.items.is_empty());
        assert_eq!(past_end.total, 21);
    }

    #[test]
    fn children_page_breadcrumb_ends_with_current_folder() {
        let (tmp, tree) = tree_with_files(1);
        let sub = tree
            .children(ROOT_ID)
            .iter()
            .copied()
            .find(|&id| tree.nodes[id as usize].name.as_ref() == std::ffi::OsStr::new("sub"))
            .unwrap();
        let page = children_page(&tree, 1, sub, 0, 10).unwrap();
        let names: Vec<&str> = page.breadcrumb.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, [tmp.path().to_string_lossy().as_ref(), "sub"]);
        assert_eq!(page.items.len(), 1);
    }

    #[test]
    fn children_page_rejects_bad_nodes() {
        let (_tmp, tree) = tree_with_files(2);
        let file = tree
            .children(ROOT_ID)
            .iter()
            .copied()
            .find(|&id| tree.nodes[id as usize].kind == NodeKind::File)
            .unwrap();
        assert_eq!(
            children_page(&tree, 1, 9999, 0, 10).unwrap_err(),
            QueryError::InvalidNode
        );
        assert_eq!(
            children_page(&tree, 1, file, 0, 10).unwrap_err(),
            QueryError::NotADirectory
        );
    }
}
