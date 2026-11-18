//! Client HTTP cho API v2. Chỉ lo việc gọi và phân loại lỗi; không retry (uploader/heartbeat tự quyết).

use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use futures_util::StreamExt;
use proto::{
    ApiResponse, EndAttemptRequest, EventBatchRequest, EventBatchResponse, EventItem, HeartbeatResponse,
    StartAttemptRequest, StartAttemptResponse, StudentExam, StudentLoginRequest, StudentLoginResponse,
};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// Chưa đăng nhập hoặc token hết hạn/không hợp lệ (server trả 401 hoặc 403): phải đăng nhập lại.
    #[error("phiên đăng nhập hết hạn hoặc không hợp lệ ({status})")]
    Unauthorized { status: u16, message: String },
    /// Request bị server từ chối vì sai dữ liệu (400, 404, 409, 422...). Gửi lại y nguyên vẫn sẽ lỗi
    /// (trừ 409 do hai lô cùng seq, xem [`ApiError::is_retryable`]).
    #[error("server từ chối ({status}): {message}")]
    Rejected { status: u16, message: String },
    /// Lỗi phía server (5xx) hoặc quá tải (429): thử lại sau.
    #[error("server lỗi ({status}): {message}")]
    Server { status: u16, message: String },
    /// Không kết nối được, timeout...
    #[error("lỗi mạng: {0}")]
    Network(#[source] reqwest::Error),
    #[error("response không đúng định dạng: {0}")]
    Decode(String),
    #[error("lỗi ghi file: {0}")]
    Io(#[from] std::io::Error),
    #[error("file tải về sai SHA-256 (mong đợi {expected}, nhận {actual})")]
    ChecksumMismatch { expected: String, actual: String },
}

impl ApiError {
    /// Lỗi tạm thời, gửi lại sau là có thể thành công.
    pub fn is_retryable(&self) -> bool {
        match self {
            ApiError::Network(_) | ApiError::Server { .. } | ApiError::Decode(_) => true,
            // 409: hai lô trùng seq gửi cùng lúc, lần sau server sẽ lọc trùng.
            ApiError::Rejected { status, .. } => *status == 409,
            _ => false,
        }
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            ApiError::Unauthorized { status, .. }
            | ApiError::Rejected { status, .. }
            | ApiError::Server { status, .. } => Some(*status),
            _ => None,
        }
    }
}

/// Clone rẻ; các bản clone dùng chung token, nên đăng nhập lại ở một chỗ thì mọi task đều thấy token mới.
#[derive(Clone)]
pub struct ApiClient {
    http: reqwest::Client,
    base_url: String,
    token: Arc<RwLock<Option<String>>>,
}

impl ApiClient {
    /// `base_url` ví dụ `https://ailogs.ptit.edu.vn/be-logs` (không có `/` ở cuối cũng được).
    pub fn new(base_url: &str, user_agent: &str) -> Result<Self, ApiError> {
        let http = reqwest::Client::builder()
            .user_agent(user_agent)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(ApiError::Network)?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            token: Arc::new(RwLock::new(None)),
        })
    }

    pub fn set_token(&self, token: impl Into<String>) {
        *self.token.write().expect("token lock poisoned") = Some(token.into());
    }

    pub fn clear_token(&self) {
        *self.token.write().expect("token lock poisoned") = None;
    }

    pub async fn login(&self, username: &str, password: &str) -> Result<StudentLoginResponse, ApiError> {
        let body = StudentLoginRequest { username: username.to_string(), password: password.to_string() };
        self.call(Method::POST, "/api/v2/auth/login", Some(&body)).await
    }

    pub async fn my_exams(&self) -> Result<Vec<StudentExam>, ApiError> {
        self.call::<(), _>(Method::GET, "/api/v2/me/exams", None).await
    }

    pub async fn start_attempt(&self, req: &StartAttemptRequest) -> Result<StartAttemptResponse, ApiError> {
        self.call(Method::POST, "/api/v2/attempts", Some(req)).await
    }

    pub async fn send_events(&self, attempt_id: i64, events: &[EventItem]) -> Result<EventBatchResponse, ApiError> {
        let path = format!("/api/v2/attempts/{attempt_id}/events");
        self.call(Method::POST, &path, Some(&EventBatchRequest { events })).await
    }

    pub async fn heartbeat(&self, attempt_id: i64) -> Result<HeartbeatResponse, ApiError> {
        let path = format!("/api/v2/attempts/{attempt_id}/heartbeat");
        self.call::<(), _>(Method::POST, &path, None).await
    }

    pub async fn end_attempt(&self, attempt_id: i64, reason: Option<&str>) -> Result<(), ApiError> {
        let path = format!("/api/v2/attempts/{attempt_id}/end");
        let body = EndAttemptRequest { reason: reason.map(str::to_string) };
        self.call_no_data(Method::POST, &path, Some(&body)).await
    }

    /// Tải .vsix về `dest`, kiểm tra SHA-256 trước khi đổi tên file tạm thành file đích.
    pub async fn download_vsix(
        &self,
        attempt_id: i64,
        extension_id: &str,
        expected_sha256: &str,
        dest: &Path,
    ) -> Result<(), ApiError> {
        let path = format!("/api/v2/attempts/{attempt_id}/extensions/{extension_id}/vsix");
        let resp = self
            .request(Method::GET, &path)
            .timeout(Duration::from_secs(300))
            .send()
            .await
            .map_err(ApiError::Network)?;
        let resp = check_status(resp).await?;

        let tmp = dest.with_extension("part");
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut hasher = Sha256::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(ApiError::Network)?;
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);

        let actual = hex::encode(hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected_sha256) {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::ChecksumMismatch { expected: expected_sha256.to_string(), actual });
        }
        tokio::fs::rename(&tmp, dest).await?;
        Ok(())
    }

    // ==================== nội bộ ====================

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut req = self.http.request(method, format!("{}{}", self.base_url, path));
        if let Some(token) = self.token.read().expect("token lock poisoned").as_deref() {
            req = req.bearer_auth(token);
        }
        req
    }

    async fn call<B: Serialize, T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T, ApiError> {
        let envelope: ApiResponse<T> = self.send(method, path, body).await?;
        envelope.data.ok_or_else(|| ApiError::Decode(format!("thiếu trường data ở {path}")))
    }

    async fn call_no_data<B: Serialize>(&self, method: Method, path: &str, body: Option<&B>) -> Result<(), ApiError> {
        let _: ApiResponse<serde_json::Value> = self.send(method, path, body).await?;
        Ok(())
    }

    async fn send<B: Serialize, T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<ApiResponse<T>, ApiError> {
        let mut req = self.request(method, path);
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = req.send().await.map_err(ApiError::Network)?;
        let resp = check_status(resp).await?;
        let bytes = resp.bytes().await.map_err(ApiError::Network)?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }
}

/// Đổi response lỗi thành [`ApiError`], lấy `message` từ body nếu server trả `ApiResponse.fail`.
async fn check_status(resp: reqwest::Response) -> Result<reqwest::Response, ApiError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let text = resp.text().await.unwrap_or_default();
    let envelope = serde_json::from_str::<ApiResponse<serde_json::Value>>(&text).ok();
    // 403 dạng ApiResponse là lỗi nghiệp vụ (vd không có tên trong ca thi); 403 của bộ lọc JWT
    // (token hết hạn/sai) là body lỗi mặc định của Spring.
    let business_forbidden = status == StatusCode::FORBIDDEN && envelope.is_some();
    let message = envelope
        .and_then(|r| r.message)
        .unwrap_or_else(|| text.chars().take(200).collect());
    let code = status.as_u16();
    Err(match status {
        StatusCode::FORBIDDEN if business_forbidden => ApiError::Rejected { status: code, message },
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ApiError::Unauthorized { status: code, message },
        StatusCode::TOO_MANY_REQUESTS => ApiError::Server { status: code, message },
        s if s.is_server_error() => ApiError::Server { status: code, message },
        _ => ApiError::Rejected { status: code, message },
    })
}
