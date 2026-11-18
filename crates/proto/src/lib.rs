//! Hợp đồng API v2 giữa ứng dụng thi và server `checking-be`.
//!
//! Tên trường dùng camelCase giống Jackson. Giờ server dạng `LocalDateTime` (không có múi giờ, là giờ Việt Nam)
//! được đọc thành [`NaiveDateTime`]. Giờ client gửi lên luôn là UTC có hậu tố `Z`.
//! Enum có biến thể `Unknown` để client cũ vẫn chạy khi server thêm giá trị mới.

use chrono::{DateTime, FixedOffset, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

// ==================== Bao response ====================

/// Mọi response v2 (trừ tải file) đều có dạng này.
#[derive(Debug, Clone, Deserialize)]
pub struct ApiResponse<T> {
    pub success: bool,
    pub message: Option<String>,
    pub data: Option<T>,
}

// ==================== Đăng nhập ====================

#[derive(Debug, Clone, Serialize)]
pub struct StudentLoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudentLoginResponse {
    pub access_token: String,
    pub token_type: String,
    /// Số giây còn hiệu lực.
    pub expires_in: u64,
    pub username: String,
    pub fullname: Option<String>,
}

// ==================== Ca thi ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WindowMode {
    Fullscreen,
    Maximized,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IdePolicy {
    WebOnly,
    VscodeOptional,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudentExam {
    pub id: i64,
    pub name: String,
    pub subject: String,
    pub start_time: NaiveDateTime,
    pub end_time: NaiveDateTime,
    pub window_mode: WindowMode,
    pub ide_policy: IdePolicy,
}

// ==================== Lần làm bài ====================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartAttemptRequest {
    pub exam_session_id: i64,
    pub device_id: Option<String>,
    pub client_version: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllowedExtension {
    pub extension_id: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeConfig {
    pub policy: IdePolicy,
    #[serde(default)]
    pub allowed_extensions: Vec<AllowedExtension>,
}

/// Danh sách để client tự phát hiện. Server đã chuẩn hoá chữ thường.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardConfig {
    #[serde(default)]
    pub blocked_extensions: Vec<String>,
    #[serde(default)]
    pub ai_domains: Vec<String>,
    #[serde(default)]
    pub review_apps: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartAttemptResponse {
    pub attempt_id: i64,
    /// Chỉ trả về một lần; gắn vào header `X-App-Token` cho các domain trong `allowed_domains`.
    pub exam_token: String,
    pub token_expires_at: NaiveDateTime,
    pub exam_session_id: i64,
    pub subject: String,
    pub exam_url: String,
    pub window_mode: WindowMode,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    pub heartbeat_sec: u64,
    pub ide: IdeConfig,
    #[serde(default)]
    pub guard: GuardConfig,
}

// ==================== Sự kiện ====================

/// Một sự kiện gửi lên server. `seq` do hàng đợi cục bộ đánh, duy nhất trong một lần làm bài.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventItem {
    pub seq: i64,
    #[serde(rename = "type")]
    pub event_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub client_time: DateTime<Utc>,
    #[serde(default)]
    pub ide_managed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventBatchRequest<'a> {
    pub events: &'a [EventItem],
}

#[derive(Debug, Clone, Deserialize)]
pub struct EventBatchResponse {
    pub accepted: u32,
    pub duplicates: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AttemptStatus {
    Active,
    Lost,
    Ended,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatResponse {
    pub status: AttemptStatus,
    pub server_time: DateTime<FixedOffset>,
    pub heartbeat_sec: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct EndAttemptRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Loại sự kiện client gửi (khớp `EventType` phía server).
pub mod event_type {
    pub const FOCUS_CHANGE: &str = "FOCUS_CHANGE";
    pub const EXAM_BLUR: &str = "EXAM_BLUR";
    pub const WINDOW_SHRINK: &str = "WINDOW_SHRINK";
    pub const MONITOR_COUNT: &str = "MONITOR_COUNT";
    pub const MULTI_MONITOR: &str = "MULTI_MONITOR";
    pub const SUSPICIOUS_PROCESS: &str = "SUSPICIOUS_PROCESS";
    pub const AI_IDE_RUNNING: &str = "AI_IDE_RUNNING";
    pub const EXTERNAL_VSCODE: &str = "EXTERNAL_VSCODE";
    pub const AI_EXTENSION_INSTALLED: &str = "AI_EXTENSION_INSTALLED";
    pub const AI_EXTENSION_ACTIVE: &str = "AI_EXTENSION_ACTIVE";
    pub const EXTENSION_ADDED: &str = "EXTENSION_ADDED";
    pub const AI_NETWORK: &str = "AI_NETWORK";
    pub const CLIPBOARD_LARGE: &str = "CLIPBOARD_LARGE";
    pub const IDE_LAUNCHED: &str = "IDE_LAUNCHED";
    pub const IDE_CLOSED: &str = "IDE_CLOSED";
    /// Trang thi cố đi tới domain ngoài danh sách được phép (đã bị chặn).
    pub const NAVIGATION_BLOCKED: &str = "NAVIGATION_BLOCKED";
}

#[cfg(test)]
mod tests {
    use super::*;

    /// JSON lấy nguyên văn từ server khi chạy thử end-to-end.
    #[test]
    fn decodes_start_attempt_response_from_server() {
        let json = r#"{"success":true,"message":"success","data":{"attemptId":1,"examToken":"Dr5ir9Tl7K3GVSy4sSpLPMu9QdIlQoPG1OqXhrIqC6I","tokenExpiresAt":"2026-11-18T13:25:52","examSessionId":1,"subject":"code","examUrl":"https://aicode.ptit.edu.vn/code/","windowMode":"MAXIMIZED","allowedDomains":["aicode.ptit.edu.vn"],"heartbeatSec":15,"ide":{"policy":"VSCODE_OPTIONAL","allowedExtensions":[]},"guard":{"blockedExtensions":["github.copilot"],"aiDomains":["api.openai.com"],"reviewApps":["cursor.exe"]}}}"#;
        let resp: ApiResponse<StartAttemptResponse> = serde_json::from_str(json).unwrap();
        let data = resp.data.unwrap();
        assert_eq!(data.attempt_id, 1);
        assert_eq!(data.window_mode, WindowMode::Maximized);
        assert_eq!(data.ide.policy, IdePolicy::VscodeOptional);
        assert_eq!(data.guard.blocked_extensions, vec!["github.copilot"]);
    }

    #[test]
    fn decodes_heartbeat_with_offset_and_unknown_status() {
        let json = r#"{"status":"PAUSED","serverTime":"2026-11-18T11:14:05.9299684+07:00","heartbeatSec":15}"#;
        let hb: HeartbeatResponse = serde_json::from_str(json).unwrap();
        assert_eq!(hb.status, AttemptStatus::Unknown);
        assert_eq!(hb.heartbeat_sec, 15);
    }

    #[test]
    fn decodes_exam_list_with_fractional_seconds() {
        let json = r#"[{"id":1,"name":"Ca thử","subject":"code","startTime":"2026-11-18T11:05:52.123","endTime":"2026-11-18T13:10:52","windowMode":"FULLSCREEN","idePolicy":"WEB_ONLY"}]"#;
        let exams: Vec<StudentExam> = serde_json::from_str(json).unwrap();
        assert_eq!(exams[0].ide_policy, IdePolicy::WebOnly);
    }

    #[test]
    fn event_serializes_as_server_expects() {
        let ev = EventItem {
            seq: 3,
            event_type: event_type::FOCUS_CHANGE.into(),
            app: Some("Code.exe".into()),
            exe: None,
            title: Some("bai.py".into()),
            client_time: "2026-11-18T04:12:22.364Z".parse().unwrap(),
            ide_managed: true,
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["type"], "FOCUS_CHANGE");
        assert_eq!(v["clientTime"], "2026-11-18T04:12:22.364Z");
        assert_eq!(v["ideManaged"], true);
        assert!(v.get("exe").is_none());
    }
}
