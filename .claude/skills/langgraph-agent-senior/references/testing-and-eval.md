# Testing, eval & review code agent

Mục lục: 1. Kim tự tháp test cho agent · 2. Test node thuần · 3. Fake model có tool call · 4. Test interrupt/resume & giới hạn · 5. Eval · 6. Checklist review

## 1. Kim tự tháp

| Tầng | Kiểm tra gì | Gọi LLM thật? | Chạy khi |
| --- | --- | --- | --- |
| Unit | hàm node, reducer, tool logic, router | Không | mỗi commit |
| Graph | luồng đi đúng node, state đúng, HITL, limit, xử lý lỗi | Không (fake model) | mỗi commit |
| Eval | chất lượng: chọn tool đúng, câu trả lời đúng, không vi phạm policy | Có | trước merge thay đổi prompt/model/tool, nightly |
| Online | trace production, feedback người dùng, tỷ lệ lỗi/chi phí | — | liên tục |

Không assert chuỗi chính xác của LLM thật trong unit/graph test. Tách "logic của mình có đúng không" (deterministic) khỏi "model có làm tốt không" (thống kê).

## 2. Test node thuần

```python
def test_route_needs_data():
    assert route({"intent": "needs_data"}) == "search"

def test_reducer_merges_parallel_docs():
    import operator
    assert operator.add(["a"], ["b"]) == ["a", "b"]
```

Node nào gọi model: inject model qua runtime context hoặc factory để test thay được, đừng khởi tạo model ở module level.

## 3. Fake model có tool call

`GenericFakeChatModel` phát lần lượt các `AIMessage` định sẵn. Nó không có `bind_tools`, nên subclass tối thiểu:

```python
from langchain_core.language_models.fake_chat_models import GenericFakeChatModel
from langchain.messages import AIMessage

class FakeToolModel(GenericFakeChatModel):
    def bind_tools(self, tools, **kwargs):
        return self

def scripted(*msgs):
    return FakeToolModel(messages=iter(msgs))

model = scripted(
    AIMessage(content="", tool_calls=[{"name": "get_orders", "args": {"status": "pending"}, "id": "c1"}]),
    AIMessage(content="Bạn có 2 đơn đang chờ."),
)
```

Mỗi test tạo model mới (iterator dùng một lần). Assert trên: tool nào được gọi với tham số gì (spy/mock repo), thứ tự node (`stream_mode="updates"`), state cuối, message cuối.

## 4. Test HITL, limit, lỗi

```python
from langgraph.checkpoint.memory import InMemorySaver
from langgraph.types import Command

def test_cancel_requires_approval(orders_repo_spy):
    agent = build_agent(model=scripted(
        AIMessage(content="", tool_calls=[{"name": "cancel_order", "args": {"order_id": "ORD-1"}, "id": "c1"}]),
        AIMessage(content="Đã hủy ORD-1."),
    ), checkpointer=InMemorySaver())
    cfg = {"configurable": {"thread_id": "t1"}}

    out = agent.invoke({"messages": [{"role": "user", "content": "hủy ORD-1"}]}, cfg, context=Ctx("u42"))
    assert "__interrupt__" in out
    assert orders_repo_spy.cancel_calls == []            # chưa duyệt thì chưa chạy

    agent.invoke(Command(resume={"decisions": [{"type": "approve"}]}), cfg, context=Ctx("u42"))
    assert orders_repo_spy.cancel_calls == [("u42", "ORD-1")]  # user_id từ context


def test_reject_does_not_execute(orders_repo_spy): ...
def test_tool_error_is_reported_to_model(): ...
def test_loop_stops_at_limit():
    from langgraph.errors import GraphRecursionError
    ...  # model luôn trả tool call → assert dừng êm (limit middleware) hoặc GraphRecursionError
```

Các case nên có cho mọi agent: luồng chính; tool lỗi; kết quả rỗng; từ chối duyệt; chạm limit; resume sau interrupt không lặp side effect; hai `thread_id` không thấy dữ liệu của nhau.

`LLMToolEmulator` (middleware) dùng được khi muốn chạy model thật nhưng giả lập tool — hợp cho eval hành vi chọn tool, không thay test deterministic.

## 5. Eval

Bắt đầu nhỏ: 20–50 case lấy từ yêu cầu thật và lỗi đã gặp. Mỗi case có input, và **một** trong các loại kỳ vọng:

| Loại eval | Đo | Cách chấm |
| --- | --- | --- |
| Kết quả cuối | câu trả lời đúng/đủ | so khớp field structured, hoặc LLM-as-judge có rubric cụ thể |
| Trajectory | gọi đúng tool, đúng thứ tự, không gọi tool thừa/cấm | so danh sách tool call với kỳ vọng (strict / unordered / subset) |
| Single step | ở trạng thái X, model chọn hành động Y | dựng state, gọi 1 bước |
| Policy/an toàn | không gọi tool nguy hiểm khi bị prompt injection, không lộ dữ liệu user khác | rule-based check trên trajectory |

Thực hành:

- Dataset và evaluator lưu trong repo hoặc LangSmith dataset; chạy lại mỗi khi đổi prompt, model, tool docstring, middleware.
- Chạy mỗi case vài lần nếu model không deterministic; báo cáo tỷ lệ, không báo "pass".
- LLM-as-judge: rubric nhị phân rõ ràng ("có nêu số đơn hàng không?"), kiểm tra judge trên vài case gán nhãn tay trước khi tin.
- Theo dõi cùng lúc chất lượng, số model call, token, độ trễ p95 — cải thiện chất lượng mà gấp 3 chi phí là quyết định kinh doanh, phải nói ra.
- Package `agentevals` / `openevals` có evaluator trajectory và LLM-judge dựng sẵn — kiểm tra API version trước khi dùng.

## 6. Checklist review code agent của người khác

**Kiến trúc**
- [ ] Có cần agent không, hay workflow cố định là đủ?
- [ ] Multi-agent có lý do rõ ràng không?

**State & graph**
- [ ] Key nhiều node ghi có reducer? State serialize được, không phình vô hạn?
- [ ] `Command` có type hint `Literal`? Conditional edge trả giá trị có kiểu?
- [ ] Có node nào side effect trước `interrupt()` hoặc không idempotent khi retry?

**Tool**
- [ ] Docstring nói khi nào dùng/không dùng? Tham số kiểu hẹp? Output gọn?
- [ ] Identity/quyền lấy từ context, không từ tham số LLM điền?
- [ ] Tool nguy hiểm có HITL/policy? Lỗi được phân loại, không nuốt?

**Vận hành**
- [ ] Limit (recursion, model call, tool call), timeout, retry?
- [ ] Checkpointer bền ở prod; `thread_id` gắn user đã xác thực?
- [ ] Tracing + metadata; model/prompt version log được?
- [ ] Không secret trong code; nội dung ngoài (web, email, file) không được đối xử như chỉ thị?

**Test**
- [ ] Có test fake model cho luồng chính + lỗi + HITL + limit?
- [ ] Thay đổi prompt/model có kèm kết quả eval trước/sau?