//! Lõi giám sát của ứng dụng thi (client v2).
//!
//! Luồng dữ liệu: bộ thu thập (monitor) -> [`event::EventSink`] -> [`queue::EventQueue`] (SQLite)
//! -> [`uploader::Uploader`] -> server. Heartbeat chạy song song để server biết máy còn kết nối.

pub mod api;
pub mod event;
pub mod guard;
pub mod ide;
pub mod monitor;
pub mod platform;
pub mod queue;
pub mod session;
pub mod uploader;
