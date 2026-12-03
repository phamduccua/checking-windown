//! Các bộ thu thập chạy nền. Mỗi bộ là một task tokio: lấy ảnh chụp trạng thái máy (qua `platform` hoặc
//! sysinfo), đưa vào logic trong `guard`, rồi đẩy sự kiện vào [`EventSink`].

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use proto::{event_type, GuardConfig};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::event::{EventDraft, EventSink};
use crate::guard::{
    activated_extensions_from_exthost_log, app_display_name, clipboard_event, extension_id_from_dir_name,
    is_vscode_process, DisplayTracker, ExtensionReporter, FocusTracker, ForegroundSnapshot, ManagedIdeInfo,
    NetworkReporter, ProcInfo, ProcessScanner, EXTENSION_ROOTS,
};
use crate::platform;

/// VS Code sạch hiện tại (None nếu sinh viên chưa mở). Bộ khởi chạy IDE ghi, các bộ thu thập đọc.
pub type SharedManagedIde = Arc<RwLock<Option<ManagedIdeInfo>>>;

#[derive(Clone)]
pub struct MonitorContext {
    pub sink: EventSink,
    pub guard: Arc<GuardConfig>,
    pub managed_ide: SharedManagedIde,
    pub shutdown: watch::Receiver<bool>,
    /// Bỏ qua chính ứng dụng thi (cửa sổ, clipboard).
    pub self_pid: u32,
    pub home_dir: Option<PathBuf>,
    pub appdata_dir: Option<PathBuf>,
}

impl MonitorContext {
    fn managed(&self) -> Option<ManagedIdeInfo> {
        self.managed_ide.read().ok().and_then(|g| g.clone())
    }
}

pub fn spawn_all(ctx: MonitorContext) -> Vec<JoinHandle<()>> {
    vec![
        tokio::spawn(focus_task(ctx.clone())),
        tokio::spawn(process_task(ctx.clone())),
        tokio::spawn(extension_task(ctx.clone())),
        tokio::spawn(network_task(ctx.clone())),
        tokio::spawn(display_task(ctx.clone())),
        tokio::spawn(clipboard_task(ctx)),
    ]
}

/// Chờ `period` hoặc đến khi có lệnh dừng. Trả false nếu phải dừng.
async fn tick(shutdown: &mut watch::Receiver<bool>, period: Duration) -> bool {
    if *shutdown.borrow() {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(period) => !*shutdown.borrow(),
        _ = shutdown.changed() => false,
    }
}


/// Đọc dòng lệnh của một tiến trình (để biết có thuộc VS Code sạch không).
fn cmdline_of(sys: &mut System, pid: u32) -> String {
    let p = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[p]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
    );
    sys.process(p)
        .map(|proc_| proc_.cmd().iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

/// Tiến trình là chính ứng dụng thi hoặc tiến trình con của nó (WebView2 chạy trang thi trong
/// các tiến trình msedgewebview2.exe con; trên macOS là các tiến trình WebKit).
fn is_own_process(sys: &mut System, pid: u32, self_pid: u32) -> bool {
    let mut current = pid;
    for _ in 0..6 {
        if current == self_pid {
            return true;
        }
        let p = Pid::from_u32(current);
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[p]), true, ProcessRefreshKind::nothing());
        match sys.process(p).and_then(|proc_| proc_.parent()) {
            Some(parent) => current = parent.as_u32(),
            None => return false,
        }
    }
    false
}

// ==================== Cửa sổ đang dùng ====================

async fn focus_task(mut ctx: MonitorContext) {
    let (poke_tx, mut poke_rx) = tokio::sync::mpsc::unbounded_channel();
    let _hook = platform::ForegroundHook::start(poke_tx);
    let mut tracker = FocusTracker::default();
    let mut sys = System::new();
    // Hook cho độ trễ thấp; chu kỳ 2 giây là lưới an toàn nếu bỏ sót sự kiện.
    let mut interval = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            Some(()) = poke_rx.recv() => {
                // Gộp loạt sự kiện liên tiếp (gõ phím làm đổi tiêu đề liên tục).
                tokio::time::sleep(Duration::from_millis(150)).await;
                while poke_rx.try_recv().is_ok() {}
            }
            _ = ctx.shutdown.changed() => break,
        }
        if *ctx.shutdown.borrow() {
            break;
        }
        let Some((pid, title)) = platform::foreground_window() else { continue };
        // Cửa sổ thi (pid == self_pid) vẫn được ghi để biết lúc sinh viên quay lại bài thi.
        let exe = platform::process_image_path(pid);
        let app = exe.as_deref().map(app_display_name).unwrap_or_else(|| format!("pid {pid}"));
        let ide_managed = match ctx.managed() {
            Some(m) if is_vscode_process(&app, exe.as_deref().map(Path::new)) => {
                m.owns_cmdline(&cmdline_of(&mut sys, pid))
            }
            _ => false,
        };
        if let Some(ev) = tracker.observe(ForegroundSnapshot { pid, app, exe, title, ide_managed }, Instant::now()) {
            ctx.sink.emit(ev);
        }
    }
}

// ==================== Tiến trình ====================

async fn process_task(mut ctx: MonitorContext) {
    let mut scanner = ProcessScanner::default();
    let mut sys = System::new();
    loop {
        let snapshot = {
            let mut owned = std::mem::take(&mut sys);
            let (owned, procs) = tokio::task::spawn_blocking(move || {
                owned.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing()
                        .with_exe(UpdateKind::OnlyIfNotSet)
                        .with_cmd(UpdateKind::OnlyIfNotSet),
                );
                let procs: Vec<ProcInfo> = owned
                    .processes()
                    .values()
                    .map(|p| ProcInfo {
                        pid: p.pid().as_u32(),
                        parent: p.parent().map(|pp| pp.as_u32()),
                        name: p.name().to_string_lossy().to_string(),
                        exe: p.exe().map(Path::to_path_buf),
                        cmdline: p.cmd().iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" "),
                    })
                    .collect();
                (owned, procs)
            })
            .await
            .unwrap_or_else(|_| (System::new(), Vec::new()));
            sys = owned;
            procs
        };
        let managed = ctx.managed();
        for ev in scanner.scan(&snapshot, &ctx.guard, managed.as_ref(), ctx.self_pid) {
            ctx.sink.emit(ev);
        }
        if !tick(&mut ctx.shutdown, Duration::from_secs(5)).await {
            break;
        }
    }
}

// ==================== Extension đã cài / đã kích hoạt ====================

async fn extension_task(mut ctx: MonitorContext) {
    let mut reporter = ExtensionReporter::default();
    loop {
        let home = ctx.home_dir.clone();
        let appdata = ctx.appdata_dir.clone();
        let (installed, activated) = tokio::task::spawn_blocking(move || {
            (
                home.as_deref().map(installed_extensions).unwrap_or_default(),
                appdata.as_deref().map(activated_extensions).unwrap_or_default(),
            )
        })
        .await
        .unwrap_or_default();

        for (editor, ids) in installed {
            for ev in reporter.report(event_type::AI_EXTENSION_INSTALLED, ids, &ctx.guard, &editor) {
                ctx.sink.emit(ev);
            }
        }
        for ev in reporter.report(event_type::AI_EXTENSION_ACTIVE, activated, &ctx.guard, "VS Code") {
            ctx.sink.emit(ev);
        }
        if !tick(&mut ctx.shutdown, Duration::from_secs(60)).await {
            break;
        }
    }
}

/// (tên trình soạn thảo, mã extension) trong các thư mục extension của người dùng.
fn installed_extensions(home: &Path) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for root in EXTENSION_ROOTS {
        let dir = home.join(root);
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let ids: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .filter_map(|e| extension_id_from_dir_name(&e.file_name().to_string_lossy()))
            .collect();
        let editor = root.split('/').next().unwrap_or(root).trim_start_matches('.').to_string();
        out.push((editor, ids));
    }
    out
}

/// Đọc exthost.log của phiên VS Code mới nhất: `<appdata>/Code/logs/<thời điểm>/window*/exthost/exthost.log`
/// (`<appdata>` là `%APPDATA%` trên Windows, `~/Library/Application Support` trên macOS).
fn activated_extensions(appdata: &Path) -> Vec<String> {
    let logs = appdata.join("Code").join("logs");
    let Ok(sessions) = std::fs::read_dir(&logs) else { return Vec::new() };
    let Some(latest) = sessions.flatten().filter(|e| e.path().is_dir()).max_by_key(|e| e.file_name()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Ok(windows) = std::fs::read_dir(latest.path()) else { return out };
    for w in windows.flatten() {
        let log = w.path().join("exthost").join("exthost.log");
        if let Ok(text) = read_tail(&log, 2 * 1024 * 1024) {
            for id in activated_extensions_from_exthost_log(&text) {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    out
}

fn read_tail(path: &Path, max: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    if len > max {
        f.seek(SeekFrom::Start(len - max))?;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

// ==================== Kết nối mạng tới dịch vụ AI ====================

async fn network_task(mut ctx: MonitorContext) {
    if ctx.guard.ai_domains.is_empty() {
        return;
    }
    let mut reporter = NetworkReporter::new(Duration::from_secs(120));
    let mut ip_to_domain: HashMap<IpAddr, String> = HashMap::new();
    let mut resolved_at: Option<Instant> = None;
    loop {
        // IP của dịch vụ AI đổi theo CDN: phân giải lại 5 phút một lần.
        if resolved_at.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
            ip_to_domain = resolve_domains(&ctx.guard.ai_domains).await;
            resolved_at = Some(Instant::now());
        }
        let conns = tokio::task::spawn_blocking(platform::established_tcp_connections).await.unwrap_or_default();
        let mut names: HashMap<u32, String> = HashMap::new();
        let now = Instant::now();
        let mut seen: HashSet<(u32, &str)> = HashSet::new();
        for (ip, pid) in conns {
            let Some(domain) = ip_to_domain.get(&ip) else { continue };
            if pid == ctx.self_pid || !seen.insert((pid, domain.as_str())) {
                continue;
            }
            let app = names
                .entry(pid)
                .or_insert_with(|| {
                    platform::process_image_path(pid).map(|p| app_display_name(&p)).unwrap_or_else(|| format!("pid {pid}"))
                })
                .clone();
            if let Some(ev) = reporter.report(&app, domain, false, now) {
                ctx.sink.emit(ev);
            }
        }
        if !tick(&mut ctx.shutdown, Duration::from_secs(10)).await {
            break;
        }
    }
}

async fn resolve_domains(domains: &[String]) -> HashMap<IpAddr, String> {
    let mut map = HashMap::new();
    for domain in domains {
        let host = domain.trim_start_matches("*.");
        match tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((host, 443))).await {
            Ok(Ok(addrs)) => {
                for a in addrs {
                    map.insert(a.ip(), domain.clone());
                }
            }
            _ => tracing::debug!("không phân giải được {host}"),
        }
    }
    map
}

// ==================== Màn hình ====================

async fn display_task(mut ctx: MonitorContext) {
    let mut tracker = DisplayTracker::default();
    loop {
        for ev in tracker.observe(platform::monitor_count()) {
            ctx.sink.emit(ev);
        }
        if !tick(&mut ctx.shutdown, Duration::from_secs(5)).await {
            break;
        }
    }
}

// ==================== Clipboard ====================

async fn clipboard_task(mut ctx: MonitorContext) {
    let mut last_seq = platform::clipboard_sequence();
    let mut sys = System::new();
    while tick(&mut ctx.shutdown, Duration::from_secs(1)).await {
        let seq = platform::clipboard_sequence();
        if seq == last_seq {
            continue;
        }
        last_seq = seq;
        let Some((chars, owner_pid)) = platform::clipboard_text_info() else { continue };
        let source = owner_pid.and_then(platform::process_image_path).map(|p| app_display_name(&p));
        let from_self = owner_pid.is_some_and(|pid| is_own_process(&mut sys, pid, ctx.self_pid));
        let from_managed = match (owner_pid, ctx.managed()) {
            (Some(pid), Some(m)) => m.owns_cmdline(&cmdline_of(&mut sys, pid)),
            _ => false,
        };
        if let Some(ev) = clipboard_event(chars, source.as_deref(), from_managed, from_self) {
            ctx.sink.emit(ev);
        }
    }
}

/// Dùng trong session để ghi các sự kiện do chính ứng dụng tạo ra (IDE_LAUNCHED...).
pub fn emit_simple(sink: &EventSink, kind: &'static str, title: impl Into<String>) {
    sink.emit(EventDraft::new(kind).app("ExamClient").title(title));
}
