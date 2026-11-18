//! Triển khai Windows (Win32). Mọi `unsafe` của crate nằm ở đây.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE_ESTAB, TCP_TABLE_OWNER_PID_ALL,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, GetClipboardOwner, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard,
};
use windows::Win32::System::Memory::GlobalSize;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, PostThreadMessageW, EVENT_OBJECT_NAMECHANGE, EVENT_SYSTEM_FOREGROUND, MSG, OBJID_WINDOW,
    SM_CMONITORS, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT,
};

/// Cửa sổ đang được dùng: (pid, tiêu đề). None nếu không có cửa sổ foreground (vd màn hình khoá).
pub fn foreground_window() -> Option<(u32, String)> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        Some((window_pid(hwnd)?, window_title(hwnd)))
    }
}

unsafe fn window_pid(hwnd: HWND) -> Option<u32> {
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    (pid != 0).then_some(pid)
}

unsafe fn window_title(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let n = GetWindowTextW(hwnd, &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Đường dẫn đầy đủ của file exe. Không cần quyền admin với tiến trình cùng người dùng.
pub fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32768];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut size);
        let _ = CloseHandle(handle);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    }
}

pub fn monitor_count() -> u32 {
    unsafe { GetSystemMetrics(SM_CMONITORS).max(0) as u32 }
}

// ==================== Clipboard ====================

pub fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// (số ký tự văn bản trong clipboard, pid của ứng dụng đã sao chép). Không đọc nội dung.
pub fn clipboard_text_info() -> Option<(usize, Option<u32>)> {
    unsafe {
        let owner_pid = GetClipboardOwner().ok().and_then(|h| window_pid(h));
        IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).ok()?;
        OpenClipboard(HWND::default()).ok()?;
        let chars = GetClipboardData(CF_UNICODETEXT.0 as u32)
            .ok()
            .map(|h: HANDLE| GlobalSize(HGLOBAL(h.0)) / 2)
            .map(|n| n.saturating_sub(1)); // bỏ ký tự kết thúc chuỗi
        let _ = CloseClipboard();
        Some((chars?, owner_pid))
    }
}

// ==================== Kết nối TCP ====================

/// Các kết nối TCP đang ESTABLISHED: (IP đích, pid). Không cần quyền admin.
pub fn established_tcp_connections() -> Vec<(IpAddr, u32)> {
    let mut out = Vec::new();
    unsafe {
        if let Some(buf) = tcp_table(AF_INET.0 as u32) {
            let count = u32::from_ne_bytes(buf[0..4].try_into().unwrap()) as usize;
            let rows = buf.as_ptr().add(4) as *const MIB_TCPROW_OWNER_PID;
            for i in 0..count {
                let row = std::ptr::read_unaligned(rows.add(i));
                if row.dwState == MIB_TCP_STATE_ESTAB.0 as u32 {
                    out.push((IpAddr::V4(Ipv4Addr::from(row.dwRemoteAddr.to_ne_bytes())), row.dwOwningPid));
                }
            }
        }
        if let Some(buf) = tcp_table(AF_INET6.0 as u32) {
            let count = u32::from_ne_bytes(buf[0..4].try_into().unwrap()) as usize;
            let rows = buf.as_ptr().add(4) as *const MIB_TCP6ROW_OWNER_PID;
            for i in 0..count {
                let row = std::ptr::read_unaligned(rows.add(i));
                if row.dwState == MIB_TCP_STATE_ESTAB.0 as u32 {
                    let ip = Ipv6Addr::from(row.ucRemoteAddr);
                    // IPv4 ánh xạ qua IPv6 (::ffff:a.b.c.d) -> đưa về IPv4 để so với kết quả phân giải DNS.
                    let ip = ip.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(ip));
                    out.push((ip, row.dwOwningPid));
                }
            }
        }
    }
    out
}

unsafe fn tcp_table(family: u32) -> Option<Vec<u8>> {
    let mut size = 0u32;
    // Lần 1 lấy kích thước; bảng có thể lớn lên giữa hai lần gọi nên thử vài lần.
    let _ = GetExtendedTcpTable(None, &mut size, false, family, TCP_TABLE_OWNER_PID_ALL, 0);
    for _ in 0..3 {
        let mut buf = vec![0u8; size as usize + 4096];
        size = buf.len() as u32;
        let rc = GetExtendedTcpTable(Some(buf.as_mut_ptr().cast()), &mut size, false, family, TCP_TABLE_OWNER_PID_ALL, 0);
        if rc == 0 {
            return Some(buf);
        }
    }
    None
}

// ==================== Hook đổi cửa sổ ====================

static HOOK_NOTIFY: Mutex<Option<tokio::sync::mpsc::UnboundedSender<()>>> = Mutex::new(None);

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // Đổi tên cửa sổ xảy ra liên tục ở mọi cửa sổ; chỉ quan tâm cửa sổ đang được dùng.
    if event == EVENT_OBJECT_NAMECHANGE && (id_object != OBJID_WINDOW.0 || hwnd != GetForegroundWindow()) {
        return;
    }
    if let Ok(guard) = HOOK_NOTIFY.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(());
        }
    }
}

/// Luồng riêng có vòng lặp message để nhận sự kiện đổi cửa sổ / đổi tiêu đề gần như tức thời.
/// Mỗi sự kiện chỉ "đánh thức" bộ theo dõi; việc đọc thông tin cửa sổ do bộ theo dõi tự làm.
pub struct ForegroundHook {
    thread_id: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

impl ForegroundHook {
    pub fn start(notify: tokio::sync::mpsc::UnboundedSender<()>) -> Self {
        *HOOK_NOTIFY.lock().expect("hook mutex poisoned") = Some(notify);
        let (tid_tx, tid_rx) = std::sync::mpsc::channel();
        let join = std::thread::Builder::new()
            .name("foreground-hook".into())
            .spawn(move || unsafe {
                let _ = tid_tx.send(GetCurrentThreadId());
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                let h1 = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(win_event_proc), 0, 0, flags);
                let h2 = SetWinEventHook(EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE, None, Some(win_event_proc), 0, 0, flags);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {}
                let _ = UnhookWinEvent(h1);
                let _ = UnhookWinEvent(h2);
            })
            .expect("không tạo được luồng hook");
        let thread_id = tid_rx.recv().unwrap_or(0);
        Self { thread_id, join: Some(join) }
    }
}

impl Drop for ForegroundHook {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        if let Ok(mut g) = HOOK_NOTIFY.lock() {
            *g = None;
        }
    }
}
