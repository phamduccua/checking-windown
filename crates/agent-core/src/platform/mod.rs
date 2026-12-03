//! Lớp phụ thuộc hệ điều hành. Phần còn lại của crate (hàng đợi, gửi log, logic phát hiện trong `guard`)
//! dùng chung cho mọi hệ điều hành và chỉ gọi các hàm dưới đây.
//!
//! | Chức năng              | Windows                         | macOS                                 | Linux       |
//! |------------------------|---------------------------------|---------------------------------------|-------------|
//! | Cửa sổ đang dùng       | SetWinEventHook + GetForeground | CGWindowListCopyWindowInfo (quét 2s)  | chưa hỗ trợ |
//! | Clipboard              | GetClipboardSequenceNumber      | NSPasteboard.changeCount              | chưa hỗ trợ |
//! | Số màn hình            | GetSystemMetrics                | CGGetActiveDisplayList                | chưa hỗ trợ |
//! | Kết nối TCP theo PID   | GetExtendedTcpTable             | lsof                                  | chưa hỗ trợ |
//! | Tiến trình             | sysinfo (dùng chung)            | sysinfo (dùng chung)                  | sysinfo     |
//!
//! Khi thêm hệ điều hành mới: tạo `linux.rs` với cùng các hàm public như `windows.rs`.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use self::macos::*;

#[cfg(any(target_os = "macos", test))]
mod lsof;

#[cfg(not(any(windows, target_os = "macos")))]
mod unsupported;
#[cfg(not(any(windows, target_os = "macos")))]
pub use self::unsupported::*;

/// Hệ điều hành hiện tại có theo dõi được cửa sổ / clipboard / màn hình / mạng hay không.
/// Ứng dụng nên cảnh báo giám thị nếu false (chỉ còn giám sát tiến trình và extension).
pub const FULL_MONITORING_SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));
