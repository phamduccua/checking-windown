//! Chạy thử lõi giám sát với server thật.
//!
//! ```text
//! set EXAM_PASSWORD=...
//! agent-cli --server http://localhost:9090 --user sv01 [--exam 1] [--data-dir .\agent-data]
//!           [--duration 120] [--open-ide]
//! ```
//! Dừng bằng Ctrl+C (hoặc hết `--duration` giây): ứng dụng gửi bù log rồi báo kết thúc bài cho server.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use agent_core::api::ApiClient;
use agent_core::ide::IdeLauncher;
use agent_core::queue::EventQueue;
use agent_core::session::{ExamSession, HeartbeatState, SessionOptions};
use anyhow::{bail, Context};
use proto::{AttemptStatus, IdePolicy, StartAttemptRequest};

struct Args {
    server: String,
    user: String,
    exam: Option<i64>,
    data_dir: PathBuf,
    duration: Option<u64>,
    open_ide: bool,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = Args {
        server: "http://localhost:9090".into(),
        user: String::new(),
        exam: None,
        data_dir: PathBuf::from("agent-data"),
        duration: None,
        open_ide: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("thiếu giá trị cho {a}"));
        match a.as_str() {
            "--server" => args.server = value()?,
            "--user" => args.user = value()?,
            "--exam" => args.exam = Some(value()?.parse()?),
            "--data-dir" => args.data_dir = PathBuf::from(value()?),
            "--duration" => args.duration = Some(value()?.parse()?),
            "--open-ide" => args.open_ide = true,
            other => bail!("tham số lạ: {other}"),
        }
    }
    if args.user.is_empty() {
        bail!("cần --user");
    }
    Ok(args)
}

/// Mã máy ngẫu nhiên, lưu lại để nhận ra cùng một máy giữa các lần chạy.
fn device_id(data_dir: &std::path::Path) -> String {
    let file = data_dir.join("device_id");
    if let Ok(id) = std::fs::read_to_string(&file) {
        if !id.trim().is_empty() {
            return id.trim().to_string();
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let _ = std::fs::write(&file, &id);
    id
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,agent_core=debug".into()),
        )
        .init();

    let args = parse_args()?;
    let password = std::env::var("EXAM_PASSWORD").context("đặt mật khẩu trong biến môi trường EXAM_PASSWORD")?;
    std::fs::create_dir_all(&args.data_dir)?;
    if !agent_core::platform::FULL_MONITORING_SUPPORTED {
        tracing::warn!("hệ điều hành này chỉ giám sát được tiến trình và extension");
    }

    let api = ApiClient::new(&args.server, concat!("ExamClient/", env!("CARGO_PKG_VERSION")))?;
    let login = api.login(&args.user, &password).await.context("đăng nhập")?;
    api.set_token(&login.access_token);
    println!("Đăng nhập: {} ({})", login.username, login.fullname.unwrap_or_default());

    let exams = api.my_exams().await?;
    for e in &exams {
        println!("  ca #{}: {} [{}] {} -> {} | {:?}", e.id, e.name, e.subject, e.start_time, e.end_time, e.ide_policy);
    }
    let exam_id = match args.exam.or_else(|| exams.first().map(|e| e.id)) {
        Some(id) => id,
        None => bail!("không có ca thi nào đang mở"),
    };

    let queue = Arc::new(EventQueue::open(&args.data_dir.join("queue.db"))?);
    let attempt = api
        .start_attempt(&StartAttemptRequest {
            exam_session_id: exam_id,
            device_id: Some(device_id(&args.data_dir)),
            client_version: Some(env!("CARGO_PKG_VERSION").into()),
        })
        .await
        .context("bắt đầu làm bài")?;
    println!(
        "Lần làm bài #{} | trang thi {} | domain {:?} | IDE {:?}",
        attempt.attempt_id, attempt.exam_url, attempt.allowed_domains, attempt.ide.policy
    );

    let ide_config = attempt.ide.clone();
    let attempt_id = attempt.attempt_id;
    let session = ExamSession::start(api.clone(), queue, attempt, SessionOptions::default());

    let mut ide = None;
    if args.open_ide && ide_config.policy == IdePolicy::VscodeOptional {
        let workspace = args.data_dir.join("BaiThi").join(attempt_id.to_string());
        let launcher = IdeLauncher::new(
            api.clone(),
            attempt_id,
            ide_config,
            &std::fs::canonicalize(&args.data_dir)?,
            std::path::absolute(workspace)?,
            session.sink(),
            session.managed_ide(),
        )?;
        ide = Some(launcher.launch().await?);
        println!("Đã mở VS Code sạch");
    }

    let mut heartbeat = session.heartbeat_state();
    let mut upload = session.upload_state();
    let deadline = async {
        match args.duration {
            Some(s) => tokio::time::sleep(Duration::from_secs(s)).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(deadline);
    let mut status_tick = tokio::time::interval(Duration::from_secs(10));
    let reason = loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break "CLIENT_EXIT",
            _ = &mut deadline => break "CLIENT_EXIT",
            Ok(()) = heartbeat.changed() => {
                let hb = *heartbeat.borrow();
                println!("heartbeat: {hb:?}");
                if hb == HeartbeatState::Ok(AttemptStatus::Ended) {
                    println!("Server đã đóng lần làm bài");
                    break "SERVER_ENDED";
                }
            }
            Ok(()) = upload.changed() => println!("gửi log: {:?}", *upload.borrow()),
            _ = status_tick.tick() => println!("còn {} sự kiện chưa gửi", session.pending()),
        }
    };

    if let Some(ide) = ide {
        ide.shutdown().await;
    }
    let report = session.end(reason, Duration::from_secs(10)).await;
    println!(
        "Kết thúc: báo server {} | còn {} sự kiện chưa gửi (sẽ gửi bù lần sau)",
        if report.ended_on_server { "thành công" } else { "thất bại" },
        report.pending_left
    );
    Ok(())
}
