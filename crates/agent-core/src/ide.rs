//! Mở VS Code "sạch" cho ca thi cho phép (IdePolicy::VscodeOptional):
//! thư mục dữ liệu và extension riêng cho từng lần làm bài, chỉ cài extension được phép (tải từ server,
//! kiểm tra SHA-256), tắt các tính năng AI có sẵn bằng settings.json, theo dõi extension bị cài thêm.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use notify::{RecursiveMode, Watcher};
use proto::{event_type, IdeConfig, IdePolicy};
use tokio::process::Command;

use crate::api::{ApiClient, ApiError};
use crate::event::{EventDraft, EventSink};
use crate::guard::{extension_id_from_dir_name, ManagedIdeInfo, VSCODE_APP};
use crate::monitor::SharedManagedIde;

/// Cài đặt cho VS Code sạch. Một số khoá chỉ có ở VS Code đời mới; khoá không tồn tại sẽ bị bỏ qua.
/// Cần kiểm chứng trên đúng phiên bản VS Code của phòng máy (P0), vì Copilot Chat đã nằm trong lõi VS Code.
const CLEAN_SETTINGS: &str = r#"{
    "chat.disableAIFeatures": true,
    "chat.commandCenter.enabled": false,
    "github.copilot.enable": { "*": false },
    "extensions.autoUpdate": false,
    "extensions.autoCheckUpdates": false,
    "extensions.ignoreRecommendations": true,
    "settingsSync.ignoredExtensions": ["*"],
    "update.mode": "none",
    "telemetry.telemetryLevel": "off",
    "workbench.startupEditor": "none",
    "workbench.enableExperiments": false,
    "security.workspace.trust.enabled": false
}
"#;

#[derive(Debug, thiserror::Error)]
pub enum IdeError {
    #[error("ca thi không cho phép dùng VS Code")]
    NotAllowed,
    #[error("không tìm thấy VS Code trên máy")]
    NotInstalled,
    #[error("không tải được extension {id}: {source}")]
    Download { id: String, source: ApiError },
    #[error("cài extension {id} thất bại: {detail}")]
    Install { id: String, detail: String },
    #[error("lỗi file: {0}")]
    Io(#[from] std::io::Error),
}

/// Tìm file chạy của VS Code.
/// - Windows `Code.exe`: cài theo người dùng, cài cho cả máy, hoặc theo `code.cmd` trong PATH.
/// - macOS `Visual Studio Code.app/Contents/MacOS/Electron` (bản cũ tên `Code`): trong `/Applications`,
///   `~/Applications`, hoặc theo lệnh `code` trong PATH (symlink tới `Contents/Resources/app/bin/code`).
#[cfg(not(target_os = "macos"))]
pub fn find_vscode() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("Programs").join("Microsoft VS Code").join("Code.exe"));
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(pf) = std::env::var_os(var) {
            candidates.push(PathBuf::from(pf).join("Microsoft VS Code").join("Code.exe"));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.join("code.cmd").is_file() {
                // ...\Microsoft VS Code\bin\code.cmd -> ...\Microsoft VS Code\Code.exe
                if let Some(root) = dir.parent() {
                    candidates.push(root.join("Code.exe"));
                }
            }
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(target_os = "macos")]
pub fn find_vscode() -> Option<PathBuf> {
    let mut bundles = vec![PathBuf::from("/Applications/Visual Studio Code.app")];
    if let Some(home) = std::env::var_os("HOME") {
        bundles.push(PathBuf::from(home).join("Applications").join("Visual Studio Code.app"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            // .../Visual Studio Code.app/Contents/Resources/app/bin/code -> .../Visual Studio Code.app
            if let Ok(real) = std::fs::canonicalize(dir.join("code")) {
                if let Some(bundle) = real.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")) {
                    bundles.push(bundle.to_path_buf());
                }
            }
        }
    }
    bundles
        .iter()
        .flat_map(|b| ["Electron", "Code"].map(|exe| b.join("Contents").join("MacOS").join(exe)))
        .find(|p| p.is_file())
}

/// Tìm `cli.js` của VS Code (dùng để cài extension từ dòng lệnh).
/// VS Code bản mới cài vào thư mục con theo phiên bản (`<cài đặt>\69047191fc\resources\app\out\cli.js`),
/// bản cũ để thẳng `<cài đặt>\resources\app\out\cli.js`. Ưu tiên đường dẫn ghi trong `bin\code.cmd`
/// vì đó chính là cách VS Code tự gọi CLI. macOS: `<gói .app>/Contents/Resources/app/out/cli.js`.
pub fn find_cli_js(code_exe: &Path) -> Option<PathBuf> {
    let root = code_exe.parent()?;

    // macOS: file chạy ở Contents/MacOS, cli.js ở Contents/Resources.
    if root.file_name().is_some_and(|n| n == "MacOS") {
        let mac = root.parent()?.join("Resources").join("app").join("out").join("cli.js");
        if mac.is_file() {
            return Some(mac);
        }
    }

    if let Ok(cmd) = std::fs::read_to_string(root.join("bin").join("code.cmd")) {
        // Dòng dạng: "%~dp0..\Code.exe" "%~dp0..\69047191fc\resources\app\out\cli.js" %*
        for part in cmd.split('"') {
            let lower = part.to_ascii_lowercase();
            if lower.ends_with("cli.js") {
                if let Some(rel) = part.strip_prefix("%~dp0..\\").or_else(|| part.strip_prefix("%~dp0../")) {
                    let candidate = root.join(rel.replace('\\', std::path::MAIN_SEPARATOR_STR));
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }

    let legacy = root.join("resources").join("app").join("out").join("cli.js");
    if legacy.is_file() {
        return Some(legacy);
    }

    // Dự phòng: thư mục con theo phiên bản, lấy bản sửa đổi gần nhất.
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path().join("resources").join("app").join("out").join("cli.js"))
        .filter(|p| p.is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

pub struct IdeLauncher {
    api: ApiClient,
    attempt_id: i64,
    config: IdeConfig,
    code_exe: PathBuf,
    root: PathBuf,
    workspace: PathBuf,
    sink: EventSink,
    shared: SharedManagedIde,
}

impl IdeLauncher {
    /// `data_dir`: thư mục dữ liệu của ứng dụng; `workspace`: thư mục bài làm (giữ lại sau khi thi).
    pub fn new(
        api: ApiClient,
        attempt_id: i64,
        config: IdeConfig,
        data_dir: &Path,
        workspace: PathBuf,
        sink: EventSink,
        shared: SharedManagedIde,
    ) -> Result<Self, IdeError> {
        if config.policy != IdePolicy::VscodeOptional {
            return Err(IdeError::NotAllowed);
        }
        let code_exe = find_vscode().ok_or(IdeError::NotInstalled)?;
        Ok(Self {
            api,
            attempt_id,
            config,
            code_exe,
            root: data_dir.join("ide").join(attempt_id.to_string()),
            workspace,
            sink,
            shared,
        })
    }

    fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    fn ext_dir(&self) -> PathBuf {
        self.root.join("ext")
    }

    /// Tạo thư mục, ghi settings.json, tải và cài extension được phép. Gọi lại nhiều lần không sao.
    pub async fn prepare(&self) -> Result<(), IdeError> {
        let user_dir = self.data_dir().join("User");
        tokio::fs::create_dir_all(&user_dir).await?;
        tokio::fs::create_dir_all(self.ext_dir()).await?;
        tokio::fs::create_dir_all(&self.workspace).await?;
        tokio::fs::write(user_dir.join("settings.json"), CLEAN_SETTINGS).await?;

        let installed = self.installed_ids();
        let downloads = self.root.join("vsix");
        tokio::fs::create_dir_all(&downloads).await?;
        for ext in &self.config.allowed_extensions {
            let id = ext.extension_id.to_ascii_lowercase();
            if installed.contains(&id) {
                continue;
            }
            let file = downloads.join(format!("{id}.vsix"));
            self.api
                .download_vsix(self.attempt_id, &id, &ext.sha256, &file)
                .await
                .map_err(|source| IdeError::Download { id: id.clone(), source })?;
            self.install_vsix(&id, &file).await?;
        }
        Ok(())
    }

    /// Cài bằng CLI của VS Code (giống `bin\code.cmd` / `bin/code` trên macOS: chạy file chạy của VS Code
    /// ở chế độ Node với `cli.js`).
    async fn install_vsix(&self, id: &str, file: &Path) -> Result<(), IdeError> {
        let cli_js = find_cli_js(&self.code_exe).ok_or_else(|| IdeError::Install {
            id: id.to_string(),
            detail: format!("không tìm thấy cli.js của VS Code cạnh {}", self.code_exe.display()),
        })?;
        let output = tokio::time::timeout(
            Duration::from_secs(180),
            Command::new(&self.code_exe)
                .env("ELECTRON_RUN_AS_NODE", "1")
                .arg(&cli_js)
                .arg("--user-data-dir")
                .arg(self.data_dir())
                .arg("--extensions-dir")
                .arg(self.ext_dir())
                .arg("--install-extension")
                .arg(file)
                .arg("--force")
                .output(),
        )
        .await
        .map_err(|_| IdeError::Install { id: id.to_string(), detail: "quá thời gian".into() })??;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).chars().take(500).collect();
            return Err(IdeError::Install { id: id.to_string(), detail });
        }
        Ok(())
    }

    fn installed_ids(&self) -> HashSet<String> {
        std::fs::read_dir(self.ext_dir())
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().is_dir())
                    .filter_map(|e| extension_id_from_dir_name(&e.file_name().to_string_lossy()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn info(&self) -> ManagedIdeInfo {
        ManagedIdeInfo {
            user_data_dir: self.data_dir(),
            extensions_dir: self.ext_dir(),
            allowed_extensions: self.config.allowed_extensions.iter().map(|e| e.extension_id.to_ascii_lowercase()).collect(),
        }
    }

    /// Mở VS Code sạch. Trả về khi tiến trình đã khởi chạy; việc theo dõi đóng/cài thêm extension chạy nền.
    pub async fn launch(&self) -> Result<ManagedIdeHandle, IdeError> {
        self.prepare().await?;
        let info = self.info();
        *self.shared.write().expect("ide lock poisoned") = Some(info.clone());

        let mut child = Command::new(&self.code_exe)
            .arg("--user-data-dir")
            .arg(self.data_dir())
            .arg("--extensions-dir")
            .arg(self.ext_dir())
            .arg("--new-window")
            .arg(&self.workspace)
            .kill_on_drop(false)
            .spawn()?;
        self.sink.emit(
            EventDraft::new(event_type::IDE_LAUNCHED)
                .app(VSCODE_APP)
                .title(format!("Mở VS Code sạch: {}", self.workspace.display()))
                .ide_managed(true),
        );

        let watcher = watch_new_extensions(self.ext_dir(), info.allowed_extensions.clone(), self.sink.clone());
        let sink = self.sink.clone();
        let exit_task = tokio::spawn(async move {
            let status = child.wait().await;
            sink.emit(
                EventDraft::new(event_type::IDE_CLOSED)
                    .app(VSCODE_APP)
                    .title(format!("VS Code sạch đã đóng ({})", status.map(|s| s.to_string()).unwrap_or_default()))
                    .ide_managed(true),
            );
        });
        Ok(ManagedIdeHandle { _watcher: watcher, exit_task, root: self.root.clone(), info, shared: self.shared.clone() })
    }
}

/// Báo mọi extension xuất hiện thêm trong thư mục extension của VS Code sạch mà không nằm trong danh sách được phép.
fn watch_new_extensions(dir: PathBuf, allowed: HashSet<String>, sink: EventSink) -> Option<notify::RecommendedWatcher> {
    let mut reported: HashSet<String> = HashSet::new();
    let base = dir.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        for path in event.paths {
            let Ok(rel) = path.strip_prefix(&base) else { continue };
            let Some(first) = rel.components().next() else { continue };
            let name = first.as_os_str().to_string_lossy();
            // Extension luôn là một thư mục; bỏ qua file và thư mục tạm/ẩn (bắt đầu bằng ".") của VS Code.
            if name.starts_with('.') || !base.join(first.as_os_str()).is_dir() {
                continue;
            }
            let Some(id) = extension_id_from_dir_name(&name) else { continue };
            if !allowed.contains(&id) && reported.insert(id.clone()) {
                sink.emit(
                    EventDraft::new(event_type::EXTENSION_ADDED)
                        .app(VSCODE_APP)
                        .title(format!("Cài thêm extension: {id}"))
                        .ide_managed(true),
                );
            }
        }
    })
    .ok()?;
    watcher.watch(&dir, RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}

pub struct ManagedIdeHandle {
    _watcher: Option<notify::RecommendedWatcher>,
    exit_task: tokio::task::JoinHandle<()>,
    root: PathBuf,
    info: ManagedIdeInfo,
    shared: SharedManagedIde,
}

impl ManagedIdeHandle {
    pub fn is_running(&self) -> bool {
        !self.exit_task.is_finished()
    }

    /// Đóng mọi tiến trình của VS Code sạch và xoá thư mục dữ liệu/extension tạm (giữ thư mục bài làm).
    pub async fn shutdown(self) {
        let info = self.info.clone();
        let _ = tokio::task::spawn_blocking(move || kill_managed_processes(&info)).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.exit_task).await;
        *self.shared.write().expect("ide lock poisoned") = None;
        // VS Code có thể giữ file thêm một lúc sau khi thoát.
        for _ in 0..5 {
            if tokio::fs::remove_dir_all(&self.root).await.is_ok() || !self.root.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

fn kill_managed_processes(info: &ManagedIdeInfo) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always));
    for p in sys.processes().values() {
        let cmd = p.cmd().iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" ");
        if info.owns_cmdline(&cmd) {
            p.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }

    #[test]
    fn finds_cli_js_from_code_cmd_in_versioned_layout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(&root.join("Code.exe"));
        touch(&root.join("69047191fc").join("resources").join("app").join("out").join("cli.js"));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(
            root.join("bin").join("code.cmd"),
            r#"@echo off
set ELECTRON_RUN_AS_NODE=1
"%~dp0..\Code.exe" "%~dp0..\69047191fc\resources\app\out\cli.js" %*
"#,
        )
        .unwrap();
        let found = find_cli_js(&root.join("Code.exe")).unwrap();
        assert!(found.ends_with(Path::new("69047191fc/resources/app/out/cli.js")));
    }

    #[test]
    fn finds_legacy_and_versioned_without_code_cmd() {
        let legacy = tempfile::tempdir().unwrap();
        touch(&legacy.path().join("resources").join("app").join("out").join("cli.js"));
        assert!(find_cli_js(&legacy.path().join("Code.exe")).is_some());

        let versioned = tempfile::tempdir().unwrap();
        touch(&versioned.path().join("abc123").join("resources").join("app").join("out").join("cli.js"));
        assert!(find_cli_js(&versioned.path().join("Code.exe")).unwrap().starts_with(versioned.path().join("abc123")));

        let empty = tempfile::tempdir().unwrap();
        assert!(find_cli_js(&empty.path().join("Code.exe")).is_none());
    }

    #[test]
    fn finds_cli_js_in_macos_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let contents = dir.path().join("Visual Studio Code.app").join("Contents");
        touch(&contents.join("MacOS").join("Electron"));
        touch(&contents.join("Resources").join("app").join("out").join("cli.js"));
        let found = find_cli_js(&contents.join("MacOS").join("Electron")).unwrap();
        assert!(found.ends_with(Path::new("Contents/Resources/app/out/cli.js")));
    }
}
