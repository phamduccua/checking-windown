//! Logic phát hiện, tách khỏi Win32 để test được: nhận ảnh chụp trạng thái máy, trả về sự kiện cần gửi.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use proto::{event_type, GuardConfig};

use crate::event::EventDraft;

/// Phần mềm điều khiển từ xa: luôn đáng ngờ trong giờ thi. So bằng [`process_key`] nên `teamviewer.exe`
/// (Windows) khớp cả `TeamViewer` (macOS).
const REMOTE_CONTROL_APPS: &[&str] = &[
    // Chỉ app đang mở; service chạy nền (vd UltraViewer_Service.exe) có sẵn khi cài nên không tính.
    "ultraviewer_desktop.exe",
    "teamviewer.exe",
    "anydesk.exe",
    "rustdesk.exe",
    "parsecd.exe",
    "chrome_remote_desktop_host.exe",
    "remoting_host.exe",
    // Tên tiến trình chỉ có trên macOS.
    "chromeremotedesktophost",
    "screens connect",
    "splashtop streamer",
];

/// Khoá so sánh tên tiến trình giữa các hệ điều hành: chữ thường, bỏ đuôi `.exe`.
/// Cấu hình từ server (vd `cursor.exe`) nhờ đó khớp cả tiến trình `Cursor` trên macOS.
pub fn process_key(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    match lower.strip_suffix(".exe") {
        Some(base) => base.to_string(),
        None => lower,
    }
}

/// Tên ứng dụng VS Code dùng trong sự kiện (cột "ứng dụng" giám thị thấy).
pub const VSCODE_APP: &str = if cfg!(target_os = "macos") { "Visual Studio Code" } else { "Code.exe" };

/// Tiến trình chính của VS Code (không phải tiến trình con kiểu helper / renderer).
/// - Windows: `Code.exe`, `Code - Insiders.exe` (tiến trình con cùng tên, phân biệt bằng tiến trình cha).
/// - macOS: file thực thi nằm ngay trong `Visual Studio Code.app/Contents/MacOS/` (tên là `Electron` hoặc
///   `Code` tuỳ phiên bản); các helper nằm trong `Contents/Frameworks/...` nên không khớp.
pub fn is_vscode_process(name: &str, exe: Option<&Path>) -> bool {
    let key = process_key(name);
    let in_app_bundle = exe.is_some_and(|e| e.to_string_lossy().contains(".app/"));
    if (key == "code" || key == "code - insiders") && !in_app_bundle {
        return true;
    }
    let Some(exe) = exe else { return false };
    let path = exe.to_string_lossy().to_ascii_lowercase().replace('\\', "/");
    ["/visual studio code.app/contents/macos/", "/visual studio code - insiders.app/contents/macos/"]
        .iter()
        .any(|bundle| path.contains(bundle))
}

/// Tên hiển thị của ứng dụng từ đường dẫn file thực thi: trên macOS lấy tên gói `.app` ngoài cùng
/// (`/Applications/Google Chrome.app/Contents/MacOS/Google Chrome` -> `Google Chrome`, VS Code -> `Visual Studio Code`
/// thay vì `Electron`); hệ điều hành khác lấy tên file (`chrome.exe`).
pub fn app_display_name(path: &str) -> String {
    let p = Path::new(path);
    let bundle = p.components().find_map(|c| {
        let s = c.as_os_str().to_string_lossy();
        let lower = s.to_ascii_lowercase();
        lower.ends_with(".app").then(|| s[..s.len() - 4].to_string())
    });
    bundle
        .or_else(|| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| path.to_string())
}

/// Thư mục chứa extension của VS Code và các bản sửa từ VS Code (tính từ thư mục người dùng).
pub const EXTENSION_ROOTS: &[&str] = &[
    ".vscode/extensions",
    ".vscode-insiders/extensions",
    ".vscode-oss/extensions",
    ".cursor/extensions",
    ".windsurf/extensions",
    ".trae/extensions",
    ".kiro/extensions",
];

/// VS Code sạch do ứng dụng thi mở. Nhận diện tiến trình qua đường dẫn `--user-data-dir` trên dòng lệnh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedIdeInfo {
    pub user_data_dir: PathBuf,
    pub extensions_dir: PathBuf,
    /// Mã extension được phép (chữ thường).
    pub allowed_extensions: HashSet<String>,
}

impl ManagedIdeInfo {
    /// Mã extension nếu `exe` nằm trong thư mục extension của VS Code sạch.
    pub fn extension_of(&self, exe: &Path) -> Option<String> {
        let rel = strip_prefix_ignore_case(exe, &self.extensions_dir)?;
        let first = rel.components().next()?;
        extension_id_from_dir_name(&first.as_os_str().to_string_lossy())
    }

    /// Dòng lệnh của tiến trình có thuộc VS Code sạch không (VS Code truyền `--user-data-dir` cho cả tiến trình con).
    pub fn owns_cmdline(&self, cmdline: &str) -> bool {
        let needle = self.user_data_dir.to_string_lossy().to_lowercase();
        !needle.is_empty() && cmdline.to_lowercase().contains(&needle)
    }
}

// ==================== Extension ====================

/// `github.copilot-1.250.0` -> `github.copilot`; `ms-vscode.cpptools-1.20.5-win32-x64` -> `ms-vscode.cpptools`;
/// `rooveterinaryinc.roo-cline-3.0.0` -> `rooveterinaryinc.roo-cline`. Trả None nếu không giống thư mục extension.
pub fn extension_id_from_dir_name(name: &str) -> Option<String> {
    let dot = name.find('.')?;
    let bytes = name.as_bytes();
    let mut cut = name.len();
    for i in dot + 1..bytes.len().saturating_sub(1) {
        if bytes[i] == b'-' && bytes[i + 1].is_ascii_digit() {
            cut = i;
            break;
        }
    }
    let id = &name[..cut];
    if dot == 0 || id.ends_with('.') || id.contains(char::is_whitespace) {
        return None;
    }
    // File quản lý của VS Code nằm cùng thư mục (extensions.json, *.vsctmp, *.vsix...) không phải extension.
    let full = name.to_ascii_lowercase();
    const FILE_SUFFIXES: &[&str] = &[".json", ".vsctmp", ".vsix", ".tmp", ".lock", ".log", ".zip"];
    if FILE_SUFFIXES.iter().any(|s| full.ends_with(s) || full.contains(&format!("{s}."))) {
        return None;
    }
    Some(id.to_ascii_lowercase())
}

/// Lấy mã extension từ đường dẫn file exe nằm trong thư mục extension (vd language server của Copilot).
pub fn extension_id_from_path(path: &Path) -> Option<String> {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    for (i, part) in parts.iter().enumerate() {
        if part.eq_ignore_ascii_case("extensions") && i > 0 {
            let parent = parts[i - 1].to_ascii_lowercase();
            let is_editor_dir = EXTENSION_ROOTS.iter().any(|root| root.split('/').next() == Some(parent.as_str()));
            if is_editor_dir {
                return parts.get(i + 1).and_then(|d| extension_id_from_dir_name(d));
            }
        }
    }
    None
}

/// Đọc log của tiến trình chạy extension (exthost.log) và lấy mã các extension đã được kích hoạt.
/// Dòng có dạng: `... ExtensionService#_doActivateExtension github.copilot-chat, startup: false, ...`.
pub fn activated_extensions_from_exthost_log(log: &str) -> Vec<String> {
    const MARKER: &str = "_doActivateExtension ";
    let mut out = Vec::new();
    for line in log.lines() {
        if let Some(pos) = line.find(MARKER) {
            let rest = &line[pos + MARKER.len()..];
            let id: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != ',')
                .collect::<String>()
                .to_ascii_lowercase();
            if id.contains('.') && !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// Báo mỗi extension cấm một lần cho mỗi loại sự kiện.
#[derive(Default)]
pub struct ExtensionReporter {
    reported: HashSet<(&'static str, String)>,
}

impl ExtensionReporter {
    pub fn report(
        &mut self,
        kind: &'static str,
        ids: impl IntoIterator<Item = String>,
        guard: &GuardConfig,
        source: &str,
    ) -> Vec<EventDraft> {
        let mut out = Vec::new();
        for id in ids {
            if guard.blocked_extensions.iter().any(|b| b == &id) && self.reported.insert((kind, id.clone())) {
                out.push(EventDraft::new(kind).app(source.to_string()).title(id));
            }
        }
        out
    }
}

// ==================== Tiến trình ====================

#[derive(Debug, Clone)]
pub struct ProcInfo {
    pub pid: u32,
    pub parent: Option<u32>,
    /// Tên tiến trình, vd `Code.exe` (Windows), `Electron` / `Cursor` (macOS).
    pub name: String,
    pub exe: Option<PathBuf>,
    pub cmdline: String,
}

/// Quét danh sách tiến trình; mỗi phát hiện chỉ báo một lần cho mỗi PID.
#[derive(Default)]
pub struct ProcessScanner {
    reported: HashSet<(u32, &'static str)>,
}

impl ProcessScanner {
    pub fn scan(
        &mut self,
        procs: &[ProcInfo],
        guard: &GuardConfig,
        managed: Option<&ManagedIdeInfo>,
        self_pid: u32,
    ) -> Vec<EventDraft> {
        let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
        let alive: HashSet<u32> = by_pid.keys().copied().collect();
        // PID có thể được tái sử dụng: quên các PID đã chết để lần sau vẫn báo.
        self.reported.retain(|(pid, _)| alive.contains(pid));

        let mut out = Vec::new();
        for p in procs {
            if p.pid == self_pid {
                continue;
            }
            let name = process_key(&p.name);
            let parent = p.parent.and_then(|pp| by_pid.get(&pp)).copied();
            let parent_name = parent.map(|pp| process_key(&pp.name));
            let exe = p.exe.as_ref().map(|e| e.to_string_lossy().to_string());

            // 1. Ứng dụng cần soi do server cấu hình (Cursor, Windsurf...). Chỉ báo tiến trình gốc.
            if guard.review_apps.iter().any(|a| process_key(a) == name) && parent_name.as_deref() != Some(name.as_str()) {
                self.push(&mut out, p.pid, event_type::AI_IDE_RUNNING, || {
                    draft(event_type::AI_IDE_RUNNING, p, exe.clone())
                });
            }

            // 2. Phần mềm điều khiển từ xa.
            if REMOTE_CONTROL_APPS.iter().any(|a| process_key(a) == name) {
                self.push(&mut out, p.pid, event_type::SUSPICIOUS_PROCESS, || {
                    draft(event_type::SUSPICIOUS_PROCESS, p, exe.clone()).title(format!("Điều khiển từ xa: {}", p.name))
                });
            }

            // 3. VS Code không do ứng dụng thi mở (chỉ xét tiến trình gốc, không xét tiến trình con của nó).
            let is_vscode = is_vscode_process(&p.name, p.exe.as_deref());
            let is_root = !parent.is_some_and(|pp| is_vscode_process(&pp.name, pp.exe.as_deref()));
            if is_vscode && is_root && !managed.is_some_and(|m| m.owns_cmdline(&p.cmdline)) {
                self.push(&mut out, p.pid, event_type::EXTERNAL_VSCODE, || {
                    draft(event_type::EXTERNAL_VSCODE, p, exe.clone()).title("VS Code không do ứng dụng thi mở")
                });
            }

            // 4. Tiến trình chạy từ thư mục extension (của VS Code thường hoặc của VS Code sạch).
            let managed_ext = managed.zip(p.exe.as_deref()).and_then(|(m, e)| m.extension_of(e));
            let in_managed = managed_ext.is_some();
            if let Some(id) = managed_ext.or_else(|| p.exe.as_deref().and_then(extension_id_from_path)) {
                if guard.blocked_extensions.iter().any(|b| b == &id) {
                    self.push(&mut out, p.pid, event_type::AI_EXTENSION_ACTIVE, || {
                        draft(event_type::AI_EXTENSION_ACTIVE, p, exe.clone()).title(id.clone())
                    });
                } else if in_managed && !managed.is_some_and(|m| m.allowed_extensions.contains(&id)) {
                    self.push(&mut out, p.pid, event_type::SUSPICIOUS_PROCESS, || {
                        draft(event_type::SUSPICIOUS_PROCESS, p, exe.clone())
                            .title(format!("Extension ngoài danh sách được phép: {id}"))
                    });
                }
            }
        }
        out
    }

    fn push(&mut self, out: &mut Vec<EventDraft>, pid: u32, kind: &'static str, make: impl FnOnce() -> EventDraft) {
        if self.reported.insert((pid, kind)) {
            out.push(make());
        }
    }
}

/// `strip_prefix` không phân biệt hoa thường (đường dẫn Windows, ổ đĩa mặc định của macOS).
fn strip_prefix_ignore_case(path: &Path, prefix: &Path) -> Option<PathBuf> {
    let mut path_iter = path.components();
    for pc in prefix.components() {
        let c = path_iter.next()?;
        if !c.as_os_str().to_string_lossy().eq_ignore_ascii_case(&pc.as_os_str().to_string_lossy()) {
            return None;
        }
    }
    Some(path_iter.as_path().to_path_buf())
}

fn draft(kind: &'static str, p: &ProcInfo, exe: Option<String>) -> EventDraft {
    let mut d = EventDraft::new(kind).app(p.name.clone());
    if let Some(exe) = exe {
        d = d.exe(exe);
    }
    d
}

// ==================== Cửa sổ đang dùng ====================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundSnapshot {
    pub pid: u32,
    pub app: String,
    pub exe: Option<String>,
    pub title: String,
    pub ide_managed: bool,
}

/// Bỏ ký hiệu đầu tiêu đề hay đổi liên tục: spinner của terminal (◐◑⠋...), dấu "●" file chưa lưu của VS Code.
pub fn normalize_title(title: &str) -> String {
    title
        .trim()
        .trim_start_matches(|c: char| !c.is_alphanumeric() && !"([{\"'<".contains(c))
        .trim()
        .to_string()
}

/// Chỉ báo khi ứng dụng hoặc tiêu đề đổi; bỏ cửa sổ không có tiêu đề (menu, tooltip...).
/// Đổi ứng dụng thì báo ngay; chỉ đổi tiêu đề trong cùng ứng dụng thì tối đa một lần mỗi `min_title_interval`
/// (tiêu đề mới nhất được báo ở lần quét sau), để cửa sổ tự đổi tiêu đề liên tục không làm ngập log.
pub struct FocusTracker {
    last: Option<(String, String)>,
    last_emit: Option<Instant>,
    min_title_interval: Duration,
}

impl Default for FocusTracker {
    fn default() -> Self {
        Self { last: None, last_emit: None, min_title_interval: Duration::from_secs(3) }
    }
}

impl FocusTracker {
    pub fn observe(&mut self, snap: ForegroundSnapshot, now: Instant) -> Option<EventDraft> {
        let title = normalize_title(&snap.title);
        if title.is_empty() {
            return None;
        }
        let key = (snap.app.clone(), title.clone());
        if self.last.as_ref() == Some(&key) {
            return None;
        }
        let same_app = self.last.as_ref().is_some_and(|(app, _)| app == &snap.app);
        let too_soon = self.last_emit.is_some_and(|t| now.duration_since(t) < self.min_title_interval);
        if same_app && too_soon {
            return None;
        }
        self.last = Some(key);
        self.last_emit = Some(now);
        let mut d = EventDraft::new(event_type::FOCUS_CHANGE).app(snap.app).title(title).ide_managed(snap.ide_managed);
        if let Some(exe) = snap.exe {
            d = d.exe(exe);
        }
        Some(d)
    }
}

// ==================== Màn hình ====================

#[derive(Default)]
pub struct DisplayTracker {
    last: Option<u32>,
}

impl DisplayTracker {
    pub fn observe(&mut self, count: u32) -> Vec<EventDraft> {
        if self.last == Some(count) {
            return Vec::new();
        }
        self.last = Some(count);
        let mut out = vec![EventDraft::new(event_type::MONITOR_COUNT).title(format!("{count} màn hình"))];
        if count > 1 {
            out.push(EventDraft::new(event_type::MULTI_MONITOR).title(format!("Đang kết nối {count} màn hình")));
        }
        out
    }
}

// ==================== Clipboard ====================

/// Sao chép từ 200 ký tự trở lên mới đáng ghi lại.
pub const CLIPBOARD_THRESHOLD_CHARS: usize = 200;

/// Chỉ ghi kích thước và nguồn, không bao giờ gửi nội dung clipboard.
pub fn clipboard_event(chars: usize, source_app: Option<&str>, from_managed_ide: bool, from_self: bool) -> Option<EventDraft> {
    if chars < CLIPBOARD_THRESHOLD_CHARS || from_managed_ide || from_self {
        return None;
    }
    let app = source_app.unwrap_or("không rõ");
    Some(
        EventDraft::new(event_type::CLIPBOARD_LARGE)
            .app(app.to_string())
            .title(format!("Sao chép {chars} ký tự từ {app}")),
    )
}

// ==================== Mạng ====================

/// Báo kết nối tới domain AI; cùng (tiến trình, domain) chỉ báo lại sau `cooldown`.
pub struct NetworkReporter {
    cooldown: Duration,
    last: HashMap<(String, String), Instant>,
}

impl NetworkReporter {
    pub fn new(cooldown: Duration) -> Self {
        Self { cooldown, last: HashMap::new() }
    }

    pub fn report(&mut self, app: &str, domain: &str, ide_managed: bool, now: Instant) -> Option<EventDraft> {
        let key = (app.to_ascii_lowercase(), domain.to_string());
        if let Some(prev) = self.last.get(&key) {
            if now.duration_since(*prev) < self.cooldown {
                return None;
            }
        }
        self.last.insert(key, now);
        Some(
            EventDraft::new(event_type::AI_NETWORK)
                .app(app.to_string())
                .title(format!("Kết nối tới {domain}"))
                .ide_managed(ide_managed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> GuardConfig {
        GuardConfig {
            blocked_extensions: vec!["github.copilot".into(), "saoudrizwan.claude-dev".into()],
            ai_domains: vec!["api.openai.com".into()],
            review_apps: vec!["cursor.exe".into()],
        }
    }

    fn proc(pid: u32, parent: Option<u32>, name: &str, exe: &str, cmd: &str) -> ProcInfo {
        ProcInfo { pid, parent, name: name.into(), exe: Some(PathBuf::from(exe)), cmdline: cmd.into() }
    }

    fn managed() -> ManagedIdeInfo {
        ManagedIdeInfo {
            user_data_dir: PathBuf::from(r"C:\Users\sv\AppData\Local\ExamClient\ide\42\data"),
            extensions_dir: PathBuf::from(r"C:\Users\sv\AppData\Local\ExamClient\ide\42\ext"),
            allowed_extensions: ["ms-python.python".to_string()].into_iter().collect(),
        }
    }

    #[test]
    fn matches_process_names_across_os() {
        assert_eq!(process_key("Cursor.EXE"), "cursor");
        assert_eq!(process_key("Cursor"), "cursor");
        let mac = |p: &str| PathBuf::from(p);
        assert!(is_vscode_process("Code.exe", Some(Path::new(r"C:\VSCode\Code.exe"))));
        assert!(is_vscode_process("Electron", Some(&mac("/Applications/Visual Studio Code.app/Contents/MacOS/Electron"))));
        assert!(is_vscode_process("Code", Some(&mac("/Users/sv/Applications/Visual Studio Code.app/Contents/MacOS/Code"))));
        assert!(!is_vscode_process(
            "Code Helper (Renderer)",
            Some(&mac("/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Renderer).app/Contents/MacOS/Code Helper (Renderer)"))
        ));
        assert!(!is_vscode_process("Electron", Some(&mac("/Applications/Slack.app/Contents/MacOS/Electron"))));
        assert_eq!(app_display_name("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"), "Google Chrome");
        assert_eq!(app_display_name("/Applications/Visual Studio Code.app/Contents/MacOS/Electron"), "Visual Studio Code");
        assert_eq!(app_display_name(r"C:\Program Files\Google\Chrome\Application\chrome.exe"), "chrome.exe");
    }

    #[test]
    fn scans_macos_processes() {
        let guard = guard();
        let vscode = "/Applications/Visual Studio Code.app/Contents/MacOS/Electron";
        let helper = "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/MacOS/Code Helper";
        let procs = vec![
            proc(10, Some(1), "Electron", vscode, vscode),
            proc(11, Some(10), "Code Helper", helper, helper),
            proc(30, Some(1), "Cursor", "/Applications/Cursor.app/Contents/MacOS/Cursor", ""),
            proc(31, Some(30), "Cursor Helper (GPU)", "/Applications/Cursor.app/Contents/Frameworks/x", ""),
            proc(40, Some(1), "TeamViewer", "/Applications/TeamViewer.app/Contents/MacOS/TeamViewer", ""),
        ];
        let mut got: Vec<_> = ProcessScanner::default()
            .scan(&procs, &guard, None, 0)
            .into_iter()
            .map(|e| (e.event_type, e.app))
            .collect();
        got.sort();
        let mut want = vec![
            (event_type::AI_IDE_RUNNING, Some("Cursor".to_string())),
            (event_type::EXTERNAL_VSCODE, Some("Electron".to_string())),
            (event_type::SUSPICIOUS_PROCESS, Some("TeamViewer".to_string())),
        ];
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn parses_extension_dir_names() {
        assert_eq!(extension_id_from_dir_name("github.copilot-1.250.0").as_deref(), Some("github.copilot"));
        assert_eq!(extension_id_from_dir_name("GitHub.copilot-chat-0.23.2").as_deref(), Some("github.copilot-chat"));
        assert_eq!(extension_id_from_dir_name("ms-vscode.cpptools-1.20.5-win32-x64").as_deref(), Some("ms-vscode.cpptools"));
        assert_eq!(extension_id_from_dir_name("rooveterinaryinc.roo-cline-3.0.0").as_deref(), Some("rooveterinaryinc.roo-cline"));
        assert_eq!(extension_id_from_dir_name(".obsolete"), None);
        // File quản lý của VS Code trong thư mục extension.
        assert_eq!(extension_id_from_dir_name("extensions.json"), None);
        assert_eq!(extension_id_from_dir_name("extensions.json.vsctmp"), None);
        assert_eq!(extension_id_from_dir_name("ms-python.python-2025.1.0.vsix"), None);
        assert_eq!(
            extension_id_from_dir_name("divyanshuagrawal.competitive-programming-helper-2025.3.1").as_deref(),
            Some("divyanshuagrawal.competitive-programming-helper")
        );
        assert_eq!(extension_id_from_dir_name("noversion"), None);
    }

    #[test]
    fn finds_extension_from_process_path() {
        let p = Path::new(r"C:\Users\sv\.vscode\extensions\github.copilot-1.250.0\dist\language-server.exe");
        assert_eq!(extension_id_from_path(p).as_deref(), Some("github.copilot"));
        let other = Path::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe");
        assert_eq!(extension_id_from_path(other), None);
    }

    #[test]
    fn parses_exthost_log() {
        let log = "2026-11-18 09:00:01.123 [info] ExtensionService#_doActivateExtension vscode.git, startup: false, activationEvent: '*'\n\
                   2026-11-18 09:00:02.456 [info] ExtensionService#_doActivateExtension GitHub.copilot-chat, startup: false\n\
                   2026-11-18 09:00:02.789 [info] something else\n\
                   2026-11-18 09:00:03.000 [info] ExtensionService#_doActivateExtension vscode.git, startup: false";
        assert_eq!(activated_extensions_from_exthost_log(log), vec!["vscode.git", "github.copilot-chat"]);
    }

    #[test]
    fn extension_reporter_reports_blocked_once() {
        let mut r = ExtensionReporter::default();
        let ids = || vec!["github.copilot".to_string(), "ms-python.python".to_string()];
        let first = r.report(event_type::AI_EXTENSION_INSTALLED, ids(), &guard(), "VS Code");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].title.as_deref(), Some("github.copilot"));
        assert!(r.report(event_type::AI_EXTENSION_INSTALLED, ids(), &guard(), "VS Code").is_empty());
    }

    #[test]
    fn scanner_flags_external_vscode_but_not_managed_one() {
        let m = managed();
        let procs = vec![
            proc(10, Some(1), "Code.exe", r"C:\VSCode\Code.exe", r#""C:\VSCode\Code.exe""#),
            proc(11, Some(10), "Code.exe", r"C:\VSCode\Code.exe", r#""C:\VSCode\Code.exe" --type=renderer"#),
            proc(20, Some(1), "Code.exe", r"C:\VSCode\Code.exe",
                 r#""C:\VSCode\Code.exe" --user-data-dir C:\Users\sv\AppData\Local\ExamClient\ide\42\data"#),
        ];
        let mut s = ProcessScanner::default();
        let events = s.scan(&procs, &guard(), Some(&m), 999);
        let kinds: Vec<_> = events.iter().map(|e| e.event_type).collect();
        assert_eq!(kinds, vec![event_type::EXTERNAL_VSCODE]);
        assert!(s.scan(&procs, &guard(), Some(&m), 999).is_empty(), "không báo lặp");
    }

    #[test]
    fn scanner_flags_ai_apps_remote_tools_and_extension_processes() {
        let m = managed();
        let procs = vec![
            proc(30, Some(1), "Cursor.exe", r"C:\Cursor\Cursor.exe", ""),
            proc(31, Some(30), "Cursor.exe", r"C:\Cursor\Cursor.exe", "--type=gpu"),
            proc(40, Some(1), "UltraViewer_Desktop.exe", r"C:\UV\UltraViewer_Desktop.exe", ""),
            proc(50, Some(20), "copilot-language-server.exe",
                 r"C:\Users\sv\.vscode\extensions\github.copilot-1.250.0\dist\copilot-language-server.exe", ""),
            proc(60, Some(20), "node.exe",
                 r"C:\Users\sv\AppData\Local\ExamClient\ide\42\ext\some.helper-1.0.0\bin\node.exe", ""),
            proc(70, Some(20), "pet.exe",
                 r"C:\Users\sv\AppData\Local\ExamClient\ide\42\ext\ms-python.python-2025.1.0\bin\pet.exe", ""),
        ];
        let mut s = ProcessScanner::default();
        let events = s.scan(&procs, &guard(), Some(&m), 999);
        let got: Vec<(&str, Option<&str>)> = events.iter().map(|e| (e.event_type, e.app.as_deref())).collect();
        assert_eq!(
            got,
            vec![
                (event_type::AI_IDE_RUNNING, Some("Cursor.exe")),
                (event_type::SUSPICIOUS_PROCESS, Some("UltraViewer_Desktop.exe")),
                (event_type::AI_EXTENSION_ACTIVE, Some("copilot-language-server.exe")),
                (event_type::SUSPICIOUS_PROCESS, Some("node.exe")),
            ]
        );
    }

    #[test]
    fn scanner_reports_again_after_pid_reuse() {
        let procs = vec![proc(30, Some(1), "Cursor.exe", r"C:\Cursor\Cursor.exe", "")];
        let mut s = ProcessScanner::default();
        assert_eq!(s.scan(&procs, &guard(), None, 999).len(), 1);
        assert_eq!(s.scan(&[], &guard(), None, 999).len(), 0);
        assert_eq!(s.scan(&procs, &guard(), None, 999).len(), 1);
    }

    #[test]
    fn focus_tracker_dedupes_and_skips_empty_titles() {
        let mut t = FocusTracker::default();
        let snap = |app: &str, title: &str| ForegroundSnapshot {
            pid: 1, app: app.into(), exe: None, title: title.into(), ide_managed: false,
        };
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        assert!(t.observe(snap("chrome.exe", "Bài thi"), s(0)).is_some());
        assert!(t.observe(snap("chrome.exe", "Bài thi "), s(10)).is_none());
        assert!(t.observe(snap("chrome.exe", ""), s(10)).is_none());
        assert!(t.observe(snap("chrome.exe", "ChatGPT"), s(10)).is_some());
        // Đổi ứng dụng: báo ngay dù vừa báo.
        assert!(t.observe(snap("Code.exe", "ChatGPT"), s(10)).is_some());
        // Cùng ứng dụng đổi tiêu đề liên tục: chặn trong 3 giây, sau đó báo tiêu đề mới nhất.
        assert!(t.observe(snap("Code.exe", "a.py"), s(11)).is_none());
        assert!(t.observe(snap("Code.exe", "b.py"), s(12)).is_none());
        let late = t.observe(snap("Code.exe", "b.py"), s(14)).unwrap();
        assert_eq!(late.title.as_deref(), Some("b.py"));
    }

    #[test]
    fn normalizes_animated_titles() {
        assert_eq!(normalize_title("◑ Ứng dụng giám sát"), "Ứng dụng giám sát");
        assert_eq!(normalize_title("⠋ npm run build"), "npm run build");
        assert_eq!(normalize_title("● main.py - bai - Visual Studio Code"), "main.py - bai - Visual Studio Code");
        assert_eq!(normalize_title("[Admin] cmd"), "[Admin] cmd");
        assert_eq!(normalize_title("  ◐  "), "");
    }

    #[test]
    fn display_tracker_reports_changes() {
        let mut d = DisplayTracker::default();
        assert_eq!(d.observe(1).len(), 1);
        assert!(d.observe(1).is_empty());
        let two = d.observe(2);
        assert_eq!(two.iter().map(|e| e.event_type).collect::<Vec<_>>(), vec![event_type::MONITOR_COUNT, event_type::MULTI_MONITOR]);
    }

    #[test]
    fn clipboard_rules() {
        assert!(clipboard_event(50, Some("chrome.exe"), false, false).is_none());
        assert!(clipboard_event(500, Some("Code.exe"), true, false).is_none());
        assert!(clipboard_event(500, Some("ExamClient.exe"), false, true).is_none());
        let e = clipboard_event(500, Some("chrome.exe"), false, false).unwrap();
        assert_eq!(e.title.as_deref(), Some("Sao chép 500 ký tự từ chrome.exe"));
    }

    #[test]
    fn network_reporter_has_cooldown() {
        let mut n = NetworkReporter::new(Duration::from_secs(60));
        let t0 = Instant::now();
        assert!(n.report("Code.exe", "api.openai.com", false, t0).is_some());
        assert!(n.report("code.exe", "api.openai.com", false, t0 + Duration::from_secs(30)).is_none());
        assert!(n.report("Code.exe", "api.openai.com", false, t0 + Duration::from_secs(61)).is_some());
        assert!(n.report("chrome.exe", "api.openai.com", false, t0 + Duration::from_secs(61)).is_some());
    }
}
