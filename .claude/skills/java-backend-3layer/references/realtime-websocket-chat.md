# Realtime: WebSocket / STOMP / Chat / SSE

## Mục lục
1. Chọn công nghệ realtime
2. Kiến trúc WebSocket nhiều instance
3. Cấu hình STOMP + broker relay
4. Xác thực & phân quyền trên WebSocket
5. Inbound handler, validation và lỗi
6. Outbound: RealtimeNotifier sau commit
7. Thiết kế hệ thống chat
8. Độ tin cậy: WebSocket không đảm bảo giao nhận
9. Presence, typing, read receipt
10. Thông báo qua SSE
11. Hiệu năng, giới hạn, bảo mật
12. Test
13. Checklist

---

## 1. Chọn công nghệ realtime

| Công nghệ | Hướng | Độ trễ | Chi phí server | Dùng cho |
|---|---|---|---|---|
| Polling định kỳ | Client → Server | Bằng chu kỳ | Cao nếu chu kỳ ngắn | Dashboard cập nhật mỗi 30–60s, số liệu không gấp |
| Long polling | Hai chiều giả lập | Thấp | Trung bình | Môi trường chặn WebSocket |
| **SSE** | Server → Client | < 1s | Thấp, chạy trên HTTP thường, tự reconnect | Thông báo, tiến trình job, feed giá, live comment chỉ đọc |
| **WebSocket (STOMP)** | Hai chiều | < 100ms | Kết nối lâu dài, cần broker khi scale | Chat, cộng tác, game nhẹ, presence |
| **WebRTC** | P2P media/data | < 300ms | Server chỉ signaling + TURN | Video/voice call, chia sẻ màn hình |
| **HLS/LL-HLS/DASH** | Server → nhiều người xem | 2–30s | CDN gánh | Livestream quy mô lớn |

Hãy chọn thứ đơn giản nhất đáp ứng được. Chỉ cần server đẩy xuống thì dùng **SSE**, không cần WebSocket. Media thì xem `realtime-webrtc-livestream.md`.

## 2. Kiến trúc WebSocket nhiều instance

Mỗi kết nối WebSocket gắn cứng vào **một** instance. Khi user A (kết nối ở pod 1) nhắn cho user B (kết nối ở pod 2), pod 1 phải có đường chuyển tin sang pod 2.

| Cách | Mô tả | Khi dùng |
|---|---|---|
| Simple broker trong bộ nhớ | `enableSimpleBroker` | **Chỉ một instance**, dev/demo |
| **STOMP broker relay** (RabbitMQ STOMP plugin / ActiveMQ Artemis) | Spring chuyển SUBSCRIBE/SEND tới broker ngoài; mọi instance dùng chung broker | **Mặc định cho production** |
| Redis Pub/Sub + simple broker | Mỗi instance subscribe Redis và chuyển tiếp vào simple broker cục bộ | Không muốn thêm RabbitMQ, tải vừa |
| Gateway WebSocket chuyên dụng (Centrifugo, Soketi, managed service) | Tách hẳn tầng kết nối khỏi app | Hàng trăm nghìn kết nối đồng thời trở lên |

```
Client ──WS──▶ LB ──▶ app pod 1 ──STOMP TCP──┐
Client ──WS──▶ LB ──▶ app pod 2 ──STOMP TCP──┼──▶ RabbitMQ (STOMP plugin)
Client ──WS──▶ LB ──▶ app pod 3 ──STOMP TCP──┘
```

Load balancer phải hỗ trợ Upgrade, và idle timeout phải **lớn hơn** chu kỳ heartbeat. Không bắt buộc sticky session vì mỗi kết nối tự gắn với pod của nó, nhưng SockJS fallback thì cần sticky.

## 3. Cấu hình STOMP + broker relay

```java
package com.example.backendservice.config;

import com.example.backendservice.websocket.interceptor.StompAuthChannelInterceptor;
import lombok.RequiredArgsConstructor;
import org.springframework.beans.factory.annotation.Value;
import org.springframework.context.annotation.Configuration;
import org.springframework.messaging.simp.config.ChannelRegistration;
import org.springframework.messaging.simp.config.MessageBrokerRegistry;
import org.springframework.util.AntPathMatcher;
import org.springframework.web.socket.config.annotation.EnableWebSocketMessageBroker;
import org.springframework.web.socket.config.annotation.StompEndpointRegistry;
import org.springframework.web.socket.config.annotation.WebSocketMessageBrokerConfigurer;
import org.springframework.web.socket.config.annotation.WebSocketTransportRegistration;

@Configuration
@EnableWebSocketMessageBroker
@RequiredArgsConstructor
public class WebSocketConfig implements WebSocketMessageBrokerConfigurer {

    private final StompAuthChannelInterceptor stompAuthChannelInterceptor;

    @Value("${app.websocket.allowed-origins}")
    private String[] allowedOrigins;

    @Value("${app.websocket.relay.host}")
    private String relayHost;

    @Value("${app.websocket.relay.port:61613}")
    private int relayPort;

    @Value("${app.websocket.relay.login}")
    private String relayLogin;

    @Value("${app.websocket.relay.passcode}")
    private String relayPasscode;

    @Override
    public void registerStompEndpoints(StompEndpointRegistry registry) {
        registry.addEndpoint("/ws").setAllowedOriginPatterns(allowedOrigins);
    }

    @Override
    public void configureMessageBroker(MessageBrokerRegistry registry) {
        registry.setApplicationDestinationPrefixes("/app");
        registry.setUserDestinationPrefix("/user");
        // RabbitMQ dùng dấu chấm làm phân tách: /topic/conversations.42
        registry.setPathMatcher(new AntPathMatcher("."));

        registry.enableStompBrokerRelay("/topic", "/queue")
                .setRelayHost(relayHost)
                .setRelayPort(relayPort)
                .setClientLogin(relayLogin)
                .setClientPasscode(relayPasscode)
                .setSystemLogin(relayLogin)
                .setSystemPasscode(relayPasscode)
                .setSystemHeartbeatSendInterval(10_000)
                .setSystemHeartbeatReceiveInterval(10_000)
                // Bắt buộc khi nhiều instance: chia sẻ registry user và chuyển tin /user/... sang pod đang giữ kết nối
                .setUserDestinationBroadcast("/topic/unresolved-user-destination")
                .setUserRegistryBroadcast("/topic/simp-user-registry");
    }

    @Override
    public void configureClientInboundChannel(ChannelRegistration registration) {
        registration.interceptors(stompAuthChannelInterceptor);
        registration.taskExecutor().corePoolSize(8).maxPoolSize(32).queueCapacity(1_000);
    }

    @Override
    public void configureClientOutboundChannel(ChannelRegistration registration) {
        registration.taskExecutor().corePoolSize(8).maxPoolSize(32).queueCapacity(10_000);
    }

    @Override
    public void configureWebSocketTransport(WebSocketTransportRegistration registration) {
        registration.setMessageSizeLimit(64 * 1024)          // khung tin tối đa 64KB
                .setSendBufferSizeLimit(512 * 1024)          // client chậm tích quá 512KB -> đóng kết nối
                .setSendTimeLimit(15_000)
                .setTimeToFirstMessage(30_000);              // mở socket mà không CONNECT trong 30s -> đóng
    }
}
```

## 4. Xác thực & phân quyền

Trình duyệt không gửi được header `Authorization` khi mở WebSocket, nên client gửi JWT trong **native header của frame STOMP CONNECT**. Không đưa token lên query string vì nó bị ghi vào access log.

```java
package com.example.backendservice.websocket.interceptor;

import com.example.backendservice.service.ConversationAccessService;
import lombok.RequiredArgsConstructor;
import org.springframework.core.convert.converter.Converter;
import org.springframework.messaging.Message;
import org.springframework.messaging.MessageChannel;
import org.springframework.messaging.MessageDeliveryException;
import org.springframework.messaging.simp.stomp.StompCommand;
import org.springframework.messaging.simp.stomp.StompHeaderAccessor;
import org.springframework.messaging.support.ChannelInterceptor;
import org.springframework.messaging.support.MessageHeaderAccessor;
import org.springframework.security.authentication.AbstractAuthenticationToken;
import org.springframework.security.oauth2.jwt.Jwt;
import org.springframework.security.oauth2.jwt.JwtDecoder;
import org.springframework.security.oauth2.jwt.JwtException;
import org.springframework.stereotype.Component;

import java.security.Principal;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

@Component
@RequiredArgsConstructor
public class StompAuthChannelInterceptor implements ChannelInterceptor {

    private static final Pattern CONVERSATION_TOPIC = Pattern.compile("^/topic/conversations\\.(\\d+)(\\.typing)?$");

    private final JwtDecoder jwtDecoder;
    private final Converter<Jwt, AbstractAuthenticationToken> jwtAuthenticationConverter;
    private final ConversationAccessService conversationAccessService;

    @Override
    public Message<?> preSend(Message<?> message, MessageChannel channel) {
        StompHeaderAccessor accessor = MessageHeaderAccessor.getAccessor(message, StompHeaderAccessor.class);
        if (accessor == null || accessor.getCommand() == null) {
            return message;
        }
        switch (accessor.getCommand()) {
            case CONNECT -> authenticate(accessor);
            case SUBSCRIBE -> authorizeSubscribe(accessor);
            case SEND -> requireUser(accessor);
            default -> { }
        }
        return message;
    }

    private void authenticate(StompHeaderAccessor accessor) {
        String header = accessor.getFirstNativeHeader("Authorization");
        if (header == null || !header.startsWith("Bearer ")) {
            throw new MessageDeliveryException("Thiếu token xác thực");
        }
        try {
            Jwt jwt = jwtDecoder.decode(header.substring(7));
            accessor.setUser(jwtAuthenticationConverter.convert(jwt));   // principal name = subject = userId
        } catch (JwtException ex) {
            throw new MessageDeliveryException("Token không hợp lệ hoặc đã hết hạn");
        }
    }

    private void authorizeSubscribe(StompHeaderAccessor accessor) {
        Principal user = requireUser(accessor);
        String destination = accessor.getDestination();
        if (destination == null) {
            throw new MessageDeliveryException("Thiếu destination");
        }
        if (destination.startsWith("/user/queue/")) {
            return;   // hàng đợi riêng của chính user, Spring tự ánh xạ theo session
        }
        Matcher matcher = CONVERSATION_TOPIC.matcher(destination);
        if (matcher.matches()) {
            long conversationId = Long.parseLong(matcher.group(1));
            conversationAccessService.assertMember(Long.valueOf(user.getName()), conversationId);
            return;
        }
        // Mặc định từ chối: không cho subscribe tuỳ ý (ví dụ /topic/# hoặc queue của người khác)
        throw new MessageDeliveryException("Không được phép subscribe " + destination);
    }

    private Principal requireUser(StompHeaderAccessor accessor) {
        Principal user = accessor.getUser();
        if (user == null) {
            throw new MessageDeliveryException("Chưa xác thực");
        }
        return user;
    }
}
```

- Exception ném trong interceptor biến thành frame STOMP `ERROR`, và kết nối bị đóng.
- `ConversationAccessService.assertMember` là service interface (inbound gọi service, đúng quy tắc). Kết quả membership nên được cache ngắn vì SUBSCRIBE rất thường xuyên.
- **Token hết hạn giữa phiên**: WebSocket sống lâu hơn access token. Hãy lưu thời điểm hết hạn vào session attributes lúc CONNECT, kiểm tra ở mỗi SEND, và buộc client reconnect với token mới.
- Có thể dùng `@EnableWebSocketSecurity` với `AuthorizationManager<Message<?>>` của Spring Security. Khi đó cần xử lý CSRF cho CONNECT (mặc định bật với client trình duyệt dùng cookie). Interceptor ở trên phù hợp với client xác thực bằng token.

## 5. Inbound handler, validation và lỗi

```java
package com.example.backendservice.model.requests;

import jakarta.validation.constraints.NotBlank;
import jakarta.validation.constraints.NotNull;
import jakarta.validation.constraints.Pattern;
import jakarta.validation.constraints.Size;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

@Getter
@Setter
@NoArgsConstructor
public class SendMessageRequest {

    /** Client tự sinh (UUID) để chống gửi trùng khi retry/reconnect. */
    @NotNull(message = "clientMessageId không được để trống")
    @Pattern(regexp = "^[0-9a-fA-F-]{36}$", message = "clientMessageId phải là UUID")
    private String clientMessageId;

    @NotBlank(message = "Nội dung tin nhắn không được để trống")
    @Size(max = 4000, message = "Tin nhắn tối đa 4000 ký tự")
    private String content;
}
```

```java
package com.example.backendservice.websocket.handler;

import com.example.backendservice.model.requests.SendMessageRequest;
import com.example.backendservice.model.response.ApiResponse;
import com.example.backendservice.model.response.MessageAckResponse;
import com.example.backendservice.service.ChatService;
import jakarta.validation.Valid;
import lombok.RequiredArgsConstructor;
import org.springframework.messaging.handler.annotation.DestinationVariable;
import org.springframework.messaging.handler.annotation.MessageMapping;
import org.springframework.messaging.handler.annotation.Payload;
import org.springframework.messaging.simp.annotation.SendToUser;
import org.springframework.stereotype.Controller;

import java.security.Principal;

@Controller
@RequiredArgsConstructor
public class ChatWebSocketHandler {

    private final ChatService chatService;

    /** Client gửi tới /app/conversations.42.send; nhận ack riêng ở /user/queue/acks. */
    @MessageMapping("conversations.{conversationId}.send")
    @SendToUser(destinations = "/queue/acks", broadcast = false)
    public ApiResponse<MessageAckResponse> send(@DestinationVariable Long conversationId,
                                                @Valid @Payload SendMessageRequest request,
                                                Principal principal) {
        return ApiResponse.success(chatService.sendMessage(Long.valueOf(principal.getName()), conversationId, request));
    }

    /** Typing: tín hiệu tạm thời, không lưu DB. */
    @MessageMapping("conversations.{conversationId}.typing")
    public void typing(@DestinationVariable Long conversationId, Principal principal) {
        chatService.notifyTyping(Long.valueOf(principal.getName()), conversationId);
    }
}
```

Lỗi của `@MessageMapping` không đi qua `@ExceptionHandler` của REST. Handler riêng đặt ở `exceptions/`, trả lỗi về hàng đợi riêng của user:

```java
package com.example.backendservice.exceptions;

import com.example.backendservice.model.response.ApiResponse;
import lombok.extern.slf4j.Slf4j;
import org.springframework.messaging.handler.annotation.MessageExceptionHandler;
import org.springframework.messaging.handler.annotation.support.MethodArgumentNotValidException;
import org.springframework.messaging.simp.annotation.SendToUser;
import org.springframework.validation.FieldError;
import org.springframework.web.bind.annotation.ControllerAdvice;

import java.util.LinkedHashMap;
import java.util.Map;

@Slf4j
@ControllerAdvice
public class WebSocketExceptionHandler {

    @MessageExceptionHandler(MethodArgumentNotValidException.class)
    @SendToUser(destinations = "/queue/errors", broadcast = false)
    public ApiResponse<Map<String, String>> handleValidation(MethodArgumentNotValidException ex) {
        Map<String, String> errors = new LinkedHashMap<>();
        if (ex.getBindingResult() != null) {
            for (FieldError fe : ex.getBindingResult().getFieldErrors()) {
                errors.putIfAbsent(fe.getField(), fe.getDefaultMessage());
            }
        }
        return ApiResponse.fail(ErrorCode.VALIDATION_FAILED.getDefaultMessage(), errors);
    }

    @MessageExceptionHandler(AppException.class)
    @SendToUser(destinations = "/queue/errors", broadcast = false)
    public ApiResponse<Object> handleApp(AppException ex) {
        return ApiResponse.fail(ex.getMessage(), ex.getData());
    }

    @MessageExceptionHandler(Exception.class)
    @SendToUser(destinations = "/queue/errors", broadcast = false)
    public ApiResponse<Object> handleUnexpected(Exception ex) {
        log.error("Lỗi xử lý tin WebSocket", ex);
        return ApiResponse.fail(ErrorCode.INTERNAL_ERROR.getDefaultMessage(), null);
    }
}
```

`@ControllerAdvice` áp dụng cho `@MessageExceptionHandler` từ Spring 5.3. Nếu dự án tách REST advice bằng `@RestControllerAdvice(basePackages=...)` thì kiểm tra cho khớp phạm vi.

## 6. Outbound: RealtimeNotifier sau commit

Service không import `SimpMessagingTemplate`, mà phụ thuộc interface:

```java
package com.example.backendservice.websocket.notifier;

public interface RealtimeNotifier {
    void toConversation(Long conversationId, Object payload);
    void toConversationTyping(Long conversationId, Object payload);
    void toUser(Long userId, String queue, Object payload);
}
```

```java
package com.example.backendservice.websocket.notifier;

import lombok.RequiredArgsConstructor;
import org.springframework.messaging.simp.SimpMessagingTemplate;
import org.springframework.stereotype.Component;

@Component
@RequiredArgsConstructor
public class StompRealtimeNotifier implements RealtimeNotifier {

    private final SimpMessagingTemplate messagingTemplate;

    @Override
    public void toConversation(Long conversationId, Object payload) {
        messagingTemplate.convertAndSend("/topic/conversations." + conversationId, payload);
    }

    @Override
    public void toConversationTyping(Long conversationId, Object payload) {
        messagingTemplate.convertAndSend("/topic/conversations." + conversationId + ".typing", payload);
    }

    @Override
    public void toUser(Long userId, String queue, Object payload) {
        messagingTemplate.convertAndSendToUser(userId.toString(), "/queue/" + queue, payload);
    }
}
```

**Chỉ đẩy realtime sau khi commit**. Đẩy trước commit mà transaction rollback thì client đã hiển thị tin không tồn tại.

```java
package com.example.backendservice.websocket.notifier;

import com.example.backendservice.model.event.MessageCreatedEvent;
import lombok.RequiredArgsConstructor;
import org.springframework.stereotype.Component;
import org.springframework.transaction.event.TransactionPhase;
import org.springframework.transaction.event.TransactionalEventListener;

@Component
@RequiredArgsConstructor
public class ChatRealtimeListener {

    private final RealtimeNotifier realtimeNotifier;

    @TransactionalEventListener(phase = TransactionPhase.AFTER_COMMIT)
    public void onMessageCreated(MessageCreatedEvent event) {
        realtimeNotifier.toConversation(event.conversationId(), event.message());
    }
}
```

## 7. Thiết kế hệ thống chat

**Schema**

```sql
CREATE TABLE conversations (
    id              BIGSERIAL PRIMARY KEY,
    type            VARCHAR(10) NOT NULL,          -- DIRECT | GROUP
    title           VARCHAR(200),
    last_message_id BIGINT,
    last_message_at TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE conversation_members (
    conversation_id      BIGINT NOT NULL REFERENCES conversations(id),
    user_id              BIGINT NOT NULL,
    role                 VARCHAR(10) NOT NULL DEFAULT 'MEMBER',
    last_read_message_id BIGINT NOT NULL DEFAULT 0,
    muted_until          TIMESTAMPTZ,
    joined_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (conversation_id, user_id)
);
CREATE INDEX idx_members_user ON conversation_members (user_id);

CREATE TABLE messages (
    id                BIGSERIAL PRIMARY KEY,       -- tăng dần -> thứ tự + cursor
    conversation_id   BIGINT NOT NULL,
    sender_id         BIGINT NOT NULL,
    client_message_id UUID   NOT NULL,
    type              VARCHAR(10) NOT NULL DEFAULT 'TEXT',
    content           TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at        TIMESTAMPTZ,
    CONSTRAINT uq_messages_client UNIQUE (sender_id, client_message_id)
);
CREATE INDEX idx_messages_conversation ON messages (conversation_id, id DESC);
```

- Danh sách hội thoại của user sắp theo `last_message_at`: denormalize vào `conversations`, cập nhật trong cùng transaction gửi tin.
- **Unread count**: đếm `messages WHERE conversation_id = ? AND id > last_read_message_id` có giới hạn (hiển thị "99+"). Với tải cao, duy trì bộ đếm trong Redis (`HINCRBY unread:{userId} {conversationId} 1` khi có tin mới, reset khi đọc).
- Bảng `messages` lớn rất nhanh: partition theo thời gian hoặc theo hash `conversation_id`. Quy mô rất lớn thì cân nhắc Cassandra/ScyllaDB cho messages, PostgreSQL cho metadata.
- File/ảnh: upload bằng presigned URL (xem resilience-and-integration.md), message chỉ lưu key.

**Service**

```java
package com.example.backendservice.service;

import com.example.backendservice.model.requests.SendMessageRequest;
import com.example.backendservice.model.response.CursorResponse;
import com.example.backendservice.model.response.MessageAckResponse;
import com.example.backendservice.model.response.MessageResponse;

public interface ChatService {

    MessageAckResponse sendMessage(Long senderId, Long conversationId, SendMessageRequest request);

    CursorResponse<MessageResponse> getHistory(Long userId, Long conversationId, Long beforeMessageId, int size);

    /** Lấy tin bị lỡ sau khi reconnect. */
    java.util.List<MessageResponse> getMessagesAfter(Long userId, Long conversationId, Long afterMessageId, int limit);

    void markRead(Long userId, Long conversationId, Long messageId);

    void notifyTyping(Long userId, Long conversationId);
}
```

```java
// ChatServiceImpl — phần gửi tin
@Override
@Transactional
public MessageAckResponse sendMessage(Long senderId, Long conversationId, SendMessageRequest request) {
    conversationAccessService.assertMember(senderId, conversationId);
    chatRateLimiter.checkSend(senderId);   // cache/ store; vượt ngưỡng -> RateLimitExceededException

    UUID clientMessageId = UUID.fromString(request.getClientMessageId());

    // Idempotent: client gửi lại (mất ack, reconnect) -> trả lại tin đã có, không tạo bản sao
    Optional<Message> existing = messageRepository.findBySenderIdAndClientMessageId(senderId, clientMessageId);
    if (existing.isPresent()) {
        return chatConverter.toAck(existing.get());
    }

    Message message = chatConverter.toEntity(request, conversationId, senderId);
    Message saved = messageRepository.save(message);
    conversationRepository.updateLastMessage(conversationId, saved.getId(), saved.getCreatedAt());

    MessageResponse response = chatConverter.toResponse(saved);
    applicationEventPublisher.publishEvent(new MessageCreatedEvent(conversationId, response));      // realtime sau commit
    eventOutbox.append("conversation", conversationId.toString(), MessageSentEvent.TYPE,
            chatConverter.toSentEvent(saved));                                                    // push notification offline

    return chatConverter.toAck(saved);
}
```

**Luồng hoàn chỉnh khi gửi tin**:
1. Client hiển thị tin ở trạng thái "đang gửi" với `clientMessageId`.
2. SEND `/app/conversations.42.send`.
3. Server lưu, commit, rồi ack về `/user/queue/acks` (`clientMessageId` → `messageId`, `createdAt`).
4. Sau commit, tin được broadcast tới `/topic/conversations.42`. Người gửi cũng nhận và khử trùng bằng `clientMessageId`.
5. Event `MessageSentEvent` qua outbox → notification service gửi push (FCM/APNs) cho thành viên **không online** hoặc đang ở hội thoại khác.
6. Không có ack sau N giây: client gửi lại cùng `clientMessageId` (an toàn nhờ idempotent).

**Gửi qua REST hay WebSocket?** Gửi tin qua `POST /api/v1/conversations/{id}/messages` rồi nhận realtime qua WebSocket cũng là thiết kế tốt, thậm chí đơn giản hơn: có HTTP status, dễ rate limit, dễ retry, dễ quan sát. Chọn WebSocket SEND khi cần độ trễ tối thiểu và đã có sẵn cơ chế ack như trên.

**Group rất lớn / kênh broadcast** (hàng nghìn thành viên trở lên): topic theo hội thoại vẫn ổn. Nhưng read receipt từng người, typing, và push notification phải được giới hạn (gộp, lấy mẫu, chỉ gửi cho người đang mở hội thoại).

## 8. Độ tin cậy: WebSocket không đảm bảo giao nhận

Đây là điểm junior hay bỏ sót:
- Kết nối có thể rớt bất kỳ lúc nào (đổi mạng, điện thoại ngủ, deploy). Tin broadcast trong lúc mất kết nối **mất luôn**.
- STOMP relay không lưu tin cho subscriber đã rời đi.

Thiết kế bắt buộc:
1. **DB là nguồn sự thật**; WebSocket chỉ là kênh báo nhanh.
2. Client lưu `lastMessageId` đã nhận cho mỗi hội thoại. **Khi reconnect**: gọi REST `GET /conversations/{id}/messages?after={lastMessageId}` để bù phần bị lỡ, rồi mới subscribe tiếp.
3. `id` tăng dần giúp client **phát hiện khoảng trống** (nhận id 105 trong khi đang có 101) để chủ động lấy bù.
4. Client reconnect với **exponential backoff + jitter**. Nếu không, khi deploy hàng chục nghìn client sẽ cùng dội vào server một lúc.
5. Deploy: graceful shutdown đóng kết nối có kiểm soát; LB rút pod ra trước khi dừng.

## 9. Presence, typing, read receipt

**Presence (online/offline)**
- Theo dõi bằng `SessionConnectedEvent`/`SessionDisconnectEvent` (listener gọi `PresenceService`), lưu vào Redis qua `PresenceStore` trong `cache/`.
- Một user có nhiều thiết bị/tab: lưu **tập session**, chỉ offline khi tập rỗng.
- Pod chết thì không bắn được disconnect event, nên presence **bắt buộc có TTL** làm mới bằng heartbeat (ví dụ TTL 60s, client/relay heartbeat 25s).
- Không broadcast mỗi thay đổi presence tới toàn bộ bạn bè ngay lập tức: gộp/throttle (ví dụ tối đa một lần mỗi 10s mỗi user). Danh sách lớn thì client hỏi theo nhu cầu (khi mở hội thoại).

```java
package com.example.backendservice.cache;

public interface PresenceStore {
    void addSession(Long userId, String sessionId);
    /** @return true nếu đây là session cuối cùng (user chuyển sang offline). */
    boolean removeSession(Long userId, String sessionId);
    void refresh(Long userId);
    boolean isOnline(Long userId);
}
```

```java
package com.example.backendservice.websocket.handler;

import com.example.backendservice.service.PresenceService;
import lombok.RequiredArgsConstructor;
import org.springframework.context.event.EventListener;
import org.springframework.messaging.simp.stomp.StompHeaderAccessor;
import org.springframework.stereotype.Component;
import org.springframework.web.socket.messaging.SessionConnectedEvent;
import org.springframework.web.socket.messaging.SessionDisconnectEvent;

import java.security.Principal;

@Component
@RequiredArgsConstructor
public class PresenceEventHandler {

    private final PresenceService presenceService;

    @EventListener
    public void onConnected(SessionConnectedEvent event) {
        Principal user = event.getUser();
        if (user != null) {
            presenceService.userConnected(Long.valueOf(user.getName()),
                    StompHeaderAccessor.wrap(event.getMessage()).getSessionId());
        }
    }

    @EventListener
    public void onDisconnected(SessionDisconnectEvent event) {
        Principal user = event.getUser();
        if (user != null) {
            presenceService.userDisconnected(Long.valueOf(user.getName()), event.getSessionId());
        }
    }
}
```

Presence là dữ liệu cá nhân: cho phép user ẩn trạng thái, và chỉ trả presence cho người có quan hệ.

**Typing indicator**: không lưu DB, không qua outbox. Client throttle (gửi tối đa 1 lần / 3s khi đang gõ); server kiểm tra membership (dùng cache) rồi đẩy thẳng lên `/topic/conversations.{id}.typing`. Client tự ẩn chỉ báo sau ~5s nếu không có tín hiệu mới.

**Read receipt**: cập nhật đơn điệu, không bao giờ lùi:

```java
@Modifying
@Query("""
        UPDATE ConversationMember m
        SET m.lastReadMessageId = :messageId
        WHERE m.conversationId = :conversationId AND m.userId = :userId AND m.lastReadMessageId < :messageId
        """)
int advanceLastRead(@Param("conversationId") Long conversationId,
                    @Param("userId") Long userId,
                    @Param("messageId") Long messageId);
```

Client chỉ gửi mark-read khi thật sự hiển thị tin và có debounce. Server chỉ broadcast receipt khi `advanceLastRead` trả về 1.

## 10. Thông báo qua SSE

Chỉ cần server → client (thông báo, tiến độ export, trạng thái đơn hàng): SSE đơn giản hơn WebSocket, đi qua HTTP thường, và trình duyệt tự reconnect kèm header `Last-Event-ID`.

```java
package com.example.backendservice.controller;

import com.example.backendservice.service.NotificationStreamService;
import lombok.RequiredArgsConstructor;
import org.springframework.http.MediaType;
import org.springframework.security.core.annotation.AuthenticationPrincipal;
import org.springframework.security.oauth2.jwt.Jwt;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.RequestHeader;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RestController;
import org.springframework.web.servlet.mvc.method.annotation.SseEmitter;

@RestController
@RequestMapping("/api/v1/notifications")
@RequiredArgsConstructor
public class NotificationStreamController {

    private final NotificationStreamService notificationStreamService;

    @GetMapping(path = "/stream", produces = MediaType.TEXT_EVENT_STREAM_VALUE)
    public SseEmitter stream(@AuthenticationPrincipal Jwt jwt,
                             @RequestHeader(name = "Last-Event-ID", required = false) String lastEventId) {
        return notificationStreamService.subscribe(Long.valueOf(jwt.getSubject()), lastEventId);
    }
}
```

`SseEmitter` là kiểu kỹ thuật của Spring MVC. Ở đây service trả nó về như một handle luồng, đây là ngoại lệ được chấp nhận của endpoint streaming. Nếu muốn service hoàn toàn không biết web, tách một `SseConnectionRegistry` trong `websocket/notifier` (outbound) để tạo và giữ emitter, còn service chỉ gọi `registry.register(userId)` rồi gửi bản bù `lastEventId`.

Yêu cầu vận hành với SSE:
- Registry emitter theo userId **trong từng instance**. Để gửi cho user đang kết nối ở pod khác thì publish qua Redis Pub/Sub; mọi pod nhận và chỉ pod đang giữ emitter mới gửi.
- Gửi comment heartbeat mỗi ~15–25s để proxy không cắt kết nối idle.
- Đặt timeout emitter (ví dụ 30 phút). Đăng ký `onCompletion`/`onTimeout`/`onError` để xoá khỏi registry, nếu không sẽ rò bộ nhớ.
- Nginx: `proxy_buffering off; proxy_read_timeout 1h;` hoặc header `X-Accel-Buffering: no`.
- Mỗi kết nối SSE giữ một request lâu dài. Bật **virtual threads** (`spring.threads.virtual.enabled=true`) để không cạn thread pool Tomcat.
- Dùng `Last-Event-ID` để gửi bù các thông báo bị lỡ, lấy từ DB.

## 11. Hiệu năng, giới hạn, bảo mật

- **Giới hạn**: kích thước frame (`setMessageSizeLimit`), buffer gửi cho client chậm (`setSendBufferSizeLimit` + `setSendTimeLimit`: client không đọc kịp thì đóng thay vì làm phình RAM server), số kết nối mỗi user, tần suất SEND mỗi session (rate limit trong interceptor hoặc service).
- **Hệ điều hành**: tăng `ulimit -n` (file descriptor); mỗi kết nối tốn vài chục KB RAM. Đo trên môi trường giống production bằng công cụ load test WebSocket (Gatling, k6).
- **Kiểm tra Origin** (`setAllowedOriginPatterns`) để chống Cross-Site WebSocket Hijacking.
- **Không tin nội dung client**: validate như REST; escape khi hiển thị (XSS) ở client; lọc link/spam nếu là kênh công khai.
- **Payload broadcast gọn**: không gửi cả object nặng. Có thể gửi thông báo "có thay đổi" rồi client tự fetch.
- Mã hoá đầu cuối (E2EE) thay đổi toàn bộ thiết kế (server không đọc được nội dung, không search được). Chỉ đưa vào khi là yêu cầu sản phẩm, và dùng giao thức đã được kiểm chứng như Signal Protocol/MLS; không tự chế.

## 12. Test

- Unit test service như bình thường (mock `RealtimeNotifier`).
- Integration test: `@SpringBootTest(webEnvironment = RANDOM_PORT)` + `WebSocketStompClient` + Testcontainers RabbitMQ (bật plugin `rabbitmq_stomp`). Kiểm tra: CONNECT thiếu token bị từ chối, SUBSCRIBE hội thoại không phải thành viên bị từ chối, gửi tin thì subscriber khác nhận được, gửi trùng `clientMessageId` không tạo bản sao.

## 13. Checklist

- [ ] Đã chọn công nghệ đúng mức (SSE nếu chỉ một chiều).
- [ ] Nhiều instance: dùng broker relay/Redis, cấu hình user destination broadcast.
- [ ] CONNECT xác thực bằng token trong STOMP header; SUBSCRIBE kiểm tra quyền, mặc định từ chối.
- [ ] Handler chỉ validate + gọi service; lỗi trả về `/user/queue/errors` dạng `ApiResponse.fail`.
- [ ] Đẩy realtime sau commit qua interface `RealtimeNotifier`.
- [ ] Tin nhắn idempotent theo `clientMessageId`; có ack; client reconnect lấy bù theo `lastMessageId`.
- [ ] Presence có TTL + heartbeat; hỗ trợ nhiều session mỗi user; broadcast có throttle.
- [ ] Giới hạn kích thước frame, buffer client chậm, rate limit gửi, kiểm tra Origin.
- [ ] Offline dùng push notification qua event, không phụ thuộc WebSocket.