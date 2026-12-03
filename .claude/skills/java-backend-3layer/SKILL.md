---
name: java-backend-3layer
description: Bộ kỹ năng Senior Backend Java / Spring Boot 4 — kiến trúc 3 layer tách bạch (Controller chỉ nhận request + @Valid, Service chỉ nghiệp vụ, Repository chỉ query), request có validation trong model/requests, converter ModelMapper trong converts, lỗi tập trung trong exceptions, phản hồi bọc ApiResponse, tuân thủ SOLID; kèm các mảng senior - tối ưu truy vấn và database, cache Redis, message queue Kafka/RabbitMQ (outbox, idempotent consumer), realtime (WebSocket, chat, SSE, WebRTC, livestream), bảo mật JWT và rate limit, resilience và tích hợp ngoài, concurrency và job, observability, testing và ArchUnit. Dùng skill này BẤT CỨ KHI NÀO người dùng viết, sửa, refactor, review, thiết kế hoặc tối ưu backend Java/Spring - REST API, CRUD, entity, JPA, query chậm, N+1, index, cache, Kafka, event, WebSocket, chat, video call, livestream, JWT, phân quyền, retry, scheduled job, logging, metrics, test - kể cả khi họ chỉ nói ngắn gọn như "làm API cho bảng X", "hệ thống bị chậm", "làm tính năng chat".
---

# Senior Java Backend — 3 Layer

Mục tiêu của skill là viết code backend mà một senior ký tên được. Code phải đúng kiến trúc, và còn phải **đúng dưới tải, đúng khi có lỗi, đúng khi chạy nhiều instance**. Mỗi class chỉ có một lý do để thay đổi. Mỗi quyết định kỹ thuật phải trả lời được câu hỏi "vì sao chọn cái này, và nó sẽ hỏng thế nào".

## 1. Tư duy trước khi viết code

Senior khác junior ở chỗ **hỏi đúng câu trước khi chọn công nghệ**. Với mỗi tính năng không tầm thường, trả lời ngắn các câu sau (tự suy luận hợp lý nếu người dùng không nói, và ghi rõ giả định ở đầu câu trả lời):

1. **Tải**: bao nhiêu request/giây, bao nhiêu bản ghi, tỷ lệ đọc/ghi? Con số đổi thì kiến trúc đổi.
2. **Nhất quán**: sai lệch dữ liệu có chấp nhận được không, và trong bao lâu (tiền, tồn kho: không; lượt xem, số like: có)?
3. **Độ trễ**: người dùng chờ được bao lâu? Phần nào tách ra xử lý bất đồng bộ được?
4. **Lỗi**: khi DB, Redis, broker hoặc API ngoài chậm hay chết thì chuyện gì xảy ra? Retry có gây trùng lặp không?
5. **Nhiều instance**: code có còn đúng khi chạy 3 pod không (lock trong JVM, cache local, scheduled job, WebSocket session)?
6. **Bảo mật**: ai được gọi, ai sở hữu tài nguyên, dữ liệu nào nhạy cảm?

**Nguyên tắc đơn giản nhất đủ dùng.** Không thêm Kafka cho app 100 người dùng, không cache khi query chưa được đo, không tách microservice khi một monolith module hoá còn gánh được. Khi đề xuất thêm hạ tầng, nêu rõ chi phí vận hành đi kèm.

## 2. Đọc file nào, khi nào

| Tình huống | Đọc |
|---|---|
| Viết module / CRUD / REST API | `references/code-templates.md` |
| Lỗi, exception, validation, mã HTTP | `references/exception-handling.md` |
| Review, refactor, phân vân "logic đặt ở đâu" | `references/solid-and-antipatterns.md` |
| Query chậm, N+1, index, phân trang lớn, batch, lock, pool, replica, migration | `references/database-performance.md` |
| Cache, Redis, distributed lock, counter, leaderboard | `references/caching.md` |
| Kafka, RabbitMQ, event, outbox, xử lý bất đồng bộ giữa service | `references/messaging.md` |
| WebSocket, STOMP, chat, presence, thông báo realtime, SSE | `references/realtime-websocket-chat.md` |
| Video call P2P, WebRTC, SFU, livestream, HLS | `references/realtime-webrtc-livestream.md` |
| Đăng nhập, JWT, refresh token, phân quyền, rate limit, CORS, OWASP | `references/security.md` |
| Gọi API ngoài, timeout, retry, circuit breaker, idempotency key, upload file | `references/resilience-and-integration.md` |
| @Async, virtual threads, scheduled job, xử lý song song | `references/concurrency-and-jobs.md` |
| Logging, tracing, metrics, health check, graceful shutdown, cấu hình deploy | `references/observability-and-operations.md` |
| Unit/integration test, Testcontainers, ArchUnit | `references/testing.md` |

Tính năng lớn thường chạm nhiều file. Ví dụ "làm chat" cần đọc realtime-websocket-chat, messaging, caching, security và database-performance. Hãy đọc đủ các file liên quan trước khi thiết kế.

## 3. Baseline công nghệ

Spring Boot **4.1** (Spring Framework 7, Jakarta EE 11, Hibernate 7, **Jackson 3** với package `tools.jackson`), Java **21+** (khuyến nghị 25), Spring Data JPA, Jakarta Validation, Lombok, ModelMapper; PostgreSQL, Redis, Kafka (hoặc RabbitMQ).

Spring Boot 4 đã modular hoá starter: một số auto-config (Flyway, test slice...) cần thêm starter riêng. Hãy tạo `pom.xml` từ start.spring.io thay vì chép tay. Nếu dự án người dùng còn ở Boot 3.x, giữ nguyên kiến trúc, đổi API tương ứng và khuyến nghị nâng cấp (dòng 3.x đã hết hỗ trợ OSS từ 6/2026).

## 4. Kiến trúc: 3 layer mở rộng

Mô hình vẫn là 3 layer, nhưng tổng quát hoá theo **hướng phụ thuộc**:

```
  INBOUND (điểm vào)              CORE                       OUTBOUND (hạ tầng)
  controller/                                               repository/        (DB)
  websocket/handler/     ──▶   service/ (interface)   ──▶   cache/             (Redis)
  messaging/consumer/          service/impl/                messaging/publisher/ (broker)
  job/                         converts/ (được service gọi)  websocket/notifier/ (đẩy realtime)
                                                            client/            (API ngoài)
```

- **Inbound** (controller, WebSocket handler, consumer, job) cùng chung quy tắc của Controller: nhận input → validate → gọi **một** method service. Không logic, không query, không convert.
- **Service** là nơi duy nhất có nghiệp vụ và transaction. Service phụ thuộc **interface** của outbound (DIP), không phụ thuộc trực tiếp `KafkaTemplate`, `RedisTemplate`, `SimpMessagingTemplate`, `RestClient`.
- **Outbound** chỉ làm việc kỹ thuật với hạ tầng của nó. Không nghiệp vụ, không gọi ngược service.

### Cấu trúc thư mục

```
com.example.backendservice
├── config/                      # Bean cấu hình: ModelMapper, Redis, Kafka, WebSocket, Async...
├── security/                    # SecurityConfig, JWT, rate limit filter, CurrentUser
├── controller/                  # [inbound] REST
├── websocket/
│   ├── handler/                 # [inbound] @MessageMapping
│   ├── interceptor/             # Xác thực CONNECT / phân quyền SUBSCRIBE
│   └── notifier/                # [outbound] RealtimeNotifier (interface) + impl
├── messaging/
│   ├── consumer/                # [inbound] @KafkaListener / @RabbitListener
│   └── publisher/               # [outbound] EventPublisher (interface) + impl, outbox relay
├── job/                         # [inbound] @Scheduled (có ShedLock)
├── service/                     # Interface nghiệp vụ
│   └── impl/                    # Toàn bộ logic nghiệp vụ
├── repository/                  # [outbound] Spring Data JPA
│   ├── projection/              # Interface/record projection cho query đọc
│   ├── specification/           # Truy vấn động
│   └── custom/                  # Fragment dùng JdbcTemplate (batch, query đặc thù)
├── cache/                       # [outbound] Redis store: presence, counter, rate limit, lock
├── client/                      # [outbound] Gọi API ngoài (interface + impl)
├── entity/
│   └── enums/
├── model/
│   ├── requests/                # Request + validation (REST, WebSocket payload)
│   ├── dto/                     # Dữ liệu nội bộ giữa service / với client ngoài
│   ├── response/                # ApiResponse, PageResponse, CursorResponse, XxxResponse
│   └── event/                   # Event payload gửi qua broker / nội bộ
├── converts/                    # Mọi chuyển đổi kiểu (ModelMapper)
└── exceptions/                  # ErrorCode, AppException + con, GlobalExceptionHandler, WebSocket/Security handler
```

Chỉ tạo thư mục khi thực sự dùng. Module CRUD đơn giản vẫn chỉ cần `controller / service / repository / model / converts / exceptions`.

## 5. Quy tắc bắt buộc từng thành phần

### Controller (và mọi inbound)
- Gắn `@Valid` cho `@RequestBody`, `@ModelAttribute`, `@Payload`; constraint (`@Positive`...) cho `@PathVariable`/`@RequestParam`.
- Gọi một method của **Service interface**, bọc `ApiResponse.success(...)`, trả `ResponseEntity` đúng status (201 khi tạo).
- KHÔNG inject repository, converter, ModelMapper, template hạ tầng. KHÔNG `if` nghiệp vụ, KHÔNG `try/catch`, KHÔNG Entity trong chữ ký.
- KHÔNG `@Validated` ở class controller (Spring 6.1+ đã có method validation; thêm vào sẽ validate hai lần).
- Consumer/job: không `try/catch` nuốt lỗi. Để error handler của broker lo retry/DLT, còn job thì log và để lần chạy sau xử lý.

### Service
- Luôn có `XxxService` (interface) và `XxxServiceImpl`.
- Nghiệp vụ, kiểm tra trùng/trạng thái/quyền sở hữu, gọi converter, gọi repository và các interface outbound, ném exception trong `exceptions/`.
- `@Transactional(readOnly = true)` ở class, `@Transactional` ở method ghi. Chuyển Entity → Response bên trong transaction. **Không gọi mạng (HTTP ngoài, broker đồng bộ) bên trong transaction DB**: dùng outbox hoặc `@TransactionalEventListener(AFTER_COMMIT)`.
- Trả Response/DTO, **không bao giờ trả Entity**.
- KHÔNG gọi `modelMapper.map`, KHÔNG viết JPQL/SQL/EntityManager/JdbcTemplate, KHÔNG import `ResponseEntity`, `ApiResponse`, `jakarta.servlet`, `org.springframework.kafka`, `org.springframework.amqp`, `org.springframework.data.redis`, `org.springframework.messaging.simp`.
- Được inject repository của entity khác để lấy entity liên kết; cần nghiệp vụ domain khác thì gọi service interface của domain đó.

### Repository
- `JpaRepository` (+ `JpaSpecificationExecutor` khi lọc động). Derived query, `@Query`, `@EntityGraph`, `@Modifying`, projection, Specification, fragment JdbcTemplate.
- Không nghiệp vụ, không nhận Request/Response; chỉ nhận kiểu đơn giản, Entity, `Pageable`, `Specification`.
- Mọi query trên bảng lớn phải có index phù hợp (xem database-performance).

### model/requests
- Mỗi use case một class (`CreateXRequest`, `UpdateXRequest`, `XSearchRequest`, `SendMessageRequest`). Class Lombok `@Getter @Setter @NoArgsConstructor`, **không dùng `record`** (ModelMapper không map được).
- Constraint trên field, luôn có `message` tiếng Việt. Ràng buộc chéo dùng `@AssertTrue` trong request. PATCH: field nullable, không dùng `@NotNull/@NotBlank`.

### model/dto, model/event
- DTO: dữ liệu đi giữa service, sang hệ thống ngoài, vào cache. Luồng CRUD thông thường là `Request → Entity → Response`; không tạo DTO bản sao chỉ cho có.
- Event: bất biến về ý nghĩa, có `eventId`, `occurredAt`, `version`. Chỉ chứa dữ liệu cần thiết, không chứa Entity. Đặt tên theo quá khứ (`OrderPlacedEvent`).

### model/response
`ApiResponse<T>` giữ **nguyên văn**, không thêm/bớt field:

```java
package com.example.backendservice.model.response;

import lombok.AllArgsConstructor;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

@Getter
@Setter
@NoArgsConstructor
@AllArgsConstructor
public class ApiResponse<T> {
    private boolean success;
    private String message;
    private T data;

    public static <T> ApiResponse<T> success(T data) {
        return new ApiResponse<>(true, "success", data);
    }

    public static <T> ApiResponse<T> success(String message, T data) {
        return new ApiResponse<>(true, message, data);
    }

    public static <T> ApiResponse<T> fail(String message, T data) {
        return new ApiResponse<>(false, message, data);
    }
}
```

Response phẳng hoá quan hệ. Danh sách dùng `PageResponse<T>` (offset) hoặc `CursorResponse<T>` (keyset, cho feed/chat/bảng lớn), không trả thẳng `Page<T>`.

### converts
- Mỗi domain một `XxxConverter` (`@Component`), inject bean ModelMapper dùng chung; không `new ModelMapper()` ngoài `config/`.
- Method theo hướng: `toEntity`, `toResponse`, `toDto`, `toEvent`, `updateEntity`. TypeMap (skip id, skip quan hệ, map field phẳng) khai báo trong `@PostConstruct` của converter.
- **Chỉ service gọi converter.** Converter không inject repository/service; entity liên kết do service truyền vào.
- Ngoại lệ có chủ đích: chuyển đổi hot path (hàng chục nghìn object/giây, ví dụ fan-out tin nhắn) có thể viết tay trong converter. ModelMapper dùng reflection, nên hãy đo trước khi đổi.

### exceptions
- `ErrorCode` (HttpStatus + message), `AppException` (abstract), các exception cụ thể. `GlobalExceptionHandler` trả mọi lỗi dạng `ApiResponse.fail(message, data)`.
- Loại lỗi mới là class mới kế thừa `AppException`, **không sửa handler** (OCP). Lỗi 5xx không lộ chi tiết nội bộ.
- WebSocket và Spring Security có kênh lỗi riêng; handler tương ứng cũng đặt ở `exceptions/`.

## 6. Luồng dữ liệu chuẩn

```
REST:      Client ─▶ Controller(@Valid Request) ─▶ ServiceImpl ─▶ Converter/Repository ─▶ Converter.toResponse ─▶ ApiResponse
Ghi+Event: ServiceImpl ─(1 transaction)─▶ Repository.save(entity) + OutboxRepository.save(event) ─▶ commit ─▶ OutboxRelayJob ─▶ Broker
Consumer:  Broker ─▶ Consumer(parse+validate) ─▶ ServiceImpl (idempotent) ─▶ ...
Realtime:  ServiceImpl ─commit─▶ AFTER_COMMIT listener ─▶ RealtimeNotifier (interface) ─▶ Broker relay ─▶ Client
Lỗi:       bất kỳ layer nào ─throw AppException─▶ GlobalExceptionHandler ─▶ ApiResponse.fail
```

## 7. Quy trình khi nhận yêu cầu

1. Trả lời 6 câu ở mục 1, nêu giả định và lựa chọn kiến trúc chính (có cần cache, queue, realtime không, và vì sao).
2. Đọc các reference liên quan ở mục 2.
3. Tính năng lớn: phác thảo trước (entity + index, API, event, luồng lỗi) rồi mới code.
4. Viết từ trong ra ngoài: entity + migration → repository → model → converter → exception mới (nếu có) → service interface → impl → inbound adapter → outbound adapter → config.
5. Mỗi file ghi rõ package, đủ import. Tạo các file nền tảng nếu dự án chưa có.
6. Kèm test cho nghiệp vụ quan trọng (xem testing.md).
7. Tự review theo checklist; nếu chạy được thì chạy `python3 scripts/check_architecture.py <src/main/java>`.
8. Kết thúc bằng mục ngắn **"Rủi ro & việc cần làm khi lên production"**: index cần tạo, cấu hình cần chỉnh, metric cần theo dõi.

## 8. Checklist tự review

**Kiến trúc**
- [ ] Inbound không import repository/converts/entity/modelmapper/template hạ tầng; không try/catch; input có `@Valid`.
- [ ] Service có interface + impl; không import HTTP/broker/Redis/WebSocket API; không viết query; không trả Entity.
- [ ] Converter chỉ được service gọi; không inject repository/service.
- [ ] Mọi lỗi nghiệp vụ ném exception trong `exceptions/`.
- [ ] Constructor injection, không field `@Autowired`.

**Dữ liệu & hiệu năng**
- [ ] Query có index phù hợp; không N+1 (`@EntityGraph`/fetch join/projection); `open-in-view: false`.
- [ ] Danh sách lớn/feed dùng keyset pagination; không `findAll()` không giới hạn.
- [ ] Cập nhật đồng thời có `@Version` hoặc câu update nguyên tử.
- [ ] Không gọi mạng trong transaction DB; transaction ngắn.

**Phân tán & lỗi**
- [ ] Code đúng khi chạy nhiều instance (không lock/cache/session chỉ nằm trong JVM khi cần chia sẻ; job có ShedLock).
- [ ] Ghi DB + phát event dùng outbox; consumer idempotent; có DLT.
- [ ] Gọi ngoài có timeout; retry chỉ cho thao tác idempotent và có backoff + jitter.
- [ ] Cache có TTL, có chiến lược invalidate sau commit, chống stampede cho key nóng.

**Bảo mật & vận hành**
- [ ] Endpoint có phân quyền; kiểm tra quyền sở hữu tài nguyên trong service; rate limit cho endpoint nhạy cảm.
- [ ] Không log dữ liệu nhạy cảm (mật khẩu, token, số thẻ); log có correlation/trace id.
- [ ] Có metric/log cho luồng quan trọng; health check; graceful shutdown.