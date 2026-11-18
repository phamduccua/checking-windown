//! Hệ điều hành chưa được hỗ trợ đầy đủ (Linux, macOS): các hàm trả về "không có dữ liệu" để crate vẫn
//! biên dịch và phần dùng chung (tiến trình, extension, hàng đợi, heartbeat) vẫn chạy.
//!
//! Ghi chú khi triển khai:
//! - Linux X11: `_NET_ACTIVE_WINDOW` (x11rb); Wayland không cho ứng dụng thường đọc cửa sổ đang dùng.
//! - macOS: `NSWorkspace.frontmostApplication`; đọc tiêu đề cửa sổ cần quyền Accessibility.

use std::net::IpAddr;

pub fn foreground_window() -> Option<(u32, String)> {
    None
}

pub fn process_image_path(_pid: u32) -> Option<String> {
    None
}

pub fn monitor_count() -> u32 {
    1
}

pub fn clipboard_sequence() -> u32 {
    0
}

pub fn clipboard_text_info() -> Option<(usize, Option<u32>)> {
    None
}

pub fn established_tcp_connections() -> Vec<(IpAddr, u32)> {
    Vec::new()
}

/// Không có hook: bộ theo dõi cửa sổ chỉ chạy theo chu kỳ (và ở đây luôn trả None).
pub struct ForegroundHook;

impl ForegroundHook {
    pub fn start(_notify: tokio::sync::mpsc::UnboundedSender<()>) -> Self {
        ForegroundHook
    }
}
