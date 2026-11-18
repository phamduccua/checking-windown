//! Gửi sự kiện trong hàng đợi lên server.
//!
//! - Thành công (kể cả bản server báo trùng): xoá khỏi hàng đợi.
//! - Lỗi tạm thời (mạng, 5xx, 429, 409): giữ nguyên, thử lại với backoff tăng dần có jitter.
//! - 401/403 do token: dừng gửi, báo cần đăng nhập lại; gửi tiếp khi có token mới.
//! - Server từ chối dữ liệu (400, 422...): chia đôi lô để tìm sự kiện hỏng; lô 1 sự kiện vẫn bị từ chối
//!   thì bỏ sự kiện đó, vì giữ lại sẽ chặn cả hàng đợi mãi mãi.
//! - 404 (lần làm bài không tồn tại hoặc không thuộc người này): bỏ toàn bộ sự kiện của lần làm bài đó.

use std::sync::Arc;
use std::time::Duration;

use rand::Rng;
use tokio::sync::{watch, Notify};

use crate::api::{ApiClient, ApiError};
use crate::queue::EventQueue;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// Chưa gửi lần nào.
    Unknown,
    Online,
    /// Mất kết nối hoặc server lỗi; đang thử lại.
    Offline,
    /// Token hết hạn: cần đăng nhập lại.
    AuthExpired,
}

#[derive(Debug, Clone, Copy)]
pub struct UploaderConfig {
    pub max_batch: usize,
    /// Chu kỳ gửi khi không có sự kiện mới đánh thức.
    pub flush_interval: Duration,
    pub min_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for UploaderConfig {
    fn default() -> Self {
        Self {
            max_batch: 200,
            flush_interval: Duration::from_secs(5),
            min_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushOutcome {
    /// Hàng đợi đã trống.
    Drained,
    /// Lỗi tạm thời, còn sự kiện chưa gửi.
    Retry,
    AuthExpired,
}

pub struct Uploader {
    api: ApiClient,
    queue: Arc<EventQueue>,
    cfg: UploaderConfig,
    batch_size: usize,
}

impl Uploader {
    pub fn new(api: ApiClient, queue: Arc<EventQueue>, cfg: UploaderConfig) -> Self {
        Self { api, queue, batch_size: cfg.max_batch.max(1), cfg }
    }

    /// Gửi đến khi hàng đợi trống hoặc gặp lỗi không gửi tiếp được.
    pub async fn flush_once(&mut self) -> FlushOutcome {
        let attempts = match self.queue.pending_attempts() {
            Ok(a) => a,
            Err(e) => {
                tracing::error!("không đọc được hàng đợi: {e}");
                return FlushOutcome::Retry;
            }
        };

        for attempt_id in attempts {
            loop {
                let batch = match self.queue.peek(attempt_id, self.batch_size) {
                    Ok(b) => b,
                    Err(e) => {
                        tracing::error!("không đọc được hàng đợi: {e}");
                        return FlushOutcome::Retry;
                    }
                };
                if batch.is_empty() {
                    break;
                }
                let seqs: Vec<i64> = batch.iter().map(|e| e.seq).collect();

                match self.api.send_events(attempt_id, &batch).await {
                    Ok(resp) => {
                        tracing::debug!(attempt_id, accepted = resp.accepted, duplicates = resp.duplicates, "đã gửi lô");
                        if let Err(e) = self.queue.ack(attempt_id, &seqs) {
                            tracing::error!("không xoá được sự kiện đã gửi: {e}");
                            return FlushOutcome::Retry;
                        }
                        self.batch_size = self.cfg.max_batch.max(1);
                    }
                    Err(ApiError::Unauthorized { .. }) => return FlushOutcome::AuthExpired,
                    Err(e) if e.is_retryable() => {
                        tracing::warn!(attempt_id, "gửi lô thất bại, sẽ thử lại: {e}");
                        return FlushOutcome::Retry;
                    }
                    Err(e) if e.status() == Some(404) => {
                        let dropped = self.queue.drop_attempt(attempt_id).unwrap_or(0);
                        tracing::warn!(attempt_id, dropped, "server không nhận lần làm bài này, bỏ sự kiện: {e}");
                        break;
                    }
                    Err(e) if batch.len() > 1 => {
                        self.batch_size = (batch.len() / 2).max(1);
                        tracing::warn!(attempt_id, next_batch = self.batch_size, "lô bị từ chối, chia nhỏ để tìm sự kiện hỏng: {e}");
                    }
                    Err(e) => {
                        tracing::error!(attempt_id, seq = seqs[0], "bỏ sự kiện server không chấp nhận: {e}");
                        if self.queue.ack(attempt_id, &seqs).is_err() {
                            return FlushOutcome::Retry;
                        }
                    }
                }
            }
        }
        FlushOutcome::Drained
    }

    /// Chạy đến khi `shutdown` chuyển sang true. `wake` được báo mỗi khi có sự kiện mới hoặc token mới.
    pub async fn run(
        mut self,
        wake: Arc<Notify>,
        mut shutdown: watch::Receiver<bool>,
        state: watch::Sender<LinkState>,
    ) {
        let mut backoff = self.cfg.min_backoff;
        loop {
            if *shutdown.borrow() {
                break;
            }
            let outcome = self.flush_once().await;
            let wait = match outcome {
                FlushOutcome::Drained => {
                    backoff = self.cfg.min_backoff;
                    state.send_if_modified(|s| std::mem::replace(s, LinkState::Online) != LinkState::Online);
                    self.cfg.flush_interval
                }
                FlushOutcome::Retry => {
                    state.send_if_modified(|s| std::mem::replace(s, LinkState::Offline) != LinkState::Offline);
                    let wait = with_jitter(backoff);
                    backoff = (backoff * 2).min(self.cfg.max_backoff);
                    wait
                }
                FlushOutcome::AuthExpired => {
                    state.send_if_modified(|s| std::mem::replace(s, LinkState::AuthExpired) != LinkState::AuthExpired);
                    // Chờ token mới (wake) hoặc thử lại thưa.
                    self.cfg.max_backoff
                }
            };
            // Khi đang lỗi thì không để sự kiện mới đánh thức sớm, tránh dồn request lên server đang hỏng.
            let wake_early = outcome == FlushOutcome::Drained || outcome == FlushOutcome::AuthExpired;
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = wake.notified(), if wake_early => {}
                _ = shutdown.changed() => {}
            }
        }
    }
}

/// Ngẫu nhiên trong [d/2, d] để hàng trăm máy mất mạng cùng lúc không gửi lại đồng loạt.
fn with_jitter(d: Duration) -> Duration {
    let ms = d.as_millis().max(2) as u64;
    Duration::from_millis(rand::thread_rng().gen_range(ms / 2..=ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::EventDraft;
    use proto::event_type;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    fn ok_body(accepted: u32) -> serde_json::Value {
        serde_json::json!({"success": true, "message": "success", "data": {"accepted": accepted, "duplicates": 0}})
    }

    async fn setup(server: &MockServer, n: usize) -> (Uploader, Arc<EventQueue>) {
        let queue = Arc::new(EventQueue::open_in_memory().unwrap());
        for i in 0..n {
            queue.enqueue(7, EventDraft::new(event_type::FOCUS_CHANGE).title(format!("t{i}"))).unwrap();
        }
        let api = ApiClient::new(&server.uri(), "test").unwrap();
        api.set_token("tok");
        let cfg = UploaderConfig { max_batch: 4, ..Default::default() };
        (Uploader::new(api, queue.clone(), cfg), queue)
    }

    #[tokio::test]
    async fn drains_queue_in_batches() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v2/attempts/7/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok_body(4)))
            .expect(3)
            .mount(&server)
            .await;
        let (mut up, queue) = setup(&server, 10).await;

        assert_eq!(up.flush_once().await, FlushOutcome::Drained);
        assert_eq!(queue.pending_count(7).unwrap(), 0);
    }

    #[tokio::test]
    async fn keeps_events_on_server_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let (mut up, queue) = setup(&server, 3).await;

        assert_eq!(up.flush_once().await, FlushOutcome::Retry);
        assert_eq!(queue.pending_count(7).unwrap(), 3);
    }

    #[tokio::test]
    async fn stops_on_expired_token() {
        let server = MockServer::start().await;
        // Body lỗi mặc định của Spring (không phải ApiResponse) = lỗi token.
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({"status": 403, "error": "Forbidden"})))
            .mount(&server)
            .await;
        let (mut up, queue) = setup(&server, 2).await;

        assert_eq!(up.flush_once().await, FlushOutcome::AuthExpired);
        assert_eq!(queue.pending_count(7).unwrap(), 2);
    }

    /// Server từ chối mọi lô có chứa seq 3: uploader phải tách được seq 3 ra, bỏ nó, và gửi hết phần còn lại.
    #[tokio::test]
    async fn isolates_and_drops_poison_event() {
        struct RejectSeq3;
        impl Respond for RejectSeq3 {
            fn respond(&self, req: &Request) -> ResponseTemplate {
                let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                let events = body["events"].as_array().unwrap();
                if events.iter().any(|e| e["seq"] == 3) {
                    ResponseTemplate::new(400).set_body_json(serde_json::json!({"success": false, "message": "Dữ liệu không hợp lệ", "data": null}))
                } else {
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"success": true, "message": "success", "data": {"accepted": events.len(), "duplicates": 0}}))
                }
            }
        }
        let server = MockServer::start().await;
        Mock::given(method("POST")).respond_with(RejectSeq3).mount(&server).await;
        let (mut up, queue) = setup(&server, 6).await;

        assert_eq!(up.flush_once().await, FlushOutcome::Drained);
        assert_eq!(queue.pending_count(7).unwrap(), 0);

        let sent: Vec<i64> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.method.as_str() == "POST")
            .filter_map(|r| {
                let v: serde_json::Value = serde_json::from_slice(&r.body).ok()?;
                let events = v["events"].as_array()?.clone();
                (!events.iter().any(|e| e["seq"] == 3)).then_some(events)
            })
            .flatten()
            .map(|e| e["seq"].as_i64().unwrap())
            .collect();
        let mut sent = sent;
        sent.sort();
        assert_eq!(sent, vec![1, 2, 4, 5, 6]);
    }

    #[tokio::test]
    async fn drops_attempt_on_404() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({"success": false, "message": "Không tìm thấy lần làm bài #7", "data": null})))
            .mount(&server)
            .await;
        let (mut up, queue) = setup(&server, 3).await;

        assert_eq!(up.flush_once().await, FlushOutcome::Drained);
        assert_eq!(queue.pending_count(7).unwrap(), 0);
    }
}
