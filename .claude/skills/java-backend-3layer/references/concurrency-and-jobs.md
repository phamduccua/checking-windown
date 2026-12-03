# Concurrency & Background Jobs

## Mục lục
1. Chọn cơ chế chạy nền
2. Virtual threads (Java 21+)
3. @Async đúng cách
4. Chạy song song nhiều lời gọi
5. @Scheduled và ShedLock
6. Job xử lý theo lô
7. Hàng đợi công việc trong DB
8. An toàn luồng trong Spring
9. Graceful shutdown cho tác vụ nền
10. Checklist

---

## 1. Chọn cơ chế chạy nền

| Nhu cầu | Dùng |
|---|---|
| Việc phụ sau khi commit, mất được (mail marketing, log phân tích) | `@TransactionalEventListener(AFTER_COMMIT)` + `@Async` |
| Việc phụ **không được mất** | Outbox + consumer, hoặc bảng job + worker |
| Chạy định kỳ (dọn dẹp, đối soát, báo cáo) | `@Scheduled` + ShedLock |
| Việc nặng, cần scale worker độc lập, cần retry/DLT | Message queue (messaging.md) |
| Nhiều lời gọi độc lập trong một request | `CompletableFuture`/`StructuredTaskScope` với executor riêng |
| Luồng nghiệp vụ dài, nhiều bước, có bù trừ | Saga / workflow engine (Temporal, Camunda) |

Thứ tự ưu tiên: **đơn giản trước**. Đừng dựng Kafka cho một việc chạy mỗi đêm.

## 2. Virtual threads (Java 21+)

```yaml
spring:
  threads:
    virtual:
      enabled: true     # Tomcat, @Async, @Scheduled dùng virtual thread
```

Lợi ích: mỗi request/kết nối một thread rẻ, code blocking vẫn đọc dễ mà chịu được hàng chục nghìn kết nối đồng thời (rất hợp với SSE, WebSocket, gọi API ngoài chậm).

Điều phải biết:
- **Không làm DB nhanh hơn**: connection pool vẫn là nút cổ chai. Virtual threads chỉ chuyển hàng đợi từ thread sang pool. Hãy thêm `@ConcurrencyLimit`/semaphore cho các đường đi tới tài nguyên có giới hạn.
- **Không dùng pool virtual thread**: tạo mới mỗi tác vụ (`Executors.newVirtualThreadPerTaskExecutor()`). Giới hạn đồng thời bằng semaphore, không bằng kích thước pool.
- **ThreadLocal** vẫn hoạt động nhưng không nên giữ dữ liệu lớn vì số thread rất nhiều. `ScopedValue` (Java 21+) là lựa chọn mới.
- **Pinning**: khối `synchronized` giữ carrier thread trong các bản JDK cũ (đã cải thiện từ JDK 24). Với JDK 21–23, thay `synchronized` bằng `ReentrantLock` ở đoạn có chặn I/O.
- Tác vụ **CPU-bound** không hưởng lợi: dùng pool thread nền tảng với số luồng ~ số core.

## 3. @Async đúng cách

```java
package com.example.backendservice.config;

import org.springframework.boot.task.ThreadPoolTaskExecutorBuilder;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;
import org.springframework.core.task.TaskExecutor;
import org.springframework.scheduling.annotation.EnableAsync;

import java.util.concurrent.RejectedExecutionException;

@Configuration
@EnableAsync
public class AsyncConfig {

    /** Pool riêng cho việc gọi hệ thống ngoài: hàng đợi có giới hạn để lỗi lộ ra sớm. */
    @Bean("notificationExecutor")
    public TaskExecutor notificationExecutor(ThreadPoolTaskExecutorBuilder builder) {
        return builder
                .corePoolSize(4)
                .maxPoolSize(16)
                .queueCapacity(500)          // KHÔNG để mặc định Integer.MAX_VALUE: hàng đợi vô hạn = OOM âm thầm
                .threadNamePrefix("notify-")
                .build();
    }
}
```

```java
@Async("notificationExecutor")
public void sendOrderConfirmation(Long orderId) { ... }
```

Bẫy thường gặp:
- **Self-invocation**: gọi method `@Async` từ cùng class thì chạy đồng bộ.
- **Nuốt lỗi**: `@Async` trả `void` thì exception chỉ đi vào `AsyncUncaughtExceptionHandler`. Hãy cấu hình handler này, hoặc trả `CompletableFuture`.
- **Mất context**: SecurityContext và MDC (correlation id) không tự truyền sang thread khác. Dùng `DelegatingSecurityContextAsyncTaskExecutor` và `TaskDecorator` để copy MDC.
- **Transaction không lan truyền**: thread mới không có transaction của caller. Method async cần DB phải tự mở `@Transactional`, và **không được nhận entity đang detached** — truyền id, không truyền entity.
- Hàng đợi đầy → `RejectedExecutionException`. Chọn chính sách rõ ràng (báo lỗi, hay `CallerRunsPolicy` để tạo backpressure).

```java
package com.example.backendservice.config;

import org.slf4j.MDC;
import org.springframework.core.task.TaskDecorator;

import java.util.Map;

public class MdcTaskDecorator implements TaskDecorator {

    @Override
    public Runnable decorate(Runnable runnable) {
        Map<String, String> context = MDC.getCopyOfContextMap();
        return () -> {
            if (context != null) {
                MDC.setContextMap(context);
            }
            try {
                runnable.run();
            } finally {
                MDC.clear();
            }
        };
    }
}
```

## 4. Chạy song song nhiều lời gọi

Trang chi tiết cần 3 nguồn độc lập (thông tin sản phẩm, đánh giá, gợi ý): chạy tuần tự tốn tổng thời gian, chạy song song tốn thời gian của cái chậm nhất.

```java
@Override
public ProductPageResponse getProductPage(Long id) {
    CompletableFuture<ProductResponse> product =
            CompletableFuture.supplyAsync(() -> getById(id), pageExecutor);
    CompletableFuture<List<ReviewResponse>> reviews =
            CompletableFuture.supplyAsync(() -> reviewService.topReviews(id), pageExecutor);
    CompletableFuture<List<ProductResponse>> related =
            CompletableFuture.supplyAsync(() -> recommendationService.related(id), pageExecutor)
                    .exceptionally(ex -> List.of());   // phần phụ hỏng thì bỏ qua

    CompletableFuture.allOf(product, reviews, related).join();
    return productConverter.toPageResponse(product.join(), reviews.join(), related.join());
}
```

- Mỗi nhánh là một **transaction/kết nối riêng**: nếu cả ba đều truy vấn DB, bạn đang dùng 3 connection cho một request. Hãy tính vào kích thước pool, hoặc chỉ song song hoá các lời gọi ra ngoài.
- Dùng executor riêng, **không dùng `ForkJoinPool.commonPool()`** (dùng chung toàn JVM, dễ bị chiếm hết).
- Luôn có timeout tổng (`orTimeout`) để một nhánh treo không giữ cả request.
- Java 21+ có `StructuredTaskScope` (API structured concurrency) gọn và an toàn hơn cho nhóm tác vụ cùng vòng đời — kiểm tra trạng thái preview/final của bản JDK đang dùng.

## 5. @Scheduled và ShedLock

Chạy nhiều instance mà không khoá thì **mọi pod đều chạy job cùng lúc**: gửi mail trùng, đối soát sai, cập nhật đè nhau.

```java
package com.example.backendservice.config;

import net.javacrumbs.shedlock.core.LockProvider;
import net.javacrumbs.shedlock.provider.jdbctemplate.JdbcTemplateLockProvider;
import net.javacrumbs.shedlock.spring.annotation.EnableSchedulerLock;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;
import org.springframework.jdbc.core.JdbcTemplate;
import org.springframework.scheduling.annotation.EnableScheduling;

@Configuration
@EnableScheduling
@EnableSchedulerLock(defaultLockAtMostFor = "PT10M")
public class SchedulingConfig {

    @Bean
    public LockProvider lockProvider(JdbcTemplate jdbcTemplate) {
        return new JdbcTemplateLockProvider(JdbcTemplateLockProvider.Configuration.builder()
                .withJdbcTemplate(jdbcTemplate)
                .usingDbTime()        // dùng giờ của DB -> không lệch giờ giữa các pod
                .build());
    }
}
```

```sql
CREATE TABLE shedlock (
    name       VARCHAR(64)  NOT NULL PRIMARY KEY,
    lock_until TIMESTAMPTZ  NOT NULL,
    locked_at  TIMESTAMPTZ  NOT NULL,
    locked_by  VARCHAR(255) NOT NULL
);
```

```java
package com.example.backendservice.job;

import com.example.backendservice.service.SubscriptionService;
import lombok.RequiredArgsConstructor;
import lombok.extern.slf4j.Slf4j;
import net.javacrumbs.shedlock.spring.annotation.SchedulerLock;
import org.springframework.scheduling.annotation.Scheduled;
import org.springframework.stereotype.Component;

@Slf4j
@Component
@RequiredArgsConstructor
public class SubscriptionRenewalJob {

    private final SubscriptionService subscriptionService;

    // Job là inbound adapter: không có logic, chỉ gọi service và log
    @Scheduled(cron = "0 0 2 * * *", zone = "Asia/Ho_Chi_Minh")
    @SchedulerLock(name = "subscription-renewal", lockAtMostFor = "PT30M", lockAtLeastFor = "PT1M")
    public void renewSubscriptions() {
        int renewed = subscriptionService.renewDueSubscriptions();
        log.info("Đã gia hạn {} gói đăng ký", renewed);
    }
}
```

- `lockAtMostFor` phải **dài hơn** thời gian chạy tệ nhất (pod chết thì lock vẫn tự hết hạn sau đó).
- `lockAtLeastFor` chống chạy hai lần khi các pod lệch giờ nhẹ.
- Luôn ghi `zone` trong cron; đừng phụ thuộc timezone mặc định của container.
- Job phải **idempotent**: chạy lại không gây hậu quả kép (bỏ lỡ một đêm là chuyện bình thường).
- Job dài nên **chia lô, có giới hạn thời gian**, và ghi tiến độ để lần sau chạy tiếp từ chỗ dở.
- Cần lịch động (mỗi user một thời điểm), retry, theo dõi lịch sử → dùng Quartz hoặc queue có delay, không cố nhét vào `@Scheduled`.

## 6. Job xử lý theo lô

```java
@Override
@Transactional
public int renewDueSubscriptions() {
    List<Long> dueIds = subscriptionRepository.findDueIds(LocalDate.now(), Limit.of(500));
    int count = 0;
    for (Long id : dueIds) {
        try {
            // Mỗi phần tử một transaction riêng (bean khác để proxy hoạt động):
            // một bản ghi lỗi không làm hỏng cả lô
            count += subscriptionRenewer.renewOne(id);
        } catch (RuntimeException ex) {
            log.error("Gia hạn subscription {} thất bại", id, ex);
        }
    }
    return count;
}
```

- Xử lý theo **lô nhỏ, lặp lại** thay vì một transaction khổng lồ: giảm lock, giảm rủi ro mất toàn bộ khi lỗi.
- Ghi lại lỗi từng phần tử để đối soát, đừng chỉ log rồi quên.
- Job gọi API ngoài: giới hạn tốc độ để không làm đối tác quá tải.
- Cần retry/song song/khởi động lại từ điểm dừng ở quy mô lớn → Spring Batch.

## 7. Hàng đợi công việc trong DB

Khi chưa muốn thêm broker, một bảng job là đủ cho tải vừa:

```sql
CREATE TABLE jobs (
    id            BIGSERIAL PRIMARY KEY,
    type          VARCHAR(50) NOT NULL,
    payload       JSONB       NOT NULL,
    status        VARCHAR(20) NOT NULL DEFAULT 'PENDING',
    attempts      INT         NOT NULL DEFAULT 0,
    run_after     TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_error    TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_jobs_pending ON jobs (run_after) WHERE status = 'PENDING';
```

```java
@Query(value = """
        SELECT * FROM jobs
        WHERE status = 'PENDING' AND run_after <= now()
        ORDER BY run_after
        LIMIT :batchSize
        FOR UPDATE SKIP LOCKED
        """, nativeQuery = true)
List<JobEntity> claimBatch(@Param("batchSize") int batchSize);
```

`FOR UPDATE SKIP LOCKED` cho phép **nhiều worker chạy song song** mà không giành nhau. Thất bại thì tăng `attempts`, đặt `run_after = now() + backoff`, vượt ngưỡng thì chuyển `FAILED` và cảnh báo. Ưu điểm: cùng transaction với dữ liệu nghiệp vụ, dễ quan sát bằng SQL. Nhược điểm: không có replay/fan-out như Kafka và tạo tải ghi lên DB chính.

## 8. An toàn luồng trong Spring

- Bean Spring là **singleton dùng chung mọi request**: không có field mutable trong controller/service/repository. Trạng thái nằm ở tham số và biến cục bộ.
- `SimpleDateFormat`, `Calendar` không thread-safe. Dùng `java.time` (bất biến) và `DateTimeFormatter`.
- Đếm/tích luỹ trong bộ nhớ chỉ đúng trong một JVM; nhiều instance thì phải ra Redis/DB.
- Cache local (`HashMap` static) trong bean là nguồn dữ liệu lệch giữa các pod và rò bộ nhớ. Dùng Caffeine có giới hạn + TTL.
- Không dùng `synchronized` cho việc đồng bộ giữa các instance; nó chỉ có tác dụng trong một JVM.

## 9. Graceful shutdown cho tác vụ nền

```yaml
server:
  shutdown: graceful
spring:
  lifecycle:
    timeout-per-shutdown-phase: 30s
  task:
    execution:
      shutdown:
        await-termination: true
        await-termination-period: 20s
    scheduling:
      shutdown:
        await-termination: true
        await-termination-period: 20s
```

Khi pod bị dừng: ngừng nhận request mới, chờ request đang chạy xong, chờ tác vụ async/scheduled kết thúc, consumer commit offset, WebSocket đóng có kiểm soát. Thời gian chờ này phải **nhỏ hơn** `terminationGracePeriodSeconds` của Kubernetes.

## 10. Checklist

- [ ] Chọn cơ chế đơn giản nhất đủ dùng; việc không được mất thì không dùng `@Async` trần.
- [ ] Executor có hàng đợi giới hạn, tên thread rõ ràng, có xử lý khi hàng đợi đầy.
- [ ] `@Async`/`@Transactional` không gọi self-invocation; async không nhận entity, chỉ nhận id.
- [ ] MDC/SecurityContext được truyền sang thread nền khi cần.
- [ ] Mọi `@Scheduled` có ShedLock, có `zone`, idempotent, chia lô.
- [ ] Bean không có trạng thái mutable; không đồng bộ giữa instance bằng `synchronized`.
- [ ] Virtual threads bật kèm giới hạn đồng thời cho DB và dependency ngoài.
- [ ] Graceful shutdown được cấu hình và nhỏ hơn grace period của nền tảng triển khai.