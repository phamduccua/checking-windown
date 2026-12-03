# Production

Mục lục: 1. Persistence bền · 2. Độ tin cậy (retry, timeout, fallback, durability) · 3. Chi phí & độ trễ · 4. Bảo mật · 5. Deploy · 6. Observability · 7. Versioning & thay đổi an toàn

## 1. Persistence bền

```python
# pip install langgraph-checkpoint-postgres
from langgraph.checkpoint.postgres import PostgresSaver
from langgraph.checkpoint.postgres.aio import AsyncPostgresSaver

# Sync
with PostgresSaver.from_conn_string(DB_URI) as checkpointer:
    checkpointer.setup()           # tạo bảng — chạy trong bước migrate/deploy, không mỗi request
    graph = build_graph(checkpointer=checkpointer)

# Async (FastAPI): mở một lần ở lifespan, dùng chung
async with AsyncPostgresSaver.from_conn_string(DB_URI) as checkpointer:
    graph = build_graph(checkpointer=checkpointer)
```

- Dùng connection pool; không mở connection mới mỗi request.
- Chính sách giữ dữ liệu: checkpoint chứa toàn bộ hội thoại (có thể có PII). Xác định TTL/xóa thread theo yêu cầu người dùng.
- Store dài hạn (`langgraph.store.postgres`) tách khỏi checkpointer về mặt ý nghĩa: khác vòng đời, khác quyền truy cập.
- Không nhận `thread_id` thô từ client: map `session → thread_id` phía server và kiểm tra ownership mỗi lần.

## 2. Độ tin cậy

| Lớp | Công cụ |
| --- | --- |
| Gọi mạng trong model | `init_chat_model(..., timeout=..., max_retries=...)` |
| Model call trong agent | `ModelRetryMiddleware`, `ModelFallbackMiddleware` |
| Tool | `ToolRetryMiddleware(tools=[...])`, timeout trong chính tool |
| Node graph | `add_node(..., retry_policy=RetryPolicy(max_attempts=3, retry_on=...))`; bản mới còn có `timeout=` và `error_handler=` trên node — kiểm tra version |
| Toàn bộ run | `recursion_limit`, limit middleware, timeout ở tầng HTTP/worker |

- Chỉ retry lỗi tạm thời (timeout, 429, 5xx). Retry lỗi validate là đốt tiền.
- `durability` khi invoke/stream: `"exit"` (lưu khi kết thúc — nhanh, mất tiến trình nếu crash giữa chừng), `"async"` (mặc định cân bằng), `"sync"` (lưu trước bước tiếp — chậm nhất, an toàn nhất cho task dài/đắt). Chọn theo cái giá của việc chạy lại.
- Task dài (phút–giờ): chạy trong worker/queue, không trong request HTTP; client theo dõi qua stream hoặc polling theo `thread_id`.
- Side effect bên ngoài dùng idempotency key (ví dụ `thread_id + tool_call_id`) để retry/resume không nhân đôi.

## 3. Chi phí & độ trễ

- Đo trước khi tối ưu: token vào/ra, số model call mỗi run, p50/p95 latency — theo từng node.
- Đòn bẩy theo thứ tự thường hiệu quả: bớt model call không cần (đưa quyết định về code) → model nhỏ cho bước dễ → cắt output tool và lịch sử (summarization, context editing) → prompt caching cho phần tĩnh (system prompt, tool schema) → song song hóa bước độc lập (`Send`, `max_concurrency`) → cache kết quả node (`cache_policy`) cho input lặp lại.
- Đặt ngân sách: hard limit số call/token mỗi run và mỗi user/ngày; khi chạm, kết thúc êm có thông báo.
- Stream sớm để giảm độ trễ cảm nhận.

## 4. Bảo mật

**Prompt injection là mặc định, không phải ngoại lệ.** Mọi nội dung từ web, email, file, kết quả tool, và cả người dùng đều có thể chứa chỉ thị.

- Quyền nằm trong code: tool kiểm tra quyền dựa trên context đã xác thực. Prompt không phải access control.
- Nguyên tắc quyền tối thiểu: agent đọc email không cần tool gửi email trong cùng phiên; tách agent hoặc lọc tool theo bước.
- Hành động không đảo ngược: HITL, hoặc allowlist đích (domain, người nhận, số tiền tối đa).
- Nội dung ngoài đưa vào message dạng dữ liệu, có đánh dấu nguồn; không nối vào system prompt.
- Chặn exfiltration: tool gọi URL tùy ý / render link / gửi dữ liệu ra ngoài cần allowlist.
- Thực thi code/shell: sandbox (container, không mạng hoặc mạng giới hạn, filesystem tạm, timeout). Không bao giờ chạy trên host.
- PII: redaction trước khi log/trace nếu chính sách yêu cầu (`PIIMiddleware`, hoặc lọc ở exporter trace).
- Secret: biến môi trường / secret manager; không vào state, không vào prompt, không vào trace.

## 5. Deploy

**Sau FastAPI (tự host):**

```python
from contextlib import asynccontextmanager
from fastapi import FastAPI, Depends
from fastapi.responses import StreamingResponse
from langgraph.checkpoint.postgres.aio import AsyncPostgresSaver

@asynccontextmanager
async def lifespan(app: FastAPI):
    async with AsyncPostgresSaver.from_conn_string(settings.db_uri) as cp:
        app.state.graph = build_graph(checkpointer=cp)
        yield

app = FastAPI(lifespan=lifespan)

@app.post("/chat/{session_id}")
async def chat(session_id: str, body: ChatIn, user=Depends(current_user)):
    thread_id = await sessions.thread_for(user.id, session_id)      # kiểm tra ownership
    config = {"configurable": {"thread_id": thread_id}, "recursion_limit": 40,
              "metadata": {"user_id": user.id, "agent_version": AGENT_VERSION}}

    async def gen():
        async for mode, chunk in app.state.graph.astream(
            {"messages": [{"role": "user", "content": body.message}]},
            config, context=Ctx(user_id=user.id), stream_mode=["messages", "updates"],
        ):
            yield to_sse(mode, chunk)       # lọc chỉ node được phép hiển thị
    return StreamingResponse(gen(), media_type="text/event-stream")
```

Endpoint resume HITL riêng nhận quyết định, validate, gọi `Command(resume=...)` với cùng `thread_id`.

**LangGraph Server / Platform:** khai `langgraph.json` trỏ tới graph đã compile (không truyền checkpointer — server tự quản), dùng SDK client cho thread/run/stream. Hợp khi cần task nền, cron, double-texting, Studio để debug. Kiểm tra docs cho cấu hình version hiện tại.

## 6. Observability

- LangSmith: `LANGSMITH_TRACING=true`, `LANGSMITH_API_KEY`, `LANGSMITH_PROJECT` theo môi trường. Hoặc OpenTelemetry/Langfuse nếu tổ chức đã chuẩn hóa.
- Mỗi run gắn `metadata` (user_id đã ẩn danh nếu cần, agent_version, prompt_version, model) và `tags` (feature, env) để lọc.
- Alert trên: tỷ lệ run chạm limit, tỷ lệ tool lỗi, chi phí/run tăng đột biến, p95 latency, tỷ lệ HITL bị reject (dấu hiệu agent đề xuất sai).
- Thu feedback người dùng (thumb up/down) gắn vào run id → nguồn case eval mới.

## 7. Versioning & thay đổi an toàn

- Prompt, tool docstring, danh sách middleware, model = "code hành vi". Version hóa và review như code.
- Đổi state schema khi đã có checkpoint cũ: thêm key có mặc định là an toàn; đổi tên/xóa key hoặc đổi tên node có thể làm thread đang dở (đặc biệt thread đang interrupt) không resume được — lên kế hoạch migrate hoặc để thread cũ chạy hết trên version cũ.
- Mọi thay đổi hành vi: chạy eval trước/sau, rollout dần (theo % user hoặc feature flag trong context), giữ đường rollback.