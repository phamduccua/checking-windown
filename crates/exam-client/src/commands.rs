//! Lệnh giao diện gọi được (chỉ cửa sổ main, xem capabilities/main.json). Chỉ nhận input và gọi `exam`.

use std::sync::Arc;

use agent_core::uploader::{Uploader, UploaderConfig};
use proto::StudentExam;
use serde::Serialize;
use tauri::{AppHandle, State, Webview};

use crate::exam::{self, anyhow_like::Result, user_message, AppState, EndPayload, StartedInfo, UserInfo, MAIN_LABEL};

/// Phòng thủ thêm: dù cấu hình quyền sai, lệnh cũng chỉ chạy khi gọi từ cửa sổ main.
fn require_main(webview: &Webview) -> Result<()> {
    if webview.label() == MAIN_LABEL {
        Ok(())
    } else {
        Err("Không được phép".into())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    version: &'static str,
    server_url: String,
    full_monitoring: bool,
    vscode_installed: bool,
    user: Option<UserInfo>,
    in_exam: bool,
}

#[tauri::command]
pub fn app_info(webview: Webview, state: State<'_, AppState>) -> Result<AppInfo> {
    require_main(&webview)?;
    Ok(AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        server_url: state.server_url.clone(),
        full_monitoring: agent_core::platform::FULL_MONITORING_SUPPORTED,
        vscode_installed: agent_core::ide::find_vscode().is_some(),
        user: state.user.lock().expect("user lock").clone(),
        in_exam: state.in_exam(),
    })
}

#[tauri::command]
pub async fn login(webview: Webview, state: State<'_, AppState>, username: String, password: String) -> Result<UserInfo> {
    require_main(&webview)?;
    let username = username.trim().to_string();
    if username.is_empty() || password.is_empty() {
        return Err("Vui lòng nhập đầy đủ tên đăng nhập và mật khẩu".into());
    }
    let resp = state.api.login(&username, &password).await.map_err(|e| user_message(&e))?;
    state.api.set_token(resp.access_token);
    let user = UserInfo { username: resp.username, fullname: resp.fullname };
    *state.user.lock().expect("user lock") = Some(user.clone());

    // Gửi bù sự kiện còn sót từ lần chạy trước (vd máy tắt đột ngột khi đang thi).
    let (api, queue) = (state.api.clone(), Arc::clone(&state.queue));
    tauri::async_runtime::spawn(async move {
        Uploader::new(api, queue, UploaderConfig::default()).flush_once().await;
    });
    Ok(user)
}

#[tauri::command]
pub fn logout(webview: Webview, state: State<'_, AppState>) -> Result<()> {
    require_main(&webview)?;
    if state.in_exam() {
        return Err("Đang làm bài, hãy thoát bài thi trước".into());
    }
    state.api.clear_token();
    *state.user.lock().expect("user lock") = None;
    Ok(())
}

#[tauri::command]
pub async fn list_exams(webview: Webview, state: State<'_, AppState>) -> Result<Vec<StudentExam>> {
    require_main(&webview)?;
    state.api.my_exams().await.map_err(|e| user_message(&e))
}

#[tauri::command]
pub async fn start_exam(webview: Webview, app: AppHandle, exam_id: i64) -> Result<StartedInfo> {
    require_main(&webview)?;
    exam::start_exam(&app, exam_id).await
}

#[tauri::command]
pub async fn relogin(webview: Webview, app: AppHandle, password: String) -> Result<()> {
    require_main(&webview)?;
    exam::relogin(&app, &password).await
}

#[tauri::command]
pub async fn exit_exam(webview: Webview, app: AppHandle) -> Result<EndPayload> {
    require_main(&webview)?;
    exam::finish_exam(&app, "CLIENT_EXIT").await
}

#[tauri::command]
pub fn focus_exam(webview: Webview, app: AppHandle) -> Result<()> {
    require_main(&webview)?;
    exam::focus_exam(&app);
    Ok(())
}

#[tauri::command]
pub async fn open_ide(webview: Webview, app: AppHandle) -> Result<()> {
    require_main(&webview)?;
    exam::open_ide(&app).await
}
