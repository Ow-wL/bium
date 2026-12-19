//! 화면(JS)에서 `invoke`로 부르는 Tauri 명령. 실제 일은 `scan::service`와 `settings`가 하고, 여기는 연결만 한다.
//!
//! 이 명령들은 `async`가 아니어서 메인 스레드에서 실행된다. 그래서 오래 걸리는 일은 하지 않고,
//! 스캔은 전용 스레드를 만들어 넘긴 뒤 바로 돌아온다.

use crate::programs::job::{self, LogStatus as UninstallLogStatus, RunError, UninstallEvent};
use crate::programs::outcome::Outcome;
use crate::programs::{self, Prepared, ProgramError, ProgramList, ProgramService};
use crate::scan::NodeId;
use crate::scan::duplicates::{DupFilePage, DupGroupPage, MinSize};
use crate::scan::locations::{self, ChainError, Environment, LocationKind, LocationReport};
use crate::scan::recommend::{AgePeriod, RecList};
use crate::scan::reveal::RevealError;
use crate::scan::service::{
    self, DeleteError, DeleteEvent, DupError, DupEvent, DupRequest, DupStatus, ExecStarted,
    LogStatus, MeasureError, PlanView, ScanEvent, ScanId, ScanService, ScanStatus, StartError,
    Target,
};
use crate::scan::system_paths;
use crate::scan::treemap::Treemap;
use crate::scan::view::{ChildrenPage, QueryError, RowLocation, SkippedPage};
use crate::settings::{SaveError, Settings, SettingsStore};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

/// 스캔을 시작하고 스캔 번호를 돌려준다. 진행·완료·실패는 `on_event` 채널로 온다.
/// 경로 검사(없음, 폴더 아님, 링크 등)도 작업 스레드에서 하며 결과는 `Failed` 이벤트로 온다.
#[tauri::command]
pub fn start_scan(
    path: String,
    on_event: Channel<ScanEvent>,
    service: State<'_, Arc<ScanService>>,
) -> Result<ScanId, StartError> {
    let reservation = service.reserve()?;
    let scan_id = reservation.scan_id;

    // 스레드로 옮겨 갈 수 있게 Arc를 복제한다(참조 횟수만 늘고 서비스는 하나다).
    let worker_service = Arc::clone(service.inner());
    let spawned = std::thread::Builder::new()
        .name("bium-scan".into())
        .spawn(move || {
            service::run_worker(&worker_service, reservation, PathBuf::from(path), |event| {
                // 화면이 새로고침되어 받을 곳이 없으면 실패한다. 스캔은 계속한다.
                let _ = on_event.send(event);
            });
        });

    if spawned.is_err() {
        service.release(scan_id);
        return Err(StartError::SpawnFailed);
    }
    Ok(scan_id)
}

/// 실행 중인 스캔에 취소 신호를 보낸다. 번호가 다르면 아무것도 하지 않고 `false`.
/// 실제로 멈추면 `Finished`(cancelled = true) 이벤트가 온다.
#[tauri::command]
pub fn cancel_scan(scan_id: ScanId, service: State<'_, Arc<ScanService>>) -> bool {
    service.cancel(scan_id)
}

/// 폴더의 바로 아래 항목을 크기순으로 `offset`부터 최대 `limit`개(상한 500) 돌려준다.
/// `node_id`가 없으면 루트. 다른 스캔의 번호면 `staleScan` 오류.
#[tauri::command]
pub fn get_children(
    scan_id: ScanId,
    node_id: Option<NodeId>,
    offset: u32,
    limit: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<ChildrenPage, QueryError> {
    service.children_page(scan_id, node_id, offset, limit)
}

/// 읽지 못하고 건너뛴 항목을 이유와 함께 돌려준다(F-SCAN-5).
#[tauri::command]
pub fn get_skipped(
    scan_id: ScanId,
    offset: u32,
    limit: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<SkippedPage, QueryError> {
    service.skipped_page(scan_id, offset, limit)
}

/// 트리맵에 그릴 항목(F-VIZ-1). `node_id`가 없으면 루트. 몇 단계까지 펼칠지(`max_depth`)는 화면이 정한다.
/// `async`라 메인 스레드가 아닌 곳에서 실행된다. 잠금 안의 작업량은 `max_nodes`(상한 3000)에 비례한다.
#[tauri::command]
pub async fn get_treemap(
    scan_id: ScanId,
    node_id: Option<NodeId>,
    max_nodes: u32,
    min_share: f64,
    max_depth: u8,
    service: State<'_, Arc<ScanService>>,
) -> Result<Treemap, QueryError> {
    service.treemap(scan_id, node_id, max_nodes, min_share, max_depth)
}

/// `folder_id` 목록에서 `node_id`(또는 그 조상)가 있는 행(F-VIZ-5). 폴더 아래에 없으면 `null`.
#[tauri::command]
pub fn locate_row(
    scan_id: ScanId,
    folder_id: Option<NodeId>,
    node_id: NodeId,
    service: State<'_, Arc<ScanService>>,
) -> Result<Option<RowLocation>, QueryError> {
    service.locate_row(scan_id, folder_id, node_id)
}

/// 항목을 파일 탐색기에서 보여 준다(F-VIZ-6). 부모 폴더를 열고 그 항목을 선택한다. 파일을 실행하지는 않는다.
///
/// 화면은 ID만 보내고 경로는 여기서 만든다. 웹뷰에는 경로를 받는 opener 권한을 열지 않았다.
/// 1) 잠금 안에서 경로 정보만 꺼내고 2) 잠금 밖의 작업 스레드에서 파일 시스템을 확인한 뒤
/// 3) 그사이 새 스캔이 시작됐는지 다시 보고 4) 탐색기를 연다. 탐색기 호출(COM)은 멈출 수 있어 작업 스레드에서 한다.
#[tauri::command]
pub async fn reveal_item(
    scan_id: ScanId,
    node_id: NodeId,
    service: State<'_, Arc<ScanService>>,
) -> Result<(), RevealError> {
    let target = service.reveal_target(scan_id, node_id)?;
    let service = Arc::clone(service.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let path = target.verify()?;
        if !service.is_current(scan_id) {
            return Err(RevealError::StaleScan);
        }
        // 플러그인은 일부 셸 오류를 알리지 않고 성공으로 돌려준다. 여기서 받은 성공은 "요청을 보냈다"는 뜻이다.
        tauri_plugin_opener::reveal_item_in_dir(&path).map_err(|_| RevealError::Failed)
    })
    .await
    .map_err(|_| RevealError::Failed)?
}

/// 크기 상위 파일(F-REC-1). 100만 항목을 한 번 훑으므로 메인 스레드를 피해 `async`로 둔다.
#[tauri::command]
pub async fn get_large_files(
    scan_id: ScanId,
    limit: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<RecList, QueryError> {
    service.large_files(scan_id, limit)
}

/// 오래 수정되지 않은 큰 파일(F-REC-2). 기간은 정해진 네 값 중 하나만 받는다.
#[tauri::command]
pub async fn get_old_files(
    scan_id: ScanId,
    period: AgePeriod,
    min_size: u64,
    limit: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<RecList, QueryError> {
    service.old_files(scan_id, period, min_size, limit)
}

/// 임시 폴더·다운로드·휴지통을 측정한다(F-REC-3). 끝날 때까지 기다렸다가 결과를 한 번에 돌려준다.
/// 경로는 여기서 OS에 물어 정하고, 화면에서는 받지 않는다. `scan_id`는 요청한 결과 화면의 스캔 번호다.
#[tauri::command]
pub async fn measure_locations(
    scan_id: ScanId,
    service: State<'_, Arc<ScanService>>,
) -> Result<LocationReport, MeasureError> {
    let reservation = service.reserve_measure(scan_id)?;
    let id = reservation.scan_id;
    let service = Arc::clone(service.inner());
    let worker = Arc::clone(&service);
    let result = tauri::async_runtime::spawn_blocking(move || {
        let measured = locations::measure(&Environment::current(), id, &reservation.cancel);
        worker
            .finish_measure(id, measured)
            .ok_or(MeasureError::Cancelled)
    })
    .await;
    result.unwrap_or_else(|_| {
        // 작업 스레드가 패닉으로 끝났다. 예약을 풀어 다시 측정할 수 있게 한다.
        service.abandon_measure(id);
        Err(MeasureError::Failed)
    })
}

/// 임시 폴더의 큰 파일을 탐색기에서 보여 준다. 화면은 (측정 번호, 순번)만 보낸다.
/// 드라이브 맨 위부터 한 단계씩 링크가 끼어들지 않았는지 확인하고, 그사이 다시 측정하지 않았는지 본 뒤 연다.
#[tauri::command]
pub async fn reveal_temp_file(
    measure_id: u64,
    index: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<(), RevealError> {
    let path = service
        .temp_file_path(measure_id, index)
        .ok_or(RevealError::StaleScan)?;
    let service = Arc::clone(service.inner());
    tauri::async_runtime::spawn_blocking(move || {
        locations::check_plain_file(&path).map_err(reveal_error)?;
        if service.temp_file_path(measure_id, index).as_ref() != Some(&path) {
            return Err(RevealError::StaleScan);
        }
        tauri_plugin_opener::reveal_item_in_dir(&path).map_err(|_| RevealError::Failed)
    })
    .await
    .map_err(|_| RevealError::Failed)?
}

/// 위치 폴더(또는 휴지통 창)를 탐색기로 연다. 화면은 위치 종류만 보내고 경로는 여기서 다시 구한다.
/// 폴더를 "선택한 채 보기"가 아니라 폴더 안을 연다. 파일을 실행하지는 않는다.
/// 지금 권한으로 읽을 수 없는 폴더는 열지 않는다(탐색기의 "계속"이 폴더 권한을 영구히 바꿀 수 있다).
#[tauri::command]
pub async fn open_location(kind: LocationKind) -> Result<(), RevealError> {
    tauri::async_runtime::spawn_blocking(move || {
        if kind == LocationKind::RecycleBin {
            return system_paths::open_recycle_bin().map_err(|_| RevealError::Failed);
        }
        let folder = Environment::current()
            .folder(kind)
            .ok_or(RevealError::Failed)?;
        locations::check_readable_dir(&folder).map_err(reveal_error)?;
        system_paths::explore_folder(&folder).map_err(|_| RevealError::Failed)
    })
    .await
    .map_err(|_| RevealError::Failed)?
}

fn reveal_error(err: ChainError) -> RevealError {
    match err {
        ChainError::NotFound => RevealError::NotFound,
        ChainError::AccessDenied => RevealError::AccessDenied,
        ChainError::Changed => RevealError::Changed,
        ChainError::Failed => RevealError::Failed,
    }
}

/// 중복 찾기를 시작하고 작업 번호를 돌려준다(F-DUP-1 ~ 5, v0.4). 진행·완료·취소는 `on_event` 채널로 온다.
/// 후보 고르기(디스크를 읽지 않음)는 잠금 안에서 하므로 메인 스레드를 피해 `async`로 둔다.
/// 파일 읽기는 전용 스레드 하나가 한다(HDD에서 번갈아 읽지 않도록, 측정 뒤 병렬화를 판단).
#[tauri::command]
pub async fn start_duplicates(
    scan_id: ScanId,
    min_size: MinSize,
    on_event: Channel<DupEvent>,
    service: State<'_, Arc<ScanService>>,
) -> Result<u64, DupError> {
    let reservation = service.reserve_duplicates(scan_id, min_size)?;
    let dup_id = reservation.dup_id;
    let worker_service = Arc::clone(service.inner());
    let spawned = std::thread::Builder::new()
        .name("bium-duplicates".into())
        .spawn(move || {
            service::run_duplicates_worker(&worker_service, reservation, |event| {
                let _ = on_event.send(event);
            });
        });
    if spawned.is_err() {
        service.abandon_duplicates(dup_id);
        return Err(DupError::SpawnFailed);
    }
    Ok(dup_id)
}

/// 진행 중인 중복 찾기에 취소 신호를 보낸다. 실제로 멈추면 `cancelled` 이벤트가 온다.
#[tauri::command]
pub fn cancel_duplicates(dup_id: u64, service: State<'_, Arc<ScanService>>) -> bool {
    service.cancel_duplicates(dup_id)
}

/// 중복 그룹 목록(낭비 용량 순).
#[tauri::command]
pub async fn get_duplicate_groups(
    dup_id: u64,
    offset: u32,
    limit: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<DupGroupPage, DupError> {
    service.duplicate_groups(dup_id, offset, limit)
}

/// 지금 화면(`scan_id`)이 이어 보일 중복 찾기 결과. 삭제를 반영한 뒤와 화면을 다시 그릴 때 부른다.
#[tauri::command]
pub fn get_duplicate_status(scan_id: ScanId, service: State<'_, Arc<ScanService>>) -> DupStatus {
    service.duplicate_status(scan_id)
}

/// 한 그룹의 파일 목록. 탐색기에서 보기는 기존 `reveal_item`에 파일의 항목 ID를 넘긴다.
#[tauri::command]
pub async fn get_duplicate_files(
    dup_id: u64,
    group: u32,
    offset: u32,
    limit: u32,
    service: State<'_, Arc<ScanService>>,
) -> Result<DupFilePage, DupError> {
    service.duplicate_files(dup_id, group, offset, limit)
}

/// 앱 로컬 데이터 폴더(`%LOCALAPPDATA%\<identifier>`). 삭제 기록과 설정이 여기 있다.
fn app_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_local_data_dir().ok()
}

/// 휴지통으로 보내기 전 준비(설계 2.1). 화면은 항목 ID만 보낸다. 고른 파일마다 보호 규칙·지금 상태를
/// 확인해 확인 창에 보여 줄 목록을 돌려주고, 실행할 계획 하나를 저장한다. 파일은 바꾸지 않는다.
#[tauri::command]
pub async fn delete_prepare(
    scan_id: ScanId,
    generation: u64,
    targets: Vec<Target>,
    app: AppHandle,
    service: State<'_, Arc<ScanService>>,
) -> Result<PlanView, DeleteError> {
    let dir = app_dir(&app).ok_or(DeleteError::CannotStart)?;
    let service = Arc::clone(service.inner());
    tauri::async_runtime::spawn_blocking(move || {
        service.prepare_delete(&dir, scan_id, generation, &targets)
    })
    .await
    .map_err(|_| DeleteError::CannotStart)?
}

/// 중복 그룹 하나의 정리 준비(v0.6 설계 2장). 화면은 중복 결과 번호와 남길 파일·지울 파일의 노드 ID만 보낸다.
/// 남길 파일을 쓸 수 없으면 계획을 저장하지 않는다(확인 창은 이유를 보인다). 파일은 바꾸지 않는다.
#[tauri::command]
pub async fn delete_prepare_duplicates(
    scan_id: ScanId,
    generation: u64,
    request: DupRequest,
    app: AppHandle,
    service: State<'_, Arc<ScanService>>,
) -> Result<PlanView, DeleteError> {
    let dir = app_dir(&app).ok_or(DeleteError::CannotStart)?;
    let service = Arc::clone(service.inner());
    tauri::async_runtime::spawn_blocking(move || {
        service.prepare_dup_delete(&dir, scan_id, generation, &request)
    })
    .await
    .map_err(|_| DeleteError::CannotStart)?
}

/// 준비한 계획을 실행한다(설계 2.2). 휴지통 이동은 전용 스레드에서 `delete::recycle::execute` 하나만 한다.
/// 진행·끝은 `on_event` 채널로 온다. 기록을 열지 못하면 아무것도 하지 않는다.
#[tauri::command]
pub async fn delete_execute(
    scan_id: ScanId,
    generation: u64,
    plan_id: u64,
    on_event: Channel<DeleteEvent>,
    app: AppHandle,
    service: State<'_, Arc<ScanService>>,
) -> Result<ExecStarted, DeleteError> {
    let dir = app_dir(&app).ok_or(DeleteError::CannotStart)?;
    // 실행 표가 슬롯을 쥔다. 아래 어느 길로 끝나든 표가 버려지면 슬롯이 풀린다.
    let ticket = service::begin_delete(service.inner(), scan_id, generation, plan_id)?;
    let total = ticket.total();
    // 기록 열기(복구 포함)와 보호 규칙 읽기는 디스크를 읽으므로 메인 스레드 밖에서 한다.
    let ((journal, ctx, recovered), ticket) = tauri::async_runtime::spawn_blocking(move || {
        service::open_for_delete(&dir, &ticket).map(|opened| (opened, ticket))
    })
    .await
    .map_err(|_| DeleteError::CannotStart)??;
    // COM을 이 스레드에서 초기화하므로 전용 스레드를 쓴다.
    std::thread::Builder::new()
        .name("bium-delete".into())
        .spawn(move || {
            service::run_delete_worker(ticket, ctx, journal, |event| {
                let _ = on_event.send(event);
            });
        })
        .map_err(|_| DeleteError::SpawnFailed)?;
    Ok(ExecStarted { total, recovered })
}

/// 삭제 중 남은 항목을 취소한다. 그 계획을 실행 중일 때만 된다. 지금 옮기고 있는 항목은 끝까지 간다.
#[tauri::command]
pub fn delete_cancel(plan_id: u64, service: State<'_, Arc<ScanService>>) -> bool {
    service.cancel_delete(plan_id)
}

/// 앱 시작 때 삭제 기록을 열어 지난 삭제 중 앱이 꺼졌던 항목을 확인한다(설계 6장).
#[tauri::command]
pub async fn get_delete_log_status(app: AppHandle) -> LogStatus {
    let Some(dir) = app_dir(&app) else {
        return LogStatus::Failed {
            recovered: 0,
            code: None,
        };
    };
    let service = app.state::<Arc<ScanService>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.startup_log_status(&dir))
        .await
        .unwrap_or(LogStatus::Failed {
            recovered: 0,
            code: None,
        })
}

/// 삭제 기록 파일을 탐색기에서 보여 준다. 경로는 여기서 정한다.
#[tauri::command]
pub async fn open_delete_log(app: AppHandle) -> Result<(), RevealError> {
    let dir = app_dir(&app).ok_or(RevealError::Failed)?;
    tauri::async_runtime::spawn_blocking(move || {
        let file = service::log_file(&dir);
        if !file.try_exists().unwrap_or(false) {
            return Err(RevealError::NotFound);
        }
        tauri_plugin_opener::reveal_item_in_dir(&file).map_err(|_| RevealError::Failed)
    })
    .await
    .map_err(|_| RevealError::Failed)?
}

/// 화면이 다시 뜰 때(새로고침 등) 실행 중인 스캔과 마지막 결과를 알아낸다.
#[tauri::command]
pub fn get_scan_status(service: State<'_, Arc<ScanService>>) -> ScanStatus {
    service.status()
}

/// 저장된 설정(테마, 언어)을 돌려준다. 화면이 첫 화면을 그리기 전에 부른다.
#[tauri::command]
pub fn get_settings(store: State<'_, SettingsStore>) -> Settings {
    store.get()
}

/// 설정을 저장한다. 값의 종류는 `Settings` 타입이 정하므로 모르는 값은 여기 오기 전에 거부된다.
#[tauri::command]
pub fn set_settings(settings: Settings, store: State<'_, SettingsStore>) -> Result<(), SaveError> {
    store.set(settings)
}

/// 설치된 프로그램 목록(v0.7 설계 2.1, F-UNI-1). 레지스트리 `Uninstall` 키 3곳을 읽기만 한다.
/// 부를 때마다 세대 번호가 바뀌고, 화면은 이후 요청에 그 세대와 행 ID만 보낸다.
#[tauri::command]
pub async fn programs_list(
    service: State<'_, Arc<ProgramService>>,
) -> Result<ProgramList, ProgramError> {
    let service = Arc::clone(service.inner());
    tauri::async_runtime::spawn_blocking(move || {
        service.list(
            &programs::registry::production_sources(),
            programs::self_dir().as_deref(),
            programs::plan::is_elevated(),
        )
    })
    .await
    .map_err(|_| ProgramError::Failed)
}

/// 제거 준비(v0.7 설계 2.3). 화면은 목록 세대와 행 ID만 보낸다. Rust가 키를 다시 읽어 실행 계획을 만들고
/// 일회용 토큰과 함께 보관한 뒤, 확인 창에 보일 내용(또는 설정 화면으로 넘기는 이유)을 돌려준다.
/// 아무것도 실행하지 않는다. 토큰은 이 창에만 쓸 수 있다.
#[tauri::command]
pub async fn programs_prepare(
    generation: u64,
    id: u32,
    window: tauri::WebviewWindow,
    service: State<'_, Arc<ProgramService>>,
) -> Result<Prepared, ProgramError> {
    let service = Arc::clone(service.inner());
    let label = window.label().to_string();
    tauri::async_runtime::spawn_blocking(move || {
        service.prepare(
            generation,
            id,
            &label,
            &programs::plan::SystemProbe,
            programs::self_dir().as_deref(),
            programs::plan::is_elevated(),
        )
    })
    .await
    .map_err(|_| ProgramError::Failed)?
}

/// Windows 설정의 "설치된 앱"을 연다(설계 U5). 고정된 주소이고 인수가 없다.
#[tauri::command]
pub async fn programs_open_settings() -> Result<(), ProgramError> {
    tauri::async_runtime::spawn_blocking(system_paths::open_installed_apps)
        .await
        .map_err(|_| ProgramError::Failed)?
        .map_err(|_| ProgramError::Failed)
}

/// 제거 실행을 시작했다. 결과는 채널의 `done`으로 온다.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStarted {
    job: String,
}

/// 확인 창에서 고른 제거 프로그램을 실행한다(v0.7 설계 2.3). 화면은 일회용 토큰만 보낸다. Rust가 보관한 계획을
/// 꺼내 키를 다시 읽고 계획을 다시 만들어 같은지 확인하고, `intent`를 디스크에 쓴 뒤에만 전용 스레드에서 실행한다.
/// 진행·결과는 `on_event` 채널로 온다.
#[tauri::command]
pub async fn programs_run(
    token: String,
    on_event: Channel<UninstallEvent>,
    window: tauri::WebviewWindow,
    app: AppHandle,
    service: State<'_, Arc<ProgramService>>,
) -> Result<RunStarted, RunError> {
    let dir = app_dir(&app).ok_or(RunError::Failed)?;
    let service = Arc::clone(service.inner());
    let label = window.label().to_string();
    // 표(Ticket)가 슬롯을 쥔다. 아래 어느 길로 끝나든 표가 버려지면 슬롯이 풀린다.
    let (ticket, journal) = tauri::async_runtime::spawn_blocking(move || {
        let ticket = job::begin(&service, &token, &label, programs::plan::is_elevated())?;
        let journal = job::prepare(
            &ticket,
            &dir,
            &programs::plan::SystemProbe,
            programs::self_dir().as_deref(),
            &service.sources(),
        )?;
        Ok::<_, RunError>((ticket, journal))
    })
    .await
    .map_err(|_| RunError::Failed)??;
    let id = ticket.job.clone();
    // 셸 실행은 STA COM 스레드를 권하므로 전용 스레드에서 한다. 기다리는 동안 이 스레드만 쓴다.
    std::thread::Builder::new()
        .name("bium-uninstall".into())
        .spawn(move || {
            job::run(ticket, journal, &programs::plan::SystemProbe, |event| {
                let _ = on_event.send(event);
            });
        })
        .map_err(|_| RunError::Failed)?;
    Ok(RunStarted { job: id })
}

/// 마지막 작업의 등록을 다시 보고 판정을 갱신한다(설계 3.2). 기록에 `observed`를 한 줄 더 쓴다.
#[tauri::command]
pub async fn programs_recheck(
    job_id: String,
    app: AppHandle,
    service: State<'_, Arc<ProgramService>>,
) -> Result<Outcome, RunError> {
    let dir = app_dir(&app).ok_or(RunError::Failed)?;
    let service = Arc::clone(service.inner());
    tauri::async_runtime::spawn_blocking(move || {
        job::recheck(
            &service,
            &job_id,
            &dir,
            &programs::plan::SystemProbe,
            &service.sources(),
        )
    })
    .await
    .map_err(|_| RunError::Failed)?
}

/// 제거 프로그램이 띄운 프로세스를 더 기다리지 않고 확인한다. 제거 프로그램은 끝내지 않는다.
#[tauri::command]
pub fn programs_stop_waiting(job_id: String, service: State<'_, Arc<ProgramService>>) -> bool {
    job::stop_waiting(&service, &job_id)
}

/// 앱 시작 때 제거 기록을 열어 지난 제거 중 앱이 꺼졌던 작업에 "중단됨"을 붙인다(설계 4장).
#[tauri::command]
pub async fn programs_log_status(
    app: AppHandle,
    service: State<'_, Arc<ProgramService>>,
) -> Result<UninstallLogStatus, ()> {
    let Some(dir) = app_dir(&app) else {
        return Ok(UninstallLogStatus::Failed);
    };
    let service = Arc::clone(service.inner());
    Ok(tauri::async_runtime::spawn_blocking(move || {
        job::log_status(&service, &dir, &programs::registry::production_sources())
    })
    .await
    .unwrap_or(UninstallLogStatus::Failed))
}

/// 실행·다시 확인이 기록을 열며 "중단됨"을 붙였지만 아직 알리지 않은 수를 가져간다(그 명령이 실패했어도).
#[tauri::command]
pub fn programs_take_recovered(service: State<'_, Arc<ProgramService>>) -> usize {
    service.take_recovered()
}

/// 업데이트 설치 전에 제거 슬롯을 잡는다(설계 U7). 제거 중이면 `false`: 화면은 끝날 때까지 기다린다.
#[tauri::command]
pub fn programs_reserve_update(service: State<'_, Arc<ProgramService>>) -> bool {
    service.reserve_update()
}

/// 업데이트 설치가 실패했을 때 잡은 슬롯을 놓는다.
#[tauri::command]
pub fn programs_release_update(service: State<'_, Arc<ProgramService>>) {
    service.release_update();
}

/// 제거 기록(v0.8 설계 R1·R2): 작업마다 잔여물을 찾을 수 있는지와 함께 돌려준다. 기록을 읽기만 한다
/// (폴더·잠금 파일을 만들지 않고, 끊긴 꼬리를 고치지 않는다).
#[tauri::command]
pub async fn residue_jobs(app: AppHandle) -> Result<programs::history::History, ()> {
    let dir = app_dir(&app).ok_or(())?;
    tauri::async_runtime::spawn_blocking(move || {
        let sid = crate::delete::sync::current_sid();
        programs::history::read(&dir, sid.as_deref())
    })
    .await
    .map_err(|_| ())
}

/// 제거 기록 파일을 탐색기에서 보여 준다. 경로는 여기서 정한다.
#[tauri::command]
pub async fn programs_open_log(app: AppHandle) -> Result<(), RevealError> {
    let dir = app_dir(&app).ok_or(RevealError::Failed)?;
    tauri::async_runtime::spawn_blocking(move || {
        let file = dir.join(programs::journal::LOG_FILE);
        if !file.try_exists().unwrap_or(false) {
            return Err(RevealError::NotFound);
        }
        tauri_plugin_opener::reveal_item_in_dir(&file).map_err(|_| RevealError::Failed)
    })
    .await
    .map_err(|_| RevealError::Failed)?
}
