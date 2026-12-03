# Security — Xác thực, phân quyền, rate limit

## Mục lục
1. Nguyên tắc
2. SecurityFilterChain
3. JWT: access token & refresh token rotation
4. Mật khẩu
5. Phân quyền: endpoint, method, quyền sở hữu
6. Lỗi 401/403 trả đúng định dạng ApiResponse
7. Rate limit
8. CORS, header bảo mật, CSRF
9. Upload file & SSRF
10. Dữ liệu nhạy cảm, log, audit
11. Checklist OWASP rút gọn

---

## 1. Nguyên tắc

- **Xác thực ở filter, phân quyền thô ở filter/annotation, phân quyền theo dữ liệu ở service.** Câu hỏi "user này có được sửa đơn hàng 42 không" cần truy vấn dữ liệu, nên thuộc nghiệp vụ.
- **Mặc định từ chối**: `anyRequest().authenticated()`, whitelist từng endpoint công khai.
- **Không tin bất kỳ dữ liệu nào từ client**, kể cả `userId` trong body. Danh tính luôn lấy từ token.
- **Phòng thủ nhiều lớp**: validation + phân quyền + rate limit + ràng buộc DB.
- Không tự viết mật mã. Dùng thư viện chuẩn và thuật toán đã được kiểm chứng.

## 2. SecurityFilterChain

```java
package com.example.backendservice.security;

import com.example.backendservice.exceptions.RestAccessDeniedHandler;
import com.example.backendservice.exceptions.RestAuthenticationEntryPoint;
import lombok.RequiredArgsConstructor;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;
import org.springframework.core.convert.converter.Converter;
import org.springframework.http.HttpMethod;
import org.springframework.security.authentication.AbstractAuthenticationToken;
import org.springframework.security.config.Customizer;
import org.springframework.security.config.annotation.method.configuration.EnableMethodSecurity;
import org.springframework.security.config.annotation.web.builders.HttpSecurity;
import org.springframework.security.config.http.SessionCreationPolicy;
import org.springframework.security.crypto.factory.PasswordEncoderFactories;
import org.springframework.security.crypto.password.PasswordEncoder;
import org.springframework.security.oauth2.jwt.Jwt;
import org.springframework.security.oauth2.server.resource.authentication.JwtAuthenticationConverter;
import org.springframework.security.oauth2.server.resource.authentication.JwtGrantedAuthoritiesConverter;
import org.springframework.security.web.SecurityFilterChain;
import org.springframework.security.web.authentication.UsernamePasswordAuthenticationFilter;
import org.springframework.web.cors.CorsConfiguration;
import org.springframework.web.cors.CorsConfigurationSource;
import org.springframework.web.cors.UrlBasedCorsConfigurationSource;

import java.util.List;

@Configuration
@EnableMethodSecurity
@RequiredArgsConstructor
public class SecurityConfig {

    private final RestAuthenticationEntryPoint authenticationEntryPoint;
    private final RestAccessDeniedHandler accessDeniedHandler;
    private final RateLimitFilter rateLimitFilter;
    private final InternalWebhookFilter internalWebhookFilter;

    @Bean
    public SecurityFilterChain filterChain(HttpSecurity http,
                                           Converter<Jwt, AbstractAuthenticationToken> jwtAuthenticationConverter)
            throws Exception {
        return http
                .csrf(csrf -> csrf.disable())                 // API stateless dùng Bearer token, không dùng cookie phiên
                .cors(Customizer.withDefaults())
                .sessionManagement(s -> s.sessionCreationPolicy(SessionCreationPolicy.STATELESS))
                .authorizeHttpRequests(auth -> auth
                        .requestMatchers("/api/v1/auth/**", "/actuator/health/**").permitAll()
                        .requestMatchers(HttpMethod.GET, "/api/v1/products/**").permitAll()
                        // /internal/** được bảo vệ bởi InternalWebhookFilter (shared secret + giới hạn IP nội bộ)
                        .requestMatchers("/internal/**").permitAll()
                        .requestMatchers("/actuator/**").hasRole("OPS")
                        .requestMatchers("/api/v1/admin/**").hasRole("ADMIN")
                        .anyRequest().authenticated())
                .oauth2ResourceServer(oauth -> oauth
                        .jwt(jwt -> jwt.jwtAuthenticationConverter(jwtAuthenticationConverter))
                        .authenticationEntryPoint(authenticationEntryPoint)
                        .accessDeniedHandler(accessDeniedHandler))
                .exceptionHandling(ex -> ex
                        .authenticationEntryPoint(authenticationEntryPoint)
                        .accessDeniedHandler(accessDeniedHandler))
                .addFilterBefore(internalWebhookFilter, UsernamePasswordAuthenticationFilter.class)
                .addFilterAfter(rateLimitFilter, UsernamePasswordAuthenticationFilter.class)
                .build();
    }

    @Bean
    public Converter<Jwt, AbstractAuthenticationToken> jwtAuthenticationConverter() {
        JwtGrantedAuthoritiesConverter authorities = new JwtGrantedAuthoritiesConverter();
        authorities.setAuthorityPrefix("ROLE_");
        authorities.setAuthoritiesClaimName("roles");

        JwtAuthenticationConverter converter = new JwtAuthenticationConverter();
        converter.setJwtGrantedAuthoritiesConverter(authorities);
        converter.setPrincipalClaimName("sub");     // principal.getName() = userId, dùng chung với WebSocket
        return converter;
    }

    @Bean
    public PasswordEncoder passwordEncoder() {
        // Delegating: hash lưu kèm tiền tố {argon2}/{bcrypt} -> đổi thuật toán sau này không phá dữ liệu cũ
        return PasswordEncoderFactories.createDelegatingPasswordEncoder();
    }

    @Bean
    public CorsConfigurationSource corsConfigurationSource() {
        CorsConfiguration config = new CorsConfiguration();
        config.setAllowedOrigins(List.of("https://app.example.com"));   // KHÔNG dùng "*" khi có credential
        config.setAllowedMethods(List.of("GET", "POST", "PUT", "PATCH", "DELETE"));
        config.setAllowedHeaders(List.of("Authorization", "Content-Type", "Idempotency-Key", "X-Request-Id"));
        config.setExposedHeaders(List.of("X-Request-Id"));
        config.setAllowCredentials(true);
        config.setMaxAge(3600L);

        UrlBasedCorsConfigurationSource source = new UrlBasedCorsConfigurationSource();
        source.registerCorsConfiguration("/api/**", config);
        return source;
    }
}
```

Dự án tự phát hành token (không dùng Keycloak/Auth0): cấu hình `JwtDecoder` với khoá của chính mình.

```yaml
spring:
  security:
    oauth2:
      resourceserver:
        jwt:
          jwk-set-uri: ${AUTH_JWKS_URI}      # dùng khi có Identity Provider ngoài
          # hoặc public-key-location: classpath:jwt-public.pem khi tự ký RS256
```

**Khoá ký**: ưu tiên RS256/ES256 (khoá bất đối xứng) để service khác chỉ cần public key. Hỗ trợ **xoay khoá** bằng JWKS có nhiều khoá và `kid` trong header token.

## 3. JWT: access token & refresh token rotation

Quy tắc:
- **Access token ngắn** (5–15 phút), stateless, chứa `sub` (userId), `roles`, `jti`, `exp`. Không chứa dữ liệu nhạy cảm — JWT chỉ được ký, **không được mã hoá**, ai cũng đọc được payload.
- **Refresh token dài** (7–30 ngày), là **chuỗi ngẫu nhiên** (không phải JWT), lưu **hash** trong DB/Redis, có `familyId`, và **xoay mỗi lần dùng**.
- **Reuse detection**: refresh token đã dùng mà bị dùng lại nghĩa là đã bị đánh cắp → thu hồi toàn bộ family (bắt đăng nhập lại).

```sql
CREATE TABLE refresh_tokens (
    id          UUID PRIMARY KEY,
    family_id   UUID        NOT NULL,
    user_id     BIGINT      NOT NULL,
    token_hash  CHAR(64)    NOT NULL UNIQUE,   -- SHA-256 hex
    expires_at  TIMESTAMPTZ NOT NULL,
    used_at     TIMESTAMPTZ,
    revoked_at  TIMESTAMPTZ,
    device_info VARCHAR(255),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_refresh_family ON refresh_tokens (family_id);
CREATE INDEX idx_refresh_user ON refresh_tokens (user_id);
```

```java
// AuthServiceImpl
@Override
@Transactional
public TokenResponse refresh(String presentedToken, String deviceInfo) {
    String hash = secretHasher.sha256Hex(presentedToken);
    RefreshToken stored = refreshTokenRepository.findByTokenHash(hash)
            .orElseThrow(() -> new UnauthorizedException("Refresh token không hợp lệ"));

    if (stored.getRevokedAt() != null || stored.getUsedAt() != null) {
        // Token cũ bị dùng lại -> nghi ngờ bị đánh cắp -> thu hồi cả family
        refreshTokenRepository.revokeFamily(stored.getFamilyId(), Instant.now());
        throw new UnauthorizedException("Phiên đăng nhập không hợp lệ, vui lòng đăng nhập lại");
    }
    if (stored.getExpiresAt().isBefore(Instant.now())) {
        throw new UnauthorizedException("Phiên đăng nhập đã hết hạn");
    }

    stored.setUsedAt(Instant.now());
    String newRefreshToken = tokenGenerator.randomToken();           // 32 byte SecureRandom, Base64URL
    refreshTokenRepository.save(authConverter.toRefreshToken(
            stored.getFamilyId(), stored.getUserId(), secretHasher.sha256Hex(newRefreshToken), deviceInfo));

    return authConverter.toTokenResponse(tokenGenerator.issueAccessToken(stored.getUserId()), newRefreshToken);
}
```

- **Đăng xuất** = thu hồi refresh token (và family). Access token vẫn còn hiệu lực đến khi hết hạn; vì vậy access token phải ngắn.
- **Thu hồi ngay lập tức** (khoá tài khoản, đổi mật khẩu, đổi quyền): duy trì danh sách đen `jti` trong Redis với TTL bằng thời gian sống còn lại của token, hoặc `tokenVersion` của user trong token và so với giá trị trong Redis/DB. Chỉ làm khi thật sự cần, vì nó biến xác thực thành stateful.
- Web: cân nhắc lưu refresh token trong **cookie `HttpOnly`, `Secure`, `SameSite=Strict`** để chống XSS đánh cắp; khi đó cần bật lại CSRF cho endpoint refresh.
- Mobile: lưu trong Keychain/Keystore.
- Luôn ghi `deviceInfo` để người dùng xem và thu hồi từng phiên.

## 4. Mật khẩu

- Hash bằng **Argon2id** (hoặc bcrypt cost ≥ 10). Không bao giờ lưu thô, không mã hoá hai chiều.
- Đăng nhập sai: thông báo chung ("Email hoặc mật khẩu không đúng"), tránh lộ email nào tồn tại. Thời gian phản hồi nên đồng đều (vẫn chạy hash giả khi user không tồn tại) để chống user enumeration.
- Khoá tạm theo IP + tài khoản sau N lần sai (rate limit mục 7), tăng dần thời gian chờ.
- Đổi mật khẩu/đặt lại mật khẩu → thu hồi toàn bộ refresh token của user.
- Token đặt lại mật khẩu: ngẫu nhiên, lưu hash, TTL 15–30 phút, dùng một lần.
- Chính sách: độ dài tối thiểu 8–12 ký tự, kiểm tra danh sách mật khẩu lộ phổ biến; không ép đổi mật khẩu định kỳ vô cớ (theo khuyến nghị NIST hiện hành).
- MFA (TOTP) cho tài khoản quản trị.

## 5. Phân quyền

**Ba tầng**:

```java
// 1. Theo đường dẫn (SecurityFilterChain): thô, theo vai trò
.requestMatchers("/api/v1/admin/**").hasRole("ADMIN")

// 2. Theo method (service hoặc controller): vai trò/quyền
@PreAuthorize("hasRole('ADMIN') or hasAuthority('ORDER_REFUND')")
public RefundResponse refund(Long orderId) { ... }

// 3. Theo dữ liệu (trong service): quyền sở hữu
private Order findOwnedOrder(Long userId, Long orderId) {
    Order order = orderRepository.findById(orderId)
            .orElseThrow(() -> new ResourceNotFoundException("Đơn hàng", "id", orderId));
    if (!order.getCustomerId().equals(userId)) {
        // Trả 404 thay vì 403 để không tiết lộ đơn hàng này có tồn tại
        throw new ResourceNotFoundException("Đơn hàng", "id", orderId);
    }
    return order;
}
```

- **IDOR là lỗ hổng phổ biến nhất**: mọi endpoint nhận id tài nguyên phải kiểm tra quyền sở hữu. Không dựa vào việc "client chỉ hiển thị id của họ".
- Lấy userId từ token, không từ request body/param.
- Đa tenant: lọc theo `tenantId` ở mọi query (Hibernate filter/`@TenantId`, hoặc bắt buộc tham số tenant trong repository) chứ không dựa vào từng lập trình viên nhớ.

Controller lấy danh tính:

```java
@GetMapping("/me/orders")
public ResponseEntity<ApiResponse<PageResponse<OrderResponse>>> myOrders(
        @AuthenticationPrincipal Jwt jwt, @Valid @ModelAttribute OrderSearchRequest request) {
    return ResponseEntity.ok(ApiResponse.success(orderService.searchForUser(Long.valueOf(jwt.getSubject()), request)));
}
```

Dự án lớn nên tạo annotation `@CurrentUserId` (`@AuthenticationPrincipal(expression = "subject")` gói lại) để controller gọn và thống nhất.

## 6. Lỗi 401/403 đúng định dạng

Spring Security chặn request **trước** `@RestControllerAdvice`, nên nếu không cấu hình thì client nhận body mặc định khác hẳn `ApiResponse`.

```java
package com.example.backendservice.exceptions;

import com.example.backendservice.model.response.ApiResponse;
import jakarta.servlet.http.HttpServletRequest;
import jakarta.servlet.http.HttpServletResponse;
import lombok.RequiredArgsConstructor;
import org.springframework.http.MediaType;
import org.springframework.security.core.AuthenticationException;
import org.springframework.security.web.AuthenticationEntryPoint;
import org.springframework.stereotype.Component;
import tools.jackson.databind.json.JsonMapper;

import java.io.IOException;

@Component
@RequiredArgsConstructor
public class RestAuthenticationEntryPoint implements AuthenticationEntryPoint {

    private final JsonMapper jsonMapper;

    @Override
    public void commence(HttpServletRequest request, HttpServletResponse response, AuthenticationException ex)
            throws IOException {
        response.setStatus(HttpServletResponse.SC_UNAUTHORIZED);
        response.setContentType(MediaType.APPLICATION_JSON_VALUE);
        response.setCharacterEncoding("UTF-8");
        response.getWriter().write(jsonMapper.writeValueAsString(
                ApiResponse.fail(ErrorCode.UNAUTHORIZED.getDefaultMessage(), null)));
    }
}
```

`RestAccessDeniedHandler` tương tự với status 403 và `ErrorCode.FORBIDDEN`.

## 7. Rate limit

Bảo vệ: đăng nhập/OTP/quên mật khẩu (chống brute force), endpoint tốn tài nguyên (tìm kiếm, export, upload), API công khai, gửi tin nhắn/bình luận (chống spam).

Thuật toán: **token bucket** cho phép bùng ngắn hạn, **sliding window** chính xác hơn về hạn mức. Trạng thái phải nằm ở Redis (không phải bộ nhớ JVM) để đúng khi chạy nhiều instance, và script Lua đảm bảo nguyên tử.

```java
package com.example.backendservice.cache;

import java.time.Duration;

public interface RateLimiter {
    /** @return true nếu còn quota. Tiêu thụ 1 token. */
    boolean tryConsume(String key, int limit, Duration window);
}
```

```java
package com.example.backendservice.cache;

import lombok.RequiredArgsConstructor;
import lombok.extern.slf4j.Slf4j;
import org.springframework.data.redis.core.StringRedisTemplate;
import org.springframework.data.redis.core.script.DefaultRedisScript;
import org.springframework.stereotype.Component;

import java.time.Duration;
import java.util.List;

@Slf4j
@Component
@RequiredArgsConstructor
public class RedisRateLimiter implements RateLimiter {

    /** Sliding window đơn giản: INCR + EXPIRE nguyên tử. */
    private static final DefaultRedisScript<Long> SCRIPT = new DefaultRedisScript<>("""
            local current = redis.call('INCR', KEYS[1])
            if current == 1 then
              redis.call('PEXPIRE', KEYS[1], ARGV[1])
            end
            return current
            """, Long.class);

    private final StringRedisTemplate redis;

    @Override
    public boolean tryConsume(String key, int limit, Duration window) {
        try {
            Long current = redis.execute(SCRIPT, List.of("app:rl:" + key), String.valueOf(window.toMillis()));
            return current == null || current <= limit;
        } catch (RuntimeException ex) {
            // Redis chết: fail-open cho API thường (không chặn người dùng thật),
            // nhưng với đăng nhập/thanh toán nên fail-closed. Quyết định theo từng endpoint.
            log.warn("Rate limiter lỗi, cho qua: {}", ex.getMessage());
            return true;
        }
    }
}
```

```java
package com.example.backendservice.security;

import com.example.backendservice.cache.RateLimiter;
import com.example.backendservice.exceptions.ErrorCode;
import com.example.backendservice.model.response.ApiResponse;
import jakarta.servlet.FilterChain;
import jakarta.servlet.ServletException;
import jakarta.servlet.http.HttpServletRequest;
import jakarta.servlet.http.HttpServletResponse;
import lombok.RequiredArgsConstructor;
import org.springframework.http.MediaType;
import org.springframework.security.core.Authentication;
import org.springframework.security.core.context.SecurityContextHolder;
import org.springframework.stereotype.Component;
import org.springframework.web.filter.OncePerRequestFilter;
import tools.jackson.databind.json.JsonMapper;

import java.io.IOException;
import java.time.Duration;

@Component
@RequiredArgsConstructor
public class RateLimitFilter extends OncePerRequestFilter {

    private final RateLimiter rateLimiter;
    private final JsonMapper jsonMapper;

    @Override
    protected void doFilterInternal(HttpServletRequest request, HttpServletResponse response, FilterChain chain)
            throws ServletException, IOException {
        String path = request.getRequestURI();
        int limit;
        Duration window;
        if (path.startsWith("/api/v1/auth/")) {
            limit = 10;
            window = Duration.ofMinutes(1);
        } else {
            limit = 300;
            window = Duration.ofMinutes(1);
        }

        if (!rateLimiter.tryConsume(callerKey(request) + ":" + path, limit, window)) {
            response.setStatus(429);
            response.setHeader("Retry-After", String.valueOf(window.toSeconds()));
            response.setContentType(MediaType.APPLICATION_JSON_VALUE);
            response.setCharacterEncoding("UTF-8");
            response.getWriter().write(jsonMapper.writeValueAsString(
                    ApiResponse.fail(ErrorCode.TOO_MANY_REQUESTS.getDefaultMessage(), null)));
            return;
        }
        chain.doFilter(request, response);
    }

    private String callerKey(HttpServletRequest request) {
        Authentication auth = SecurityContextHolder.getContext().getAuthentication();
        if (auth != null && auth.isAuthenticated() && !"anonymousUser".equals(auth.getPrincipal())) {
            return "u:" + auth.getName();
        }
        return "ip:" + clientIp(request);
    }

    private String clientIp(HttpServletRequest request) {
        // Chỉ tin X-Forwarded-For khi ứng dụng đứng sau proxy tin cậy (đặt server.forward-headers-strategy=framework)
        return request.getRemoteAddr();
    }
}
```

Giới hạn theo nghiệp vụ (mỗi user gửi tối đa N tin/phút, mỗi tài khoản tạo tối đa N đơn/ngày) thì đặt trong **service**, gọi `RateLimiter` qua interface và ném `RateLimitExceededException`.

Bảo vệ đăng nhập nên có **hai khoá**: theo IP và theo tài khoản, để kẻ tấn công dùng nhiều IP vẫn không brute force được một tài khoản.

## 8. CORS, header bảo mật, CSRF

- **CORS**: liệt kê origin cụ thể, không dùng `*` cùng `allowCredentials=true` (Spring sẽ báo lỗi). CORS không phải cơ chế phân quyền.
- **CSRF**: API stateless dùng `Authorization: Bearer` thì tắt được. Nếu **có dùng cookie** để xác thực (kể cả chỉ cho refresh token) thì phải bật CSRF cho các endpoint đó.
- **Header**: HSTS, `X-Content-Type-Options: nosniff`, `Referrer-Policy`, `Content-Security-Policy` (khi có phần giao diện do backend phục vụ). Spring Security bật một số mặc định; phần còn lại cấu hình trong `headers(...)`.
- Endpoint nội bộ (`/internal/**` cho webhook, `/actuator/**`): giới hạn theo mạng/IP, thêm shared secret hoặc chữ ký HMAC, và **không expose ra internet**. So sánh secret bằng `MessageDigest.isEqual` (constant-time), không dùng `equals`.

## 9. Upload file & SSRF

**Upload**:
- Ưu tiên **presigned URL** tới object storage: client upload thẳng, backend chỉ cấp URL và lưu metadata. Tiết kiệm băng thông và tránh giữ request lâu.
- Giới hạn dung lượng (`spring.servlet.multipart.max-file-size`), kiểm tra **content type thật** (magic bytes) chứ không tin phần mở rộng hay header.
- Sinh tên file mới (UUID), không dùng tên do người dùng đặt (path traversal). Không phục vụ file người dùng tải lên từ cùng domain với ứng dụng (hoặc phải đặt `Content-Disposition: attachment` và domain riêng).
- Quét virus cho môi trường nhạy cảm; xử lý ảnh (resize, strip EXIF) bằng worker qua queue.

**SSRF**: mọi tính năng "nhập URL để tải về" (avatar từ URL, webhook người dùng đặt, import từ link) đều là nguy cơ. Kiểm tra allow-list domain, chặn IP nội bộ/loopback/link-local (169.254.169.254 là metadata cloud), cấm redirect tới IP nội bộ, đặt timeout. Spring Boot 4.1 có `InetAddressFilter` hỗ trợ chặn lớp tấn công này — nên dùng nếu ứng dụng có tính năng như vậy.

## 10. Dữ liệu nhạy cảm, log, audit

- **Không log**: mật khẩu, token, OTP, số thẻ, CVV, secret, nội dung tin nhắn riêng tư, dữ liệu sức khoẻ. Log id thay vì dữ liệu.
- Mã hoá ở tầng lưu trữ cho dữ liệu nhạy cảm (số CMND/CCCD, thông tin thanh toán), hoặc tốt hơn là **không lưu** (dùng token hoá của cổng thanh toán).
- **Audit log** cho hành động quan trọng: ai, làm gì, khi nào, trên tài nguyên nào, IP. Lưu bảng riêng (append-only), không sửa/xoá.
- Secret lấy từ biến môi trường/Vault/Secrets Manager, không commit vào repo. Xoay secret định kỳ và khi có người rời đội.
- Quét phụ thuộc (OWASP Dependency-Check, Trivy, GitHub Dependabot) trong CI; nâng cấp bản vá bảo mật kịp thời.
- Tuân thủ quyền riêng tư: thời hạn lưu dữ liệu, xoá theo yêu cầu, xuất dữ liệu cá nhân.

## 11. Checklist OWASP rút gọn

- [ ] **Broken access control**: mọi endpoint theo id có kiểm tra quyền sở hữu; userId lấy từ token; đa tenant lọc tenant ở repository.
- [ ] **Cryptographic failures**: mật khẩu hash Argon2id/bcrypt; TLS bắt buộc; không lưu dữ liệu nhạy cảm không cần thiết.
- [ ] **Injection**: dùng tham số hoá (JPA/JdbcTemplate) — không nối chuỗi SQL; validate đầu vào; escape khi render.
- [ ] **Insecure design**: có rate limit, có giới hạn, có hạn mức nghiệp vụ.
- [ ] **Security misconfiguration**: actuator/swagger không public ở production; stack trace không lộ ra client; CORS chặt.
- [ ] **Vulnerable components**: quét phụ thuộc trong CI, nâng cấp Spring Boot theo dòng còn được hỗ trợ.
- [ ] **Auth failures**: access token ngắn, refresh rotation + reuse detection, khoá brute force, MFA cho admin.
- [ ] **Integrity**: xác minh chữ ký webhook; không deserialize dữ liệu không tin cậy thành kiểu tuỳ ý.
- [ ] **Logging & monitoring**: audit hành động nhạy cảm, cảnh báo đăng nhập sai bất thường, không log bí mật.
- [ ] **SSRF**: chặn IP nội bộ với mọi tính năng fetch URL do người dùng cung cấp.