# Exception Handling — thư mục `exceptions/`

## Mục lục
1. Nguyên tắc
2. Phân loại lỗi & HTTP status
3. ErrorCode
4. AppException và các exception cụ thể
5. GlobalExceptionHandler
6. Mẫu JSON trả về
7. Thêm loại lỗi mới
8. Những điều không được làm

---

## 1. Nguyên tắc

- **Service ném, handler bắt.** Service phát hiện vi phạm thì `throw` exception cụ thể; controller không `try/catch`; `GlobalExceptionHandler` là nơi duy nhất quyết định HTTP status và body lỗi.
- **Mọi lỗi đều là `ApiResponse.fail(message, data)`.** Client chỉ phải xử lý một định dạng.
- **Message cho người dùng, log cho lập trình viên.** Lỗi 4xx trả message rõ nghĩa; lỗi 5xx trả message chung chung và log đầy đủ stack trace.
- **Mở rộng không sửa (OCP).** Mọi exception nghiệp vụ kế thừa `AppException` mang sẵn `ErrorCode`, handler chỉ cần một method chung cho tất cả.

## 2. Phân loại lỗi & HTTP status

| Tình huống | Exception | Status |
|---|---|---|
| Body/param sai định dạng, thiếu field (Jakarta Validation) | (Spring tự ném) | 400 |
| JSON hỏng, enum sai, sai kiểu dữ liệu | (Spring tự ném) | 400 |
| Yêu cầu không hợp lệ phát hiện ở service (không phải validation hình thức) | `BadRequestException` | 400 |
| Chưa đăng nhập / token sai | `UnauthorizedException` | 401 |
| Không có quyền với tài nguyên | `ForbiddenException` | 403 |
| Không tìm thấy tài nguyên | `ResourceNotFoundException` | 404 |
| Trùng dữ liệu unique | `DuplicateResourceException` | 409 |
| Vi phạm ràng buộc DB (race condition khi unique) | (Spring ném `DataIntegrityViolationException`) | 409 |
| Vi phạm quy tắc nghiệp vụ (hết hàng, sai trạng thái...) | `BusinessException` | 422 |
| Cập nhật đồng thời (`@Version`) | Spring ném `ObjectOptimisticLockingFailureException`, hoặc `ConcurrentUpdateException` | 409 |
| Vượt hạn mức gọi | `RateLimitExceededException` | 429 |
| Hệ thống bên ngoài lỗi | `ExternalServiceException` | 502 |
| Không lấy được lock / DB timeout | `LockAcquisitionException`, `CannotAcquireLockException` | 503 |
| Lỗi không lường trước | `Exception` | 500 |

## 3. ErrorCode

```java
package com.example.backendservice.exceptions;

import lombok.Getter;
import org.springframework.http.HttpStatus;

@Getter
public enum ErrorCode {
    VALIDATION_FAILED(HttpStatus.BAD_REQUEST, "Dữ liệu không hợp lệ"),
    BAD_REQUEST(HttpStatus.BAD_REQUEST, "Yêu cầu không hợp lệ"),
    UNAUTHORIZED(HttpStatus.UNAUTHORIZED, "Bạn chưa đăng nhập hoặc phiên đăng nhập đã hết hạn"),
    FORBIDDEN(HttpStatus.FORBIDDEN, "Bạn không có quyền thực hiện thao tác này"),
    RESOURCE_NOT_FOUND(HttpStatus.NOT_FOUND, "Không tìm thấy tài nguyên"),
    METHOD_NOT_ALLOWED(HttpStatus.METHOD_NOT_ALLOWED, "Phương thức HTTP không được hỗ trợ"),
    UNSUPPORTED_MEDIA_TYPE(HttpStatus.UNSUPPORTED_MEDIA_TYPE, "Content-Type không được hỗ trợ"),
    DUPLICATE_RESOURCE(HttpStatus.CONFLICT, "Dữ liệu đã tồn tại"),
    DATA_INTEGRITY_VIOLATION(HttpStatus.CONFLICT, "Dữ liệu vi phạm ràng buộc"),
    CONCURRENT_UPDATE(HttpStatus.CONFLICT, "Dữ liệu vừa được người khác cập nhật, vui lòng tải lại"),
    BUSINESS_RULE_VIOLATION(HttpStatus.UNPROCESSABLE_ENTITY, "Vi phạm quy tắc nghiệp vụ"),
    TOO_MANY_REQUESTS(HttpStatus.TOO_MANY_REQUESTS, "Bạn thao tác quá nhanh, vui lòng thử lại sau"),
    INTERNAL_ERROR(HttpStatus.INTERNAL_SERVER_ERROR, "Đã xảy ra lỗi hệ thống, vui lòng thử lại sau"),
    EXTERNAL_SERVICE_ERROR(HttpStatus.BAD_GATEWAY, "Dịch vụ bên ngoài đang gặp sự cố"),
    SERVICE_UNAVAILABLE(HttpStatus.SERVICE_UNAVAILABLE, "Hệ thống đang bận, vui lòng thử lại sau");

    private final HttpStatus status;
    private final String defaultMessage;

    ErrorCode(HttpStatus status, String defaultMessage) {
        this.status = status;
        this.defaultMessage = defaultMessage;
    }
}
```

## 4. AppException và các exception cụ thể

```java
package com.example.backendservice.exceptions;

import lombok.Getter;

@Getter
public abstract class AppException extends RuntimeException {

    private final ErrorCode errorCode;
    private final transient Object data;

    protected AppException(ErrorCode errorCode) {
        this(errorCode, errorCode.getDefaultMessage(), null);
    }

    protected AppException(ErrorCode errorCode, String message) {
        this(errorCode, message, null);
    }

    protected AppException(ErrorCode errorCode, String message, Object data) {
        super(message);
        this.errorCode = errorCode;
        this.data = data;
    }
}
```

```java
package com.example.backendservice.exceptions;

public class ResourceNotFoundException extends AppException {

    public ResourceNotFoundException(String resource, String field, Object value) {
        super(ErrorCode.RESOURCE_NOT_FOUND,
                String.format("Không tìm thấy %s với %s = %s", resource, field, value));
    }

    public ResourceNotFoundException(String message) {
        super(ErrorCode.RESOURCE_NOT_FOUND, message);
    }
}
```

```java
package com.example.backendservice.exceptions;

public class DuplicateResourceException extends AppException {

    public DuplicateResourceException(String resource, String field, Object value) {
        super(ErrorCode.DUPLICATE_RESOURCE,
                String.format("%s với %s = %s đã tồn tại", resource, field, value));
    }
}
```

```java
package com.example.backendservice.exceptions;

public class BusinessException extends AppException {

    public BusinessException(String message) {
        super(ErrorCode.BUSINESS_RULE_VIOLATION, message);
    }

    public BusinessException(String message, Object data) {
        super(ErrorCode.BUSINESS_RULE_VIOLATION, message, data);
    }
}
```

```java
package com.example.backendservice.exceptions;

public class BadRequestException extends AppException {

    public BadRequestException(String message) {
        super(ErrorCode.BAD_REQUEST, message);
    }
}
```

```java
package com.example.backendservice.exceptions;

public class UnauthorizedException extends AppException {

    public UnauthorizedException() {
        super(ErrorCode.UNAUTHORIZED);
    }

    public UnauthorizedException(String message) {
        super(ErrorCode.UNAUTHORIZED, message);
    }
}
```

```java
package com.example.backendservice.exceptions;

public class ForbiddenException extends AppException {

    public ForbiddenException() {
        super(ErrorCode.FORBIDDEN);
    }

    public ForbiddenException(String message) {
        super(ErrorCode.FORBIDDEN, message);
    }
}
```

```java
package com.example.backendservice.exceptions;

public class ConcurrentUpdateException extends AppException {

    public ConcurrentUpdateException(String message) {
        super(ErrorCode.CONCURRENT_UPDATE, message);
    }
}
```

```java
package com.example.backendservice.exceptions;

public class RateLimitExceededException extends AppException {

    public RateLimitExceededException() {
        super(ErrorCode.TOO_MANY_REQUESTS);
    }

    public RateLimitExceededException(String message) {
        super(ErrorCode.TOO_MANY_REQUESTS, message);
    }
}
```

```java
package com.example.backendservice.exceptions;

import lombok.Getter;

/** Lỗi khi gọi hệ thống bên ngoài. Giữ lại tên dịch vụ và status gốc để log/metric, KHÔNG trả ra client. */
@Getter
public class ExternalServiceException extends AppException {

    private final String service;
    private final int upstreamStatus;

    public ExternalServiceException(String service, int upstreamStatus) {
        super(ErrorCode.EXTERNAL_SERVICE_ERROR);
        this.service = service;
        this.upstreamStatus = upstreamStatus;
    }
}
```

```java
package com.example.backendservice.exceptions;

public class LockAcquisitionException extends AppException {

    public LockAcquisitionException(String resource) {
        super(ErrorCode.SERVICE_UNAVAILABLE, "Tài nguyên đang được xử lý, vui lòng thử lại: " + resource);
    }
}
```

## 5. GlobalExceptionHandler

Ghi chú về validation trong Spring 6.1+:
- `@Valid @RequestBody` / `@Valid @ModelAttribute` lỗi → `MethodArgumentNotValidException` (lớp con của `BindException`).
- Khi method controller có constraint trên tham số (ví dụ `@PathVariable @Positive Long id`), Spring bật method validation và **mọi** lỗi của method đó (kể cả lỗi của `@RequestBody`) được ném dưới dạng `HandlerMethodValidationException`.
- `ConstraintViolationException` xuất hiện khi dùng `@Validated` ở bean khác (ví dụ service) — vẫn xử lý để an toàn.

```java
package com.example.backendservice.exceptions;

import com.example.backendservice.model.response.ApiResponse;
import jakarta.validation.ConstraintViolationException;
import lombok.extern.slf4j.Slf4j;
import org.springframework.dao.CannotAcquireLockException;
import org.springframework.dao.DataIntegrityViolationException;
import org.springframework.dao.PessimisticLockingFailureException;
import org.springframework.dao.QueryTimeoutException;
import org.springframework.orm.ObjectOptimisticLockingFailureException;
import org.springframework.http.ResponseEntity;
import org.springframework.http.converter.HttpMessageNotReadableException;
import org.springframework.validation.BindException;
import org.springframework.validation.FieldError;
import org.springframework.validation.method.ParameterErrors;
import org.springframework.validation.method.ParameterValidationResult;
import org.springframework.web.HttpMediaTypeNotSupportedException;
import org.springframework.web.HttpRequestMethodNotSupportedException;
import org.springframework.web.bind.MissingServletRequestParameterException;
import org.springframework.web.bind.annotation.ExceptionHandler;
import org.springframework.web.bind.annotation.RestControllerAdvice;
import org.springframework.web.method.annotation.HandlerMethodValidationException;
import org.springframework.web.method.annotation.MethodArgumentTypeMismatchException;
import org.springframework.web.servlet.resource.NoResourceFoundException;

import java.util.LinkedHashMap;
import java.util.Map;

@Slf4j
@RestControllerAdvice
public class GlobalExceptionHandler {

    // ===== Lỗi nghiệp vụ do service ném (một handler cho mọi AppException) =====

    @ExceptionHandler(AppException.class)
    public ResponseEntity<ApiResponse<Object>> handleAppException(AppException ex) {
        ErrorCode code = ex.getErrorCode();
        if (code.getStatus().is5xxServerError()) {
            log.error("Application error [{}]: {}", code, ex.getMessage(), ex);
        } else {
            log.warn("Application error [{}]: {}", code, ex.getMessage());
        }
        return build(code, ex.getMessage(), ex.getData());
    }

    // ===== Validation =====

    // @Valid @RequestBody và @Valid @ModelAttribute
    @ExceptionHandler(BindException.class)
    public ResponseEntity<ApiResponse<Object>> handleBindException(BindException ex) {
        Map<String, String> errors = new LinkedHashMap<>();
        for (FieldError fe : ex.getBindingResult().getFieldErrors()) {
            errors.putIfAbsent(fe.getField(), fe.getDefaultMessage());
        }
        ex.getBindingResult().getGlobalErrors()
                .forEach(ge -> errors.putIfAbsent(ge.getObjectName(), ge.getDefaultMessage()));
        return build(ErrorCode.VALIDATION_FAILED, ErrorCode.VALIDATION_FAILED.getDefaultMessage(), errors);
    }

    // Constraint trên @PathVariable / @RequestParam (method validation của Spring 6.1+)
    @ExceptionHandler(HandlerMethodValidationException.class)
    public ResponseEntity<ApiResponse<Object>> handleHandlerMethodValidation(HandlerMethodValidationException ex) {
        Map<String, String> errors = new LinkedHashMap<>();
        for (ParameterValidationResult result : ex.getParameterValidationResults()) {
            if (result instanceof ParameterErrors parameterErrors) {
                parameterErrors.getFieldErrors()
                        .forEach(fe -> errors.putIfAbsent(fe.getField(), fe.getDefaultMessage()));
            } else {
                String name = result.getMethodParameter().getParameterName();
                result.getResolvableErrors()
                        .forEach(err -> errors.putIfAbsent(name, err.getDefaultMessage()));
            }
        }
        return build(ErrorCode.VALIDATION_FAILED, ErrorCode.VALIDATION_FAILED.getDefaultMessage(), errors);
    }

    // @Validated trên bean khác controller
    @ExceptionHandler(ConstraintViolationException.class)
    public ResponseEntity<ApiResponse<Object>> handleConstraintViolation(ConstraintViolationException ex) {
        Map<String, String> errors = new LinkedHashMap<>();
        ex.getConstraintViolations().forEach(v -> {
            String path = v.getPropertyPath().toString();
            String field = path.contains(".") ? path.substring(path.lastIndexOf('.') + 1) : path;
            errors.putIfAbsent(field, v.getMessage());
        });
        return build(ErrorCode.VALIDATION_FAILED, ErrorCode.VALIDATION_FAILED.getDefaultMessage(), errors);
    }

    // ===== Lỗi định dạng request =====

    @ExceptionHandler(HttpMessageNotReadableException.class)
    public ResponseEntity<ApiResponse<Object>> handleNotReadable(HttpMessageNotReadableException ex) {
        log.warn("Malformed request body: {}", ex.getMostSpecificCause().getMessage());
        return build(ErrorCode.BAD_REQUEST, "Body không đúng định dạng JSON hoặc sai kiểu dữ liệu", null);
    }

    @ExceptionHandler(MethodArgumentTypeMismatchException.class)
    public ResponseEntity<ApiResponse<Object>> handleTypeMismatch(MethodArgumentTypeMismatchException ex) {
        String message = String.format("Tham số '%s' có giá trị '%s' không hợp lệ", ex.getName(), ex.getValue());
        return build(ErrorCode.BAD_REQUEST, message, null);
    }

    @ExceptionHandler(MissingServletRequestParameterException.class)
    public ResponseEntity<ApiResponse<Object>> handleMissingParam(MissingServletRequestParameterException ex) {
        return build(ErrorCode.BAD_REQUEST, "Thiếu tham số bắt buộc: " + ex.getParameterName(), null);
    }

    @ExceptionHandler(HttpRequestMethodNotSupportedException.class)
    public ResponseEntity<ApiResponse<Object>> handleMethodNotSupported(HttpRequestMethodNotSupportedException ex) {
        return build(ErrorCode.METHOD_NOT_ALLOWED, "Phương thức " + ex.getMethod() + " không được hỗ trợ", null);
    }

    @ExceptionHandler(HttpMediaTypeNotSupportedException.class)
    public ResponseEntity<ApiResponse<Object>> handleMediaType(HttpMediaTypeNotSupportedException ex) {
        return build(ErrorCode.UNSUPPORTED_MEDIA_TYPE, ErrorCode.UNSUPPORTED_MEDIA_TYPE.getDefaultMessage(), null);
    }

    @ExceptionHandler(NoResourceFoundException.class)
    public ResponseEntity<ApiResponse<Object>> handleNoResource(NoResourceFoundException ex) {
        return build(ErrorCode.RESOURCE_NOT_FOUND, "Không tìm thấy đường dẫn: /" + ex.getResourcePath(), null);
    }

    // ===== Lỗi tầng dữ liệu =====

    @ExceptionHandler(DataIntegrityViolationException.class)
    public ResponseEntity<ApiResponse<Object>> handleDataIntegrity(DataIntegrityViolationException ex) {
        log.warn("Data integrity violation: {}", ex.getMostSpecificCause().getMessage());
        return build(ErrorCode.DATA_INTEGRITY_VIOLATION, ErrorCode.DATA_INTEGRITY_VIOLATION.getDefaultMessage(), null);
    }

    @ExceptionHandler(ObjectOptimisticLockingFailureException.class)
    public ResponseEntity<ApiResponse<Object>> handleOptimisticLock(ObjectOptimisticLockingFailureException ex) {
        log.warn("Xung đột cập nhật đồng thời: {}", ex.getMessage());
        return build(ErrorCode.CONCURRENT_UPDATE, ErrorCode.CONCURRENT_UPDATE.getDefaultMessage(), null);
    }

    @ExceptionHandler({PessimisticLockingFailureException.class, CannotAcquireLockException.class,
            QueryTimeoutException.class})
    public ResponseEntity<ApiResponse<Object>> handleLockFailure(Exception ex) {
        log.warn("Không lấy được lock / query timeout: {}", ex.getMessage());
        return build(ErrorCode.SERVICE_UNAVAILABLE, ErrorCode.SERVICE_UNAVAILABLE.getDefaultMessage(), null);
    }

    // ===== Fallback =====

    @ExceptionHandler(Exception.class)
    public ResponseEntity<ApiResponse<Object>> handleUnexpected(Exception ex) {
        log.error("Unexpected error", ex);
        return build(ErrorCode.INTERNAL_ERROR, ErrorCode.INTERNAL_ERROR.getDefaultMessage(), null);
    }

    private ResponseEntity<ApiResponse<Object>> build(ErrorCode code, String message, Object data) {
        return ResponseEntity.status(code.getStatus()).body(ApiResponse.fail(message, data));
    }
}
```

Tương thích phiên bản: `getParameterValidationResults()` có từ Spring 6.2 (Boot 3.4). Với Boot 3.2–3.3 dùng `getAllValidationResults()`. `NoResourceFoundException` có từ Spring 6.1.

Các kênh lỗi khác cũng trả `ApiResponse.fail`, và class xử lý đều đặt trong `exceptions/`:
- **WebSocket/STOMP**: `WebSocketExceptionHandler` với `@MessageExceptionHandler` (xem realtime-websocket-chat.md).
- **Spring Security**: `RestAuthenticationEntryPoint` (401) và `RestAccessDeniedHandler` (403) (xem security.md).
- **Kafka/Rabbit consumer**: lỗi không đi qua handler HTTP mà do error handler của listener xử lý (retry/DLT, xem messaging.md).

Nếu dự án có Spring Security: `AccessDeniedException` / `AuthenticationException` bị filter chain xử lý trước khi tới controller advice, nên cần cấu hình `AuthenticationEntryPoint` và `AccessDeniedHandler` ghi JSON dạng `ApiResponse.fail(...)` tương ứng — đặt các class này trong `exceptions/` (hoặc `config/security/` nếu dự án đã có).

## 6. Mẫu JSON trả về

Validation (400):
```json
{
  "success": false,
  "message": "Dữ liệu không hợp lệ",
  "data": {
    "name": "Tên sản phẩm không được để trống",
    "price": "Giá phải lớn hơn 0"
  }
}
```

Không tìm thấy (404):
```json
{ "success": false, "message": "Không tìm thấy Sản phẩm với id = 42", "data": null }
```

Nghiệp vụ (422):
```json
{ "success": false, "message": "Sản phẩm không đủ tồn kho", "data": null }
```

## 7. Thêm loại lỗi mới

Ví dụ lỗi hết hạn mã giảm giá:
1. (Tuỳ chọn) thêm hằng vào `ErrorCode` nếu cần status/message mặc định riêng.
2. Tạo class:

```java
package com.example.backendservice.exceptions;

public class VoucherExpiredException extends AppException {

    public VoucherExpiredException(String voucherCode) {
        super(ErrorCode.BUSINESS_RULE_VIOLATION, "Mã giảm giá " + voucherCode + " đã hết hạn");
    }
}
```

3. Ném trong service. **Không sửa `GlobalExceptionHandler`.**

## 8. Những điều không được làm

- `try { ... } catch (Exception e) { return ApiResponse.fail(...); }` trong controller hoặc service.
- Service trả `null` / `Optional.empty()` rồi controller tự `if (x == null)` để trả 404.
- Ném `RuntimeException("...")` trần — handler sẽ coi là 500.
- Bắt exception rồi nuốt (`catch (Exception e) {}`) hoặc chỉ `e.printStackTrace()`.
- Trả `ex.getMessage()` của lỗi 500 / lỗi DB ra client (lộ tên bảng, câu SQL).
- Viết `@ExceptionHandler` riêng trong từng controller.