//! Một phiên làm bài trên máy: ghép các bộ thu thập, hàng đợi, uploader và heartbeat.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use proto::{AttemptStatus, StartAttemptResponse};
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;

use crate::api::{ApiClient, ApiError};
use crate::event::EventSink;
use crate::monitor::{self, MonitorContext, SharedManagedIde};
use crate::queue::EventQueue;
use crate::uploader::{FlushOutcome, LinkState, Uploader, UploaderConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeartbeatState {
    Unknown,
    Ok(AttemptStatus),
    /// Không gửi được (mất mạng, server lỗi); server sẽ đánh dấu LOST nếu kéo dài.
    Failing,
    AuthExpired,
}

#[derive(Debug, Clone)]
pub struct SessionOptions {
    pub uploader: UploaderConfig,
    /// Bật các bộ thu thập trên máy. Tắt trong test để chỉ chạy hàng đợi + uploader + heartbeat.
    pub enable_monitors: bool,
    pub home_dir: Option<PathBuf>,
    pub appdata_dir: Option<PathBuf>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            uploader: UploaderConfig::default(),
            enable_monitors: true,
            home_dir: home_dir(),
            appdata_dir: appdata_dir(),
        }
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
}

/// Thư mục dữ liệu ứng dụng của người dùng, nơi VS Code ghi log (`Code/logs`).
fn appdata_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home_dir().map(|h| h.join("Library").join("Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home_dir().map(|h| h.join(".config")))
    }
}

#[derive(Debug)]
pub struct EndReport {
    /// Số sự kiện chưa gửi được (vẫn nằm trong hàng đợi, lần mở ứng dụng sau sẽ gửi bù).
    pub pending_left: u64,
    /// Đã báo kết thúc cho server thành công chưa (nếu chưa, server tự đóng khi hết giờ).
    pub ended_on_server: bool,
}

pub struct ExamSession {
    attempt: StartAttemptResponse,
    api: ApiClient,
    queue: Arc<EventQueue>,
    sink: Option<EventSink>,
    wake: Arc<Notify>,
    heartbeat_wake: Arc<Notify>,
    shutdown_tx: watch::Sender<bool>,
    upload_rx: watch::Receiver<LinkState>,
    heartbeat_rx: watch::Receiver<HeartbeatState>,
    managed_ide: SharedManagedIde,
    uploader_cfg: UploaderConfig,
    writer: JoinHandle<()>,
    uploader: JoinHandle<()>,
    background: Vec<JoinHandle<()>>,
}

impl ExamSession {
    /// Phải gọi trong runtime tokio.
    pub fn start(api: ApiClient, queue: Arc<EventQueue>, attempt: StartAttemptResponse, opts: SessionOptions) -> Self {
        let attempt_id = attempt.attempt_id;
        let (sink, mut rx) = EventSink::channel();
        let wake = Arc::new(Notify::new());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (upload_tx, upload_rx) = watch::channel(LinkState::Unknown);
        let (heartbeat_tx, heartbeat_rx) = watch::channel(HeartbeatState::Unknown);
        let managed_ide: SharedManagedIde = Arc::new(RwLock::new(None));

        // Ghi sự kiện xuống SQLite theo thứ tự đến, rồi đánh thức uploader.
        let writer = {
            let queue = queue.clone();
            let wake = wake.clone();
            tokio::spawn(async move {
                while let Some(draft) = rx.recv().await {
                    if let Err(e) = queue.enqueue(attempt_id, draft) {
                        tracing::error!("không ghi được sự kiện xuống hàng đợi: {e}");
                    }
                    wake.notify_one();
                }
            })
        };

        let uploader = tokio::spawn(
            Uploader::new(api.clone(), queue.clone(), opts.uploader).run(wake.clone(), shutdown_rx.clone(), upload_tx),
        );

        let heartbeat_wake = Arc::new(Notify::new());
        let mut background = vec![tokio::spawn(heartbeat_loop(
            api.clone(),
            attempt_id,
            attempt.heartbeat_sec,
            heartbeat_tx,
            heartbeat_wake.clone(),
            shutdown_rx.clone(),
        ))];

        if opts.enable_monitors {
            background.extend(monitor::spawn_all(MonitorContext {
                sink: sink.clone(),
                guard: Arc::new(attempt.guard.clone()),
                managed_ide: managed_ide.clone(),
                shutdown: shutdown_rx,
                self_pid: std::process::id(),
                home_dir: opts.home_dir,
                appdata_dir: opts.appdata_dir,
            }));
        }

        Self {
            attempt,
            api,
            queue,
            sink: Some(sink),
            wake,
            heartbeat_wake,
            shutdown_tx,
            upload_rx,
            heartbeat_rx,
            managed_ide,
            uploader_cfg: opts.uploader,
            writer,
            uploader,
            background,
        }
    }

    pub fn attempt(&self) -> &StartAttemptResponse {
        &self.attempt
    }

    /// Để ứng dụng ghi các sự kiện của chính nó (thu nhỏ cửa sổ thi, mở VS Code...).
    pub fn sink(&self) -> EventSink {
        self.sink.clone().expect("phiên đã kết thúc")
    }

    pub fn upload_state(&self) -> watch::Receiver<LinkState> {
        self.upload_rx.clone()
    }

    /// Theo dõi giá trị này: `Ok(Ended)` nghĩa là server đã đóng lần làm bài (hết giờ / bị thay),
    /// ứng dụng phải gọi [`ExamSession::end`] và quay về màn hình chọn ca.
    pub fn heartbeat_state(&self) -> watch::Receiver<HeartbeatState> {
        self.heartbeat_rx.clone()
    }

    pub fn managed_ide(&self) -> SharedManagedIde {
        self.managed_ide.clone()
    }

    pub fn pending(&self) -> u64 {
        self.queue.pending_count(self.attempt.attempt_id).unwrap_or(0)
    }

    /// Gọi sau khi sinh viên đăng nhập lại (token mới đã được đặt vào ApiClient dùng chung).
    pub fn token_refreshed(&self) {
        self.wake.notify_one();
        self.heartbeat_wake.notify_one();
    }

    /// Dừng thu thập, gửi bù trong tối đa `flush_timeout`, rồi báo kết thúc cho server.
    pub async fn end(mut self, reason: &str, flush_timeout: Duration) -> EndReport {
        let attempt_id = self.attempt.attempt_id;
        let _ = self.shutdown_tx.send(true);
        self.uploader.abort(); // đang gửi dở cũng không sao: chưa ack thì lần flush cuối gửi lại, server lọc trùng
        for task in self.background.drain(..) {
            let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
        }
        // Đóng kênh sự kiện để luồng ghi xử lý nốt phần còn lại rồi thoát.
        drop(self.sink.take());
        let _ = tokio::time::timeout(Duration::from_secs(3), &mut self.writer).await;

        let mut uploader = Uploader::new(self.api.clone(), self.queue.clone(), self.uploader_cfg);
        let _ = tokio::time::timeout(flush_timeout, async {
            while uploader.flush_once().await == FlushOutcome::Retry {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
        .await;

        let mut ended_on_server = false;
        for _ in 0..2 {
            match self.api.end_attempt(attempt_id, Some(reason)).await {
                Ok(()) => {
                    ended_on_server = true;
                    break;
                }
                Err(e) if e.is_retryable() => tracing::warn!("báo kết thúc thất bại, thử lại: {e}"),
                Err(e) => {
                    tracing::warn!("server không nhận lệnh kết thúc: {e}");
                    break;
                }
            }
        }
        EndReport { pending_left: self.queue.pending_count(attempt_id).unwrap_or(0), ended_on_server }
    }
}

impl Drop for ExamSession {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        self.uploader.abort();
    }
}

async fn heartbeat_loop(
    api: ApiClient,
    attempt_id: i64,
    initial_sec: u64,
    state: watch::Sender<HeartbeatState>,
    wake: Arc<Notify>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut period = Duration::from_secs(initial_sec.max(5));
    loop {
        let next = match api.heartbeat(attempt_id).await {
            Ok(hb) => {
                period = Duration::from_secs(hb.heartbeat_sec.max(5));
                set_if_changed(&state, HeartbeatState::Ok(hb.status));
                if hb.status == AttemptStatus::Ended {
                    break;
                }
                period
            }
            Err(ApiError::Unauthorized { .. }) => {
                set_if_changed(&state, HeartbeatState::AuthExpired);
                period
            }
            Err(e) => {
                tracing::warn!("heartbeat thất bại: {e}");
                set_if_changed(&state, HeartbeatState::Failing);
                // Thử lại sớm hơn để server không kịp đánh dấu LOST khi chỉ chập chờn.
                (period / 3).max(Duration::from_secs(3))
            }
        };
        tokio::select! {
            _ = tokio::time::sleep(next) => {}
            // Có token mới: gửi heartbeat ngay để trạng thái hồi phục tức thì.
            _ = wake.notified() => {}
            _ = shutdown.changed() => break,
        }
        if *shutdown.borrow() {
            break;
        }
    }
}

/// Chỉ báo cho bên theo dõi khi giá trị thực sự đổi.
fn set_if_changed<T: PartialEq>(tx: &watch::Sender<T>, value: T) {
    tx.send_if_modified(|cur| {
        if *cur == value {
            false
        } else {
            *cur = value;
            true
        }
    });
}
