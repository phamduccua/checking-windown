# Resilience & Tích hợp hệ thống ngoài

## Mục lục
1. Nguyên tắc: mọi thứ bên ngoài đều sẽ hỏng
2. Đặt tích hợp sau interface trong `client/`
3. HTTP client & timeout
4. Retry, backoff, jitter
5. Circuit breaker, bulkhead, fallback
6. Idempotency key cho API của chính mình
7. Webhook: nhận và gửi
8. Lưu trữ file / object storage
9. Hợp đồng API: versioning, phân trang, lỗi
10. Checklist

---

## 1. Nguyên tắc

Mọi lời gọi ra khỏi tiến trình (HTTP, DB, Redis, broker, S3) đều có thể: chậm, lỗi, trả sai, hoặc **thành công nhưng bạn không biết** (timeout sau khi bên kia đã xử lý). Thiết kế phải trả lời được:
- Chờ bao lâu thì bỏ? (**timeout**)
- Thử lại được không? (**idempotent hay không**)
- Thử lại bao nhiêu lần, cách nhau bao lâu? (**backoff + jitter**)
- Bên kia sập lâu thì làm gì? (**circuit breaker + fallback**)
- Chức năng này hỏng thì phần còn lại của hệ thống có sống không? (**bulkhead**)

Câu nguy hiểm nhất là "API đó chắc không bao giờ chậm đâu". Một dependency chậm 30 giây không timeout sẽ giữ hết thread/connection và làm sập toàn bộ ứng dụng.

## 2. Đặt tích hợp sau interface trong `client/`

```java
package com.example.backendservice.client;

import com.example.backendservice.model.dto.PaymentChargeDto;
import com.example.backendservice.model.dto.PaymentResultDto;

public interface PaymentGatewayClient {
    PaymentResultDto charge(PaymentChargeDto request);
    PaymentResultDto getStatus(String providerRef);
}
```

Service phụ thuộc interface này, nên: đổi nhà cung cấp không đụng nghiệp vụ, test mock dễ, và mọi cấu hình kỹ thuật (timeout, retry, header, mã lỗi riêng của nhà cung cấp) nằm gọn ở implementation. Implementation dịch mã lỗi của đối tác sang exception của hệ thống (`ExternalServiceException`, `BusinessException`), service không bao giờ đọc `HttpStatus` của bên thứ ba.

## 3. HTTP client & timeout

Spring Boot 4 hỗ trợ **HTTP Service Client** khai báo bằng interface, kèm auto-configuration:

```java
package com.example.backendservice.client;

import com.example.backendservice.model.dto.PaymentChargeDto;
import com.example.backendservice.model.dto.PaymentResultDto;
import org.springframework.web.service.annotation.GetExchange;
import org.springframework.web.service.annotation.HttpExchange;
import org.springframework.web.service.annotation.PostExchange;
import org.springframework.web.bind.annotation.PathVariable;
import org.springframework.web.bind.annotation.RequestBody;

@HttpExchange(url = "/v1", accept = "application/json")
public interface PaymentGatewayApi {

    @PostExchange("/charges")
    PaymentResultDto charge(@RequestBody PaymentChargeDto request);

    @GetExchange("/charges/{ref}")
    PaymentResultDto getStatus(@PathVariable String ref);
}
```

```yaml
spring:
  http:
    client:
      connect-timeout: 2s
      read-timeout: 5s          # luôn đặt; mặc định "không timeout" là bẫy chết người
```

Nếu dự án dùng `RestClient` trực tiếp thì cấu hình timeout trên request factory và tạo bean riêng cho từng đối tác (mỗi đối tác một timeout khác nhau).

Nguyên tắc chọn timeout:
- Timeout **nhỏ hơn** timeout của tầng trên (client của bạn chờ 10s thì gọi ngoài không được chờ 30s).
- Tổng thời gian tệ nhất = `(timeout × (1 + số lần retry)) + tổng backoff`. Tính ra con số này và so với SLA của endpoint.
- Đường đọc (hiển thị) nên timeout ngắn và có fallback; đường ghi tiền nên timeout dài hơn nhưng **không retry mù**.

## 4. Retry, backoff, jitter

Spring Framework 7 có sẵn `@Retryable` (không cần thư viện ngoài):

```java
package com.example.backendservice.config;

import org.springframework.context.annotation.Configuration;
import org.springframework.resilience.annotation.EnableResilientMethods;

@Configuration
@EnableResilientMethods
public class ResilienceConfig {
}
```

```java
package com.example.backendservice.client;

import com.example.backendservice.exceptions.ExternalServiceException;
import com.example.backendservice.model.dto.PaymentChargeDto;
import com.example.backendservice.model.dto.PaymentResultDto;
import lombok.RequiredArgsConstructor;
import lombok.extern.slf4j.Slf4j;
import org.springframework.resilience.annotation.ConcurrencyLimit;
import org.springframework.resilience.annotation.Retryable;
import org.springframework.stereotype.Component;
import org.springframework.web.client.ResourceAccessException;
import org.springframework.web.client.RestClientResponseException;

@Slf4j
@Component
@RequiredArgsConstructor
public class HttpPaymentGatewayClient implements PaymentGatewayClient {

    private final PaymentGatewayApi api;

    @Override
    // Chỉ retry lỗi mạng/tạm thời; KHÔNG retry lỗi 4xx (sai dữ liệu thì thử lại vẫn sai)
    @Retryable(includes = ResourceAccessException.class, maxRetries = 3,
            delay = 200, multiplier = 2, maxDelay = 2_000, jitter = 100)
    @ConcurrencyLimit(20)   // tối đa 20 lời gọi đồng thời -> bulkhead, không làm sập cổng thanh toán
    public PaymentResultDto charge(PaymentChargeDto request) {
        try {
            return api.charge(request);
        } catch (RestClientResponseException ex) {
            log.warn("Cổng thanh toán trả {}: {}", ex.getStatusCode(), ex.getResponseBodyAsString());
            throw new ExternalServiceException("payment-gateway", ex.getStatusCode().value());
        }
    }

    @Override
    @Retryable(includes = ResourceAccessException.class, maxRetries = 5, delay = 500, multiplier = 2)
    public PaymentResultDto getStatus(String providerRef) {
        return api.getStatus(providerRef);   // đọc thuần tuý -> retry thoải mái
    }
}
```

Quy tắc retry:
- **Chỉ retry thao tác idempotent**. `GET`, `PUT`, `DELETE` thường idempotent; `POST` thì không, trừ khi có **idempotency key** (mục 6).
- **Không retry lỗi nghiệp vụ** (4xx, "số dư không đủ", "đơn đã huỷ"): chỉ tốn thời gian và có thể gây tác dụng phụ.
- **Luôn có jitter**, nếu không thì sau một sự cố mọi client cùng retry đồng loạt và giết dịch vụ vừa hồi phục.
- **Không retry lồng nhau** (client retry 3, service retry 3, gateway retry 3 = 27 lần). Chọn một tầng để retry.
- Tôn trọng `Retry-After` khi bên kia trả 429/503.
- Timeout khi **ghi**: không biết bên kia đã xử lý hay chưa → truy vấn trạng thái (`getStatus`) trước khi gửi lại, hoặc gửi lại với cùng idempotency key.

`RetryTemplate` dùng cho đoạn code cần retry mà không qua proxy (bên trong một method).

## 5. Circuit breaker, bulkhead, fallback

- **Bulkhead**: giới hạn tài nguyên cho từng dependency để một chỗ hỏng không nuốt hết thread/connection. `@ConcurrencyLimit(n)` của Spring 7 là cách gọn nhất; thread pool riêng cho từng client là cách cổ điển.
- **Circuit breaker**: sau một tỷ lệ lỗi nhất định thì "mở mạch", trả lỗi ngay trong một khoảng thời gian rồi thử lại dè dặt (half-open). Spring Framework 7 chưa có circuit breaker tích hợp, nên dùng **Resilience4j** hoặc Spring Cloud Circuit Breaker (kiểm tra bản tương thích với Boot 4).
- **Fallback**: trả dữ liệu cache cũ, giá trị mặc định, hoặc chức năng rút gọn. Chỉ fallback khi **đúng về nghiệp vụ** — không bao giờ fallback thành "coi như thanh toán thành công".

```java
// Ví dụ fallback đúng: dịch vụ gợi ý sập -> trả danh sách phổ biến từ cache
@Override
public List<ProductResponse> recommend(Long userId) {
    try {
        return recommendationClient.recommend(userId);
    } catch (ExternalServiceException ex) {
        log.warn("Recommendation service lỗi, dùng danh sách phổ biến: {}", ex.getMessage());
        return popularProductsCache.getOrEmpty();
    }
}
```

Suy giảm có kiểm soát (graceful degradation) là dấu hiệu của hệ thống trưởng thành: chức năng phụ hỏng thì tắt chức năng đó, không làm hỏng luồng chính.

## 6. Idempotency key cho API của chính mình

API tạo tài nguyên có tác dụng phụ (đặt hàng, thanh toán, chuyển tiền) phải an toàn khi client retry sau timeout.

Quy ước: client gửi header `Idempotency-Key` (UUID) cho mỗi ý định nghiệp vụ. Server:
1. Lưu `(key, userId)` cùng **hash của request body** và kết quả.
2. Key mới → xử lý, lưu kết quả.
3. Key đã có + cùng body → trả lại **kết quả cũ**, không xử lý lại.
4. Key đã có + body khác → 409 (client dùng sai key).

```sql
CREATE TABLE idempotency_records (
    idempotency_key VARCHAR(100) NOT NULL,
    user_id         BIGINT       NOT NULL,
    request_hash    CHAR(64)     NOT NULL,
    response_body   TEXT,
    status          VARCHAR(20)  NOT NULL,   -- IN_PROGRESS | COMPLETED
    created_at      TIMESTAMPTZ  NOT NULL DEFAULT now(),
    PRIMARY KEY (idempotency_key, user_id)
);
```

- Bản ghi `IN_PROGRESS` được tạo **trước** khi xử lý (khoá chính chống hai request song song; request thứ hai nhận 409 "đang xử lý, vui lòng chờ").
- Dọn bản ghi cũ sau 24–48 giờ bằng job.
- Cách triển khai gọn: một `IdempotencyService` + interceptor/aspect cho các endpoint được đánh dấu, thay vì lặp lại trong từng service.
- Nếu đã có khoá tự nhiên (clientMessageId của chat, orderCode do client sinh) thì dùng luôn, không cần bảng riêng.

## 7. Webhook

**Nhận webhook từ đối tác**:
- **Xác minh chữ ký** (HMAC của body với shared secret) trước khi tin bất cứ điều gì. So sánh constant-time. Kiểm tra timestamp để chống replay.
- Đọc **body thô** để tính chữ ký (đừng để framework chuyển đổi rồi serialize lại — thứ tự field có thể đổi).
- **Idempotent** theo id sự kiện của đối tác.
- Phản hồi **2xx nhanh**: lưu sự kiện vào bảng/queue rồi xử lý bất đồng bộ. Đối tác thường timeout vài giây và retry.
- Không tin số tiền/trạng thái trong webhook cho các quyết định lớn: **gọi ngược API đối tác để xác minh** (`getStatus`) với giao dịch tiền.

**Gửi webhook cho khách hàng**:
- Ký payload, gửi kèm timestamp và id sự kiện.
- Retry có backoff (ví dụ 1m, 5m, 30m, 2h, 6h) rồi bỏ; cho phép khách xem lịch sử và gửi lại thủ công.
- Timeout ngắn, giới hạn đồng thời, và **chặn SSRF** (URL do khách nhập, xem security.md).
- Gửi qua queue, không gửi trong request/transaction nghiệp vụ.

## 8. Lưu trữ file / object storage

- Mặc định: **presigned URL** (S3/MinIO/GCS). Upload: backend cấp URL PUT có hạn; client upload thẳng; sau đó client gọi API "confirm" để backend lưu metadata (hoặc dùng event của storage).
- Tải xuống: presigned GET ngắn hạn, hoặc CDN có ký. Không stream file lớn qua ứng dụng Java.
- Lưu trong DB: key, content type, size, checksum, owner, trạng thái (`PENDING` → `CONFIRMED`). Job dọn các file `PENDING` quá hạn không được confirm.
- Xử lý nặng (resize ảnh, transcode, quét virus, trích xuất text) đẩy qua queue cho worker.

## 9. Hợp đồng API

- **Versioning**: `/api/v1/...` là cách đơn giản và rõ ràng nhất. Spring Framework 7 cũng hỗ trợ versioning theo media type/header (`@GetMapping(version = "1.1")`) khi cần chi tiết hơn. Thay đổi phá vỡ → version mới, chạy song song, thông báo lịch ngừng hỗ trợ.
- **Thay đổi không phá vỡ**: thêm field optional, thêm giá trị enum (client phải xử lý giá trị lạ), thêm endpoint. Xoá/đổi tên field, siết validation, đổi kiểu dữ liệu là phá vỡ.
- **Phân trang** thống nhất trong toàn hệ thống (`PageResponse`/`CursorResponse`), đặt `size` tối đa.
- **Định dạng lỗi thống nhất** là `ApiResponse.fail` cho mọi endpoint, mọi loại lỗi.
- **Tài liệu**: springdoc-openapi sinh OpenAPI từ code; không để tài liệu viết tay lệch với thực tế. Bảo vệ swagger-ui ở production.
- Trả **mã trạng thái đúng ngữ nghĩa**; đừng trả 200 kèm `success=false` cho lỗi hệ thống — client và hạ tầng giám sát dựa vào status code.

## 10. Checklist

- [ ] Mọi lời gọi ngoài có connect timeout và read timeout rõ ràng.
- [ ] Tích hợp nằm sau interface trong `client/`; service không biết HTTP của đối tác.
- [ ] Retry chỉ cho thao tác idempotent, có backoff + jitter, không lồng nhiều tầng.
- [ ] Có giới hạn đồng thời cho từng dependency; dependency quan trọng có circuit breaker.
- [ ] Fallback (nếu có) đúng về nghiệp vụ, không che giấu lỗi tiền bạc.
- [ ] API ghi có idempotency key; timeout khi ghi thì xác minh trạng thái trước khi gửi lại.
- [ ] Webhook nhận: xác minh chữ ký, idempotent, phản hồi nhanh, xác minh lại với giao dịch tiền.
- [ ] Upload/download qua presigned URL; xử lý nặng đưa vào queue.
- [ ] API có version, định dạng lỗi và phân trang thống nhất, tài liệu sinh tự động.