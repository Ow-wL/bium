//! 실험용: IFileOperation으로 휴지통에 보낼 때 콜백에 무엇이 오는지 본다. 임시 폴더의 테스트 파일에만 쓴다.
//! 사용: recycle_probe <trash|recycle> <abort|noabort> <path>...
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::UI::Shell::*;
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, implement};

#[implement(IFileOperationProgressSink)]
struct Sink {
    abort_without_recycle: bool,
    log: Rc<RefCell<Vec<String>>>,
}

fn name(item: &Ref<IShellItem>) -> String {
    match item.as_ref() {
        Some(i) => unsafe {
            match i.GetDisplayName(SIGDN_FILESYSPATH) {
                Ok(p) => {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as _));
                    s
                }
                Err(e) => format!("<name err {e}>"),
            }
        },
        None => "<null>".into(),
    }
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> { Ok(()) }
    fn FinishOperations(&self, hr: HRESULT) -> windows::core::Result<()> {
        self.log.borrow_mut().push(format!("  Finish hr={:#010x}", hr.0)); Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn PreDeleteItem(&self, flags: u32, item: Ref<IShellItem>) -> windows::core::Result<()> {
        let recycle = flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0;
        self.log.borrow_mut().push(format!("  Pre  flags={flags:#x} recycle={recycle} {}", name(&item)));
        if self.abort_without_recycle && !recycle {
            self.log.borrow_mut().push("  -> abort (no recycle flag)".into());
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn PostDeleteItem(&self, flags: u32, item: Ref<IShellItem>, hr: HRESULT, newly: Ref<IShellItem>) -> windows::core::Result<()> {
        self.log.borrow_mut().push(format!(
            "  Post flags={flags:#x} hr={:#010x} newly={} item={}",
            hr.0, name(&newly), name(&item)
        ));
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> windows::core::Result<()> { Ok(()) }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> { Ok(()) }
    fn ResetTimer(&self) -> windows::core::Result<()> { Ok(()) }
    fn PauseTimer(&self) -> windows::core::Result<()> { Ok(()) }
    fn ResumeTimer(&self) -> windows::core::Result<()> { Ok(()) }
}

fn main() -> windows::core::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args[1] == "direct" {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        for path in &args[2..] {
            direct(path);
        }
        return Ok(());
    }
    let flags = match args[1].as_str() {
        "trash" => FOF_NO_UI | FOF_ALLOWUNDO | FOF_WANTNUKEWARNING,
        "recycle" => FOF_NO_UI | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE,
        "nuke" => FOF_NO_UI,
        _ => panic!("mode"),
    };
    let abort = args[2] == "abort";
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    for path in &args[3..] {
        println!("== {path} (exists before: {})", std::path::Path::new(path).exists());
        let log = Rc::new(RefCell::new(vec![]));
        let sink: IFileOperationProgressSink = Sink { abort_without_recycle: abort, log: log.clone() }.into();
        let result: windows::core::Result<bool> = (|| unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            op.SetOperationFlags(flags)?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path.as_str()), None)?;
            op.Advise(&sink)?;
            op.DeleteItem(&item, None)?;
            let perform = op.PerformOperations();
            let aborted = op.GetAnyOperationsAborted()?.as_bool();
            println!("  PerformOperations={:?} aborted={aborted}", perform.as_ref().err().map(|e| format!("{:#010x}", e.code().0)));
            Ok(aborted)
        })();
        // 로그 출력
        for l in log.borrow().iter() { println!("{l}"); }
        println!("  result={:?} exists after: {}", result.map_err(|e| format!("{:#010x}", e.code().0)), std::path::Path::new(path).exists());
    }
    Ok(())
}

/// ITransferSource::RecycleItem을 직접 부른다(IFileOperation의 복사 엔진을 거치지 않음).
fn direct(path: &str) {
    println!("== direct {path} (exists before: {})", std::path::Path::new(path).exists());
    let before = file_id(path);
    println!("  id before: {before:?}");
    let result: windows::core::Result<IShellItem> = (|| unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let parent = item.GetParent()?;
        let source: ITransferSource = parent.BindToHandler(None, &BHID_Transfer)?;
        let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        source.RecycleItem(&item, &bin, TSF_NORMAL.0 as u32)
    })();
    match result {
        Ok(newly) => {
            let shown = unsafe {
                match newly.GetDisplayName(SIGDN_FILESYSPATH) {
                    Ok(p) => {
                        let s = p.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(p.0 as _));
                        s
                    }
                    Err(e) => format!("<name err {:#010x}>", e.code().0),
                }
            };
            println!("  RecycleItem ok newly={shown}");
            let after = file_id(&shown);
            println!("  id of newly: {after:?} same={}", before.is_some() && before == after);
        }
        Err(e) => println!("  RecycleItem err={:#010x} {}", e.code().0, e.message()),
    }
    println!("  exists after: {}", std::path::Path::new(path).exists());
}

/// 볼륨 일련번호 + 128비트 파일 ID. 폴더도 열 수 있게 BACKUP_SEMANTICS, 링크는 따라가지 않는다.
fn file_id(path: &str) -> Option<String> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx};
    let f = std::fs::OpenOptions::new()
        .access_mode(0x80)
        .share_mode(7)
        .custom_flags(0x0200_0000 | 0x0020_0000)
        .open(path)
        .ok()?;
    let mut info = FILE_ID_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(f.as_raw_handle()),
            FileIdInfo,
            &mut info as *mut _ as _,
            size_of::<FILE_ID_INFO>() as u32,
        )
        .ok()?
    };
    let id: String = info.FileId.Identifier.iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("{:016x}:{id}", info.VolumeSerialNumber))
}
