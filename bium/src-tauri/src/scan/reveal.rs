//! 파일 탐색기에서 위치 보기(F-VIZ-6)의 대상 확인.
//!
//! 화면은 경로가 아니라 (스캔 번호, 항목 ID)를 보낸다. 여기서 ID로 경로를 만들고,
//! 탐색기를 열기 직전에 그 경로가 스캔 때와 같은 모양인지 확인한다(SPEC 2장, 5장 4번의 읽기 전용 버전).
//!
//! 확인하는 것:
//! - 시작 경로부터 대상의 부모까지 모든 구성 요소가 "링크가 아닌 폴더"다. 스캔 뒤 중간 폴더가
//!   정션이나 심볼릭 링크로 바뀌었으면 같은 이름이라도 다른 곳을 가리키므로 열지 않는다.
//! - 대상 자신이 아직 있고, 종류(폴더/파일/링크)가 스캔 때와 같다.
//!
//! 같은 종류의 다른 파일로 바뀐 경우까지 구별하지는 않는다. v0.2의 약속은 "스캔 결과의 위치를
//! 지금 상태로 확인한 뒤 보여 준다"이다. 확인과 탐색기 호출 사이의 짧은 틈은 남는다(읽기 전용이라 피해는 없다).

use super::{NodeId, NodeKind, ScanTree};
use serde::Serialize;
use std::fs;
use std::io;
use std::path::PathBuf;

/// 탐색기에서 보기 실패 이유. JSON 모양: `{ "kind": "changed" }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RevealError {
    /// 요청한 스캔 결과가 이제 없다.
    StaleScan,
    InvalidNode,
    /// 항목이 사라졌다.
    NotFound,
    /// 항목이나 상위 폴더의 종류가 스캔 때와 다르다(예: 폴더가 정션으로 바뀜).
    Changed,
    /// 지금 권한으로 읽을 수 없다(위치 폴더 열기). 관리자 권한으로 다시 시도하지 않는다.
    AccessDenied,
    /// 그 밖의 이유로 확인하거나 열지 못했다.
    Failed,
}

/// ID로 찾은 대상. 잠금 안에서 만들고, 파일 시스템 확인은 잠금 밖에서 한다.
#[derive(Debug, Clone)]
pub struct RevealTarget {
    pub root: PathBuf,
    /// 시작 경로 아래의 이름들(대상까지). 루트 자신이면 비어 있다.
    pub names: Vec<std::ffi::OsString>,
    pub kind: NodeKind,
}

impl RevealTarget {
    pub fn of(tree: &ScanTree, id: NodeId) -> Option<Self> {
        let node = tree.node(id)?;
        let names = tree
            .ancestors_and_self(id)
            .into_iter()
            .skip(1)
            .map(|n| tree.nodes[n as usize].name.to_os_string())
            .collect();
        Some(Self {
            root: tree.root_path.clone(),
            names,
            kind: node.kind,
        })
    }

    #[cfg(test)]
    pub fn path(&self) -> PathBuf {
        let mut path = self.root.clone();
        path.extend(&self.names);
        path
    }

    /// 지금 파일 시스템이 스캔 때 모양과 맞는지 확인하고, 맞으면 대상 경로를 돌려준다.
    pub fn verify(&self) -> Result<PathBuf, RevealError> {
        // 시작 경로와 중간 폴더: 링크가 아닌 폴더여야 한다.
        let mut path = self.root.clone();
        check_plain_dir(&path)?;
        let Some((last, middle)) = self.names.split_last() else {
            // 대상이 시작 경로 자신.
            return Ok(path);
        };
        for name in middle {
            path.push(name);
            check_plain_dir(&path)?;
        }
        path.push(last);

        // 대상: 링크를 따라가지 않고 그 항목 자체의 종류를 본다.
        let meta = fs::symlink_metadata(&path).map_err(from_io)?;
        let file_type = meta.file_type();
        let same = match self.kind {
            NodeKind::Link => file_type.is_symlink(),
            NodeKind::Dir => file_type.is_dir() && !file_type.is_symlink(),
            NodeKind::File => file_type.is_file() && !file_type.is_symlink(),
        };
        if same {
            Ok(path)
        } else {
            Err(RevealError::Changed)
        }
    }
}

fn check_plain_dir(path: &std::path::Path) -> Result<(), RevealError> {
    let meta = fs::symlink_metadata(path).map_err(from_io)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(RevealError::Changed);
    }
    Ok(())
}

fn from_io(err: io::Error) -> RevealError {
    match err.kind() {
        io::ErrorKind::NotFound => RevealError::NotFound,
        _ => RevealError::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{ROOT_ID, scan};
    use std::ffi::OsStr;
    use std::process::Command;
    use std::sync::atomic::AtomicBool;
    use tempfile::TempDir;

    fn find(tree: &ScanTree, parent: NodeId, name: &str) -> NodeId {
        tree.children(parent)
            .iter()
            .copied()
            .find(|&id| tree.nodes[id as usize].name.as_ref() == OsStr::new(name))
            .unwrap()
    }

    /// root/sub/file.txt, root/other/
    fn sample() -> (TempDir, ScanTree) {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("sub")).unwrap();
        fs::create_dir_all(tmp.path().join("other")).unwrap();
        fs::write(tmp.path().join("sub").join("file.txt"), b"hi").unwrap();
        let tree = scan(tmp.path(), &AtomicBool::new(false), |_| {}).unwrap();
        (tmp, tree)
    }

    #[test]
    fn builds_path_from_id_and_verifies_unchanged_items() {
        let (tmp, tree) = sample();
        let sub = find(&tree, ROOT_ID, "sub");
        let file = find(&tree, sub, "file.txt");

        let target = RevealTarget::of(&tree, file).unwrap();
        assert_eq!(target.path(), tmp.path().join("sub").join("file.txt"));
        assert_eq!(
            target.verify().unwrap(),
            tmp.path().join("sub").join("file.txt")
        );

        assert_eq!(
            RevealTarget::of(&tree, sub).unwrap().verify().unwrap(),
            tmp.path().join("sub")
        );
        assert_eq!(
            RevealTarget::of(&tree, ROOT_ID).unwrap().verify().unwrap(),
            tmp.path()
        );
        assert!(RevealTarget::of(&tree, 99_999).is_none());
    }

    #[test]
    fn reports_missing_and_changed_kind() {
        let (tmp, tree) = sample();
        let sub = find(&tree, ROOT_ID, "sub");
        let file = find(&tree, sub, "file.txt");
        let other = find(&tree, ROOT_ID, "other");

        // 폴더가 같은 이름의 파일로 바뀜. 테스트 전용 임시 폴더 안에서 이름 바꾸기로만 만든다(지우지 않는다).
        fs::rename(tmp.path().join("other"), tmp.path().join("other-old")).unwrap();
        fs::write(tmp.path().join("other"), b"now a file").unwrap();
        assert_eq!(
            RevealTarget::of(&tree, other)
                .unwrap()
                .verify()
                .unwrap_err(),
            RevealError::Changed
        );

        fs::rename(
            tmp.path().join("sub").join("file.txt"),
            tmp.path().join("moved.txt"),
        )
        .unwrap();
        assert_eq!(
            RevealTarget::of(&tree, file).unwrap().verify().unwrap_err(),
            RevealError::NotFound
        );
    }

    /// 스캔 뒤 중간 폴더가 정션으로 바뀌면, 정션 안에 같은 이름의 파일이 있어도 열지 않는다.
    #[test]
    fn rejects_parent_replaced_by_junction() {
        let (tmp, tree) = sample();
        let sub = find(&tree, ROOT_ID, "sub");
        let file = find(&tree, sub, "file.txt");

        // 다른 곳에 같은 이름의 파일을 만들고, sub을 그곳을 가리키는 정션으로 바꾼다(임시 폴더 안에서만).
        let elsewhere = tmp.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join("file.txt"), b"other").unwrap();
        fs::rename(tmp.path().join("sub"), tmp.path().join("sub-old")).unwrap();
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(tmp.path().join("sub"))
            .arg(&elsewhere)
            .output()
            .unwrap();
        assert!(status.status.success(), "mklink 실패: {status:?}");

        assert_eq!(
            RevealTarget::of(&tree, file).unwrap().verify().unwrap_err(),
            RevealError::Changed
        );
        assert_eq!(
            RevealTarget::of(&tree, sub).unwrap().verify().unwrap_err(),
            RevealError::Changed
        );
    }
}
