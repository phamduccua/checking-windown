//! Lớp phụ thuộc hệ điều hành. Phần còn lại của crate (hàng đợi, gửi log, logic phát hiện trong `guard`)
//! dùng chung cho mọi hệ điều hành và chỉ gọi các hàm dưới đây.
//!
//! | Chức năng              | Windows                         | Linux / macOS            |
//! |------------------------|---------------------------------|--------------------------|
//! | Cửa sổ đang dùng       | SetWinEventHook + GetForeground | chưa hỗ trợ              |
//! | Clipboard              | GetClipboardSequenceNumber      | chưa hỗ trợ              |
//! | Số màn hình            | GetSystemMetrics                | chưa hỗ trợ              |
//! | Kết nối TCP theo PID   | GetExtendedTcpTable             | chưa hỗ trợ              |
//! | Tiến trình             | sysinfo (dùng chung)            | sysinfo (dùng chung)     |
//!
//! Khi thêm hệ điều hành mới: tạo `linux.rs` / `macos.rs` với cùng các hàm public như `windows.rs`.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(windows))]
mod unsupported;
#[cfg(not(windows))]
pub use self::unsupported::*;

/// Hệ điều hành hiện tại có theo dõi được cửa sổ / clipboard / màn hình / mạng hay không.
/// Ứng dụng nên cảnh báo giám thị nếu false (chỉ còn giám sát tiến trình và extension).
pub const FULL_MONITORING_SUPPORTED: bool = cfg!(windows);
