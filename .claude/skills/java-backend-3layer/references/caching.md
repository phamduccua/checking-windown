# Caching & Redis

## Mục lục
1. Khi nào nên cache, khi nào không
2. Các pattern
3. Cấu hình Spring Cache + Redis
4. Dùng cache trong service
5. Thiết kế key & TTL
6. Invalidation và tính nhất quán
7. Stampede, penetration, avalanche, hot key
8. Cache hai tầng (Caffeine + Redis)
9. Redis cho tính năng: counter, leaderboard, presence, distributed lock
10. Vận hành Redis
11. Checklist

---

## 1. Khi nào nên cache

**Nên** khi đồng thời thoả mãn cả bốn điều:
- Đọc nhiều hơn ghi rõ rệt (≥ 10:1).
- Tính toán hoặc query đắt, **và đã tối ưu query mà vẫn chưa đủ** (cache không phải thuốc chữa query thiếu index).
- Chấp nhận dữ liệu cũ trong một khoảng TTL.
- Tập key hữu hạn và có phân bố "nóng" (một phần nhỏ key chiếm phần lớn lượt đọc).

**Không nên**:
- Dữ liệu cần chính xác tức thời khi ra quyết định (số dư, tồn kho lúc đặt hàng, quyền truy cập vừa bị thu hồi). Cache chỉ dùng để hiển thị; quyết định phải đọc DB hoặc dùng update nguyên tử.
- Kết quả tìm kiếm nhiều tham số (tỷ lệ trúng thấp, tốn RAM).
- Dữ liệu cá nhân hoá mỗi người một bản mà lượt đọc lại thấp.

Mỗi cache thêm vào là thêm một nguồn sai lệch dữ liệu. Hãy ghi rõ trong code/PR: **nguồn sự thật, TTL, cách invalidate, và chuyện gì xảy ra khi cache sai**.

## 2. Các pattern

| Pattern | Mô tả | Dùng khi |
|---|---|---|
| **Cache-aside** (mặc định) | Đọc cache → miss thì đọc DB → ghi cache. Khi ghi DB thì **xoá** cache | Hầu hết trường hợp; `@Cacheable` + `@CacheEvict` |
| Read-through | Cache tự gọi loader khi miss | Cache local Caffeine `LoadingCache` |
| Write-through | Ghi cache và DB đồng bộ | Hiếm dùng với Redis |
| **Write-behind** | Ghi vào Redis, job định kỳ flush xuống DB | Bộ đếm tần suất cao (lượt xem, like), chấp nhận mất vài giây dữ liệu khi Redis chết |

Khi dữ liệu thay đổi, **xoá key, đừng cập nhật key**. Hai request ghi đồng thời cập nhật cache theo thứ tự khác nhau sẽ để lại giá trị sai vĩnh viễn (đến hết TTL).

## 3. Cấu hình Spring Cache + Redis

Tên cache tập trung một chỗ:

```java
package com.example.backendservice.cache;

public final class CacheNames {

    private CacheNames() {
    }

    public static final String PRODUCT_DETAIL = "product:detail:v1";
    public static final String CATEGORY_TREE = "category:tree:v1";
}
```

Hậu tố `v1` dùng khi đổi cấu trúc object cache (thêm/đổi field): tăng lên `v2` là mọi key cũ tự bị bỏ qua, không lỗi deserialize khi deploy.

```java
package com.example.backendservice.config;

import com.example.backendservice.cache.CacheNames;
import lombok.extern.slf4j.Slf4j;
import org.springframework.cache.Cache;
import org.springframework.cache.annotation.CachingConfigurer;
import org.springframework.cache.annotation.EnableCaching;
import org.springframework.cache.interceptor.CacheErrorHandler;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;
import org.springframework.data.redis.cache.RedisCacheConfiguration;
import org.springframework.data.redis.cache.RedisCacheManager;
import org.springframework.data.redis.connection.RedisConnectionFactory;
import org.springframework.data.redis.serializer.RedisSerializationContext.SerializationPair;
import org.springframework.data.redis.serializer.RedisSerializer;

import java.time.Duration;
import java.util.concurrent.ThreadLocalRandom;

@Slf4j
@Configuration
@EnableCaching
public class RedisCacheConfig implements CachingConfigurer {

    @Bean
    public RedisCacheManager cacheManager(RedisConnectionFactory connectionFactory) {
        RedisCacheConfiguration defaults = RedisCacheConfiguration.defaultCacheConfig()
                .prefixCacheNameWith("app:")
                .serializeKeysWith(SerializationPair.fromSerializer(RedisSerializer.string()))
                .serializeValuesWith(SerializationPair.fromSerializer(RedisSerializer.json()))
                .disableCachingNullValues()
                .entryTtl(jitteredTtl(Duration.ofMinutes(10)));

        return RedisCacheManager.builder(connectionFactory)
                .cacheDefaults(defaults)
                .withCacheConfiguration(CacheNames.PRODUCT_DETAIL, defaults.entryTtl(jitteredTtl(Duration.ofMinutes(30))))
                .withCacheConfiguration(CacheNames.CATEGORY_TREE, defaults.entryTtl(jitteredTtl(Duration.ofHours(6))))
                // put/evict chỉ thực thi SAU KHI transaction commit -> không xoá cache rồi rollback
                .transactionAware()
                .build();
    }

    /** TTL ± 10% để các key tạo cùng lúc không hết hạn cùng lúc (chống avalanche). */
    private static org.springframework.data.redis.cache.RedisCacheWriter.TtlFunction jitteredTtl(Duration base) {
        return (key, value) -> {
            long baseMs = base.toMillis();
            long jitter = ThreadLocalRandom.current().nextLong(-baseMs / 10, baseMs / 10 + 1);
            return Duration.ofMillis(baseMs + jitter);
        };
    }

    /** Redis lỗi thì log và coi như cache miss: hệ thống chậm đi nhưng không sập theo Redis. */
    @Override
    public CacheErrorHandler errorHandler() {
        return new CacheErrorHandler() {
            @Override
            public void handleCacheGetError(RuntimeException ex, Cache cache, Object key) {
                log.warn("Cache GET lỗi cache={} key={}: {}", cache.getName(), key, ex.getMessage());
            }

            @Override
            public void handleCachePutError(RuntimeException ex, Cache cache, Object key, Object value) {
                log.warn("Cache PUT lỗi cache={} key={}: {}", cache.getName(), key, ex.getMessage());
            }

            @Override
            public void handleCacheEvictError(RuntimeException ex, Cache cache, Object key) {
                // Evict thất bại = dữ liệu cũ tồn tại tới hết TTL -> log ERROR để theo dõi
                log.error("Cache EVICT lỗi cache={} key={}", cache.getName(), key, ex);
            }

            @Override
            public void handleCacheClearError(RuntimeException ex, Cache cache) {
                log.error("Cache CLEAR lỗi cache={}", cache.getName(), ex);
            }
        };
    }
}
```

```yaml
spring:
  data:
    redis:
      host: ${REDIS_HOST}
      port: 6379
      timeout: 500ms            # cache phải nhanh; chậm hơn DB thì vô nghĩa
      connect-timeout: 1s
      lettuce:
        pool:
          max-active: 32
```

Ghi chú:
- Spring Boot 4 dùng Jackson 3. Hãy kiểm tra `RedisSerializer.json()` của phiên bản Spring Data Redis đang dùng: nó lưu kèm thông tin kiểu (`@class`). Class cache phải có constructor rỗng và **phải nằm trong allow-list** của serializer nếu cấu hình polymorphic typing chặt.
- Chỉ cache **Response/DTO**, không cache Entity (lazy proxy, trạng thái managed, lộ field nội bộ).

## 4. Dùng cache trong service

Annotation cache đặt trên **method của ServiceImpl** vì đó là nơi biết ngữ nghĩa nghiệp vụ của dữ liệu. Controller không biết cache tồn tại.

```java
@Override
@Cacheable(cacheNames = CacheNames.PRODUCT_DETAIL, key = "#id", sync = true)
public ProductResponse getById(Long id) {
    return productConverter.toResponse(findProductOrThrow(id));
}

@Override
@Transactional
@CacheEvict(cacheNames = CacheNames.PRODUCT_DETAIL, key = "#id")
public ProductResponse update(Long id, UpdateProductRequest request) {
    // ... như cũ
}

@Override
@Transactional
@CacheEvict(cacheNames = CacheNames.PRODUCT_DETAIL, key = "#id")
public void delete(Long id) {
    // ... như cũ
}
```

Bẫy thường gặp:
- **Self-invocation**: `this.getById(id)` gọi từ method khác trong cùng class thì cache bị bỏ qua (giống `@Transactional`).
- `sync = true` chỉ khoá **trong một JVM**: 5 instance vẫn có thể cùng lúc chạy 5 query khi key hết hạn. Key rất nóng cần xử lý ở mục 7.
- Không cache method ném exception kiểu "không tìm thấy". Nếu cần chống penetration, dùng cơ chế riêng (mục 7).
- Cache theo user phải có userId trong key: `key = "#userId + ':' + #id"`. Quên điều này là lộ dữ liệu người khác.
- Dữ liệu dẫn xuất (danh sách chứa sản phẩm vừa sửa) cũng phải bị evict; nếu không liệt kê được thì dùng TTL ngắn.

## 5. Thiết kế key & TTL

- Định dạng: `app:<domain>:<loại>:<phiên bản>:<id>`, ví dụ `app:product:detail:v1::42` (Spring thêm `::` giữa tên cache và key).
- Không dùng `KEYS *` ở production (chặn Redis). Duyệt key dùng `SCAN`. Xoá theo nhóm thì tăng phiên bản trong tên, hoặc dùng SET lưu danh sách key liên quan.
- **TTL luôn có**. Không có TTL là rò bộ nhớ và dữ liệu sai vĩnh viễn. Gợi ý:
  - Dữ liệu tham chiếu ít đổi (danh mục, cấu hình): vài giờ.
  - Chi tiết thực thể: 10–60 phút.
  - Kết quả tổng hợp/đếm: 30 giây – vài phút.
- TTL ngắn là lưới an toàn cho mọi lỗi invalidate bạn chưa nghĩ tới.

## 6. Invalidation và tính nhất quán

**Race kinh điển của cache-aside**:
1. Request A đọc cache miss, đọc DB được bản cũ (v1).
2. Request B cập nhật DB lên v2, xoá cache.
3. A ghi v1 vào cache. Cache giữ bản cũ tới hết TTL.

Giảm thiểu, theo mức độ cần thiết:
1. **Xoá sau commit** (`transactionAware()` hoặc `@TransactionalEventListener(AFTER_COMMIT)`), không xoá trước khi ghi DB.
2. **TTL ngắn** cho dữ liệu hay đổi.
3. **Double delete có trễ**: xoá ngay sau commit, rồi xoá lần nữa sau ~1 giây (dùng scheduled executor hoặc message có delay).
4. **Ghi kèm version**: lưu `version` của entity trong giá trị cache; khi ghi cache dùng Lua script chỉ ghi nếu version mới hơn.
5. Hệ thống nhiều service: invalidate bằng **CDC/event** (Debezium → Kafka → consumer xoá cache) để không phụ thuộc vào việc mọi đường ghi đều nhớ xoá cache.

Xoá cache bằng event sau commit, khi service không dùng annotation:

```java
package com.example.backendservice.cache;

public interface ProductCacheInvalidator {
    void evictProduct(Long productId);
}
```

```java
// Trong ServiceImpl: publish event nội bộ trong transaction
applicationEventPublisher.publishEvent(new ProductChangedEvent(product.getId()));
```

```java
package com.example.backendservice.cache;

import com.example.backendservice.model.event.ProductChangedEvent;
import lombok.RequiredArgsConstructor;
import org.springframework.stereotype.Component;
import org.springframework.transaction.event.TransactionPhase;
import org.springframework.transaction.event.TransactionalEventListener;

@Component
@RequiredArgsConstructor
public class ProductCacheEvictionListener {

    private final ProductCacheInvalidator invalidator;

    @TransactionalEventListener(phase = TransactionPhase.AFTER_COMMIT)
    public void onProductChanged(ProductChangedEvent event) {
        invalidator.evictProduct(event.productId());
    }
}
```

## 7. Stampede, penetration, avalanche, hot key

| Vấn đề | Triệu chứng | Giải pháp |
|---|---|---|
| **Stampede** (thundering herd) | Key nóng hết hạn → hàng nghìn request cùng query DB | `sync = true` (trong một JVM); distributed: lock ngắn theo key (chỉ 1 request nạp lại, còn lại chờ ngắn rồi đọc cache); tốt nhất là **refresh sớm**: làm mới nền trước khi hết hạn, trả bản cũ trong lúc làm mới (stale-while-revalidate) |
| **Penetration** | Truy vấn id không tồn tại liên tục (tấn công hoặc bug) → luôn miss → luôn hit DB | Cache giá trị "không tồn tại" với TTL ngắn (30–60s); validate id từ sớm; Bloom filter cho tập id lớn; rate limit |
| **Avalanche** | Nhiều key hết hạn cùng lúc, hoặc Redis sập → DB bị dội | TTL jitter (đã cấu hình); `CacheErrorHandler` fallback về DB kèm **bulkhead/concurrency limit** trên đường DB; warm-up cache khi deploy |
| **Hot key** | Một key nhận hàng chục nghìn đọc/giây làm nghẽn một node Redis | Cache tầng 1 local (Caffeine) TTL vài giây; nhân bản key (`key#0..key#9`) đọc ngẫu nhiên |
| **Big key** | Value vài MB (danh sách khổng lồ) → lệnh chậm, mạng nghẽn | Chia nhỏ, phân trang, chỉ cache id rồi multi-get |

Chống penetration bằng cache "không tồn tại" (cache-aside tường minh trong một store):

```java
package com.example.backendservice.cache;

import com.example.backendservice.model.response.ProductResponse;

import java.util.Optional;
import java.util.function.Supplier;

public interface ProductDetailCache {

    /**
     * Trả về từ cache; nếu miss thì gọi loader.
     * Loader trả Optional.empty() nghĩa là không tồn tại -> ghi dấu "không tồn tại" TTL ngắn.
     */
    Optional<ProductResponse> getOrLoad(Long id, Supplier<Optional<ProductResponse>> loader);
}
```

```java
package com.example.backendservice.cache;

import com.example.backendservice.model.response.ProductResponse;
import lombok.RequiredArgsConstructor;
import lombok.extern.slf4j.Slf4j;
import org.springframework.data.redis.core.RedisTemplate;
import org.springframework.stereotype.Component;

import java.time.Duration;
import java.util.Optional;
import java.util.function.Supplier;

@Slf4j
@Component
@RequiredArgsConstructor
public class RedisProductDetailCache implements ProductDetailCache {

    private static final String NOT_FOUND_MARKER = "__NF__";
    private static final Duration TTL = Duration.ofMinutes(30);
    private static final Duration NOT_FOUND_TTL = Duration.ofSeconds(60);

    private final RedisTemplate<String, Object> redisTemplate;   // bean cấu hình với JSON serializer

    @Override
    public Optional<ProductResponse> getOrLoad(Long id, Supplier<Optional<ProductResponse>> loader) {
        String key = "app:product:detail:v1::" + id;
        try {
            Object cached = redisTemplate.opsForValue().get(key);
            if (NOT_FOUND_MARKER.equals(cached)) {
                return Optional.empty();
            }
            if (cached instanceof ProductResponse response) {
                return Optional.of(response);
            }
        } catch (RuntimeException ex) {
            log.warn("Redis GET lỗi, fallback DB: {}", ex.getMessage());
            return loader.get();
        }

        Optional<ProductResponse> loaded = loader.get();
        try {
            redisTemplate.opsForValue().set(key, loaded.<Object>map(r -> r).orElse(NOT_FOUND_MARKER),
                    loaded.isPresent() ? TTL : NOT_FOUND_TTL);
        } catch (RuntimeException ex) {
            log.warn("Redis SET lỗi: {}", ex.getMessage());
        }
        return loaded;
    }
}
```

Service dùng qua interface:

```java
return productDetailCache.getOrLoad(id,
                () -> productRepository.findWithCategoryById(id).map(productConverter::toResponse))
        .orElseThrow(() -> new ResourceNotFoundException(RESOURCE, "id", id));
```

## 8. Cache hai tầng (Caffeine + Redis)

Dùng khi độ trễ Redis (~1ms mỗi lần qua mạng) vẫn là đáng kể, hoặc có hot key:
- L1: Caffeine trong JVM, TTL rất ngắn (5–30s), giới hạn số phần tử.
- L2: Redis, TTL dài hơn.
- Đọc L1 → L2 → DB. Khi ghi: xoá L2, rồi **publish thông điệp invalidate** qua Redis Pub/Sub để mọi instance xoá L1.
- Pub/Sub không đảm bảo giao nhận: TTL ngắn của L1 là lưới an toàn bắt buộc.

Chỉ thêm tầng này khi metric chứng minh cần. Nó làm debug dữ liệu cũ khó hơn đáng kể.

## 9. Redis cho tính năng

Code dùng trực tiếp `RedisTemplate`/`StringRedisTemplate` chỉ nằm trong `cache/` (outbound), sau một interface. Service không import `org.springframework.data.redis`.

**Bộ đếm lượt xem (write-behind)**: `INCR` trên Redis, job định kỳ flush xuống DB.

```java
package com.example.backendservice.cache;

import java.util.Map;

public interface ViewCounterStore {
    void increment(Long productId);
    /** Lấy và reset các bộ đếm đang tích luỹ (dùng cho job flush). */
    Map<Long, Long> drain();
}
```

```java
package com.example.backendservice.cache;

import lombok.RequiredArgsConstructor;
import org.springframework.data.redis.core.StringRedisTemplate;
import org.springframework.stereotype.Component;

import java.util.HashMap;
import java.util.Map;

@Component
@RequiredArgsConstructor
public class RedisViewCounterStore implements ViewCounterStore {

    private static final String HASH_KEY = "app:product:views:pending";
    private static final String DRAIN_KEY_PREFIX = "app:product:views:draining:";

    private final StringRedisTemplate redis;

    @Override
    public void increment(Long productId) {
        redis.opsForHash().increment(HASH_KEY, productId.toString(), 1);
    }

    @Override
    public Map<Long, Long> drain() {
        if (!Boolean.TRUE.equals(redis.hasKey(HASH_KEY))) {
            return Map.of();
        }
        String drainKey = DRAIN_KEY_PREFIX + System.currentTimeMillis();
        // RENAMENX nguyên tử: lượt xem mới sẽ ghi vào hash mới, không mất dữ liệu trong lúc flush
        Boolean renamed = redis.renameIfAbsent(HASH_KEY, drainKey);
        if (!Boolean.TRUE.equals(renamed)) {
            return Map.of();   // không có gì để flush
        }
        Map<Long, Long> result = new HashMap<>();
        redis.<String, String>opsForHash().entries(drainKey)
                .forEach((k, v) -> result.put(Long.valueOf(k), Long.valueOf(v)));
        redis.delete(drainKey);
        return result;
    }
}
```

`drain()` giả định chỉ một tiến trình flush tại một thời điểm. Job flush chạy với ShedLock (concurrency-and-jobs.md) và gọi service `recordViews(Map)`; service dùng batch update cộng dồn `view_count = view_count + ?`.

**Các cấu trúc khác**

| Tính năng | Cấu trúc Redis | Ghi chú |
|---|---|---|
| Đếm người xem duy nhất (xấp xỉ) | HyperLogLog `PFADD`/`PFCOUNT` | ~12KB mỗi key, sai số ~0.81% |
| Bảng xếp hạng | Sorted Set `ZINCRBY`, `ZREVRANGE` | Top N O(log n) |
| Online/presence | Key có TTL mỗi user `SET presence:{id} 1 EX 60` + heartbeat, hoặc Sorted Set score = lastSeen | Xem realtime-websocket-chat.md |
| Rate limit | Lua script token bucket / sliding window | Xem security.md |
| Hàng đợi nhẹ / fan-out | Redis Streams (consumer group) | Chưa cần Kafka thì dùng; không thay Kafka cho event nghiệp vụ quan trọng |
| Idempotency key | `SET key value NX EX 86400` | Xem resilience-and-integration.md |

**Distributed lock**

Chỉ dùng để điều phối tài nguyên **ngoài DB** (gọi API bên thứ ba không idempotent, tạo file, đảm bảo chỉ một worker xử lý một tác vụ dài). Dữ liệu trong DB thì dùng lock DB/unique constraint/update nguyên tử.

```java
package com.example.backendservice.cache;

import java.time.Duration;
import java.util.function.Supplier;

public interface DistributedLock {
    /** Chạy action nếu lấy được lock trong waitTime; không lấy được thì ném LockAcquisitionException. */
    <T> T executeWithLock(String lockKey, Duration waitTime, Supplier<T> action);
}
```

```java
package com.example.backendservice.cache;

import com.example.backendservice.exceptions.LockAcquisitionException;
import lombok.RequiredArgsConstructor;
import org.redisson.api.RLock;
import org.redisson.api.RedissonClient;
import org.springframework.stereotype.Component;

import java.time.Duration;
import java.util.concurrent.TimeUnit;
import java.util.function.Supplier;

@Component
@RequiredArgsConstructor
public class RedissonDistributedLock implements DistributedLock {

    private final RedissonClient redissonClient;

    @Override
    public <T> T executeWithLock(String lockKey, Duration waitTime, Supplier<T> action) {
        RLock lock = redissonClient.getLock("app:lock:" + lockKey);
        boolean acquired;
        try {
            // Không truyền leaseTime -> Redisson watchdog tự gia hạn khi tiến trình còn sống
            acquired = lock.tryLock(waitTime.toMillis(), TimeUnit.MILLISECONDS);
        } catch (InterruptedException ex) {
            Thread.currentThread().interrupt();
            throw new LockAcquisitionException(lockKey);
        }
        if (!acquired) {
            throw new LockAcquisitionException(lockKey);
        }
        try {
            return action.get();
        } finally {
            if (lock.isHeldByCurrentThread()) {
                lock.unlock();
            }
        }
    }
}
```

Sự thật cần biết về lock trên Redis:
- Lock có thể "mất" khi tiến trình bị GC pause dài, mạng phân mảnh hoặc Redis failover. Hai tiến trình có thể cùng tưởng mình giữ lock.
- Việc yêu cầu **đúng tuyệt đối** thì phải có **fencing token** (số tăng dần ghi kèm, hệ thống đích từ chối token cũ) hoặc ràng buộc ở DB.
- Lock bằng `SET NX PX` tự viết phải unlock bằng Lua so khớp giá trị (chỉ xoá lock của chính mình).

## 10. Vận hành Redis

- **Tách instance** theo mục đích:
  - Cache: `maxmemory-policy allkeys-lru`, mất dữ liệu được.
  - Lock/rate limit/presence/stream: `noeviction`, cần bền hơn.
  - Dùng chung một instance thì eviction có thể xoá mất lock.
- Đặt `maxmemory`, theo dõi `evicted_keys`, `used_memory`, hit ratio (`keyspace_hits / (hits + misses)`), latency.
- Không chạy lệnh O(N) trên key lớn (`KEYS`, `HGETALL` hash triệu phần tử, `SMEMBERS` set lớn). Dùng `SCAN`/`HSCAN`.
- Dùng pipeline hoặc `MGET` khi đọc nhiều key, tránh vòng lặp mỗi key một round-trip.
- Redis Cluster: các key trong một lệnh multi-key/Lua phải cùng hash slot, nên dùng hash tag `{user:42}:a`, `{user:42}:b`.
- Timeout client ngắn (vài trăm ms). Redis chậm thì fallback, không để request treo.

## 11. Checklist

- [ ] Có số liệu chứng minh cần cache; query đã được tối ưu trước.
- [ ] Ghi rõ nguồn sự thật, TTL, cách invalidate.
- [ ] Cache Response/DTO, không cache Entity; key có phiên bản; key theo user có userId.
- [ ] TTL có jitter; evict sau commit; không cập nhật cache khi ghi mà xoá.
- [ ] Redis lỗi thì fallback về DB và có giới hạn đồng thời trên đường DB.
- [ ] Key nóng có chống stampede; id không tồn tại có chống penetration.
- [ ] Code Redis nằm trong `cache/` sau interface; service không import Redis API.
- [ ] Lock phân tán chỉ cho tài nguyên ngoài DB; biết giới hạn và cần fencing khi cần đúng tuyệt đối.