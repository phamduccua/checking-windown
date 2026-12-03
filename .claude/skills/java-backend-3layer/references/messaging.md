# Messaging — Kafka / RabbitMQ / Event

## Mục lục
1. Khi nào cần message queue
2. Chọn công nghệ
3. Ngữ nghĩa giao nhận & nguyên tắc vàng
4. Thiết kế event
5. Dual-write và Transactional Outbox
6. Kafka: cấu hình producer, topic, partition
7. Consumer idempotent
8. Retry, DLT, poison message
9. RabbitMQ (khi chọn Rabbit)
10. Event nội bộ trong một ứng dụng
11. Saga: giao dịch xuyên service
12. Vận hành & giám sát
13. Checklist

---

## 1. Khi nào cần message queue

Dùng khi có ít nhất một nhu cầu sau:
- **Tách thời gian**: việc chậm hoặc không cần kết quả ngay (gửi mail, xử lý ảnh/video, tính điểm thưởng, đồng bộ search index).
- **Tách hệ thống**: service A không nên biết hay chờ service B; nhiều bên cùng quan tâm một sự kiện.
- **San tải**: đỉnh tải vượt khả năng xử lý tức thời; hàng đợi hấp thụ rồi xử lý dần.
- **Luồng sự kiện/log** cần phát lại (replay), phân tích, CDC.

Không dùng khi client cần kết quả ngay trong request, hoặc hệ thống chỉ có một ứng dụng với tải thấp. Khi đó `@TransactionalEventListener` + `@Async`, hoặc Spring Modulith event publication registry, là đủ.

## 2. Chọn công nghệ

| | Kafka | RabbitMQ | Redis Streams |
|---|---|---|---|
| Mô hình | Log phân vùng, lưu theo thời gian, consumer tự giữ offset | Broker hàng đợi, xoá khi đã ack, routing linh hoạt (exchange) | Stream nhẹ trong Redis |
| Mạnh ở | Thông lượng rất cao, replay, nhiều consumer group độc lập, event sourcing/CDC | Routing phức tạp, task queue, ưu tiên, TTL/delay, request-reply | Đơn giản, đã có Redis sẵn |
| Thứ tự | Theo partition (theo key) | Theo queue (một consumer) | Theo stream |
| Vận hành | Nặng hơn (KRaft, partition, retention) | Vừa phải | Nhẹ, nhưng giới hạn bởi RAM |
| Chọn khi | Event nghiệp vụ giữa nhiều service, cần replay, tải lớn | Background job, task phân phối cho worker, routing theo loại | Hệ thống nhỏ, dữ liệu mất được |

Mặc định trong skill này: **Kafka cho event giữa các service**, **RabbitMQ cho task queue** nếu dự án đã có. Không dùng cả hai nếu không có lý do rõ ràng.

## 3. Ngữ nghĩa giao nhận & nguyên tắc vàng

- Thực tế chỉ có **at-least-once**: message có thể đến **nhiều lần** (retry của producer, consumer chết trước khi commit offset, rebalance). "Exactly-once" của Kafka chỉ đúng trong phạm vi Kafka → Kafka, không bao gồm DB của bạn.
- Vì vậy có ba nguyên tắc vàng:
  1. **Producer**: không mất event khi ghi DB thành công → **Outbox**.
  2. **Consumer**: xử lý trùng không gây sai → **Idempotent**.
  3. **Lỗi**: message hỏng không làm tắc cả luồng → **Retry có giới hạn + DLT**.
- Thứ tự chỉ đảm bảo trong cùng partition. Event của cùng một aggregate (cùng orderId) phải dùng **cùng key**.

## 4. Thiết kế event

- Đặt tên theo **sự kiện đã xảy ra**, thì quá khứ: `OrderPlacedEvent`, không phải `PlaceOrderCommand` (command là yêu cầu làm, event là thông báo đã làm).
- Luôn có metadata: `eventId` (UUID, dùng cho idempotency), `occurredAt`, `version` (schema), cùng id aggregate.
- Chứa đủ dữ liệu để phần lớn consumer không phải gọi ngược lại service nguồn, nhưng **không chứa Entity** hay dữ liệu nhạy cảm không cần thiết.
- **Tiến hoá schema**: chỉ thêm field (optional), không đổi nghĩa hay xoá field. Thay đổi phá vỡ thì tạo topic/version mới (`order.placed.v2`) và chạy song song một thời gian. Consumer phải bỏ qua field lạ (tolerant reader).
- Hệ thống nhiều team: dùng Schema Registry (Avro/Protobuf) để kiểm tra tương thích tự động. Skill này dùng JSON cho đơn giản.

Event là dữ liệu bất biến, dùng `record` trong `model/event`. ModelMapper không map vào record, nên converter dựng event bằng constructor:

```java
package com.example.backendservice.model.event;

import java.math.BigDecimal;
import java.time.Instant;
import java.util.List;
import java.util.UUID;

public record OrderPlacedEvent(
        UUID eventId,
        Instant occurredAt,
        int version,
        Long orderId,
        Long customerId,
        BigDecimal totalAmount,
        List<Item> items
) {
    public static final String TYPE = "order.placed.v1";

    public record Item(Long productId, int quantity, BigDecimal unitPrice) {
    }
}
```

```java
// OrderConverter (converts/)
public OrderPlacedEvent toPlacedEvent(Order order) {
    return new OrderPlacedEvent(
            UUID.randomUUID(),
            Instant.now(),
            1,
            order.getId(),
            order.getCustomerId(),
            order.getTotalAmount(),
            order.getItems().stream()
                    .map(i -> new OrderPlacedEvent.Item(i.getProductId(), i.getQuantity(), i.getUnitPrice()))
                    .toList());
}
```

## 5. Dual-write và Transactional Outbox

**Sai lầm phổ biến nhất**:

```java
@Transactional
public OrderResponse placeOrder(...) {
    orderRepository.save(order);
    kafkaTemplate.send("order.placed.v1", event);   // (1) gửi trước commit: commit lỗi -> event "ma"
    return ...;
}                                                   // (2) gửi sau commit: app chết giữa chừng -> mất event
```

DB và broker không cùng một transaction, nên không có thứ tự nào an toàn. **Outbox** giải quyết bằng cách ghi event vào bảng trong **cùng transaction** với dữ liệu nghiệp vụ, sau đó một relay đọc bảng và gửi lên broker.

```sql
-- V10__outbox.sql
CREATE TABLE outbox_events (
    id             UUID PRIMARY KEY,
    aggregate_type VARCHAR(50)  NOT NULL,
    aggregate_id   VARCHAR(100) NOT NULL,
    event_type     VARCHAR(100) NOT NULL,
    payload        TEXT         NOT NULL,
    created_at     TIMESTAMPTZ  NOT NULL DEFAULT now(),
    published_at   TIMESTAMPTZ
);
CREATE INDEX idx_outbox_unpublished ON outbox_events (created_at) WHERE published_at IS NULL;
```

```java
package com.example.backendservice.entity;

import jakarta.persistence.Column;
import jakarta.persistence.Entity;
import jakarta.persistence.Id;
import jakarta.persistence.Table;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.time.Instant;
import java.util.UUID;

@Getter
@Setter
@NoArgsConstructor
@Entity
@Table(name = "outbox_events")
public class OutboxEvent {

    @Id
    private UUID id;

    @Column(name = "aggregate_type", nullable = false, length = 50)
    private String aggregateType;

    @Column(name = "aggregate_id", nullable = false, length = 100)
    private String aggregateId;

    @Column(name = "event_type", nullable = false, length = 100)
    private String eventType;

    @Column(nullable = false, columnDefinition = "text")
    private String payload;

    @Column(name = "created_at", nullable = false)
    private Instant createdAt;

    @Column(name = "published_at")
    private Instant publishedAt;
}
```

```java
package com.example.backendservice.repository;

import com.example.backendservice.entity.OutboxEvent;
import org.springframework.data.jpa.repository.JpaRepository;
import org.springframework.data.jpa.repository.Modifying;
import org.springframework.data.jpa.repository.Query;
import org.springframework.data.repository.query.Param;
import org.springframework.stereotype.Repository;

import java.time.Instant;
import java.util.List;
import java.util.UUID;

@Repository
public interface OutboxEventRepository extends JpaRepository<OutboxEvent, UUID> {

    @Query(value = """
            SELECT * FROM outbox_events
            WHERE published_at IS NULL
            ORDER BY created_at
            LIMIT :batchSize
            FOR UPDATE SKIP LOCKED
            """, nativeQuery = true)
    List<OutboxEvent> lockUnpublishedBatch(@Param("batchSize") int batchSize);

    @Modifying
    @Query("DELETE FROM OutboxEvent o WHERE o.publishedAt < :before")
    int deletePublishedBefore(@Param("before") Instant before);
}
```

Service ghi outbox qua interface. Service không biết Kafka tồn tại:

```java
package com.example.backendservice.messaging.publisher;

public interface EventOutbox {
    /** Ghi event vào outbox trong transaction hiện tại. Bắt buộc gọi bên trong @Transactional. */
    void append(String aggregateType, String aggregateId, String eventType, Object event);
}
```

```java
package com.example.backendservice.messaging.publisher;

import com.example.backendservice.entity.OutboxEvent;
import com.example.backendservice.repository.OutboxEventRepository;
import lombok.RequiredArgsConstructor;
import org.springframework.stereotype.Component;
import org.springframework.transaction.annotation.Propagation;
import org.springframework.transaction.annotation.Transactional;
import tools.jackson.databind.json.JsonMapper;

import java.time.Instant;
import java.util.UUID;

@Component
@RequiredArgsConstructor
public class JpaEventOutbox implements EventOutbox {

    private final OutboxEventRepository outboxEventRepository;
    private final JsonMapper jsonMapper;

    @Override
    @Transactional(propagation = Propagation.MANDATORY)   // ném lỗi nếu gọi ngoài transaction
    public void append(String aggregateType, String aggregateId, String eventType, Object event) {
        OutboxEvent outbox = new OutboxEvent();
        outbox.setId(UUID.randomUUID());
        outbox.setAggregateType(aggregateType);
        outbox.setAggregateId(aggregateId);
        outbox.setEventType(eventType);
        outbox.setPayload(jsonMapper.writeValueAsString(event));
        outbox.setCreatedAt(Instant.now());
        outboxEventRepository.save(outbox);
    }
}
```

Trong `OrderServiceImpl`:

```java
@Override
@Transactional
public OrderResponse placeOrder(Long customerId, PlaceOrderRequest request) {
    Order order = /* kiểm tra nghiệp vụ, tính tiền, ... */;
    Order saved = orderRepository.save(order);

    eventOutbox.append("order", saved.getId().toString(), OrderPlacedEvent.TYPE,
            orderConverter.toPlacedEvent(saved));

    return orderConverter.toResponse(saved);
}
```

Relay chạy định kỳ. Đây là **ngoại lệ có chủ đích** với quy tắc "không gọi mạng trong transaction": relay giữ lock trên các dòng outbox trong lúc gửi để không gửi trùng giữa các lượt chạy. Bù lại, lô nhỏ, timeout gửi ngắn, và chỉ một instance chạy (ShedLock) để giữ thứ tự.

```java
package com.example.backendservice.messaging.publisher;

import com.example.backendservice.entity.OutboxEvent;
import com.example.backendservice.repository.OutboxEventRepository;
import lombok.RequiredArgsConstructor;
import lombok.extern.slf4j.Slf4j;
import net.javacrumbs.shedlock.spring.annotation.SchedulerLock;
import org.springframework.kafka.core.KafkaTemplate;
import org.springframework.scheduling.annotation.Scheduled;
import org.springframework.stereotype.Component;
import org.springframework.transaction.annotation.Transactional;

import java.time.Instant;
import java.time.temporal.ChronoUnit;
import java.util.List;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;

@Slf4j
@Component
@RequiredArgsConstructor
public class KafkaOutboxRelay {

    private static final int BATCH_SIZE = 100;

    private final OutboxEventRepository outboxEventRepository;
    private final KafkaTemplate<String, String> kafkaTemplate;

    @Scheduled(fixedDelayString = "${app.outbox.relay-delay-ms:500}")
    @SchedulerLock(name = "outbox-relay", lockAtMostFor = "PT1M")
    @Transactional
    public void relay() {
        List<OutboxEvent> batch = outboxEventRepository.lockUnpublishedBatch(BATCH_SIZE);
        for (OutboxEvent event : batch) {
            try {
                // Topic = event_type; key = aggregate_id -> cùng aggregate vào cùng partition, giữ thứ tự
                kafkaTemplate.send(event.getEventType(), event.getAggregateId(), event.getPayload())
                        .get(5, TimeUnit.SECONDS);
                event.setPublishedAt(Instant.now());
            } catch (InterruptedException ex) {
                Thread.currentThread().interrupt();
                return;   // các event đã gửi trong lô được đánh dấu khi commit; phần còn lại gửi lượt sau
            } catch (ExecutionException | TimeoutException ex) {
                log.error("Gửi outbox event {} thất bại, sẽ thử lại lượt sau", event.getId(), ex);
                return;   // dừng để không vượt qua event lỗi -> giữ thứ tự
            }
        }
    }

    @Scheduled(cron = "0 0 3 * * *")
    @SchedulerLock(name = "outbox-cleanup", lockAtMostFor = "PT30M")
    @Transactional
    public void cleanup() {
        int deleted = outboxEventRepository.deletePublishedBefore(Instant.now().minus(7, ChronoUnit.DAYS));
        log.info("Đã xoá {} outbox event cũ", deleted);
    }
}
```

`return` trong `catch` vẫn commit transaction, nên các event gửi thành công trước đó được đánh dấu. Event gửi thành công nhưng app chết trước commit sẽ được gửi lại; consumer idempotent xử lý phần trùng này.

**Khi tải lớn** (hàng nghìn event/giây): thay polling bằng **CDC** (Debezium đọc WAL của PostgreSQL, Outbox Event Router), hoặc dùng Spring Modulith Event Publication Registry cho hệ thống vừa phải.

## 6. Kafka: producer, topic, partition

```yaml
spring:
  kafka:
    bootstrap-servers: ${KAFKA_BOOTSTRAP}
    producer:
      key-serializer: org.apache.kafka.common.serialization.StringSerializer
      value-serializer: org.apache.kafka.common.serialization.StringSerializer
      acks: all
      properties:
        enable.idempotence: true           # chống trùng do retry của producer
        max.in.flight.requests.per.connection: 5
        delivery.timeout.ms: 30000
        linger.ms: 5                        # gom batch
        compression.type: lz4
    consumer:
      group-id: ${spring.application.name}
      key-deserializer: org.apache.kafka.common.serialization.StringDeserializer
      value-deserializer: org.apache.kafka.common.serialization.StringDeserializer
      auto-offset-reset: earliest
      enable-auto-commit: false
      properties:
        max.poll.records: 100
        max.poll.interval.ms: 300000        # xử lý 1 lô poll phải xong trong khoảng này, nếu không bị kick khỏi group
        isolation.level: read_committed
    listener:
      ack-mode: record                      # commit offset sau từng record xử lý thành công
      concurrency: 3                        # <= số partition
```

Payload là chuỗi JSON đã serialize sẵn trong outbox, nên producer/consumer dùng `String`. Cách này tránh phụ thuộc header kiểu Java giữa các service, và các service viết bằng ngôn ngữ khác vẫn đọc được.

Khai báo topic trong code (hoặc IaC):

```java
package com.example.backendservice.config;

import com.example.backendservice.model.event.OrderPlacedEvent;
import org.apache.kafka.clients.admin.NewTopic;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;
import org.springframework.kafka.config.TopicBuilder;

@Configuration
public class KafkaTopicConfig {

    @Bean
    public NewTopic orderPlacedTopic() {
        return TopicBuilder.name(OrderPlacedEvent.TYPE)
                .partitions(12)
                .replicas(3)
                .config("min.insync.replicas", "2")
                .config("retention.ms", String.valueOf(7L * 24 * 3600 * 1000))
                .build();
    }

    @Bean
    public NewTopic orderPlacedDlt() {
        return TopicBuilder.name(OrderPlacedEvent.TYPE + ".DLT").partitions(12).replicas(3).build();
    }
}
```

**Partition**:
- Số partition quyết định mức song song tối đa của một consumer group. Tăng thì được, **giảm thì không**, và tăng sẽ đổi ánh xạ key → partition (thứ tự theo key bị xáo trộn tại thời điểm đổi). Hãy chọn dư ngay từ đầu (ví dụ 12–24).
- Key phân bố lệch (một tenant chiếm 50% event) tạo partition nóng. Khi đó cân nhắc key phức hợp.

## 7. Consumer idempotent

Consumer là **inbound adapter**: parse → gọi service. Idempotency là nghiệp vụ ("đã xử lý event này chưa"), nên nằm trong **service**, cùng transaction với tác động.

```sql
CREATE TABLE processed_messages (
    message_id   UUID        NOT NULL,
    consumer     VARCHAR(100) NOT NULL,
    processed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (message_id, consumer)
);
```

```java
package com.example.backendservice.messaging.consumer;

import com.example.backendservice.model.event.OrderPlacedEvent;
import com.example.backendservice.service.InventoryService;
import lombok.RequiredArgsConstructor;
import lombok.extern.slf4j.Slf4j;
import org.apache.kafka.clients.consumer.ConsumerRecord;
import org.springframework.kafka.annotation.KafkaListener;
import org.springframework.stereotype.Component;
import tools.jackson.databind.json.JsonMapper;

@Slf4j
@Component
@RequiredArgsConstructor
public class OrderPlacedConsumer {

    private final JsonMapper jsonMapper;
    private final InventoryService inventoryService;

    @KafkaListener(topics = OrderPlacedEvent.TYPE, groupId = "inventory-service")
    public void onMessage(ConsumerRecord<String, String> record) {
        // Parse lỗi -> JacksonException -> không retry, vào DLT (cấu hình ở mục 8)
        OrderPlacedEvent event = jsonMapper.readValue(record.value(), OrderPlacedEvent.class);
        inventoryService.reserveForOrder(event);
    }
}
```

```java
// InventoryServiceImpl
private static final String CONSUMER_NAME = "inventory.reserve-for-order";

@Override
@Transactional
public void reserveForOrder(OrderPlacedEvent event) {
    if (processedMessageRepository.existsByMessageIdAndConsumer(event.eventId(), CONSUMER_NAME)) {
        log.info("Bỏ qua event trùng {}", event.eventId());
        return;
    }
    processedMessageRepository.save(processedMessageConverter.toEntity(event.eventId(), CONSUMER_NAME));

    List<OrderPlacedEvent.Item> reserved = new ArrayList<>();
    for (OrderPlacedEvent.Item item : event.items()) {
        if (productRepository.decreaseStock(item.productId(), item.quantity()) == 0) {
            // Thiếu hàng là KẾT QUẢ NGHIỆP VỤ, không phải lỗi kỹ thuật:
            // hoàn lại phần đã trừ (cùng transaction), phát event thất bại, KHÔNG throw để khỏi retry vô ích
            reserved.forEach(r -> productRepository.increaseStock(r.productId(), r.quantity()));
            eventOutbox.append("order", event.orderId().toString(), StockReservationFailedEvent.TYPE,
                    inventoryConverter.toReservationFailedEvent(event, item.productId()));
            return;
        }
        reserved.add(item);
    }

    eventOutbox.append("order", event.orderId().toString(), StockReservedEvent.TYPE,
            inventoryConverter.toReservedEvent(event));
}
```

Nguyên tắc: **lỗi nghiệp vụ không bao giờ retry**. Kết quả nghiệp vụ âm tính (thiếu hàng, thẻ bị từ chối) được ghi nhận thành event để bước sau của saga xử lý. Chỉ lỗi kỹ thuật tạm thời (DB timeout, deadlock) mới ném ra để error handler retry.

Tránh race giữa hai lần giao cùng một message: khoá chính `(message_id, consumer)` là hàng rào cuối. Lần giao thứ hai insert trùng → `DataIntegrityViolationException` → rollback → retry → lần sau `exists` = true → bỏ qua.

Không phải lúc nào cũng cần bảng `processed_messages`. Nếu tác động tự nhiên đã idempotent (set trạng thái `PAID` cho đơn, upsert theo khoá tự nhiên) thì không cần.

## 8. Retry, DLT, poison message

```java
package com.example.backendservice.config;

import com.example.backendservice.exceptions.BusinessException;
import com.example.backendservice.exceptions.ResourceNotFoundException;
import lombok.extern.slf4j.Slf4j;
import org.apache.kafka.common.TopicPartition;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;
import org.springframework.kafka.core.KafkaTemplate;
import org.springframework.kafka.listener.DeadLetterPublishingRecoverer;
import org.springframework.kafka.listener.DefaultErrorHandler;
import org.springframework.kafka.support.ExponentialBackOffWithMaxRetries;
import tools.jackson.core.JacksonException;

@Slf4j
@Configuration
public class KafkaErrorHandlingConfig {

    @Bean
    public DefaultErrorHandler kafkaErrorHandler(KafkaTemplate<String, String> kafkaTemplate) {
        DeadLetterPublishingRecoverer recoverer = new DeadLetterPublishingRecoverer(kafkaTemplate,
                (record, ex) -> new TopicPartition(record.topic() + ".DLT", record.partition()));

        ExponentialBackOffWithMaxRetries backOff = new ExponentialBackOffWithMaxRetries(4);
        backOff.setInitialInterval(1_000);
        backOff.setMultiplier(2.0);
        backOff.setMaxInterval(10_000);

        DefaultErrorHandler handler = new DefaultErrorHandler(recoverer, backOff);
        // Lỗi không bao giờ tự khỏi -> vào DLT ngay, không chặn partition
        handler.addNotRetryableExceptions(
                JacksonException.class,
                BusinessException.class,
                ResourceNotFoundException.class,
                IllegalArgumentException.class);
        handler.setRetryListeners((record, ex, attempt) ->
                log.warn("Retry lần {} cho {}-{}@{}: {}", attempt, record.topic(), record.partition(),
                        record.offset(), ex.getMessage()));
        return handler;
    }
}
```

Spring Boot tự gắn bean `DefaultErrorHandler` vào listener container factory mặc định.

- **Blocking retry** (như trên) giữ thứ tự nhưng **chặn partition** trong suốt thời gian backoff. Giữ tổng thời gian retry nhỏ hơn `max.poll.interval.ms`.
- **Non-blocking retry** (`@RetryableTopic`, chuyển message sang topic retry có delay) không chặn partition nhưng **mất thứ tự**. Chỉ dùng khi thứ tự không quan trọng.
- **DLT không phải thùng rác**: phải có cảnh báo khi DLT có message, có runbook, và có công cụ đẩy lại (replay) sau khi sửa lỗi.
- Consumer gọi API ngoài bị sập kéo dài: tạm dừng container (`KafkaListenerEndpointRegistry#getListenerContainer(id).pause()`) khi circuit breaker mở, thay vì đổ hàng loạt message vào DLT.

## 9. RabbitMQ

Khi chọn Rabbit cho task queue:
- **Publisher confirms + mandatory**: biết chắc broker đã nhận và route được message.
- **Manual ack**, `prefetch` nhỏ (10–50) để một worker không ôm quá nhiều message.
- **Quorum queue** cho queue quan trọng (bền, nhân bản).
- **DLX** (dead letter exchange) + queue retry có TTL để làm retry có delay.
- Outbox và idempotent consumer vẫn áp dụng y hệt.

```yaml
spring:
  rabbitmq:
    publisher-confirm-type: correlated
    publisher-returns: true
    template:
      mandatory: true
    listener:
      simple:
        acknowledge-mode: auto        # Spring ack khi listener trả về bình thường, nack khi ném lỗi
        prefetch: 20
        default-requeue-rejected: false   # lỗi -> sang DLX, không requeue vòng lặp vô hạn
        retry:
          enabled: true
          max-attempts: 4
          initial-interval: 1s
          multiplier: 2
```

```java
package com.example.backendservice.config;

import org.springframework.amqp.core.Binding;
import org.springframework.amqp.core.BindingBuilder;
import org.springframework.amqp.core.DirectExchange;
import org.springframework.amqp.core.Queue;
import org.springframework.amqp.core.QueueBuilder;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;

@Configuration
public class RabbitTopologyConfig {

    public static final String EXCHANGE = "media.exchange";
    public static final String QUEUE = "media.thumbnail.generate";
    public static final String DLX = "media.dlx";
    public static final String DLQ = QUEUE + ".dlq";

    @Bean
    DirectExchange mediaExchange() {
        return new DirectExchange(EXCHANGE);
    }

    @Bean
    DirectExchange deadLetterExchange() {
        return new DirectExchange(DLX);
    }

    @Bean
    Queue thumbnailQueue() {
        return QueueBuilder.durable(QUEUE).quorum()
                .deadLetterExchange(DLX).deadLetterRoutingKey(DLQ)
                .build();
    }

    @Bean
    Queue thumbnailDlq() {
        return QueueBuilder.durable(DLQ).quorum().build();
    }

    @Bean
    Binding thumbnailBinding() {
        return BindingBuilder.bind(thumbnailQueue()).to(mediaExchange()).with(QUEUE);
    }

    @Bean
    Binding dlqBinding() {
        return BindingBuilder.bind(thumbnailDlq()).to(deadLetterExchange()).with(DLQ);
    }
}
```

## 10. Event nội bộ trong một ứng dụng

Chưa cần broker nhưng muốn tách module (đặt hàng xong thì gửi mail, cộng điểm):

```java
// Service phát event trong transaction
applicationEventPublisher.publishEvent(orderConverter.toPlacedEvent(saved));
```

```java
package com.example.backendservice.messaging.consumer;

import com.example.backendservice.model.event.OrderPlacedEvent;
import com.example.backendservice.service.NotificationService;
import lombok.RequiredArgsConstructor;
import org.springframework.scheduling.annotation.Async;
import org.springframework.stereotype.Component;
import org.springframework.transaction.event.TransactionPhase;
import org.springframework.transaction.event.TransactionalEventListener;

@Component
@RequiredArgsConstructor
public class OrderPlacedLocalListener {

    private final NotificationService notificationService;

    @Async
    @TransactionalEventListener(phase = TransactionPhase.AFTER_COMMIT)
    public void onOrderPlaced(OrderPlacedEvent event) {
        notificationService.sendOrderConfirmation(event.orderId());
    }
}
```

Giới hạn: app chết sau commit nhưng trước khi listener chạy xong thì **mất việc**. Chấp nhận được cho việc phụ (mail marketing). Việc quan trọng thì dùng outbox, hoặc **Spring Modulith Event Publication Registry** (tự lưu event chưa hoàn thành vào DB và chạy lại khi khởi động).

Listener `AFTER_COMMIT` cần ghi DB phải mở transaction mới: đặt `@Transactional(propagation = REQUIRES_NEW)` ở method service mà nó gọi.

## 11. Saga

Giao dịch trải qua nhiều service (đặt hàng → trừ kho → thanh toán → giao hàng) không dùng distributed transaction (2PC). Thay vào đó dùng saga: chuỗi transaction cục bộ, mỗi bước có **hành động bù trừ**.

- **Choreography**: mỗi service nghe event và phát event tiếp theo. Đơn giản khi có ít bước; nhiều bước thì khó theo dõi luồng.
- **Orchestration**: một orchestrator (service riêng hoặc engine như Temporal/Camunda) điều khiển từng bước. Luồng rõ ràng, dễ xử lý timeout/bù trừ; dùng khi có từ 4–5 bước trở lên hoặc có logic rẽ nhánh.
- Thiết kế trạng thái trung gian hiển thị được cho người dùng (`PENDING_PAYMENT`), và mỗi bước bù trừ phải idempotent.

## 12. Vận hành & giám sát

- **Consumer lag** theo group/partition là metric số 1. Lag tăng đều nghĩa là xử lý không kịp.
- Số message vào DLT; tỷ lệ retry; thời gian xử lý mỗi message.
- Outbox: số event chưa publish và tuổi của event cũ nhất (cảnh báo khi > 1 phút).
- Tracing: Spring Kafka + Micrometer tự lan truyền trace context qua header khi bật observation (`spring.kafka.template.observation-enabled`, `spring.kafka.listener.observation-enabled`).
- Deploy/rolling restart: graceful shutdown để consumer commit offset trước khi dừng (xem observability-and-operations.md).

## 13. Checklist

- [ ] Có lý do rõ ràng để dùng broker; đã chọn Kafka/Rabbit có lập luận.
- [ ] Ghi DB + phát event dùng outbox (hoặc CDC / Modulith registry), không gửi broker trong service.
- [ ] Event có `eventId`, `occurredAt`, `version`; đặt tên thì quá khứ; thay đổi schema chỉ thêm field.
- [ ] Key partition = id aggregate; số partition dư cho tăng trưởng.
- [ ] Producer `acks=all`, `enable.idempotence=true`.
- [ ] Consumer chỉ parse + gọi service; service idempotent trong cùng transaction.
- [ ] Lỗi nghiệp vụ/parse không retry; lỗi tạm thời retry có backoff; có DLT + cảnh báo + cách replay.
- [ ] Theo dõi consumer lag, DLT, tuổi outbox.