# LangGraph patterns

Mục lục: 1. State & reducer · 2. Routing (conditional edge, Command) · 3. Map-reduce với Send · 4. Human-in-the-loop · 5. Persistence & time travel · 6. Runtime context & Store · 7. Subgraph & agent làm node · 8. Multi-agent · 9. Streaming · 10. Cấu trúc project

Mọi snippet ở đây viết cho `langgraph` 1.x. Nếu repo dùng version khác, kiểm chứng trước.

## 1. State & reducer

```python
import operator
from typing import Annotated
from typing_extensions import TypedDict
from langchain.messages import AnyMessage
from langgraph.graph.message import add_messages


class State(TypedDict):
    messages: Annotated[list[AnyMessage], add_messages]  # append + cập nhật theo id
    docs: Annotated[list[str], operator.add]              # nhiều node song song cùng ghi
    intent: str                                           # ghi đè, chỉ 1 node ghi
    attempts: int
```

Quy tắc:

- **Không reducer = ghi đè.** Hai node song song cùng ghi key không reducer trong một super-step → `InvalidUpdateError`.
- Reducer tự viết phải thuần và chịu được `None`/rỗng. Cần "reset" list thì thiết kế reducer nhận sentinel, đừng hack.
- Tách **input/output schema** (`StateGraph(State, input_schema=In, output_schema=Out)`) khi không muốn lộ state nội bộ ra API.
- Node private-state: node có thể khai type input riêng (TypedDict con) để chỉ thấy phần cần thiết.
- State phải JSON/msgpack-serializable được — không đặt client, connection, lock vào đây (dùng runtime context).
- Kiểm soát kích thước: messages dài → tóm tắt / `RemoveMessage` / trim trước khi gọi model, không để checkpoint phình vô hạn.

## 2. Routing

**Conditional edge** khi quyết định chỉ phụ thuộc state:

```python
from typing import Literal

def route(state: State) -> Literal["search", "answer"]:
    return "search" if state["intent"] == "needs_data" else "answer"

builder.add_conditional_edges("classify", route)
```

Để `intent` là field có kiểu do một node structured-output ghi:

```python
from pydantic import BaseModel, Field
from langchain.chat_models import init_chat_model

class Intent(BaseModel):
    intent: Literal["needs_data", "chitchat", "out_of_scope"]
    reason: str = Field(description="một câu ngắn")

classifier = init_chat_model("anthropic:claude-haiku-4-5").with_structured_output(Intent)

def classify(state: State):
    result = classifier.invoke(state["messages"])
    return {"intent": result.intent}
```

**`Command`** khi node vừa cập nhật vừa điều hướng (không cần edge riêng):

```python
from langgraph.types import Command

def review(state: State) -> Command[Literal["publish", "revise"]]:
    if state["attempts"] >= 3:
        return Command(update={"final": "escalated"}, goto="publish")
    ...
    return Command(update={"attempts": state["attempts"] + 1}, goto="revise")
```

Type hint `Command[Literal[...]]` là bắt buộc để graph biết cạnh tồn tại (vẽ graph, validate). Trong subgraph muốn nhảy ra graph cha: `Command(goto="x", graph=Command.PARENT)`.

**Vòng lặp có bộ đếm**, không chỉ trông vào recursion_limit: recursion limit là cầu dao an toàn, bộ đếm trong state là logic nghiệp vụ (và cho phép kết thúc êm, có thông báo, thay vì exception).

## 3. Map-reduce với `Send`

```python
from langgraph.types import Send

class WorkerIn(TypedDict):
    topic: str

def fan_out(state: State):
    return [Send("summarize", {"topic": t}) for t in state["topics"]]

def summarize(state: WorkerIn):
    return {"summaries": [do_summary(state["topic"])]}   # key có reducer operator.add

builder.add_conditional_edges(START, fan_out, ["summarize"])
builder.add_edge("summarize", "reduce")
```

- Worker nhận payload riêng, không nhận cả state → cô lập, dễ test.
- Thứ tự kết quả không đảm bảo — sort hoặc gắn id nếu cần.
- Giới hạn độ song song thực tế bằng `max_concurrency` trong config để không bị rate limit provider.

## 4. Human-in-the-loop

Cần: checkpointer + `thread_id` + `interrupt()`.

```python
from langgraph.types import interrupt, Command

def approve_refund(state: State) -> Command[Literal["execute_refund", "__end__"]]:
    decision = interrupt({
        "type": "refund_approval",
        "amount": state["amount"],
        "order_id": state["order_id"],
    })  # payload JSON-serializable, đủ để UI hiển thị mà không cần đọc state
    if decision.get("approved"):
        return Command(update={"amount": decision.get("amount", state["amount"])}, goto="execute_refund")
    return Command(update={"final": "rejected"}, goto="__end__")

# Caller
out = graph.invoke(inp, config)              # out["__interrupt__"] chứa payload
out = graph.invoke(Command(resume={"approved": True}), config)
```

Luật cứng:

1. **Node chạy lại từ đầu khi resume.** Mọi thứ trước `interrupt()` trong node đó chạy lần hai. Side effect đặt ở node sau (như `execute_refund` ở trên).
2. **Không bọc `interrupt()` trong `try/except Exception`** — nó hoạt động bằng exception đặc biệt.
3. **Nhiều interrupt trong một node được khớp theo thứ tự.** Đừng để thứ tự thay đổi theo điều kiện giữa các lần chạy.
4. Validate giá trị resume như validate input người dùng — nó đến từ bên ngoài.
5. Với `create_agent`, dùng `HumanInTheLoopMiddleware` thay vì tự viết; resume với `Command(resume={"decisions": [{"type": "approve" | "edit" | "reject", ...}]})`, một decision cho mỗi tool call bị chặn, đúng thứ tự.

## 5. Persistence & time travel

```python
from langgraph.checkpoint.memory import InMemorySaver         # test/dev
# from langgraph.checkpoint.postgres import PostgresSaver     # pip install langgraph-checkpoint-postgres

graph = builder.compile(checkpointer=InMemorySaver())
config = {"configurable": {"thread_id": "session-abc"}}

snapshot = graph.get_state(config)            # values, next, tasks, interrupts
for s in graph.get_state_history(config):     # debug: xem từng checkpoint
    ...
graph.update_state(config, {"intent": "chitchat"})   # sửa state thủ công (admin/debug)
```

- `thread_id` = con trỏ hội thoại. Sinh phía server, gắn với user đã xác thực; không nhận tùy ý từ client.
- Time travel (invoke với `checkpoint_id` cũ) hữu ích để debug/replay, nhưng replay sẽ gọi lại tool có side effect sau checkpoint đó.
- Subgraph dùng checkpointer của cha; chỉ truyền `checkpointer=True` khi subgraph cần bộ nhớ riêng qua nhiều lần gọi.

## 6. Runtime context & Store

```python
from dataclasses import dataclass
from langgraph.runtime import Runtime
from langgraph.store.memory import InMemoryStore   # prod: Postgres store

@dataclass
class Ctx:
    user_id: str
    model_name: str = "anthropic:claude-sonnet-4-5"

def personalize(state: State, runtime: Runtime[Ctx]):
    ns = ("users", runtime.context.user_id, "prefs")
    prefs = [item.value for item in runtime.store.search(ns)]
    return {"prefs": prefs}

builder = StateGraph(State, context_schema=Ctx)
graph = builder.compile(checkpointer=..., store=InMemoryStore())
graph.invoke(inp, config, context=Ctx(user_id=user.id))
```

- Context: bất biến trong một lần chạy, không bị checkpoint. Đặt identity, quyền, cấu hình model, dependency ở đây.
- Store: namespace luôn bắt đầu bằng tenant/user để không rò chéo. Store hỗ trợ semantic search nếu cấu hình index embedding.
- Ghi long-term memory có chủ đích (tool `remember` hoặc node cuối phiên), không ghi mọi thứ.

## 7. Subgraph & agent làm node

Agent của `create_agent` là một compiled graph → thêm thẳng làm node nếu state chung key `messages`:

```python
support_agent = create_agent(model, tools=support_tools, name="support")
builder.add_node("support", support_agent)
```

Khi schema khác nhau, bọc trong hàm để map vào/ra — ranh giới rõ ràng, cô lập context:

```python
def call_research(state: State):
    out = research_agent.invoke({"messages": [{"role": "user", "content": state["question"]}]})
    return {"research_notes": out["messages"][-1].content}
```

Middleware của agent vẫn chạy khi agent là node/subgraph.

## 8. Multi-agent

Chỉ dùng khi Bước 1 của SKILL.md đã loại các bậc thấp hơn. Hai pattern chính:

- **Supervisor / agent-as-tool**: một agent điều phối gọi các agent con như tool. Context của agent con cô lập; supervisor chỉ thấy kết quả tóm tắt. Dễ kiểm soát, dễ trace. Mặc định chọn cái này.

```python
@tool
def research(question: str) -> str:
    """Giao cho agent nghiên cứu khi cần tìm và tổng hợp nhiều nguồn."""
    out = research_agent.invoke({"messages": [{"role": "user", "content": question}]})
    return out["messages"][-1].content

supervisor = create_agent(model, tools=[research, write_report])
```

- **Handoff**: agent chuyển quyền điều khiển cho agent khác (qua `Command(goto=..., graph=Command.PARENT)` trong tool hoặc node). Hợp khi người dùng nói chuyện trực tiếp lần lượt với từng "chuyên viên". Khó debug hơn — cần state `active_agent` rõ ràng.

Rủi ro chung: tổng số model call nhân lên, lỗi lan truyền, agent con trả lời mơ hồ. Mỗi agent con cần output contract (structured hoặc định dạng rõ) và giới hạn riêng.

Với task dài nhiều bước kiểu coding/research (lập kế hoạch, filesystem, subagent), cân nhắc gói Deep Agents (`create_deep_agent`) thay vì tự lắp — kiểm chứng API ở version đang cài.

## 9. Streaming

```python
for mode, chunk in graph.stream(inp, config, stream_mode=["updates", "messages"]):
    if mode == "messages":
        token, meta = chunk            # meta["langgraph_node"] để lọc node nào đang nói
    elif mode == "updates":
        ...                            # {node_name: partial_update} — hiển thị tiến trình
```

- `values`: toàn bộ state sau mỗi bước (nặng). `updates`: chỉ phần thay đổi. `messages`: token LLM. `custom`: dữ liệu tự phát từ node/tool qua stream writer. `debug`: mọi thứ.
- Lọc token theo node/tag để không stream nội dung của node phân loại nội bộ ra UI.
- Trong server async dùng `astream`. Phiên bản mới có API streaming dạng event; kiểm tra docs version đang cài trước khi dùng.

## 10. Cấu trúc project gợi ý

```
app/agents/<tên_agent>/
  state.py        # State, Ctx, schema input/output
  tools.py        # tool + docstring
  nodes.py        # hàm node thuần
  prompts.py      # prompt có version
  graph.py        # build_graph(checkpointer, store) -> CompiledStateGraph
  config.py       # model name, limit, timeout — một chỗ
tests/agents/<tên_agent>/
  test_nodes.py   # không gọi LLM
  test_graph.py   # fake model
evals/<tên_agent>/  # dataset + evaluator, chạy riêng khỏi CI nhanh
```

`build_graph` nhận checkpointer/store làm tham số (dependency injection) để test dùng in-memory, prod dùng Postgres. `langgraph.json` nếu deploy lên LangGraph Server.