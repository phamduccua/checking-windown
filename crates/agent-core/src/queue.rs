//! Hàng đợi sự kiện bền vững (SQLite). Sự kiện được ghi xuống đĩa trước rồi mới gửi, nên mất mạng,
//! tắt máy hay ứng dụng bị crash đều không làm mất log: lần chạy sau sẽ gửi bù.
//!
//! `seq` được cấp tăng dần cho từng lần làm bài và lưu cùng sự kiện, nên gửi lại bao nhiêu lần
//! server cũng chỉ lưu một bản (server chống trùng theo (attemptId, seq)).

use std::path::Path;
use std::sync::Mutex;

use proto::EventItem;
use rusqlite::{params, Connection, OptionalExtension};

use crate::event::EventDraft;

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("lỗi SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("dữ liệu trong hàng đợi hỏng: {0}")]
    Corrupt(#[from] serde_json::Error),
}

pub struct EventQueue {
    conn: Mutex<Connection>,
}

impl EventQueue {
    pub fn open(path: &Path) -> Result<Self, QueueError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, QueueError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, QueueError> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS attempt_seq (
                 attempt_id INTEGER PRIMARY KEY,
                 next_seq   INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS events (
                 attempt_id INTEGER NOT NULL,
                 seq        INTEGER NOT NULL,
                 payload    TEXT    NOT NULL,
                 PRIMARY KEY (attempt_id, seq)
             );",
        )?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Cấp seq và ghi sự kiện trong cùng một transaction.
    pub fn enqueue(&self, attempt_id: i64, draft: EventDraft) -> Result<EventItem, QueueError> {
        let mut conn = self.conn.lock().expect("queue mutex poisoned");
        let tx = conn.transaction()?;
        let seq: i64 = tx
            .query_row("SELECT next_seq FROM attempt_seq WHERE attempt_id = ?1", [attempt_id], |r| r.get(0))
            .optional()?
            .unwrap_or(1);
        let item = EventItem {
            seq,
            event_type: draft.event_type.to_string(),
            app: draft.app,
            exe: draft.exe,
            title: draft.title,
            client_time: draft.client_time,
            ide_managed: draft.ide_managed,
        };
        tx.execute(
            "INSERT INTO events (attempt_id, seq, payload) VALUES (?1, ?2, ?3)",
            params![attempt_id, seq, serde_json::to_string(&item)?],
        )?;
        tx.execute(
            "INSERT INTO attempt_seq (attempt_id, next_seq) VALUES (?1, ?2)
             ON CONFLICT(attempt_id) DO UPDATE SET next_seq = excluded.next_seq",
            params![attempt_id, seq + 1],
        )?;
        tx.commit()?;
        Ok(item)
    }

    /// Lấy tối đa `limit` sự kiện cũ nhất chưa gửi được (không xoá).
    pub fn peek(&self, attempt_id: i64, limit: usize) -> Result<Vec<EventItem>, QueueError> {
        let conn = self.conn.lock().expect("queue mutex poisoned");
        let mut stmt = conn.prepare_cached(
            "SELECT payload FROM events WHERE attempt_id = ?1 ORDER BY seq LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![attempt_id, limit as i64], |r| r.get::<_, String>(0))?;
        let mut items = Vec::new();
        for row in rows {
            items.push(serde_json::from_str(&row?)?);
        }
        Ok(items)
    }

    /// Xoá các sự kiện server đã nhận (kể cả bản server báo là trùng).
    pub fn ack(&self, attempt_id: i64, seqs: &[i64]) -> Result<(), QueueError> {
        let mut conn = self.conn.lock().expect("queue mutex poisoned");
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("DELETE FROM events WHERE attempt_id = ?1 AND seq = ?2")?;
            for seq in seqs {
                stmt.execute(params![attempt_id, seq])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Các lần làm bài còn sự kiện chưa gửi (gồm cả lần làm bài cũ của lần chạy trước).
    pub fn pending_attempts(&self) -> Result<Vec<i64>, QueueError> {
        let conn = self.conn.lock().expect("queue mutex poisoned");
        let mut stmt = conn.prepare_cached("SELECT DISTINCT attempt_id FROM events ORDER BY attempt_id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    pub fn pending_count(&self, attempt_id: i64) -> Result<u64, QueueError> {
        let conn = self.conn.lock().expect("queue mutex poisoned");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM events WHERE attempt_id = ?1", [attempt_id], |r| r.get(0))?;
        Ok(n as u64)
    }

    /// Bỏ toàn bộ sự kiện của một lần làm bài (server báo không tồn tại / không thuộc người dùng này).
    pub fn drop_attempt(&self, attempt_id: i64) -> Result<u64, QueueError> {
        let conn = self.conn.lock().expect("queue mutex poisoned");
        let n = conn.execute("DELETE FROM events WHERE attempt_id = ?1", [attempt_id])?;
        Ok(n as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::event_type;

    fn draft(title: &str) -> EventDraft {
        EventDraft::new(event_type::FOCUS_CHANGE).app("chrome.exe").title(title)
    }

    #[test]
    fn assigns_increasing_seq_per_attempt() {
        let q = EventQueue::open_in_memory().unwrap();
        assert_eq!(q.enqueue(1, draft("a")).unwrap().seq, 1);
        assert_eq!(q.enqueue(1, draft("b")).unwrap().seq, 2);
        assert_eq!(q.enqueue(2, draft("c")).unwrap().seq, 1);
        assert_eq!(q.pending_attempts().unwrap(), vec![1, 2]);
    }

    #[test]
    fn seq_is_not_reused_after_ack() {
        let q = EventQueue::open_in_memory().unwrap();
        q.enqueue(1, draft("a")).unwrap();
        q.enqueue(1, draft("b")).unwrap();
        q.ack(1, &[1, 2]).unwrap();
        assert_eq!(q.pending_count(1).unwrap(), 0);
        // Nếu dùng lại seq 1, server sẽ coi là bản trùng và bỏ mất sự kiện mới.
        assert_eq!(q.enqueue(1, draft("c")).unwrap().seq, 3);
    }

    #[test]
    fn peek_returns_oldest_first_and_ack_removes_only_given() {
        let q = EventQueue::open_in_memory().unwrap();
        for t in ["a", "b", "c"] {
            q.enqueue(5, draft(t)).unwrap();
        }
        let batch = q.peek(5, 2).unwrap();
        assert_eq!(batch.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(batch[1].title.as_deref(), Some("b"));
        q.ack(5, &[1]).unwrap();
        assert_eq!(q.peek(5, 10).unwrap().iter().map(|e| e.seq).collect::<Vec<_>>(), vec![2, 3]);
    }

    #[test]
    fn survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.db");
        {
            let q = EventQueue::open(&path).unwrap();
            q.enqueue(9, draft("trước khi tắt máy")).unwrap();
        }
        let q = EventQueue::open(&path).unwrap();
        let items = q.peek(9, 10).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title.as_deref(), Some("trước khi tắt máy"));
        assert_eq!(q.enqueue(9, draft("sau")).unwrap().seq, 2);
    }
}
