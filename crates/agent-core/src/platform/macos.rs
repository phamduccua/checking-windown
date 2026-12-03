//! Triển khai macOS (CoreGraphics, AppKit, libproc, lsof). Không cần quyền admin.
//!
//! Quyền hệ thống liên quan:
//! - Tiêu đề cửa sổ (`kCGWindowName`) chỉ đọc được khi ứng dụng có quyền **Ghi màn hình** (Screen Recording,
//!   macOS 10.15+). Chưa có quyền thì dùng tên ứng dụng làm tiêu đề: vẫn biết sinh viên chuyển sang ứng dụng
//!   nào, chỉ không biết tab / file nào.
//! - Không có khái niệm "chủ clipboard" như Windows: lấy ứng dụng đang dùng tại lúc phát hiện sao chép
//!   (quét mỗi giây nên gần như luôn là ứng dụng vừa sao chép).
//! - Kết nối TCP lấy qua `lsof`: chỉ thấy tiến trình của chính người dùng (đủ cho trình duyệt, IDE...).

use std::net::IpAddr;
use std::process::Command;

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{
    kCGNullWindowID, kCGWindowLayer, kCGWindowName, kCGWindowOwnerName, kCGWindowOwnerPID,
    CGGetActiveDisplayList, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
    CGWindowListCopyWindowInfo, CGWindowListOption,
};

type WindowInfo = CFDictionary<CFString, CFType>;

fn dict_number(d: &WindowInfo, key: &CFString) -> Option<i64> {
    d.get(key)?.downcast::<CFNumber>().ok()?.as_i64()
}

fn dict_string(d: &WindowInfo, key: &CFString) -> Option<String> {
    Some(d.get(key)?.downcast::<CFString>().ok()?.to_string())
}

/// Cửa sổ đang được dùng: (pid, tiêu đề). Danh sách cửa sổ của CoreGraphics xếp từ trước ra sau,
/// nên cửa sổ thường (layer 0) đầu tiên là cửa sổ đang ở trên cùng.
pub fn foreground_window() -> Option<(u32, String)> {
    let list = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    // SAFETY: CGWindowListCopyWindowInfo trả về mảng các CFDictionary có khoá CFString.
    let list: &CFArray<WindowInfo> = unsafe { list.cast_unchecked() };
    let (k_layer, k_pid, k_name, k_owner) =
        unsafe { (kCGWindowLayer, kCGWindowOwnerPID, kCGWindowName, kCGWindowOwnerName) };
    for i in 0..list.len() {
        let Some(win) = list.get(i) else { continue };
        if dict_number(&win, k_layer) != Some(0) {
            continue;
        }
        let Some(pid) = dict_number(&win, k_pid).and_then(|p| u32::try_from(p).ok()) else { continue };
        let title = dict_string(&win, k_name)
            .filter(|t| !t.trim().is_empty())
            .or_else(|| dict_string(&win, k_owner))
            .unwrap_or_default();
        return Some((pid, title));
    }
    None
}

/// Đường dẫn đầy đủ của file thực thi (vd `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`).
pub fn process_image_path(pid: u32) -> Option<String> {
    let pid = i32::try_from(pid).ok()?;
    let mut buf = vec![0u8; 4 * 1024]; // PROC_PIDPATHINFO_MAXSIZE
    // SAFETY: buf hợp lệ với đúng kích thước truyền vào.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).ok()
}

pub fn monitor_count() -> u32 {
    let mut count = 0u32;
    // SAFETY: chỉ hỏi số lượng (mảng null, max 0).
    let err = unsafe { CGGetActiveDisplayList(0, std::ptr::null_mut(), &mut count) };
    if err.0 != 0 {
        return 1;
    }
    count.max(1)
}

// ==================== Clipboard ====================

pub fn clipboard_sequence() -> u32 {
    objc2::rc::autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount() as u32)
}

/// (số ký tự văn bản trong clipboard, pid ứng dụng đang dùng). Chỉ đếm độ dài, không gửi nội dung đi đâu.
/// Độ dài tính theo UTF-16 giống bản Windows.
pub fn clipboard_text_info() -> Option<(usize, Option<u32>)> {
    let chars = objc2::rc::autoreleasepool(|_| {
        let pb = NSPasteboard::generalPasteboard();
        // SAFETY: hằng số AppKit, luôn hợp lệ.
        let ty = unsafe { NSPasteboardTypeString };
        pb.stringForType(ty).map(|s| s.length())
    })?;
    Some((chars, foreground_window().map(|(pid, _)| pid)))
}

// ==================== Kết nối TCP ====================

/// Các kết nối TCP đang ESTABLISHED: (IP đích, pid).
pub fn established_tcp_connections() -> Vec<(IpAddr, u32)> {
    let output = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-w", "-iTCP", "-sTCP:ESTABLISHED", "-Fpn"])
        .output();
    match output {
        // lsof trả mã 1 khi không có kết nối nào; vẫn đọc stdout.
        Ok(out) => super::lsof::parse_lsof(&String::from_utf8_lossy(&out.stdout)),
        Err(e) => {
            tracing::debug!("không chạy được lsof: {e}");
            Vec::new()
        }
    }
}

// ==================== Theo dõi đổi cửa sổ ====================

/// macOS không có hook toàn cục cho đổi cửa sổ mà không cần vòng lặp sự kiện ở luồng chính,
/// nên bộ theo dõi chạy theo chu kỳ. Khi khởi động, xin quyền Ghi màn hình để đọc được tiêu đề cửa sổ
/// (macOS hiện hộp thoại một lần; cấp quyền xong cần mở lại ứng dụng).
pub struct ForegroundHook;

impl ForegroundHook {
    pub fn start(_notify: tokio::sync::mpsc::UnboundedSender<()>) -> Self {
        if !window_titles_available() {
            tracing::warn!("chưa có quyền Ghi màn hình: chỉ ghi được tên ứng dụng, không có tiêu đề cửa sổ");
            CGRequestScreenCaptureAccess();
        }
        ForegroundHook
    }
}

/// Có đọc được tiêu đề cửa sổ của ứng dụng khác không (quyền Ghi màn hình).
pub fn window_titles_available() -> bool {
    CGPreflightScreenCaptureAccess()
}
