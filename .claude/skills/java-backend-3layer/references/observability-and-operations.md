# Observability & Vận hành

## Mục lục
1. Ba trụ cột và câu hỏi cần trả lời
2. Logging
3. Correlation id & tracing
4. Metrics
5. Health check & probe
6. Cấu hình theo môi trường
7. Deploy: graceful shutdown, rolling update
8. Khi có sự cố
9. Checklist

---

## 1. Ba trụ cột và câu hỏi cần trả lời

| Trụ cột | Trả lời câu hỏi |
|---|---|
| **Metrics** | Hệ thống có đang khoẻ không? Bao nhiêu lỗi, chậm bao nhiêu, còn dư tài nguyên không? |
| **Logs** | Chuyện gì đã xảy ra với **request cụ thể này**? |
| **Traces** | Thời gian đi đâu trong một request xuyên nhiều service/thành phần? |

Tính năng chỉ được coi là hoàn thành khi trả lời được: *khi nó hỏng lúc 2 giờ sáng, người trực biết bằng cách nào, và nhìn vào đâu?*

## 2. Logging

**Mức log**
- `ERROR`: cần người xử lý (lỗi 5xx, mất kết nối kéo dài, job thất bại). Mỗi ERROR nên đáng để bật cảnh báo.
- `WARN`: bất thường nhưng tự phục hồi (retry, fallback, validation thất bại bất thường, cache lỗi).
- `INFO`: sự kiện nghiệp vụ quan trọng (đơn hàng được tạo, job chạy xong) — số lượng nhỏ.
- `DEBUG`: chi tiết phục vụ điều tra, mặc định tắt ở production.

**Nội dung**
- Log **có cấu trúc** (JSON) để tìm kiếm theo trường. Boot 4 hỗ trợ structured logging sẵn:

```yaml
logging:
  structured:
    format:
      console: ecs        # hoặc logstash / gelf, tuỳ hệ thống thu thập log
  level:
    root: info
    com.example.backendservice: info
```

- Luôn kèm **ngữ cảnh**: `orderId=123 userId=45`, không log kiểu "Có lỗi xảy ra".
- Log exception **kèm stack trace** (`log.error("...", ex)`), không `log.error(ex.getMessage())`.
- **Không log dữ liệu nhạy cảm**: mật khẩu, token, OTP, số thẻ, nội dung tin nhắn riêng tư, dữ liệu cá nhân không cần thiết.
- Không log trong vòng lặp nóng; không log cùng một lỗi ở nhiều tầng (bắt → bọc → ném; chỉ log ở nơi xử lý cuối).
- Với request lỗi 4xx thì `WARN` một dòng gọn là đủ; 5xx mới cần đầy đủ.

## 3. Correlation id & tracing

Mỗi request cần một id xuyên suốt log, và xuyên suốt cả các service khác.

```java
package com.example.backendservice.config;

import jakarta.servlet.FilterChain;
import jakarta.servlet.ServletException;
import jakarta.servlet.http.HttpServletRequest;
import jakarta.servlet.http.HttpServletResponse;
import org.slf4j.MDC;
import org.springframework.core.Ordered;
import org.springframework.core.annotation.Order;
import org.springframework.stereotype.Component;
import org.springframework.web.filter.OncePerRequestFilter;

import java.io.IOException;
import java.util.UUID;

@Component
@Order(Ordered.HIGHEST_PRECEDENCE)
public class RequestIdFilter extends OncePerRequestFilter {

    private static final String HEADER = "X-Request-Id";
    private static final String MDC_KEY = "requestId";

    @Override
    protected void doFilterInternal(HttpServletRequest request, HttpServletResponse response, FilterChain chain)
            throws ServletException, IOException {
        String requestId = request.getHeader(HEADER);
        if (requestId == null || requestId.isBlank() || requestId.length() > 64) {
            requestId = UUID.randomUUID().toString();
        }
        MDC.put(MDC_KEY, requestId);
        response.setHeader(HEADER, requestId);
        try {
            chain.doFilter(request, response);
        } finally {
            MDC.remove(MDC_KEY);   // bắt buộc: thread được tái sử dụng
        }
    }
}
```

Trả `X-Request-Id` về client để khi người dùng báo lỗi, chỉ cần id đó là tìm ra toàn bộ log.

**Tracing phân tán**: Boot 4 có starter OpenTelemetry chính thức.

```yaml
management:
  tracing:
    sampling:
      probability: 0.1          # 10% ở production; 1.0 ở dev
  otlp:
    tracing:
      endpoint: ${OTEL_ENDPOINT}
```

- `traceId`/`spanId` tự được đưa vào MDC, nên log và trace liên kết được với nhau.
- Trace context tự lan truyền qua HTTP client của Spring và qua Kafka (khi bật observation cho template/listener).
- Thêm span cho đoạn nghiệp vụ quan trọng bằng `@Observed` hoặc `ObservationRegistry`; đừng đo mọi method.
- Luôn lấy mẫu 100% cho request lỗi nếu hệ thống hỗ trợ (tail sampling).

## 4. Metrics

Micrometer + Actuator, xuất sang Prometheus:

```yaml
management:
  endpoints:
    web:
      exposure:
        include: health,info,metrics,prometheus
  endpoint:
    health:
      probes:
        enabled: true
      show-details: when-authorized
  metrics:
    tags:
      application: ${spring.application.name}
```

**Metric có sẵn cần theo dõi**: `http.server.requests` (đếm + độ trễ theo status/uri), `jvm.memory.used`, `jvm.gc.pause`, `process.cpu.usage`, `hikaricp.connections.*`, `spring.data.repository.invocations`, `cache.gets` (hit/miss), `kafka.consumer.fetch.manager.records.lag.max`, `executor.*`.

**Metric nghiệp vụ** — đo trong service:

```java
package com.example.backendservice.service.impl;

import io.micrometer.core.instrument.Counter;
import io.micrometer.core.instrument.MeterRegistry;
import io.micrometer.core.instrument.Timer;

// ...
private final Counter ordersPlaced;
private final Timer checkoutTimer;

public OrderServiceImpl(MeterRegistry meterRegistry, /* các dependency khác */) {
    this.ordersPlaced = Counter.builder("orders.placed")
            .description("Số đơn hàng được tạo thành công")
            .register(meterRegistry);
    this.checkoutTimer = Timer.builder("orders.checkout")
            .publishPercentileHistogram()
            .register(meterRegistry);
}
```

- **Cardinality**: không bao giờ dùng userId, orderId, email làm tag — sẽ làm nổ hệ thống metric. Tag phải là tập hữu hạn nhỏ (status, loại, vùng).
- Theo dõi **tỷ lệ lỗi và độ trễ p95/p99**, không phải trung bình. Trung bình che giấu đuôi chậm.
- Bốn tín hiệu vàng: **độ trễ, lưu lượng, tỷ lệ lỗi, mức bão hoà** (pool, hàng đợi, CPU, bộ nhớ).
- Cảnh báo dựa trên **triệu chứng người dùng cảm nhận được** (tỷ lệ 5xx, p99 tăng, consumer lag tăng), không cảnh báo mọi biến động CPU.

## 5. Health check & probe

- `/actuator/health/liveness`: tiến trình còn sống không. **Không** kiểm tra dependency ngoài — DB chậm mà bị restart liên tục sẽ làm mọi thứ tệ hơn.
- `/actuator/health/readiness`: sẵn sàng nhận traffic chưa (đã kết nối DB, đã nạp cache khởi động). Dependency **bắt buộc** thì đưa vào readiness; dependency phụ thì không.
- Health check tuỳ chỉnh (`HealthIndicator`) phải nhanh và có timeout.
- Bảo vệ actuator: cổng riêng (`management.server.port`) hoặc yêu cầu vai trò OPS; không public ra internet.

## 6. Cấu hình theo môi trường

- 12-factor: cấu hình từ **biến môi trường**, không hard-code, không commit secret.
- Dùng profile (`dev`, `staging`, `prod`) cho khác biệt cấu trúc; giá trị nhạy cảm lấy từ env/Vault.
- `ddl-auto: validate` ở mọi môi trường ngoài dev; migration chạy bằng Flyway.
- `spring.jpa.open-in-view: false`, `server.shutdown: graceful`, `server.forward-headers-strategy: framework` (khi đứng sau proxy).
- Giới hạn tài nguyên container và JVM khớp nhau: JVM hiện đại tự nhận cgroup, nhưng nên đặt `-XX:MaxRAMPercentage=75` thay vì `-Xmx` cố định.
- Đặt tên ứng dụng (`spring.application.name`) — nó là tag của mọi log/metric/trace.

## 7. Deploy

- **Graceful shutdown** (xem concurrency-and-jobs.md) + `preStop` hook vài giây để load balancer kịp rút pod ra.
- **Rolling update**: phiên bản cũ và mới chạy song song trong giây lát, nên thay đổi DB phải tương thích hai chiều (expand-contract, xem database-performance.md).
- **Migration** chạy trước khi pod mới nhận traffic; với nhiều pod, Flyway tự khoá nên chỉ một pod thực thi.
- Bật **readiness** đúng để traffic không vào pod chưa sẵn sàng.
- Có cách **quay lui** (rollback) rõ ràng, kể cả cho migration (viết migration không phá dữ liệu cũ ngay).
- Feature flag cho tính năng rủi ro: bật dần theo phần trăm người dùng, tắt được ngay khi có sự cố mà không cần deploy.

## 8. Khi có sự cố

Thứ tự thực dụng:
1. **Giảm thiệt hại trước** (rollback, tắt feature flag, tăng instance, chặn nguồn tải bất thường), tìm nguyên nhân sau.
2. Nhìn **thay đổi gần nhất**: deploy, migration, đổi cấu hình, đợt khuyến mãi. Phần lớn sự cố đến từ thay đổi.
3. Đọc theo thứ tự: tỷ lệ lỗi & độ trễ (metrics) → trace request lỗi → log theo `requestId`/`traceId`.
4. Kiểm tra mức bão hoà: connection pool pending, consumer lag, hàng đợi executor, CPU/memory, GC pause, số kết nối DB.
5. Ghi **postmortem không đổ lỗi**: dòng thời gian, nguyên nhân gốc, cách phát hiện, và hành động sửa (bao gồm thêm cảnh báo/test để lần sau phát hiện sớm hơn).

Công cụ cần chuẩn bị sẵn từ trước: thread dump (`jcmd <pid> Thread.print`), heap dump khi OOM (`-XX:+HeapDumpOnOutOfMemoryError`), và profiler liên tục nếu có (JFR).

## 9. Checklist

- [ ] Log có cấu trúc, có `requestId`/`traceId`, không chứa dữ liệu nhạy cảm.
- [ ] Mỗi ERROR đều đáng để cảnh báo; không log trùng ở nhiều tầng.
- [ ] Tracing bật với tỷ lệ lấy mẫu hợp lý, lan truyền qua HTTP và broker.
- [ ] Metric nghiệp vụ cho luồng quan trọng; tag không có cardinality cao.
- [ ] Cảnh báo theo tín hiệu người dùng cảm nhận (5xx, p99, lag), có ngưỡng rõ ràng.
- [ ] Liveness không phụ thuộc dependency ngoài; readiness phản ánh đúng khả năng phục vụ.
- [ ] Actuator được bảo vệ; cấu hình từ env; migration bằng Flyway với `ddl-auto: validate`.
- [ ] Graceful shutdown, rolling update tương thích hai chiều, có đường quay lui.