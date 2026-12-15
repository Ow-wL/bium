use super::*;
use crate::delete::policy::real_path;
use std::fs;
use std::path::Path;

/// 이 PC의 보호 경로와 동기화 폴더. 앱 설정 폴더는 테스트에 없는 곳으로 둔다.
fn context() -> Context {
    Context::load(Path::new(r"C:\Nowhere\bium-settings"), None).expect("규칙")
}

const BODY: &[u8] = b"same content in every copy";

/// 임시 폴더의 `dir\keep.bin`과 그 조건.
fn keep_file() -> (tempfile::TempDir, PathBuf, KeepSpec) {
    let temp = tempfile::tempdir().unwrap();
    let dir = real_path(temp.path()).unwrap().join("dir");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("keep.bin");
    fs::write(&path, BODY).unwrap();
    let spec = KeepSpec {
        path: path.clone(),
        snapshot: snapshot::take(&path).unwrap(),
        hash: *blake3::hash(BODY).as_bytes(),
    };
    (temp, path, spec)
}

fn open(spec: &KeepSpec) -> Result<KeepGuard, Begin> {
    KeepGuard::open(&context(), spec, &AtomicBool::new(false))
}

#[test]
fn the_held_keeper_cannot_be_written_renamed_or_deleted() {
    let (_temp, path, spec) = keep_file();
    let guard = open(&spec).expect("확인 통과");
    assert_eq!(guard.verify(&context(), &spec, None), Ok(()));
    // 쥔 동안: 쓰기·이름 바꾸기·지우기 모두 공유 위반으로 실패한다.
    let write = fs::OpenOptions::new().write(true).open(&path);
    assert_eq!(write.unwrap_err().raw_os_error(), Some(32));
    assert!(fs::rename(&path, path.with_file_name("moved.bin")).is_err());
    assert!(fs::remove_file(&path).is_err());
    // 읽기는 된다(다른 프로그램이 내용을 보는 것은 막지 않는다).
    assert_eq!(fs::read(&path).unwrap(), BODY);
    drop(guard);
    // 놓으면 다시 쓸 수 있다.
    assert!(fs::OpenOptions::new().write(true).open(&path).is_ok());
}

#[test]
fn a_different_content_or_a_changed_file_fails_before_anything() {
    let (_temp, path, spec) = keep_file();
    let wrong = KeepSpec {
        hash: *blake3::hash(b"other").as_bytes(),
        ..spec.clone()
    };
    assert_eq!(
        open(&wrong).err(),
        Some(Begin::Failed(KeepReason::ContentDiffers))
    );
    fs::write(&path, b"changed after the dialog").unwrap();
    assert_eq!(
        open(&spec).err(),
        Some(Begin::Failed(KeepReason::Changed(ChangeReason::Size)))
    );
    fs::remove_file(&path).unwrap();
    assert_eq!(open(&spec).err(), Some(Begin::Failed(KeepReason::Moved)));
}

#[test]
fn a_keeper_open_for_writing_elsewhere_is_in_use() {
    let (_temp, path, spec) = keep_file();
    let _writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
    assert_eq!(open(&spec).err(), Some(Begin::Failed(KeepReason::InUse)));
}

#[test]
fn cancel_stops_hashing() {
    let (_temp, _path, spec) = keep_file();
    let cancel = AtomicBool::new(true);
    assert_eq!(
        KeepGuard::open(&context(), &spec, &cancel).err(),
        Some(Begin::Cancelled)
    );
}

#[test]
fn verify_catches_the_deletee_being_the_keeper_and_attribute_changes() {
    let (_temp, path, spec) = keep_file();
    let guard = open(&spec).unwrap();
    assert_eq!(
        guard.verify(&context(), &spec, Some(spec.snapshot.facts.id)),
        Err(KeepReason::Moved)
    );
    let other = FileId {
        volume: 1,
        id: [3; 16],
    };
    assert_eq!(guard.verify(&context(), &spec, Some(other)), Ok(()));
    // 속성 바꾸기는 공유 제한의 예외라 쥔 동안에도 된다. 그래서 호출마다 다시 본다.
    let original = fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    // 속성을 바꾸면 변경 시각도 바뀐다(먼저 비교되는 값으로 걸린다).
    assert!(matches!(
        guard.verify(&context(), &spec, None),
        Err(KeepReason::Changed(
            ChangeReason::ChangeTime | ChangeReason::Attributes
        ))
    ));
    // 임시 폴더를 지울 수 있게 되돌린다.
    fs::set_permissions(&path, original).unwrap();
}

#[test]
fn renaming_the_parent_folder_while_held_is_caught_or_refused() {
    let (temp, path, spec) = keep_file();
    let guard = open(&spec).unwrap();
    let dir = path.parent().unwrap();
    let renamed = real_path(temp.path()).unwrap().join("dir-renamed");
    match fs::rename(dir, &renamed) {
        // 바꾸기가 실제로 됐으면 기록 경로는 더는 그 파일을 가리키지 않는다.
        Ok(()) => {
            assert!(renamed.join("keep.bin").exists() && !path.exists());
            assert_eq!(
                guard.verify(&context(), &spec, None),
                Err(KeepReason::Moved)
            );
        }
        // Windows가 열린 하위 파일 때문에 거절했다: 경로는 그대로다.
        Err(e) => {
            eprintln!("상위 폴더 이름 바꾸기 거절: {e}");
            assert!(path.exists());
            assert_eq!(guard.verify(&context(), &spec, None), Ok(()));
        }
    }
}
