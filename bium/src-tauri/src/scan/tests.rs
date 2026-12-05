//! 스캔 테스트. 모든 테스트는 `tempfile`이 만든 임시 폴더 안에서만 파일을 만들고 읽는다.

use super::*;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use tempfile::TempDir;

fn write_file(path: &Path, size: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, vec![0u8; size]).unwrap();
}

fn scan_ok(root: &Path) -> ScanTree {
    scan(root, &AtomicBool::new(false), |_| {}).expect("스캔이 시작되어야 한다")
}

/// 이름으로 노드를 찾는다(테스트용, 같은 이름이 하나뿐일 때).
fn find(tree: &ScanTree, name: &str) -> NodeId {
    let matches: Vec<NodeId> = (0..tree.nodes.len() as NodeId)
        .filter(|&id| tree.nodes[id as usize].name.as_ref() == std::ffi::OsStr::new(name))
        .collect();
    assert_eq!(matches.len(), 1, "이름이 {name}인 노드는 하나여야 한다");
    matches[0]
}

/// `mklink /J`로 정션을 만든다. 정션은 관리자 권한 없이 만들 수 있다.
fn create_junction(link: &Path, target: &Path) {
    let status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .expect("cmd 실행");
    assert!(status.status.success(), "정션 생성 실패: {status:?}");
}

#[test]
fn sums_sizes_and_file_counts_per_folder() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_file(&root.join("a/one.bin"), 10);
    write_file(&root.join("a/b/two.bin"), 20);
    write_file(&root.join("c.bin"), 5);
    fs::create_dir(root.join("empty")).unwrap();

    let tree = scan_ok(root);

    assert_eq!(tree.root().size, 35);
    assert_eq!(tree.root().file_count, 3);
    assert!(!tree.is_partial());
    assert!(!tree.root().incomplete);

    let a = find(&tree, "a");
    assert_eq!(tree.nodes[a as usize].size, 30);
    assert_eq!(tree.nodes[a as usize].file_count, 2);

    let empty = find(&tree, "empty");
    assert_eq!(tree.nodes[empty as usize].size, 0);
    assert!(
        !tree.nodes[empty as usize].incomplete,
        "빈 폴더는 끝까지 읽은 폴더다"
    );

    // 바로 아래 항목이 크기순으로 나온다(F-SCAN-3).
    assert_eq!(tree.children(ROOT_ID), [a, find(&tree, "c.bin"), empty]);
    assert!(tree.children(empty).is_empty());
    assert!(
        tree.children(find(&tree, "c.bin")).is_empty(),
        "파일에는 자식이 없다"
    );
    assert!(tree.children(9999).is_empty(), "없는 ID는 빈 조각");

    let two = find(&tree, "two.bin");
    assert_eq!(
        tree.ancestors_and_self(two),
        [ROOT_ID, a, find(&tree, "b"), two]
    );

    // ID로 전체 경로를 되찾을 수 있다.
    assert_eq!(
        tree.path_of(find(&tree, "two.bin")).unwrap(),
        root.join("a").join("b").join("two.bin")
    );
    assert_eq!(tree.path_of(ROOT_ID).unwrap(), root);
}

#[test]
fn every_child_comes_after_its_parent() {
    let tmp = TempDir::new().unwrap();
    write_file(&tmp.path().join("x/y/z/deep.bin"), 1);
    write_file(&tmp.path().join("x/other.bin"), 1);

    let tree = scan_ok(tmp.path());

    for (index, node) in tree.nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            assert!(
                (parent as usize) < index,
                "자식 ID는 부모 ID보다 커야 집계가 맞다"
            );
        }
    }
}

#[test]
fn rejects_missing_path_and_file_root() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file.bin");
    write_file(&file, 1);
    let never = AtomicBool::new(false);

    assert_eq!(
        scan(&tmp.path().join("missing"), &never, |_| {}).unwrap_err(),
        ScanError::NotFound
    );
    assert_eq!(
        scan(&file, &never, |_| {}).unwrap_err(),
        ScanError::NotADirectory
    );
}

#[test]
fn does_not_follow_junctions() {
    let tmp = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    write_file(&outside.path().join("big.bin"), 1000);

    let root = tmp.path().join("root");
    write_file(&root.join("own.bin"), 3);
    create_junction(&root.join("link"), outside.path());

    let tree = scan_ok(&root);

    let link = find(&tree, "link");
    assert_eq!(tree.nodes[link as usize].kind, NodeKind::Link);
    assert_eq!(tree.nodes[link as usize].size, 0);
    // 정션 너머의 파일은 합계에도, 노드 목록에도 없다.
    assert_eq!(tree.root().size, 3);
    assert_eq!(tree.root().file_count, 1);
    assert!(
        tree.nodes
            .iter()
            .all(|n| n.name.as_ref() != std::ffi::OsStr::new("big.bin"))
    );
    // 링크를 건너뛰는 것은 정상 동작이므로 부분 결과가 아니다.
    assert!(!tree.is_partial());
}

#[test]
fn rejects_junction_as_root() {
    let tmp = TempDir::new().unwrap();
    let target = tmp.path().join("target");
    fs::create_dir(&target).unwrap();
    let link = tmp.path().join("link");
    create_junction(&link, &target);

    let result = scan(&link, &AtomicBool::new(false), |_| {});
    assert_eq!(result.unwrap_err(), ScanError::RootIsLink);
}

/// 임시 폴더에 "목록 읽기 거부" 권한을 걸고, 테스트가 끝나면(실패해도) 되돌린다.
struct DenyListGuard {
    path: PathBuf,
}

impl DenyListGuard {
    fn new(path: &Path) -> Self {
        // *S-1-1-0 = Everyone. (RD) = 폴더 목록 읽기.
        let output = Command::new("icacls")
            .arg(path)
            .args(["/deny", "*S-1-1-0:(RD)"])
            .output()
            .expect("icacls 실행");
        assert!(output.status.success(), "권한 설정 실패: {output:?}");
        Self {
            path: path.to_path_buf(),
        }
    }
}

// Drop: 값이 사라질 때(테스트가 패닉으로 끝나도) 자동으로 실행된다.
impl Drop for DenyListGuard {
    fn drop(&mut self) {
        let _ = Command::new("icacls")
            .arg(&self.path)
            .args(["/remove:d", "*S-1-1-0"])
            .output();
    }
}

#[test]
fn skips_access_denied_folder_and_keeps_siblings() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let locked = root.join("locked");
    write_file(&locked.join("secret.bin"), 50);
    write_file(&root.join("open/visible.bin"), 7);

    let tree = {
        let _guard = DenyListGuard::new(&locked);
        scan_ok(root)
    };

    assert_eq!(tree.skipped.len(), 1);
    assert_eq!(tree.skipped[0].path, locked);
    assert_eq!(tree.skipped[0].reason, SkipReason::AccessDenied);
    assert!(tree.is_partial());

    let locked_id = find(&tree, "locked");
    assert!(tree.nodes[locked_id as usize].incomplete);
    // 끝까지 못 읽은 폴더가 있으면 상위 폴더도 부분 합계다.
    assert!(tree.root().incomplete);
    // 거부된 폴더 옆의 폴더는 정상 집계된다.
    assert_eq!(tree.nodes[find(&tree, "open") as usize].size, 7);
    assert!(!tree.nodes[find(&tree, "open") as usize].incomplete);
    assert_eq!(tree.root().size, 7);
}

#[test]
fn cancel_before_start_returns_error() {
    let tmp = TempDir::new().unwrap();
    let result = scan(tmp.path(), &AtomicBool::new(true), |_| {});
    assert_eq!(result.unwrap_err(), ScanError::Cancelled);
}

#[test]
fn cancel_during_scan_returns_consistent_partial_tree() {
    let tmp = TempDir::new().unwrap();
    for dir in 0..10 {
        for file in 0..100 {
            write_file(&tmp.path().join(format!("d{dir}/f{file}.bin")), 2);
        }
    }

    let cancel = AtomicBool::new(false);
    let mut reports = 0;
    // 첫 진행 보고가 오면 취소한다.
    let tree = scan(tmp.path(), &cancel, |progress| {
        reports += 1;
        assert!(progress.current_dir.starts_with(tmp.path()));
        cancel.store(true, Ordering::Relaxed);
    })
    .unwrap();

    assert_eq!(reports, 1);
    assert!(tree.cancelled);
    assert!(tree.is_partial());
    assert!(tree.root().incomplete);
    assert!(
        tree.root().file_count < 1000,
        "취소 후에는 일부만 읽어야 한다"
    );

    // 취소돼도 합계는 실제로 기록된 파일과 맞아야 한다.
    let recorded_files = tree
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::File)
        .count() as u64;
    assert_eq!(tree.root().file_count, recorded_files);
    assert_eq!(tree.root().size, recorded_files * 2);
}

#[test]
fn recognizes_cloud_attributes() {
    assert!(is_cloud_not_local(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS));
    assert!(is_cloud_not_local(FILE_ATTRIBUTE_RECALL_ON_OPEN));
    assert!(is_cloud_not_local(FILE_ATTRIBUTE_OFFLINE));
    // FILE_ATTRIBUTE_ARCHIVE(0x20), FILE_ATTRIBUTE_DIRECTORY(0x10)는 일반 항목이다.
    assert!(!is_cloud_not_local(0x20 | 0x10));
}

#[test]
fn cancel_is_noticed_between_empty_folders() {
    // 루트에 빈 폴더만 PROGRESS_CHECK_EVERY개 둔다. 마지막 항목에서 진행 보고가 와서 취소되면,
    // 남은 빈 폴더들은 항목이 없어 항목 단위 확인이 불리지 않는다. 폴더 단위 확인이 이를 잡아야 한다.
    let tmp = TempDir::new().unwrap();
    for i in 0..PROGRESS_CHECK_EVERY {
        fs::create_dir(tmp.path().join(format!("empty{i}"))).unwrap();
    }

    let cancel = AtomicBool::new(false);
    let tree = scan(tmp.path(), &cancel, |_| {
        cancel.store(true, Ordering::Relaxed)
    })
    .unwrap();

    assert!(tree.cancelled);
    let dirs: Vec<&Node> = tree.nodes.iter().skip(1).collect();
    assert_eq!(dirs.len(), PROGRESS_CHECK_EVERY as usize);
    assert!(
        dirs.iter().all(|n| n.incomplete),
        "읽지 못한 빈 폴더는 빈 폴더가 아니라 미완료다"
    );
}

#[test]
fn child_index_breaks_size_ties_by_name() {
    let tmp = TempDir::new().unwrap();
    write_file(&tmp.path().join("b.bin"), 4);
    write_file(&tmp.path().join("a.bin"), 4);
    write_file(&tmp.path().join("c.bin"), 9);

    let tree = scan_ok(tmp.path());

    let names: Vec<&std::ffi::OsStr> = tree
        .children(ROOT_ID)
        .iter()
        .map(|&id| tree.nodes[id as usize].name.as_ref())
        .collect();
    assert_eq!(names, ["c.bin", "a.bin", "b.bin"]);
}

#[test]
fn child_index_covers_every_node_once() {
    let tmp = TempDir::new().unwrap();
    for i in 0..5 {
        write_file(&tmp.path().join(format!("d{i}/x/f.bin")), i);
    }
    let tree = scan_ok(tmp.path());

    // 루트를 뺀 모든 노드가 정확히 한 번, 자기 부모 구간에 들어 있다.
    let mut seen = vec![0u32; tree.nodes.len()];
    for parent in 0..tree.nodes.len() as NodeId {
        for &child in tree.children(parent) {
            assert_eq!(tree.nodes[child as usize].parent, Some(parent));
            seen[child as usize] += 1;
        }
    }
    assert_eq!(seen[0], 0);
    assert!(seen[1..].iter().all(|&count| count == 1));
}
