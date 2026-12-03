//! Trạng thái ứng dụng và vòng đời một lần làm bài: bắt đầu -> mở cửa sổ thi -> theo dõi -> kết thúc.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::api::{ApiClient, ApiError};
use agent_core::event::{EventDraft, EventSink};
use agent_core::ide::{IdeLauncher, ManagedIdeHandle};
use agent_core::queue::EventQueue;
use agent_core::session::{ExamSession, HeartbeatState, SessionOptions};
use agent_core::uploader::LinkState;
use proto::{event_type, AttemptStatus, IdeConfig, IdePolicy, StartAttemptRequest, WindowMode};
use serde::Serialize;
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Emitter, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::domains::{control_action, navigation_allowed};

pub const MAIN_LABEL: &str = "main";
pub const EXAM_LABEL: &str = "exam";
const TOOLBAR_JS: &str = include_str!("toolbar.js");

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInfo {
    pub username: String,
    pub fullname: Option<String>,
}

/// Thông tin đọc được không cần await (dùng trong xử lý sự kiện cửa sổ, vốn là hàm đồng bộ).
#[derive(Clone)]
pub struct LiveInfo {
    pub sink: EventSink,
    pub window_mode: WindowMode,
    pub ide_allowed: bool,
}

pub struct Running {
    session: ExamSession,
    ide_config: IdeConfig,
    ide: Option<ManagedIdeHandle>,
    status_task: JoinHandle<()>,
}

pub struct AppState {
    pub api: ApiClient,
    pub queue: Arc<EventQueue>,
    pub data_dir: PathBuf,
    pub device_id: String,
    pub server_url: String,
    pub user: Mutex<Option<UserInfo>>,
    pub running: tokio::sync::Mutex<Option<Running>>,
    pub live: Mutex<Option<LiveInfo>>,
    finishing: AtomicBool,
    exam_minimized: AtomicBool,
    ide_starting: AtomicBool,
}

impl AppState {
    pub fn new(data_dir: PathBuf, server_url: String) -> anyhow_like::Result<Self> {
        let api = ApiClient::new(&server_url, concat!("ExamClient/", env!("CARGO_PKG_VERSION")))
            .map_err(|e| e.to_string())?;
        let queue = Arc::new(EventQueue::open(&data_dir.join("queue.db")).map_err(|e| e.to_string())?);
        Ok(Self {
            api,
            queue,
            device_id: device_id(&data_dir),
            data_dir,
            server_url,
            user: Mutex::new(None),
            running: tokio::sync::Mutex::new(None),
            live: Mutex::new(None),
            finishing: AtomicBool::new(false),
            exam_minimized: AtomicBool::new(false),
            ide_starting: AtomicBool::new(false),
        })
    }

    pub fn live(&self) -> Option<LiveInfo> {
        self.live.lock().ok().and_then(|g| g.clone())
    }

    pub fn in_exam(&self) -> bool {
        self.live().is_some()
    }
}

/// Lỗi trả về giao diện là chuỗi tiếng Việt.
pub mod anyhow_like {
    pub type Result<T> = std::result::Result<T, String>;
}

/// Mã máy ngẫu nhiên, lưu lại để nhận ra cùng một máy giữa các lần mở ứng dụng.
fn device_id(data_dir: &std::path::Path) -> String {
    let file = data_dir.join("device_id");
    if let Ok(id) = std::fs::read_to_string(&file) {
        if !id.trim().is_empty() {
            return id.trim().to_string();
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let _ = std::fs::write(&file, &id);
    id
}

/// Diễn giải lỗi API cho sinh viên.
pub fn user_message(err: &ApiError) -> String {
    match err {
        ApiError::Network(_) => "Không kết nối được máy chủ, kiểm tra mạng rồi thử lại".into(),
        ApiError::Unauthorized { message, .. } | ApiError::Rejected { message, .. } if !message.is_empty() => {
            message.clone()
        }
        ApiError::Unauthorized { .. } => "Phiên đăng nhập đã hết hạn, vui lòng đăng nhập lại".into(),
        ApiError::Server { .. } => "Máy chủ đang gặp sự cố, vui lòng thử lại sau".into(),
        other => other.to_string(),
    }
}

// ==================== Bắt đầu ====================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedInfo {
    pub attempt_id: i64,
    pub window_mode: WindowMode,
    pub ide_allowed: bool,
}

pub async fn start_exam(app: &AppHandle, exam_session_id: i64) -> anyhow_like::Result<StartedInfo> {
    let state = app.state::<AppState>();
    let mut running = state.running.lock().await;
    if running.is_some() {
        return Err("Đang có bài thi mở".into());
    }

    let attempt = state
        .api
        .start_attempt(&StartAttemptRequest {
            exam_session_id,
            device_id: Some(state.device_id.clone()),
            client_version: Some(env!("CARGO_PKG_VERSION").into()),
        })
        .await
        .map_err(|e| user_message(&e))?;

    let attempt_id = attempt.attempt_id;
    let token = attempt.exam_token.clone();
    let username = state.user.lock().expect("user lock").as_ref().map(|u| u.username.clone()).unwrap_or_default();
    let exam_url = attempt.exam_url.clone();
    let allowed = attempt.allowed_domains.clone();
    let mode = attempt.window_mode;
    let ide_config = attempt.ide.clone();
    let ide_allowed = ide_config.policy == IdePolicy::VscodeOptional;

    let session = ExamSession::start(state.api.clone(), state.queue.clone(), attempt, SessionOptions::default());
    let sink = session.sink();
    *state.live.lock().expect("live lock") = Some(LiveInfo { sink: sink.clone(), window_mode: mode, ide_allowed });
    state.exam_minimized.store(false, Ordering::SeqCst);

    if let Err(e) = open_exam_window(app, &exam_url, allowed, token, username, mode, sink) {
        tracing::error!("không mở được cửa sổ thi: {e}");
        *state.live.lock().expect("live lock") = None;
        session.end("CLIENT_ERROR", Duration::from_secs(5)).await;
        return Err(format!("Không mở được trang thi: {e}"));
    }

    let status_task = tokio::spawn(status_loop(app.clone(), attempt_id, session.upload_state(), session.heartbeat_state()));
    *running = Some(Running { session, ide_config, ide: None, status_task });

    if let Some(main) = app.get_webview_window(MAIN_LABEL) {
        let _ = main.minimize();
    }
    Ok(StartedInfo { attempt_id, window_mode: mode, ide_allowed })
}

fn open_exam_window(
    app: &AppHandle,
    exam_url: &str,
    allowed: Vec<String>,
    token: String,
    username: String,
    mode: WindowMode,
    sink: EventSink,
) -> Result<WebviewWindow, String> {
    let target: Url = exam_url.parse().map_err(|e| format!("URL trang thi không hợp lệ: {e}"))?;

    let nav_app = app.clone();
    let nav_allowed = allowed.clone();
    let nav_sink = sink.clone();
    let new_app = app.clone();
    let new_allowed = allowed.clone();
    let new_sink = sink;

    // Mở trang trống trước, gắn bộ chèn header xong mới điều hướng tới trang thi,
    // để ngay request đầu tiên cũng có X-App-Token.
    let builder = WebviewWindowBuilder::new(app, EXAM_LABEL, WebviewUrl::External("about:blank".parse().unwrap()))
        .title("Bài thi - Checking AI PTIT")
        .incognito(true)
        .initialization_script(TOOLBAR_JS)
        // Trang thi (aicode) kiểm tra window.isApp hoặc user-agent để mở nút "Bắt đầu làm bài" (xem marker.rs).
        .initialization_script("window.isApp = true;")
        .on_navigation(move |url| {
            if let Some(action) = control_action(url) {
                let app = nav_app.clone();
                tauri::async_runtime::spawn(async move { handle_control(&app, &action).await });
                return false;
            }
            if navigation_allowed(url, &nav_allowed) {
                return true;
            }
            nav_sink.emit(blocked_event(url));
            false
        })
        .on_new_window(move |url, _features| {
            // Không mở cửa sổ mới: link hợp lệ mở ngay trong cửa sổ thi, link ngoài bị chặn.
            if navigation_allowed(&url, &new_allowed) {
                if let Some(w) = new_app.get_webview_window(EXAM_LABEL) {
                    let _ = w.navigate(url);
                }
            } else {
                new_sink.emit(blocked_event(&url));
            }
            NewWindowResponse::Deny
        });

    // macOS: WKWebView không sửa được header của request, gắn bằng script và đặt user-agent ngay khi tạo.
    #[cfg(target_os = "macos")]
    let builder = builder
        .user_agent(&crate::marker::user_agent_with_marker(crate::marker::MACOS_WEBKIT_USER_AGENT))
        .initialization_script_for_all_frames(crate::marker::exam_headers_script(&token, &username, &allowed));

    let builder = match mode {
        WindowMode::Maximized => builder.maximized(true).inner_size(1280.0, 800.0),
        // Mặc định (kể cả giá trị lạ từ server) là chế độ khoá chặt nhất.
        _ => builder.fullscreen(true).decorations(false).always_on_top(true),
    };
    let window = builder.build().map_err(|e| e.to_string())?;

    #[cfg(windows)]
    {
        crate::webview2::install_exam_headers(&window, token, username, allowed).map_err(|e| e.to_string())?;
        window.navigate(target).map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        let with_headers = crate::domains::url_allowed(&target, &allowed);
        crate::wkwebview::load_exam_page(&window, &target, token, username, with_headers).map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (token, username, allowed);
        window.navigate(target).map_err(|e| e.to_string())?;
    }
    let _ = window.set_focus();
    Ok(window)
}

fn blocked_event(url: &Url) -> EventDraft {
    let shown: String = url.as_str().chars().take(300).collect();
    EventDraft::new(event_type::NAVIGATION_BLOCKED).app("ExamClient").title(format!("Chặn truy cập {shown}"))
}

async fn handle_control(app: &AppHandle, action: &str) {
    match action {
        // Trang thi chỉ được *yêu cầu* thoát; việc kết thúc do sinh viên xác nhận ở cửa sổ ứng dụng.
        "exit-request" => show_exit_confirm(app),
        "open-ide" => {
            if let Err(e) = open_ide(app).await {
                toolbar_message(app, &e);
                notice(app, &e);
            }
        }
        other => tracing::warn!("lệnh lạ từ thanh công cụ: {other}"),
    }
}

// ==================== Trạng thái ====================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusPayload {
    pub attempt_id: i64,
    /// Online | Offline | AuthExpired | Unknown
    pub link: &'static str,
    pub pending: u64,
    pub ide_allowed: bool,
    pub ide_running: bool,
}

fn combined_link(upload: LinkState, heartbeat: HeartbeatState) -> &'static str {
    if upload == LinkState::AuthExpired || heartbeat == HeartbeatState::AuthExpired {
        "AuthExpired"
    } else if upload == LinkState::Offline || heartbeat == HeartbeatState::Failing {
        "Offline"
    } else if upload == LinkState::Online || matches!(heartbeat, HeartbeatState::Ok(_)) {
        "Online"
    } else {
        "Unknown"
    }
}

async fn status_loop(
    app: AppHandle,
    attempt_id: i64,
    mut upload: watch::Receiver<LinkState>,
    mut heartbeat: watch::Receiver<HeartbeatState>,
) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let mut auth_notified = false;
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            r = upload.changed() => if r.is_err() { break },
            r = heartbeat.changed() => if r.is_err() { break },
        }
        let hb = *heartbeat.borrow();
        if hb == HeartbeatState::Ok(AttemptStatus::Ended) {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = finish_exam(&app, "SERVER_ENDED").await;
            });
            break;
        }
        let link = combined_link(*upload.borrow(), hb);
        if link == "AuthExpired" {
            if !auth_notified {
                auth_notified = true;
                show_relogin(&app);
            }
        } else {
            auth_notified = false;
        }

        let state = app.state::<AppState>();
        let ide_allowed = state.live().is_some_and(|l| l.ide_allowed);
        let ide_running = match state.running.try_lock() {
            Ok(guard) => guard.as_ref().and_then(|r| r.ide.as_ref()).is_some_and(|i| i.is_running()),
            Err(_) => false,
        };
        let payload = StatusPayload {
            attempt_id,
            link,
            pending: state.queue.pending_count(attempt_id).unwrap_or(0),
            ide_allowed,
            ide_running,
        };
        let _ = app.emit("exam-status", &payload);
        if let Some(w) = app.get_webview_window(EXAM_LABEL) {
            let js = serde_json::json!({
                "link": payload.link,
                "pending": payload.pending,
                "ideAllowed": payload.ide_allowed,
                "ideRunning": payload.ide_running,
            });
            let _ = w.eval(format!("window.__examClient&&window.__examClient.status({js})"));
        }
    }
}

fn toolbar_message(app: &AppHandle, message: &str) {
    if let Some(w) = app.get_webview_window(EXAM_LABEL) {
        let js = serde_json::json!({ "message": message });
        let _ = w.eval(format!("window.__examClient&&window.__examClient.status({js})"));
    }
}

fn notice(app: &AppHandle, message: &str) {
    let _ = app.emit("notice", message);
}

/// Đưa cửa sổ ứng dụng lên trên cửa sổ thi (kể cả khi cửa sổ thi đang toàn màn hình, luôn trên cùng).
fn bring_main_to_front(app: &AppHandle) {
    if let Some(exam) = app.get_webview_window(EXAM_LABEL) {
        let _ = exam.set_always_on_top(false);
    }
    if let Some(main) = app.get_webview_window(MAIN_LABEL) {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_always_on_top(true);
        let _ = main.set_focus();
    }
}

/// Token hết hạn: sinh viên nhập lại mật khẩu ở cửa sổ ứng dụng.
fn show_relogin(app: &AppHandle) {
    bring_main_to_front(app);
    let _ = app.emit("auth-expired", ());
}

/// Nút Thoát trên trang thi hoặc Alt+F4: hỏi xác nhận ở cửa sổ ứng dụng.
pub fn show_exit_confirm(app: &AppHandle) {
    bring_main_to_front(app);
    let _ = app.emit("confirm-exit", ());
}

pub async fn relogin(app: &AppHandle, password: &str) -> anyhow_like::Result<()> {
    let state = app.state::<AppState>();
    let username = state.user.lock().expect("user lock").as_ref().map(|u| u.username.clone()).ok_or("Chưa đăng nhập")?;
    let login = state.api.login(&username, password).await.map_err(|e| user_message(&e))?;
    state.api.set_token(login.access_token);
    if let Some(r) = state.running.lock().await.as_ref() {
        r.session.token_refreshed();
    }
    focus_exam(app);
    Ok(())
}

pub fn focus_exam(app: &AppHandle) {
    let state = app.state::<AppState>();
    let fullscreen = state.live().is_some_and(|l| l.window_mode != WindowMode::Maximized);
    if let Some(main) = app.get_webview_window(MAIN_LABEL) {
        let _ = main.set_always_on_top(false);
    }
    if let Some(exam) = app.get_webview_window(EXAM_LABEL) {
        let _ = exam.set_always_on_top(fullscreen);
        let _ = exam.unminimize();
        let _ = exam.set_focus();
    }
}

// ==================== VS Code sạch ====================

pub async fn open_ide(app: &AppHandle) -> anyhow_like::Result<()> {
    let state = app.state::<AppState>();
    if state.ide_starting.swap(true, Ordering::SeqCst) {
        return Err("VS Code đang được chuẩn bị".into());
    }
    let result = open_ide_inner(app).await;
    state.ide_starting.store(false, Ordering::SeqCst);
    result
}

async fn open_ide_inner(app: &AppHandle) -> anyhow_like::Result<()> {
    let state = app.state::<AppState>();
    // Lấy những gì cần rồi nhả khoá: tải và cài extension có thể mất vài phút.
    let (attempt_id, config, sink, shared) = {
        let running = state.running.lock().await;
        let r = running.as_ref().ok_or("Chưa bắt đầu làm bài")?;
        if r.ide.as_ref().is_some_and(|i| i.is_running()) {
            return Err("VS Code của bài thi đang mở".into());
        }
        if r.ide_config.policy != IdePolicy::VscodeOptional {
            return Err("Ca thi này không cho phép dùng VS Code".into());
        }
        (r.session.attempt().attempt_id, r.ide_config.clone(), r.session.sink(), r.session.managed_ide())
    };
    let workspace = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("BaiThi")
        .join(attempt_id.to_string());
    toolbar_message(app, "Đang chuẩn bị VS Code...");
    let launcher = IdeLauncher::new(state.api.clone(), attempt_id, config, &state.data_dir, workspace, sink, shared)
        .map_err(|e| e.to_string())?;
    let handle = launcher.launch().await.map_err(|e| {
        tracing::error!(attempt_id, "không mở được VS Code: {e}");
        format!("Không mở được VS Code: {e}")
    })?;
    toolbar_message(app, "");

    let mut running = state.running.lock().await;
    match running.as_mut() {
        Some(r) if r.session.attempt().attempt_id == attempt_id => r.ide = Some(handle),
        // Bài thi đã kết thúc trong lúc đang mở VS Code: đóng luôn.
        _ => handle.shutdown().await,
    }
    Ok(())
}

// ==================== Kết thúc ====================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EndPayload {
    pub reason: String,
    /// Số sự kiện chưa gửi được; lần mở ứng dụng sau sẽ gửi bù.
    pub pending_left: u64,
    pub ended_on_server: bool,
}

pub async fn finish_exam(app: &AppHandle, reason: &str) -> anyhow_like::Result<EndPayload> {
    let state = app.state::<AppState>();
    if state.finishing.swap(true, Ordering::SeqCst) {
        return Err("Đang kết thúc bài thi".into());
    }
    let taken = state.running.lock().await.take();
    *state.live.lock().expect("live lock") = None;

    let payload = match taken {
        Some(r) => {
            r.status_task.abort();
            if let Some(w) = app.get_webview_window(EXAM_LABEL) {
                let _ = w.destroy();
            }
            if let Some(ide) = r.ide {
                ide.shutdown().await;
            }
            let report = r.session.end(reason, Duration::from_secs(10)).await;
            EndPayload { reason: reason.into(), pending_left: report.pending_left, ended_on_server: report.ended_on_server }
        }
        None => EndPayload { reason: reason.into(), pending_left: 0, ended_on_server: false },
    };

    if let Some(main) = app.get_webview_window(MAIN_LABEL) {
        let _ = main.set_always_on_top(false);
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
    let _ = app.emit("exam-ended", &payload);
    state.finishing.store(false, Ordering::SeqCst);
    Ok(payload)
}

// ==================== Sự kiện cửa sổ ====================

pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    let state = app.state::<AppState>();
    let live = state.live();

    match (window.label(), event) {
        (MAIN_LABEL, WindowEvent::CloseRequested { api, .. }) if live.is_some() => {
            api.prevent_close();
            notice(app, "Đang làm bài: dùng nút Thoát để kết thúc bài thi");
            focus_exam(app);
        }
        (EXAM_LABEL, WindowEvent::CloseRequested { api, .. }) => {
            // Alt+F4 / nút đóng: hỏi xác nhận thay vì đóng ngay.
            api.prevent_close();
            show_exit_confirm(app);
        }
        (EXAM_LABEL, WindowEvent::Focused(false)) => {
            if let Some(l) = live.filter(|_| !state.finishing.load(Ordering::SeqCst)) {
                l.sink.emit(EventDraft::new(event_type::EXAM_BLUR).app("ExamClient").title("Rời khỏi cửa sổ thi"));
            }
        }
        (EXAM_LABEL, WindowEvent::Resized(_)) => {
            let Some(l) = live else { return };
            let minimized = window.is_minimized().unwrap_or(false);
            let was_minimized = state.exam_minimized.swap(minimized, Ordering::SeqCst);
            let lockdown = l.window_mode != WindowMode::Maximized;
            if minimized && !was_minimized {
                l.sink.emit(EventDraft::new(event_type::WINDOW_SHRINK).app("ExamClient").title("Thu nhỏ cửa sổ thi"));
                if lockdown {
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            } else if lockdown && !minimized && !window.is_fullscreen().unwrap_or(true) {
                l.sink.emit(EventDraft::new(event_type::WINDOW_SHRINK).app("ExamClient").title("Thoát chế độ toàn màn hình"));
                let _ = window.set_fullscreen(true);
            }
        }
        _ => {}
    }
}
