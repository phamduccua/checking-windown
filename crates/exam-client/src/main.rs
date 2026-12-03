// Bản release không mở cửa sổ console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod domains;
mod exam;
mod marker;
#[cfg(windows)]
mod webview2;
#[cfg(target_os = "macos")]
mod wkwebview;

use tauri::{Manager, RunEvent};

use crate::exam::{AppState, EXAM_LABEL, MAIN_LABEL};

/// Có thể đổi khi chạy thử bằng biến môi trường EXAM_SERVER_URL.
const DEFAULT_SERVER_URL: &str = "https://ailogs.ptit.edu.vn/be-logs";

fn init_logging(data_dir: &std::path::Path) {
    let log_dir = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,agent_core=info,exam_client=info".into());
    match std::fs::OpenOptions::new().create(true).append(true).open(log_dir.join("exam-client.log")) {
        Ok(file) => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .init(),
        Err(_) => tracing_subscriber::fmt().with_env_filter(filter).init(),
    }
}

fn main() {
    let app = tauri::Builder::default()
        // Chỉ cho chạy một bản; mở lần hai thì đưa cửa sổ đang dùng lên trước.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let label = if app.state::<AppState>().in_exam() { EXAM_LABEL } else { MAIN_LABEL };
            if let Some(w) = app.get_webview_window(label) {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .setup(|app| {
            let data_dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            init_logging(&data_dir);
            let server_url = std::env::var("EXAM_SERVER_URL").unwrap_or_else(|_| DEFAULT_SERVER_URL.to_string());
            tracing::info!(version = env!("CARGO_PKG_VERSION"), %server_url, "khởi động");
            let state = AppState::new(data_dir, server_url)?;
            app.manage(state);
            Ok(())
        })
        .on_window_event(exam::on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::login,
            commands::logout,
            commands::list_exams,
            commands::start_exam,
            commands::relogin,
            commands::exit_exam,
            commands::focus_exam,
            commands::open_ide,
        ])
        .build(tauri::generate_context!())
        .expect("không khởi tạo được ứng dụng");

    app.run(|app, event| {
        // Không cho thoát ứng dụng khi đang làm bài (phải bấm Thoát để gửi bù log và báo kết thúc).
        if let RunEvent::ExitRequested { api, .. } = event {
            if app.state::<AppState>().in_exam() {
                api.prevent_exit();
            }
        }
    });
}
