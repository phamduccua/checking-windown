# Tools, middleware & structured output (LangChain v1)

Mục lục: 1. Viết tool tốt · 2. ToolRuntime · 3. Lỗi trong tool · 4. Middleware built-in · 5. Custom middleware · 6. Structured output · 7. Chọn model

## 1. Viết tool tốt

Model chỉ thấy **tên + docstring + JSON schema tham số + output**. Đó là toàn bộ "tài liệu" của nó.

```python
from typing import Literal
from langchain.tools import tool

@tool
def search_tickets(
    query: str,
    status: Literal["open", "closed", "any"] = "open",
    limit: int = 5,
) -> str:
    """Tìm ticket hỗ trợ theo từ khóa trong tiêu đề/nội dung.

    Dùng khi người dùng hỏi về một sự cố đã báo trước đó.
    KHÔNG dùng để tạo ticket mới (dùng create_ticket).
    Trả về tối đa `limit` ticket: id, tiêu đề, trạng thái, ngày cập nhật.
    """
    rows = tickets_repo.search(query, status=status, limit=min(limit, 20))
    if not rows:
        return f"Không có ticket nào khớp '{query}' (status={status}). Thử từ khóa khác hoặc status='any'."
    return "\n".join(f"{r.id} | {r.title} | {r.status} | {r.updated:%Y-%m-%d}" for r in rows)
```

Checklist:

- Tên là động từ + đối tượng, không trùng nghĩa với tool khác. Hai tool dễ nhầm → gộp hoặc viết rõ ranh giới trong docstring.
- Tham số: ít, kiểu hẹp (`Literal`, enum, Pydantic có `Field(description=...)`), có mặc định hợp lý, chặn giá trị nguy hiểm trong code (`min(limit, 20)`).
- Output: gọn, có cấu trúc, chỉ field cần. Kết quả rỗng phải nói rõ là rỗng và gợi ý bước tiếp — nếu không model sẽ gọi lại y hệt.
- Tool dài/chậm: làm async (`async def`), có timeout.
- Số lượng tool: vài chục tool làm model chọn sai. Nhóm theo bước, hoặc lọc động (`LLMToolSelectorMiddleware` / `wrap_model_call` đổi `request.tools`).
- Tool ghi/xóa/gửi/thanh toán: đánh dấu trong `HumanInTheLoopMiddleware`, và vẫn kiểm quyền trong code.

## 2. `ToolRuntime` — truy cập context, state, store

Tham số kiểu `ToolRuntime` bị ẩn khỏi schema model thấy, được framework tiêm vào:

```python
from dataclasses import dataclass
from langchain.tools import tool, ToolRuntime

@dataclass
class Ctx:
    user_id: str

@tool
def remember(fact: str, runtime: ToolRuntime[Ctx]) -> str:
    """Lưu một sự thật lâu dài về người dùng (sở thích, thông tin nền) khi họ nói rõ."""
    runtime.store.put(("users", runtime.context.user_id, "facts"), key=fact[:40], value={"fact": fact})
    return "Đã lưu."
```

`runtime` còn có `state` (đọc messages/custom state), `tool_call_id`, `stream_writer` (phát tiến trình ra `stream_mode="custom"`). Tool muốn **cập nhật state** thì trả `Command(update={..., "messages": [ToolMessage(..., tool_call_id=runtime.tool_call_id)]})`.

## 3. Lỗi trong tool

Phân loại trước khi xử lý:

| Loại lỗi | Ví dụ | Xử lý |
| --- | --- | --- |
| Model truyền sai | id sai định dạng, không tồn tại | trả `ToolMessage`/chuỗi mô tả cách sửa để model tự chữa |
| Tạm thời | timeout, 429, 503 | retry có backoff (`ToolRetryMiddleware` hoặc `RetryPolicy` trên node) |
| Không được phép | user không có quyền | trả thông báo từ chối rõ, không tiết lộ chi tiết nội bộ |
| Bug / hệ thống | exception không lường | log + trace, trả lỗi chung cho model, alert |

Bắt lỗi tập trung bằng middleware thay vì `try` trong từng tool:

```python
from langchain.agents.middleware import wrap_tool_call
from langchain.messages import ToolMessage

@wrap_tool_call
def tool_errors_to_model(request, handler):
    try:
        return handler(request)
    except PermissionError:
        return ToolMessage(content="Không có quyền thực hiện thao tác này.", tool_call_id=request.tool_call["id"])
    except ValueError as e:  # lỗi đầu vào — cho model tự sửa
        return ToolMessage(content=f"Tham số không hợp lệ: {e}", tool_call_id=request.tool_call["id"])
    # lỗi khác: để nổi lên cho retry/alert
```

Bản mới có `ToolErrorMiddleware` built-in; dùng nếu đủ nhu cầu.

## 4. Middleware built-in (kiểm tra danh sách ở version đang cài)

| Nhu cầu | Middleware |
| --- | --- |
| Duyệt người trước tool | `HumanInTheLoopMiddleware(interrupt_on={"send_email": True, "read_email": False})` |
| Giới hạn số lần gọi model / tool | `ModelCallLimitMiddleware(run_limit=..., thread_limit=...)`, `ToolCallLimitMiddleware(tool_name=None, run_limit=...)` |
| Retry | `ModelRetryMiddleware(max_retries=...)`, `ToolRetryMiddleware(max_retries=..., tools=[...])` |
| Fallback model khi provider lỗi | `ModelFallbackMiddleware("openai:...", "anthropic:...")` |
| Hội thoại dài | `SummarizationMiddleware(model=..., trigger=("tokens", N), keep=("messages", 20))`; `ContextEditingMiddleware` để dọn output tool cũ |
| PII | `PIIMiddleware("email", strategy="redact", apply_to_input=True)` |
| Nhiều tool | `LLMToolSelectorMiddleware(max_tools=..., always_include=[...])` |
| Test không gọi tool thật | `LLMToolEmulator` |
| Kế hoạch nhiều bước | `TodoListMiddleware` |

Thứ tự: middleware chạy theo thứ tự danh sách ở chiều vào (`before_*`, lớp ngoài của `wrap_*`) và ngược lại ở chiều ra (`after_*`). Đặt limit/guardrail ở ngoài cùng, retry/fallback gần model.

## 5. Custom middleware

Chọn hook nhỏ nhất đủ dùng:

| Hook | Chạy khi | Dùng cho |
| --- | --- | --- |
| `@before_agent` / `@after_agent` | đầu/cuối một lần invoke | validate input, guardrail output, load/lưu memory |
| `@before_model` / `@after_model` | trước/sau mỗi lần gọi model | trim messages, kiểm tra tool call, cập nhật custom state |
| `@wrap_model_call` | bao quanh lần gọi model | đổi model/tools/prompt động, cache, fallback tùy biến |
| `@wrap_tool_call` | bao quanh mỗi tool call | lỗi, audit log, policy check, timeout |
| `@dynamic_prompt` | tạo system prompt mỗi lần gọi | prompt theo user/tier/ngôn ngữ |

```python
from langchain.agents.middleware import dynamic_prompt, wrap_model_call, before_model, ModelRequest
from langchain.agents import AgentState
from langchain.messages import AIMessage
from langgraph.runtime import Runtime

@dynamic_prompt
def prompt_by_role(request: ModelRequest) -> str:
    role = request.runtime.context.role
    base = "Bạn là trợ lý nội bộ."
    return base + (" Người dùng là admin, có thể xem báo cáo tài chính." if role == "admin" else "")

@wrap_model_call
def readonly_tools_for_viewers(request: ModelRequest, handler):
    if request.runtime.context.role == "viewer":
        request = request.override(tools=[t for t in request.tools if t.name.startswith("get_")])
    return handler(request)

@before_model(can_jump_to=["end"])
def stop_if_too_long(state: AgentState, runtime: Runtime):
    if len(state["messages"]) > 200:
        return {
            "messages": [AIMessage(content="Hội thoại quá dài, vui lòng mở phiên mới.")],
            "jump_to": "end",
        }
    return None
```

Middleware cần state riêng: subclass `AgentMiddleware` với `state_schema`. Hook async: định nghĩa bản `async` khi agent chạy `ainvoke`.

**Không** tự viết lại vòng lặp agent bằng `StateGraph` chỉ để chèn logic mà middleware làm được — bạn mất HITL, limit, summarization có sẵn và phải tự bảo trì.

## 6. Structured output

Gọi đơn:

```python
from pydantic import BaseModel, Field

class Invoice(BaseModel):
    vendor: str
    total: float = Field(ge=0)
    currency: Literal["VND", "USD"]

extractor = init_chat_model("anthropic:claude-sonnet-4-5").with_structured_output(Invoice)
inv = extractor.invoke(text)       # Invoice, hoặc raise nếu không parse được
```

Agent trả kết quả có cấu trúc sau khi dùng tool:

```python
from langchain.agents.structured_output import ToolStrategy

agent = create_agent(model, tools=[...], response_format=ToolStrategy(Invoice))
out = agent.invoke(...)
out["structured_response"]         # Invoice
```

`ProviderStrategy` dùng native structured output của provider khi hỗ trợ; truyền thẳng class Pydantic thì framework tự chọn. Luôn validate lại ràng buộc nghiệp vụ trong code (tổng tiền khớp dòng chi tiết...) — schema hợp lệ không có nghĩa dữ liệu đúng.

## 7. Chọn và cấu hình model

- `init_chat_model("provider:model", temperature=..., timeout=..., max_retries=...)` — một factory ở `config.py`.
- Model rẻ/nhanh cho phân loại, routing, tóm tắt; model mạnh cho bước suy luận chính. Đo trên eval trước khi quyết.
- Đặt `timeout` và `max_tokens` cho mọi model. Bật prompt caching của provider cho system prompt/tool schema dài (có middleware riêng cho Anthropic trong `langchain-anthropic`).
- Model name luôn đi qua cấu hình, log vào trace metadata để so sánh eval giữa các version.