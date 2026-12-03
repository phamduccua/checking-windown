# Database Performance & Tối ưu truy vấn

## Mục lục
1. Quy trình tối ưu (đo trước, sửa sau)
2. Index
3. Đọc EXPLAIN ANALYZE
4. N+1 và chiến lược fetch
5. Projection cho query đọc
6. Phân trang: offset vs keyset
7. Ghi hàng loạt (batch insert/update)
8. Đồng thời: optimistic, pessimistic, update nguyên tử
9. Transaction: phạm vi, isolation, lỗi thường gặp
10. Connection pool (HikariCP)
11. Read replica
12. Migration an toàn (Flyway, zero-downtime)
13. Bảng rất lớn: partition, archive, denormalize
14. Checklist

---

## 1. Quy trình tối ưu

1. **Đo**: bật log SQL chậm ở DB (`log_min_duration_statement = 200ms` với PostgreSQL), dùng `pg_stat_statements` để tìm query tốn tổng thời gian nhiều nhất (không phải query chậm nhất một lần), kết hợp metric/trace của ứng dụng.
2. **Tìm nguyên nhân** bằng `EXPLAIN (ANALYZE, BUFFERS)` với tham số thật.
3. **Sửa theo thứ tự rẻ → đắt**: bỏ query thừa (N+1) → chọn ít cột hơn (projection) → index → viết lại query (keyset, bỏ `OR`, bỏ hàm trên cột) → cache → denormalize/partition → read replica.
4. **Đo lại** với cùng bộ dữ liệu. Ghi kết quả vào PR.

Dev local với vài trăm dòng không nói lên gì. Hãy test với dữ liệu cỡ production, ví dụ sinh bằng `generate_series`.

Bật trong môi trường dev để phát hiện N+1 sớm:

```yaml
# application-dev.yml
spring:
  jpa:
    properties:
      hibernate:
        generate_statistics: true
        session.events.log.LOG_QUERIES_SLOWER_THAN_MS: 100
logging:
  level:
    org.hibernate.SQL: debug
    org.hibernate.orm.jdbc.bind: trace   # xem tham số bind (chỉ dev)
```

## 2. Index

**Nguyên tắc chọn index**
- Index phục vụ **query**, không phục vụ bảng. Liệt kê các query thật (WHERE, JOIN, ORDER BY) rồi mới thiết kế.
- **Composite index theo thứ tự**: cột lọc bằng (`=`) trước, cột lọc khoảng (`>`, `<`, `BETWEEN`) hoặc `ORDER BY` sau. Index `(category_id, created_at DESC)` phục vụ `WHERE category_id = ? ORDER BY created_at DESC LIMIT 20`; index `(created_at, category_id)` thì không phục vụ tốt.
- **Quy tắc tiền tố trái**: index `(a, b, c)` dùng được cho `a`, `a+b`, `a+b+c`, nhưng không dùng được cho `b` hay `c` đứng một mình.
- **Covering index** (`INCLUDE`): thêm cột SELECT vào index để có index-only scan.
- **Partial index**: chỉ index phần dữ liệu hay truy vấn, ví dụ `WHERE status = 'ACTIVE'` hay `WHERE deleted_at IS NULL`.
- **Foreign key phải có index** ở phía con (PostgreSQL không tự tạo). Thiếu index này thì JOIN chậm và `DELETE` bảng cha quét toàn bảng con.
- Cột độ chọn lọc thấp (boolean, enum 3 giá trị) đứng một mình thường vô dụng; hãy ghép vào composite hoặc dùng partial index.
- Mỗi index làm chậm ghi và tốn RAM. Định kỳ xoá index không dùng (`pg_stat_user_indexes.idx_scan = 0`).

**Những thứ làm index vô hiệu**
- Hàm trên cột: `WHERE LOWER(email) = ?` → cần expression index `CREATE INDEX ... ON users (LOWER(email))`.
- `LIKE '%abc%'` (wildcard đầu) → dùng `pg_trgm` + GIN index, hoặc search engine.
- Ép kiểu ngầm (so sánh `varchar` với số).
- `OR` giữa các cột khác nhau → tách thành `UNION ALL` hoặc để planner dùng BitmapOr.
- `OFFSET` lớn: index vẫn phải đọc qua toàn bộ các dòng bị bỏ.

Ví dụ migration cho module Product:

```sql
-- V2__product_indexes.sql
CREATE INDEX idx_products_category_created ON products (category_id, created_at DESC, id DESC);
CREATE INDEX idx_products_active_price ON products (price) WHERE status = 'ACTIVE';
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE INDEX idx_products_name_trgm ON products USING gin (name gin_trgm_ops);
```

Khai báo index trong entity chỉ để làm tài liệu. **Nguồn sự thật là migration**, không dùng `ddl-auto: update`:

```java
@Table(name = "products", indexes = {
        @Index(name = "idx_products_category_created", columnList = "category_id, created_at DESC, id DESC")
})
```

## 3. Đọc EXPLAIN ANALYZE

```sql
EXPLAIN (ANALYZE, BUFFERS)
SELECT id, name, price FROM products
WHERE category_id = 12 ORDER BY created_at DESC, id DESC LIMIT 20;
```

Cần nhìn vào:
- **Seq Scan** trên bảng lớn trong khi chỉ lấy ít dòng → thiếu index hoặc index không dùng được.
- **rows ước lượng vs thực tế** lệch hàng chục lần → thống kê cũ (`ANALYZE products;`) hoặc dữ liệu lệch; planner sẽ chọn sai plan.
- **Sort** với `Sort Method: external merge Disk` → sort tràn ra đĩa; cần index theo `ORDER BY` hoặc tăng `work_mem`.
- **Nested Loop** với vòng ngoài hàng nghìn lần → thiếu index ở cột JOIN phía trong.
- **Buffers: shared read** lớn → đọc đĩa nhiều; `shared hit` là đọc từ cache.
- **Heap Fetches** cao trong Index Only Scan → cần `VACUUM` (visibility map cũ).

## 4. N+1 và chiến lược fetch

**Mặc định**: mọi `@ManyToOne`/`@OneToOne` khai báo `fetch = LAZY` (mặc định JPA là EAGER, rất nguy hiểm). `@OneToMany` mặc định đã LAZY. Sau đó **chủ động** lấy quan hệ theo từng use case:

| Cách | Khi dùng | Lưu ý |
|---|---|---|
| `@EntityGraph(attributePaths = ...)` | Lấy quan hệ `ToOne` kèm entity, có phân trang | Gọn, dùng được với derived query và Specification |
| `JOIN FETCH` trong `@Query` | Query tuỳ biến | Với phân trang cần `countQuery` riêng |
| Fetch collection (`ToMany`) + phân trang | **Tránh** | Hibernate cảnh báo HHH90003004 và phân trang **trong bộ nhớ**. Làm 2 bước: query id theo trang → query entity + collection theo danh sách id |
| `@BatchSize(size = 50)` / `hibernate.default_batch_fetch_size: 50` | Lưới an toàn khi phải lazy load | Đổi N+1 thành N/50+1; không thay thế fetch chủ động |
| Projection | Màn hình chỉ đọc | Nhanh nhất, xem mục 5 |

Phân trang có collection, 2 bước:

```java
// repository
@Query("SELECT o.id FROM Order o WHERE o.customerId = :customerId")
Page<Long> findIdsByCustomerId(@Param("customerId") Long customerId, Pageable pageable);

@EntityGraph(attributePaths = {"items", "items.product"})
@Query("SELECT o FROM Order o WHERE o.id IN :ids")
List<Order> findAllWithItemsByIdIn(@Param("ids") Collection<Long> ids);
```

Service lấy trang id, rồi lấy entity theo id và **sắp xếp lại theo thứ tự id của trang** (vì `IN` không giữ thứ tự).

Không dùng `MultipleBagFetchException` workaround bằng cách đổi `List` thành `Set` rồi fetch 2 collection cùng lúc: kết quả là tích Descartes. Hãy fetch từng collection trong query riêng.

## 5. Projection cho query đọc

Entity mang theo dirty checking, snapshot và lazy proxy. Màn hình danh sách chỉ đọc thì dùng projection để select đúng cột:

```java
package com.example.backendservice.repository.projection;

import java.math.BigDecimal;
import java.time.LocalDateTime;

public interface ProductSummaryView {
    Long getId();
    String getName();
    BigDecimal getPrice();
    String getCategoryName();
    LocalDateTime getCreatedAt();
}
```

```java
// trong ProductRepository
@Query("""
        SELECT p.id AS id, p.name AS name, p.price AS price,
               c.name AS categoryName, p.createdAt AS createdAt
        FROM Product p JOIN p.category c
        WHERE c.id = :categoryId AND p.status = com.example.backendservice.entity.enums.ProductStatus.ACTIVE
        """)
Page<ProductSummaryView> findSummariesByCategory(@Param("categoryId") Long categoryId, Pageable pageable);
```

Converter map projection → response **bằng tay** trong `ProductConverter`. Source của projection là JDK proxy, ModelMapper tra TypeMap theo class runtime nên không ổn định. Đây là ngoại lệ có chủ đích:

```java
public ProductSummaryResponse toSummaryResponse(ProductSummaryView view) {
    ProductSummaryResponse response = new ProductSummaryResponse();
    response.setId(view.getId());
    response.setName(view.getName());
    response.setPrice(view.getPrice());
    response.setCategoryName(view.getCategoryName());
    response.setCreatedAt(view.getCreatedAt());
    return response;
}
```

Service query đọc nặng nên chạy `@Transactional(readOnly = true)`: Hibernate bỏ dirty checking, và routing replica (mục 11) dựa vào cờ này.

## 6. Phân trang: offset vs keyset

`OFFSET 100000 LIMIT 20` buộc DB đọc rồi bỏ 100.000 dòng; trang càng sâu càng chậm, và dữ liệu mới chèn vào làm lặp/mất dòng. `COUNT(*)` trên bảng lớn cũng đắt.

| | Offset (`PageResponse`) | Keyset / cursor (`CursorResponse`) |
|---|---|---|
| Nhảy tới trang N | Có | Không |
| Hiệu năng trang sâu | Giảm tuyến tính | Hằng số (dùng index) |
| Ổn định khi có dữ liệu mới | Lặp/mất dòng | Ổn định |
| Dùng cho | Admin, bảng nhỏ | Feed, chat, lịch sử, API công khai, export |

Keyset cần sắp xếp theo **cột duy nhất** hoặc tổ hợp duy nhất `(created_at, id)`, và index khớp với thứ tự đó.

```java
package com.example.backendservice.model.response;

import lombok.AllArgsConstructor;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.util.List;

@Getter
@Setter
@NoArgsConstructor
@AllArgsConstructor
public class CursorResponse<T> {
    private List<T> content;
    private String nextCursor;   // null = hết dữ liệu
    private boolean hasNext;
}
```

```java
// ProductRepository — lấy limit + 1 dòng để biết còn trang sau không
@EntityGraph(attributePaths = "category")
@Query("""
        SELECT p FROM Product p
        WHERE p.category.id = :categoryId
          AND (p.createdAt < :createdAt OR (p.createdAt = :createdAt AND p.id < :id))
        ORDER BY p.createdAt DESC, p.id DESC
        """)
List<Product> findNextPage(@Param("categoryId") Long categoryId,
                           @Param("createdAt") LocalDateTime createdAt,
                           @Param("id") Long id,
                           Limit limit);

@EntityGraph(attributePaths = "category")
@Query("SELECT p FROM Product p WHERE p.category.id = :categoryId ORDER BY p.createdAt DESC, p.id DESC")
List<Product> findFirstPage(@Param("categoryId") Long categoryId, Limit limit);
```

(`org.springframework.data.domain.Limit`, có từ Spring Data 3.2. Spring Data còn có API `Window`/`ScrollPosition.keyset()` tương đương.)

Mã hoá cursor là việc chuyển đổi, nên đặt trong `converts/`. Cursor phải **opaque** để client không tự chế:

```java
package com.example.backendservice.converts;

import com.example.backendservice.exceptions.BadRequestException;
import org.springframework.stereotype.Component;

import java.nio.charset.StandardCharsets;
import java.time.LocalDateTime;
import java.util.Base64;

@Component
public class CursorCodec {

    public record Position(LocalDateTime createdAt, Long id) {
    }

    public String encode(LocalDateTime createdAt, Long id) {
        String raw = createdAt + "|" + id;
        return Base64.getUrlEncoder().withoutPadding().encodeToString(raw.getBytes(StandardCharsets.UTF_8));
    }

    public Position decode(String cursor) {
        try {
            String raw = new String(Base64.getUrlDecoder().decode(cursor), StandardCharsets.UTF_8);
            String[] parts = raw.split("\\|", 2);
            return new Position(LocalDateTime.parse(parts[0]), Long.parseLong(parts[1]));
        } catch (RuntimeException ex) {
            throw new BadRequestException("Cursor không hợp lệ");
        }
    }
}
```

Service:

```java
@Override
public CursorResponse<ProductResponse> listByCategory(Long categoryId, String cursor, int size) {
    Limit limit = Limit.of(size + 1);
    List<Product> rows = (cursor == null)
            ? productRepository.findFirstPage(categoryId, limit)
            : findAfter(categoryId, cursorCodec.decode(cursor), limit);

    boolean hasNext = rows.size() > size;
    List<Product> pageRows = hasNext ? rows.subList(0, size) : rows;
    Product last = pageRows.isEmpty() ? null : pageRows.get(pageRows.size() - 1);
    String nextCursor = hasNext ? cursorCodec.encode(last.getCreatedAt(), last.getId()) : null;

    return new CursorResponse<>(pageRows.stream().map(productConverter::toResponse).toList(), nextCursor, hasNext);
}

private List<Product> findAfter(Long categoryId, CursorCodec.Position pos, Limit limit) {
    return productRepository.findNextPage(categoryId, pos.createdAt(), pos.id(), limit);
}
```

Nếu vẫn cần tổng số bản ghi cho UI, hãy ước lượng (`pg_class.reltuples`) hoặc cache count có TTL, thay vì `COUNT(*)` mỗi request.

## 7. Ghi hàng loạt

**`GenerationType.IDENTITY` tắt JDBC batch insert của Hibernate** (Hibernate phải chạy từng câu INSERT để lấy id). Bảng cần ghi hàng loạt nên dùng SEQUENCE với `allocationSize` khớp `INCREMENT BY` của sequence:

```java
@Id
@GeneratedValue(strategy = GenerationType.SEQUENCE, generator = "order_item_seq")
@SequenceGenerator(name = "order_item_seq", sequenceName = "order_item_seq", allocationSize = 50)
private Long id;
```

```sql
CREATE SEQUENCE order_item_seq INCREMENT BY 50;
```

```yaml
spring:
  jpa:
    properties:
      hibernate:
        jdbc.batch_size: 50
        order_inserts: true
        order_updates: true
        jdbc.batch_versioned_data: true
```

Với lô lớn qua JPA, flush + clear định kỳ để persistence context không phình:

```java
// trong ServiceImpl, @Transactional
for (int i = 0; i < items.size(); i++) {
    orderItemRepository.save(items.get(i));
    if ((i + 1) % 50 == 0) {
        orderItemRepository.flushAndClear();   // method trong custom fragment gọi entityManager.flush()/clear()
    }
}
```

Import hàng trăm nghìn dòng trở lên: bỏ JPA, dùng JdbcTemplate batch trong fragment repository (hoặc `COPY` của PostgreSQL). Nên chia transaction theo lô (ví dụ mỗi lô 5.000 dòng) để không giữ lock quá lâu.

```java
package com.example.backendservice.repository.custom;

import com.example.backendservice.entity.Product;

import java.util.List;

public interface ProductRepositoryCustom {
    int[][] batchUpdatePrices(List<Product> products);
}
```

```java
package com.example.backendservice.repository.custom;

import com.example.backendservice.entity.Product;
import lombok.RequiredArgsConstructor;
import org.springframework.jdbc.core.JdbcTemplate;

import java.util.List;

// Tên class phải là <tên interface fragment> + "Impl" để Spring Data tự ghép
@RequiredArgsConstructor
public class ProductRepositoryCustomImpl implements ProductRepositoryCustom {

    private final JdbcTemplate jdbcTemplate;

    @Override
    public int[][] batchUpdatePrices(List<Product> products) {
        return jdbcTemplate.batchUpdate(
                "UPDATE products SET price = ?, updated_at = now() WHERE id = ?",
                products, 500,
                (ps, p) -> {
                    ps.setBigDecimal(1, p.getPrice());
                    ps.setLong(2, p.getId());
                });
    }
}
```

`ProductRepository extends JpaRepository<Product, Long>, ProductRepositoryCustom`. Với PostgreSQL, thêm `reWriteBatchedInserts=true` vào JDBC URL để driver gộp batch insert.

**Bulk update/delete** (`@Modifying @Query`) bỏ qua persistence context, `@Version` và entity listener. Dùng `clearAutomatically = true`, và nhớ rằng cache/event sẽ không tự chạy theo.

## 8. Đồng thời

Chọn theo xác suất xung đột và chi phí khi thua:

| Kỹ thuật | Khi dùng |
|---|---|
| **Update nguyên tử** `UPDATE ... SET stock = stock - :q WHERE id = :id AND stock >= :q` | Bộ đếm, tồn kho, số dư: một câu lệnh, không race, nhanh nhất |
| **Optimistic lock** `@Version` | Xung đột hiếm (sửa hồ sơ, cập nhật đơn), chấp nhận báo lỗi 409 để client tải lại |
| **Pessimistic lock** `SELECT ... FOR UPDATE` | Xung đột thường xuyên, phải đọc-xử lý-ghi nhiều bước trong một transaction ngắn |
| `FOR UPDATE SKIP LOCKED` | Hàng đợi công việc trong DB (outbox relay, job worker nhiều instance) |
| Distributed lock (Redis) | Điều phối thứ **không nằm trong một DB**, xem caching.md. Không dùng thay lock DB cho dữ liệu DB |
| Unique constraint | Chống trùng (đăng ký email, idempotency key): luôn là hàng rào cuối cùng |

Optimistic:

```java
// Entity
@Version
private Long version;
```

Handler cho `ObjectOptimisticLockingFailureException` trả 409 (xem exception-handling.md). Client gửi kèm `version` trong `UpdateXRequest`, service so khớp trước khi sửa để phát hiện client đang giữ bản cũ:

```java
if (!product.getVersion().equals(request.getVersion())) {
    throw new ConcurrentUpdateException("Sản phẩm đã được người khác cập nhật, vui lòng tải lại");
}
```

Pessimistic, luôn đặt timeout để không treo:

```java
@Lock(LockModeType.PESSIMISTIC_WRITE)
@QueryHints(@QueryHint(name = "jakarta.persistence.lock.timeout", value = "3000"))
@Query("SELECT w FROM Wallet w WHERE w.id = :id")
Optional<Wallet> findByIdForUpdate(@Param("id") Long id);
```

**Deadlock**: khi khoá nhiều dòng (chuyển tiền A→B và B→A cùng lúc), luôn khoá theo thứ tự cố định (id nhỏ trước). PostgreSQL phát hiện deadlock và huỷ một transaction; bắt lỗi này ở tầng retry (`@Retryable` cho `CannotAcquireLockException`/`PessimisticLockingFailureException`), đặt ở **method service ngoài cùng**, bên ngoài transaction.

## 9. Transaction

- **Ngắn**: không gọi HTTP, không gửi mail, không publish broker đồng bộ, không sleep trong transaction. Connection bị giữ suốt thời gian đó, pool cạn rất nhanh.
- **Self-invocation**: gọi method `@Transactional` từ method khác trong **cùng class** thì annotation không có tác dụng (proxy bị bỏ qua). Hãy tách sang bean khác.
- `@Transactional` mặc định chỉ rollback với unchecked exception. `AppException` là `RuntimeException` nên rollback đúng.
- `REQUIRES_NEW` chỉ dùng cho việc cần ghi độc lập (audit log thất bại vẫn phải lưu), và nó chiếm thêm một connection.
- Isolation mặc định của PostgreSQL là READ COMMITTED. Chỉ nâng lên `REPEATABLE_READ`/`SERIALIZABLE` khi có lý do, và khi đó phải retry được lỗi serialization.
- Hành động sau commit (gửi realtime, xoá cache): `@TransactionalEventListener(phase = AFTER_COMMIT)`.

## 10. Connection pool (HikariCP)

Pool lớn **không** làm DB nhanh hơn; quá nhiều kết nối đồng thời làm DB chậm vì context switch và tranh chấp lock.

```yaml
spring:
  datasource:
    hikari:
      maximum-pool-size: 20          # điểm khởi đầu ~ (số core DB × 2) chia cho số instance app; đo rồi chỉnh
      minimum-idle: 20               # pool cố định, tránh tạo kết nối lúc tải tăng
      connection-timeout: 3000       # chờ lấy connection tối đa 3s rồi báo lỗi thay vì treo request
      max-lifetime: 1800000          # nhỏ hơn timeout của DB/proxy/firewall
      leak-detection-threshold: 20000
```

- Tổng kết nối = `maximum-pool-size × số instance`, phải nhỏ hơn `max_connections` của DB (trừ phần cho migration/admin). Nhiều instance thì đặt PgBouncer (transaction pooling) ở giữa.
- **Virtual threads không tăng throughput DB**: pool vẫn là nút cổ chai. Thêm `@ConcurrencyLimit` hoặc bulkhead để hàng nghìn virtual thread không cùng xếp hàng chờ connection.
- Theo dõi `hikaricp_connections_pending` và `hikaricp_connections_acquire_seconds`: pending tăng liên tục nghĩa là transaction quá dài hoặc pool quá nhỏ.
- Boot 4.1 có tuỳ chọn lazy JDBC connection (chỉ lấy connection khi thực sự chạy câu lệnh đầu tiên). Nên bật khi service có nhiều transaction bắt đầu bằng logic không đụng DB.

## 11. Read replica

Chuyển query `readOnly` sang replica bằng routing datasource:

```java
package com.example.backendservice.config;

import org.springframework.jdbc.datasource.lookup.AbstractRoutingDataSource;
import org.springframework.transaction.support.TransactionSynchronizationManager;

public class ReadWriteRoutingDataSource extends AbstractRoutingDataSource {

    public enum Route { PRIMARY, REPLICA }

    @Override
    protected Object determineCurrentLookupKey() {
        return TransactionSynchronizationManager.isCurrentTransactionReadOnly() ? Route.REPLICA : Route.PRIMARY;
    }
}
```

```java
package com.example.backendservice.config;

import com.zaxxer.hikari.HikariDataSource;
import org.springframework.boot.context.properties.ConfigurationProperties;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;
import org.springframework.context.annotation.Primary;
import org.springframework.jdbc.datasource.LazyConnectionDataSourceProxy;

import javax.sql.DataSource;
import java.util.Map;

@Configuration
public class DataSourceRoutingConfig {

    @Bean
    @ConfigurationProperties("app.datasource.primary.hikari")
    public HikariDataSource primaryDataSource() {
        return new HikariDataSource();
    }

    @Bean
    @ConfigurationProperties("app.datasource.replica.hikari")
    public HikariDataSource replicaDataSource() {
        return new HikariDataSource();
    }

    @Bean
    @Primary
    public DataSource dataSource() {
        ReadWriteRoutingDataSource routing = new ReadWriteRoutingDataSource();
        routing.setTargetDataSources(Map.of(
                ReadWriteRoutingDataSource.Route.PRIMARY, primaryDataSource(),
                ReadWriteRoutingDataSource.Route.REPLICA, replicaDataSource()));
        routing.setDefaultTargetDataSource(primaryDataSource());
        routing.afterPropertiesSet();
        // Lazy proxy: chỉ lấy connection thật khi chạy câu lệnh đầu tiên, lúc đó cờ readOnly đã được set
        return new LazyConnectionDataSourceProxy(routing);
    }
}
```

**Replication lag**: người dùng vừa ghi xong rồi đọc lại có thể không thấy dữ liệu mới. Luồng "ghi xong đọc ngay" (trả về sau khi tạo, trang chi tiết sau khi sửa) phải đọc từ primary, tức là chạy trong transaction không readOnly. Không route query cần dữ liệu tức thời (kiểm tra số dư, tồn kho) sang replica.

## 12. Migration an toàn

- Dùng **Flyway** (Boot 4 cần starter `spring-boot-starter-flyway`), `ddl-auto: validate`. Migration đã chạy thì không bao giờ sửa, chỉ thêm file mới.
- **Expand → migrate → contract** cho thay đổi phá vỡ, triển khai qua nhiều bản release:
  1. Thêm cột mới (nullable) và code ghi cả hai cột.
  2. Backfill theo lô nhỏ.
  3. Code đọc cột mới.
  4. Release sau mới xoá cột cũ.
- PostgreSQL:
  - `CREATE INDEX CONCURRENTLY` để không khoá ghi. Lệnh này không chạy được trong transaction, nên phải đặt ở file migration riêng và cấu hình Flyway cho phép chạy ngoài transaction cho file đó.
  - Thêm cột `NOT NULL DEFAULT <hằng số>` là nhanh từ PG 11. Thêm FK/CHECK trên bảng lớn thì dùng `NOT VALID` rồi `VALIDATE CONSTRAINT` ở bước sau.
  - Đặt `SET lock_timeout = '5s'` ở đầu migration để migration không treo cả hệ thống khi chờ lock.
- Backfill hàng triệu dòng: không làm trong một câu UPDATE. Hãy chạy job theo lô `WHERE id BETWEEN ...` có nghỉ giữa các lô.

## 13. Bảng rất lớn

- **Partition** theo thời gian (log, event, tin nhắn, đơn hàng cũ): `PARTITION BY RANGE (created_at)`, tạo partition trước bằng `pg_partman` hoặc job. Xoá dữ liệu cũ bằng `DROP` partition thay vì `DELETE`.
- **Archive**: chuyển dữ liệu nguội sang bảng/kho lưu trữ khác.
- **Denormalize có chủ đích**: lưu sẵn `comment_count`, `last_message_at` và cập nhật bằng update nguyên tử hoặc event, thay vì `COUNT`/`MAX` mỗi lần đọc. Ghi rõ nguồn sự thật và cách đồng bộ lại khi lệch.
- **Tìm kiếm full-text phức tạp** (gợi ý, sai chính tả, xếp hạng): đồng bộ sang Elasticsearch/OpenSearch qua event/CDC; DB vẫn là nguồn sự thật.
- **Soft delete** (`deleted_at`) làm mọi query phải lọc thêm: cần partial index `WHERE deleted_at IS NULL`, hoặc cân nhắc bảng lưu trữ riêng.

## 14. Checklist

- [ ] Mỗi query mới đã được chạy `EXPLAIN ANALYZE` với dữ liệu cỡ thật.
- [ ] Mọi FK phía con có index; composite index đúng thứ tự (bằng → khoảng/sort).
- [ ] Không N+1: bật SQL log khi dev, dùng `@EntityGraph`/projection.
- [ ] Không fetch collection kèm phân trang trong một query.
- [ ] Feed/chat/bảng lớn dùng keyset; không `COUNT(*)` bảng lớn mỗi request.
- [ ] Ghi hàng loạt dùng SEQUENCE + batch_size, hoặc JdbcTemplate batch.
- [ ] Cập nhật đồng thời: update nguyên tử, `@Version`, hoặc lock có timeout.
- [ ] Transaction ngắn, không gọi mạng; pool size tính theo số instance.
- [ ] Migration không khoá bảng lớn; thay đổi phá vỡ theo expand-contract.