//! 트리맵에 그릴 항목 고르기(F-VIZ-1).
//!
//! 화면이 사각형 배치(squarify)를 하고, 여기서는 "무엇을 그릴지"만 정한다.
//! 폴더 아래 전체를 보내면 100만 항목이 될 수 있으므로, 큰 항목부터 정해진 개수까지만 고르고
//! 고르지 않은 나머지는 폴더마다 "나머지" 한 칸으로 묶는다.
//!
//! 작업량: 힙에는 부모마다 "다음 후보" 하나씩만 올린다. 항목 하나를 고를 때 다음 형제 하나와
//! (폴더면) 첫 자식 하나만 넣으므로, 자식이 100만 개인 폴더도 고른 개수에 비례하는 일만 한다.
//! 조회는 스캔 결과 잠금 안에서 하므로 이 상한이 잠금 시간의 상한이 된다.

use super::category::FileCategory;
use super::view::{Crumb, NodeInfo, QueryError, breadcrumb};
use super::{NodeId, NodeKind, ScanTree, is_cloud_not_local};
use serde::Serialize;
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

/// 한 번에 고를 수 있는 실제 항목 수의 상한. 화면이 더 크게 요청해도 여기서 자른다.
pub const MAX_NODES: u32 = 3000;
/// 폴더 안으로 펼치는 깊이의 상한(대상 폴더 바로 아래가 1). 실제 깊이는 화면이 `max_depth`로 정한다.
/// 깊을수록 칸이 작아지고 폴더 이름 줄이 겹겹이 쌓여 한눈에 보기 어렵다. 더 깊은 내용은 그 폴더에 들어가서 본다.
pub const MAX_DEPTH: u8 = 6;
/// `min_share`의 허용 범위. 너무 작으면 쓸모없이 작은 칸까지 고르고, 너무 크면 거의 아무것도 안 보인다.
const MIN_SHARE_RANGE: (f64, f64) = (1e-5, 0.05);

/// 트리맵 칸 하나. 실제 항목이거나, 폴더 안에서 고르지 않은 항목을 묶은 "나머지"다.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreemapItem {
    /// 실제 항목의 ID. "나머지" 칸은 실제 항목이 아니라 `None`이다(선택·탐색기 열기 대상이 아니다).
    pub id: Option<NodeId>,
    /// 이 응답의 `items` 안에서 부모의 위치. 대상 폴더 바로 아래면 `None`.
    pub parent: Option<u32>,
    pub name: String,
    /// "dir" | "file" | "link" | "rest"
    pub kind: &'static str,
    pub category: Option<&'static str>,
    /// 원래 크기(폴더는 하위 합계). 배치 가중치는 화면이 말단 칸에만 준다.
    pub size: u64,
    pub file_count: u64,
    pub incomplete: bool,
    pub cloud_not_local: bool,
    /// 폴더 안의 항목을 하나 이상 골라 펼쳤다. 펼치지 않은 폴더는 한 칸으로 그린다.
    pub expanded: bool,
    /// "나머지" 칸이 묶은 항목 수. 실제 항목은 0.
    pub rest_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Treemap {
    pub scan_id: u64,
    /// 대상 폴더.
    pub folder: NodeInfo,
    pub breadcrumb: Vec<Crumb>,
    /// 스캔 전체 크기(전체 대비 비율용, F-VIZ-3).
    pub total_size: u64,
    /// 실제 항목을 먼저, "나머지" 칸을 뒤에 둔다. 부모는 항상 자식보다 앞에 있다.
    pub items: Vec<TreemapItem>,
    /// 개수 상한에 닿아 멈췄다(기준보다 큰 항목이 더 있었다).
    pub truncated: bool,
}

/// 힙의 후보. 크기가 큰 것이 먼저, 같으면 ID가 작은 것이 먼저 나온다.
#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    size: u64,
    id: NodeId,
    /// 부모 폴더(자식 구간을 다시 찾을 때 쓴다).
    parent_node: NodeId,
    /// 부모의 결과 위치. 대상 폴더면 `None`.
    parent_out: Option<u32>,
    /// 부모의 자식 구간 안에서의 위치. 다음 형제를 찾는 데 쓴다.
    sibling_pos: u32,
    depth: u8,
}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.size, Reverse(self.id)).cmp(&(other.size, Reverse(other.id)))
    }
}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `folder` 아래에서 그릴 항목을 고른다.
///
/// - 크기가 `folder 크기 × min_share` 이상인 항목만 고른다(최소 1바이트라 크기 0인 항목은 고르지 않는다).
/// - 큰 것부터 최대 `max_nodes`개(상한 `MAX_NODES`), 깊이 `max_depth`까지(1 ~ `MAX_DEPTH`로 제한).
/// - 펼친 폴더와 대상 폴더마다, 고르지 않은 자식의 크기 합을 "나머지" 칸 하나로 붙인다(크기가 0이면 붙이지 않는다).
///   그래서 폴더마다 "고른 자식 크기 합 + 나머지 = 폴더 크기"가 성립한다.
pub fn treemap(
    tree: &ScanTree,
    scan_id: u64,
    folder: NodeId,
    max_nodes: u32,
    min_share: f64,
    max_depth: u8,
) -> Result<Treemap, QueryError> {
    let target = tree.node(folder).ok_or(QueryError::InvalidNode)?;
    if target.kind != NodeKind::Dir {
        return Err(QueryError::NotADirectory);
    }
    let max_nodes = max_nodes.min(MAX_NODES) as usize;
    let max_depth = max_depth.clamp(1, MAX_DEPTH);
    let min_share = if min_share.is_finite() {
        min_share.clamp(MIN_SHARE_RANGE.0, MIN_SHARE_RANGE.1)
    } else {
        MIN_SHARE_RANGE.0
    };
    // f64 곱셈 결과를 올림한다. 크기가 매우 커도 u64로 돌아올 때 포화한다.
    let min_size = ((target.size as f64 * min_share).ceil() as u64).max(1);

    let mut items: Vec<TreemapItem> = Vec::new();
    // 결과 위치별로 "고른 자식 크기 합, 고른 자식 수". 대상 폴더 몫은 따로 둔다.
    let mut picked: Vec<(u64, u32)> = Vec::new();
    let mut root_picked: (u64, u32) = (0, 0);
    let mut heap = BinaryHeap::new();

    let first_child = |parent: NodeId, parent_out: Option<u32>, depth: u8| -> Option<Candidate> {
        let &id = tree.children(parent).first()?;
        let size = tree.nodes[id as usize].size;
        (size >= min_size).then_some(Candidate {
            size,
            id,
            parent_node: parent,
            parent_out,
            sibling_pos: 0,
            depth,
        })
    };

    heap.extend(first_child(folder, None, 1));
    let mut truncated = false;
    while let Some(c) = heap.pop() {
        if items.len() >= max_nodes {
            truncated = true;
            break;
        }
        let out = items.len() as u32;
        let node = &tree.nodes[c.id as usize];
        items.push(TreemapItem {
            id: Some(c.id),
            parent: c.parent_out,
            name: node.name.to_string_lossy().into_owned(),
            kind: kind_str(node.kind),
            category: (node.kind == NodeKind::File).then(|| FileCategory::of(&node.name).as_str()),
            size: node.size,
            file_count: node.file_count,
            incomplete: node.incomplete,
            cloud_not_local: is_cloud_not_local(node.attributes),
            expanded: false,
            rest_count: 0,
        });
        picked.push((0, 0));
        let slot = match c.parent_out {
            Some(p) => &mut picked[p as usize],
            None => &mut root_picked,
        };
        slot.0 += node.size;
        slot.1 += 1;

        // 다음 형제: 자식 구간이 크기 내림차순이라 기준 미만이면 그 뒤도 모두 미만이다.
        let next_pos = c.sibling_pos + 1;
        if let Some(&next) = tree.children(c.parent_node).get(next_pos as usize) {
            let size = tree.nodes[next as usize].size;
            if size >= min_size {
                heap.push(Candidate {
                    size,
                    id: next,
                    sibling_pos: next_pos,
                    ..c
                });
            }
        }
        // 폴더면 첫 자식. 항목이 하나뿐인 폴더(예: `2022` 안에 `Community`만)는 깊이를 쓰지 않는다.
        // 화면이 이런 사슬을 한 칸("2022 › Community")으로 합치므로, 깊이를 쓰면 안쪽이 보이기 전에 깊이가 끝난다.
        if node.kind == NodeKind::Dir {
            let child_depth = if tree.children(c.id).len() == 1 {
                c.depth
            } else {
                c.depth + 1
            };
            if child_depth <= max_depth {
                heap.extend(first_child(c.id, Some(out), child_depth));
            }
        }
    }

    // 펼침 표시와 "나머지" 칸.
    let real_count = items.len();
    let mut rests = Vec::new();
    for (index, item) in items.iter_mut().enumerate().take(real_count) {
        let (sum, count) = picked[index];
        if count == 0 {
            continue;
        }
        item.expanded = true;
        let id = item.id.expect("실제 항목");
        rests.extend(rest_item(tree, id, Some(index as u32), sum, count));
    }
    rests.extend(rest_item(tree, folder, None, root_picked.0, root_picked.1));
    items.extend(rests);

    Ok(Treemap {
        scan_id,
        folder: NodeInfo::of(tree, folder),
        breadcrumb: breadcrumb(tree, folder),
        total_size: tree.root().size,
        items,
        truncated,
    })
}

fn kind_str(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Dir => "dir",
        NodeKind::File => "file",
        NodeKind::Link => "link",
    }
}

/// 폴더 `dir`에서 고르지 않은 자식을 묶은 칸. 묶을 크기가 없으면 `None`.
fn rest_item(
    tree: &ScanTree,
    dir: NodeId,
    parent: Option<u32>,
    picked_size: u64,
    picked_count: u32,
) -> Option<TreemapItem> {
    let node = &tree.nodes[dir as usize];
    // 폴더 크기는 자식 크기의 합이라 고른 합보다 작을 수 없다. 혹시 어긋나도 음수가 되지 않게 한다.
    let size = node.size.saturating_sub(picked_size);
    let total = tree.children(dir).len() as u32;
    if size == 0 {
        return None;
    }
    Some(TreemapItem {
        id: None,
        parent,
        name: String::new(),
        kind: "rest",
        category: None,
        size,
        file_count: 0,
        incomplete: false,
        cloud_not_local: false,
        expanded: false,
        rest_count: total.saturating_sub(picked_count),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{ROOT_ID, scan};
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use tempfile::TempDir;

    fn write(path: &Path, size: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0u8; size]).unwrap();
    }

    fn scan_dir(path: &Path) -> ScanTree {
        scan(path, &AtomicBool::new(false), |_| {}).unwrap()
    }

    /// big/ (a 600, b 300, deep/x 50) , mid.bin 40, small.bin 9, zero.bin 0, empty/
    fn sample() -> (TempDir, ScanTree) {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write(&root.join("big").join("a.mp4"), 600);
        write(&root.join("big").join("b.zip"), 300);
        write(&root.join("big").join("deep").join("x.txt"), 50);
        write(&root.join("mid.bin"), 40);
        write(&root.join("small.bin"), 9);
        write(&root.join("zero.bin"), 0);
        fs::create_dir(root.join("empty")).unwrap();
        let tree = scan_dir(root);
        (tmp, tree)
    }

    fn by_name<'a>(map: &'a Treemap, name: &str) -> &'a TreemapItem {
        map.items.iter().find(|i| i.name == name).unwrap()
    }

    /// 펼친 폴더(와 대상 폴더)마다 고른 자식 + 나머지 = 폴더 크기, 고른 합 ≤ 폴더 크기.
    fn assert_sizes_balance(tree: &ScanTree, map: &Treemap, folder: NodeId) {
        let mut parents: Vec<(Option<u32>, u64)> = vec![(None, tree.nodes[folder as usize].size)];
        for (i, item) in map.items.iter().enumerate() {
            if item.expanded {
                parents.push((Some(i as u32), item.size));
            }
        }
        for (parent, size) in parents {
            let children: Vec<&TreemapItem> =
                map.items.iter().filter(|i| i.parent == parent).collect();
            let real: u64 = children
                .iter()
                .filter(|i| i.kind != "rest")
                .map(|i| i.size)
                .sum();
            let all: u64 = children.iter().map(|i| i.size).sum();
            assert!(real <= size, "고른 합 {real} > 폴더 {size}");
            assert_eq!(all, size, "부모 {parent:?}의 칸 합이 폴더 크기와 다르다");
        }
    }

    #[test]
    fn picks_big_items_and_balances_sizes() {
        let (_tmp, tree) = sample();
        let map = treemap(&tree, 1, ROOT_ID, 100, 0.05, MAX_DEPTH).unwrap();
        // 기준 = 999 × 0.05 → 50바이트. small(9), zero(0), empty(0)는 고르지 않는다.
        let names: Vec<&str> = map
            .items
            .iter()
            .filter(|i| i.id.is_some())
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, ["big", "a.mp4", "b.zip", "deep", "x.txt"]);
        assert!(!names.contains(&"mid.bin"));
        assert!(by_name(&map, "big").expanded);
        assert_eq!(by_name(&map, "a.mp4").category, Some("video"));
        assert_eq!(by_name(&map, "big").category, None);
        assert!(!map.truncated);
        assert_eq!(map.total_size, 999);
        assert_sizes_balance(&tree, &map, ROOT_ID);

        // 루트의 나머지: mid 40 + small 9 (+ 크기 0인 항목 둘). 개수는 고르지 않은 직계 항목 전체.
        let rest = map
            .items
            .iter()
            .find(|i| i.kind == "rest" && i.parent.is_none())
            .unwrap();
        assert_eq!(rest.size, 49);
        assert_eq!(rest.rest_count, 4);
        assert_eq!(rest.id, None);
    }

    #[test]
    fn parents_come_before_children() {
        let (_tmp, tree) = sample();
        let map = treemap(&tree, 1, ROOT_ID, 100, 0.00001, MAX_DEPTH).unwrap();
        for (i, item) in map.items.iter().enumerate() {
            if let Some(p) = item.parent {
                assert!((p as usize) < i);
                assert!(map.items[p as usize].expanded);
            }
        }
        // 크기 0인 항목은 기준이 아무리 작아도 고르지 않는다.
        assert!(map.items.iter().all(|i| i.size > 0));
        assert_sizes_balance(&tree, &map, ROOT_ID);
    }

    #[test]
    fn stops_at_node_budget_and_keeps_balance() {
        let (_tmp, tree) = sample();
        let map = treemap(&tree, 1, ROOT_ID, 2, 0.00001, MAX_DEPTH).unwrap();
        let real: Vec<&str> = map
            .items
            .iter()
            .filter(|i| i.id.is_some())
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(real, ["big", "a.mp4"]);
        assert!(map.truncated);
        assert_sizes_balance(&tree, &map, ROOT_ID);
        // 상한보다 크게 요청해도 MAX_NODES로 자른다.
        let map = treemap(&tree, 1, ROOT_ID, u32::MAX, 0.00001, MAX_DEPTH).unwrap();
        assert!(map.items.iter().filter(|i| i.id.is_some()).count() <= MAX_NODES as usize);
    }

    #[test]
    fn wide_folder_work_is_bounded_by_budget() {
        // 같은 크기 파일 2,000개: 예산 10개면 10개만 고르고 나머지로 묶는다.
        let tmp = TempDir::new().unwrap();
        for i in 0..2000 {
            write(&tmp.path().join(format!("f{i:04}.dat")), 10);
        }
        let tree = scan_dir(tmp.path());
        let map = treemap(&tree, 1, ROOT_ID, 10, 0.00001, MAX_DEPTH).unwrap();
        let real: Vec<&str> = map
            .items
            .iter()
            .filter(|i| i.id.is_some())
            .map(|i| i.name.as_str())
            .collect();
        // 크기가 같으면 목록 순서(이름순)대로 고른다.
        assert_eq!(real.first(), Some(&"f0000.dat"));
        assert_eq!(real.len(), 10);
        let rest = map.items.last().unwrap();
        assert_eq!(
            (rest.kind, rest.size, rest.rest_count),
            ("rest", 19_900, 1990)
        );
        assert!(map.truncated);
    }

    #[test]
    fn depth_is_limited() {
        let tmp = TempDir::new().unwrap();
        // d0/d1/…/d11. 각 폴더에 작은 파일을 하나씩 두어 폴더마다 항목이 둘이 되게 한다(깊이를 쓰는 폴더).
        let mut path = tmp.path().to_path_buf();
        for level in 0..12 {
            path.push(format!("d{level}"));
            write(&path.join("pad.bin"), 1);
        }
        write(&path.join("leaf.bin"), 100);
        let tree = scan_dir(tmp.path());
        // 요청한 깊이까지만 폴더를 고르고 가장 깊은 것은 펼치지 않는다. 0은 1로, 상한보다 크면 MAX_DEPTH로 자른다.
        for (asked, expected) in [
            (0, 1),
            (1, 1),
            (2, 2),
            (MAX_DEPTH, MAX_DEPTH),
            (u8::MAX, MAX_DEPTH),
        ] {
            let map = treemap(&tree, 1, ROOT_ID, 100, 0.00001, asked).unwrap();
            let dirs: Vec<&TreemapItem> = map.items.iter().filter(|i| i.kind == "dir").collect();
            assert_eq!(dirs.len(), expected as usize, "max_depth {asked}");
            assert!(!dirs.last().unwrap().expanded);
            assert_sizes_balance(&tree, &map, ROOT_ID);
        }
    }

    #[test]
    fn single_child_chain_does_not_use_depth() {
        // a/b/c/{x.bin, y.bin}: a와 b는 항목이 하나뿐이라 깊이를 쓰지 않는다.
        let tmp = TempDir::new().unwrap();
        let c = tmp.path().join("a").join("b").join("c");
        write(&c.join("x.bin"), 60);
        write(&c.join("y.bin"), 40);
        let tree = scan_dir(tmp.path());
        let names = |depth: u8| -> Vec<String> {
            let map = treemap(&tree, 1, ROOT_ID, 100, 0.01, depth).unwrap();
            assert_sizes_balance(&tree, &map, ROOT_ID);
            map.items
                .iter()
                .filter(|i| i.id.is_some())
                .map(|i| i.name.clone())
                .collect()
        };
        // 깊이 1: 사슬 a › b › c까지(모두 깊이 1). c의 파일은 깊이 2라 고르지 않는다.
        assert_eq!(names(1), ["a", "b", "c"]);
        // 깊이 2: c 안의 파일까지.
        assert_eq!(names(2), ["a", "b", "c", "x.bin", "y.bin"]);
    }

    #[test]
    fn rejects_files_unknown_ids_and_handles_empty_folder() {
        let (_tmp, tree) = sample();
        let file = tree
            .children(ROOT_ID)
            .iter()
            .copied()
            .find(|&id| tree.nodes[id as usize].kind == NodeKind::File)
            .unwrap();
        assert_eq!(
            treemap(&tree, 1, file, 10, 0.01, MAX_DEPTH).unwrap_err(),
            QueryError::NotADirectory
        );
        assert_eq!(
            treemap(&tree, 1, 99_999, 10, 0.01, MAX_DEPTH).unwrap_err(),
            QueryError::InvalidNode
        );

        let empty = tree
            .children(ROOT_ID)
            .iter()
            .copied()
            .find(|&id| tree.nodes[id as usize].name.as_ref() == std::ffi::OsStr::new("empty"))
            .unwrap();
        let map = treemap(&tree, 1, empty, 10, 0.01, MAX_DEPTH).unwrap();
        assert!(map.items.is_empty());
        assert_eq!(map.folder.size, 0);
        assert_eq!(map.breadcrumb.len(), 2);
        // 이상한 비율 값도 받아들이고 범위 안으로 자른다.
        assert!(treemap(&tree, 1, ROOT_ID, 10, f64::NAN, MAX_DEPTH).is_ok());
    }
}
