use chrono::{DateTime, Utc};

/// Sự kiện vừa thu thập, chưa có `seq` (hàng đợi đánh số khi ghi xuống đĩa).
#[derive(Debug, Clone, PartialEq)]
pub struct EventDraft {
    pub event_type: &'static str,
    pub app: Option<String>,
    pub exe: Option<String>,
    pub title: Option<String>,
    pub client_time: DateTime<Utc>,
    pub ide_managed: bool,
}

impl EventDraft {
    pub fn new(event_type: &'static str) -> Self {
        Self { event_type, app: None, exe: None, title: None, client_time: Utc::now(), ide_managed: false }
    }

    pub fn app(mut self, app: impl Into<String>) -> Self {
        self.app = Some(app.into());
        self
    }

    pub fn exe(mut self, exe: impl Into<String>) -> Self {
        self.exe = Some(exe.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn ide_managed(mut self, value: bool) -> Self {
        self.ide_managed = value;
        self
    }
}

/// Nơi các bộ thu thập đẩy sự kiện vào. Gửi không chặn; nếu phiên đã dừng thì bỏ qua.
#[derive(Clone)]
pub struct EventSink {
    tx: tokio::sync::mpsc::UnboundedSender<EventDraft>,
}

impl EventSink {
    pub fn channel() -> (Self, tokio::sync::mpsc::UnboundedReceiver<EventDraft>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (Self { tx }, rx)
    }

    pub fn emit(&self, event: EventDraft) {
        let _ = self.tx.send(event);
    }
}
