# Testing

## Mục lục
1. Test cái gì, ở tầng nào
2. Unit test service
3. Slice test controller
4. Test repository & query với Testcontainers
5. Integration test luồng đầy đủ
6. Test bất đồng bộ, messaging, WebSocket
7. ArchUnit: ép kiến trúc bằng test
8. Dữ liệu test & tránh test rung
9. Ngoài JUnit
10. Checklist

---

## 1. Test cái gì, ở tầng nào

| Tầng | Công cụ | Kiểm tra | Tỷ trọng |
|---|---|---|---|
| Unit (service) | JUnit 5 + Mockito | Quy tắc nghiệp vụ, nhánh lỗi, tính toán | Nhiều nhất |
| Slice controller | `@WebMvcTest` + `RestTestClient`/`MockMvcTester` | Validation, mã HTTP, định dạng `ApiResponse`, phân quyền | Nhiều |
| Repository | `@DataJpaTest` + Testcontainers | Query thật, index, ràng buộc, projection | Vừa |
| Integration | `@SpringBootTest` + Testcontainers | Luồng xuyên tầng, transaction, event, cache | Ít nhưng cho luồng quan trọng |
| Kiến trúc | ArchUnit | Ranh giới layer | Một bộ, chạy luôn |

Ưu tiên test **hành vi nghiệp vụ** ("đặt hàng khi hết tồn kho thì báo lỗi và không trừ kho"), không test cách cài đặt ("service gọi repository.save đúng một lần"). Test bám vào cách cài đặt sẽ vỡ mỗi lần refactor mà chẳng bắt được lỗi thật.

Đừng chạy theo con số coverage. Hãy đảm bảo: mọi nhánh nghiệp vụ có điều kiện, mọi luồng tiền bạc, và mọi lỗi từng xảy ra ở production đều có test.

## 2. Unit test service

```java
package com.example.backendservice.service.impl;

import com.example.backendservice.exceptions.DuplicateResourceException;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.extension.ExtendWith;
import org.mockito.InjectMocks;
import org.mockito.Mock;
import org.mockito.junit.jupiter.MockitoExtension;

import static org.assertj.core.api.Assertions.assertThatThrownBy;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.BDDMockito.given;
import static org.mockito.Mockito.never;
import static org.mockito.Mockito.verify;

@ExtendWith(MockitoExtension.class)
class ProductServiceImplTest {

    @Mock ProductRepository productRepository;
    @Mock CategoryRepository categoryRepository;
    @Mock ProductConverter productConverter;
    @Mock PageConverter pageConverter;

    @InjectMocks ProductServiceImpl productService;

    @Test
    void khong_tao_san_pham_khi_sku_da_ton_tai() {
        CreateProductRequest request = ProductTestData.createRequest("SKU-001");
        given(productRepository.existsBySku("SKU-001")).willReturn(true);

        assertThatThrownBy(() -> productService.create(request))
                .isInstanceOf(DuplicateResourceException.class)
                .hasMessageContaining("SKU-001");

        verify(productRepository, never()).save(any());
    }
}
```

- Mock **cộng tác viên trực tiếp** (repository, converter, client), không mock kiểu dữ liệu.
- Mỗi test một hành vi; tên test mô tả hành vi bằng ngôn ngữ nghiệp vụ.
- Không mock `ModelMapper` bằng mock trả `null` rồi assert `null` — hãy mock converter ở mức ý nghĩa.
- Kiểm tra cả **tác dụng phụ không xảy ra** (`never()`), đó thường là phần quan trọng nhất của nhánh lỗi.

## 3. Slice test controller

```java
package com.example.backendservice.controller;

import org.junit.jupiter.api.Test;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.boot.test.autoconfigure.web.servlet.WebMvcTest;
import org.springframework.http.MediaType;
import org.springframework.test.context.bean.override.mockito.MockitoBean;
import org.springframework.test.web.servlet.MockMvc;

import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.post;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.jsonPath;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.status;

@WebMvcTest(ProductController.class)
class ProductControllerTest {

    @Autowired MockMvc mockMvc;

    @MockitoBean ProductService productService;   // @MockBean cũ đã bị thay bằng @MockitoBean

    @Test
    void tra_400_va_liet_ke_loi_khi_thieu_truong_bat_buoc() throws Exception {
        mockMvc.perform(post("/api/v1/products")
                        .contentType(MediaType.APPLICATION_JSON)
                        .content("""
                                {"name": "", "sku": "abc", "price": -1, "stock": -5, "categoryId": 0}
                                """))
                .andExpect(status().isBadRequest())
                .andExpect(jsonPath("$.success").value(false))
                .andExpect(jsonPath("$.data.name").exists())
                .andExpect(jsonPath("$.data.sku").exists())
                .andExpect(jsonPath("$.data.price").exists());
    }
}
```

Slice này kiểm tra đúng thứ controller chịu trách nhiệm: binding, validation, status, hình dạng `ApiResponse`. Nhớ import cả `GlobalExceptionHandler` (thường được `@WebMvcTest` nạp sẵn nhờ `@RestControllerAdvice`) và cấu hình security nếu endpoint yêu cầu đăng nhập (`@WithMockUser` hoặc `SecurityMockMvcRequestPostProcessors.jwt()`).

Spring Framework 7 có `RestTestClient` dùng chung API cho unit, slice và end-to-end; dự án mới nên dùng nó cho nhất quán.

## 4. Test repository & query với Testcontainers

H2 **không phải PostgreSQL**: khác kiểu dữ liệu, khác hành vi index, không có `FOR UPDATE SKIP LOCKED`, không có JSONB. Query chạy ở H2 rồi hỏng ở production là chuyện thường. Hãy test trên chính DB của production.

```java
package com.example.backendservice.repository;

import org.junit.jupiter.api.Test;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.boot.test.autoconfigure.jdbc.AutoConfigureTestDatabase;
import org.springframework.boot.test.autoconfigure.orm.jpa.DataJpaTest;
import org.springframework.boot.testcontainers.service.connection.ServiceConnection;
import org.testcontainers.containers.PostgreSQLContainer;
import org.testcontainers.junit.jupiter.Container;
import org.testcontainers.junit.jupiter.Testcontainers;

import static org.assertj.core.api.Assertions.assertThat;

@Testcontainers
@DataJpaTest
@AutoConfigureTestDatabase(replace = AutoConfigureTestDatabase.Replace.NONE)
class ProductRepositoryTest {

    @Container
    @ServiceConnection   // tự cấu hình datasource, không cần @DynamicPropertySource
    static final PostgreSQLContainer<?> POSTGRES = new PostgreSQLContainer<>("postgres:16-alpine");

    @Autowired ProductRepository productRepository;

    @Test
    void decrease_stock_khong_cho_ton_kho_am() {
        Product product = productRepository.save(ProductTestData.product("SKU-1", 5));

        assertThat(productRepository.decreaseStock(product.getId(), 10)).isZero();
        assertThat(productRepository.decreaseStock(product.getId(), 5)).isEqualTo(1);
    }
}
```

Nên test ở tầng này: query native/JPQL phức tạp, keyset pagination, `FOR UPDATE SKIP LOCKED`, ràng buộc unique, projection, và **số lượng query** (dùng `hibernate.generate_statistics` hoặc thư viện đếm query) để chống N+1 quay lại.

Chạy Flyway trong test để migration cũng được kiểm chứng. Tái sử dụng container (`withReuse(true)` + `testcontainers.reuse.enable=true`) để test nhanh hơn ở máy dev.

## 5. Integration test luồng đầy đủ

```java
@SpringBootTest(webEnvironment = SpringBootTest.WebEnvironment.RANDOM_PORT)
@Testcontainers
class OrderFlowIntegrationTest {

    @Container @ServiceConnection
    static final PostgreSQLContainer<?> POSTGRES = new PostgreSQLContainer<>("postgres:16-alpine");

    @Container @ServiceConnection
    static final GenericContainer<?> REDIS = new GenericContainer<>("redis:7-alpine").withExposedPorts(6379);

    @Container @ServiceConnection
    static final KafkaContainer KAFKA = new KafkaContainer("apache/kafka:3.8.0");

    // ... test đặt hàng: gọi API -> kiểm tra DB -> kiểm tra outbox -> kiểm tra event lên Kafka
}
```

Số lượng test loại này nên ít nhưng bao được luồng sống còn (đăng ký/đăng nhập, đặt hàng, thanh toán). Dùng **một** lớp cấu hình container dùng chung để Spring context được cache giữa các test, tránh khởi động lại liên tục.

## 6. Test bất đồng bộ, messaging, WebSocket

- Không dùng `Thread.sleep`. Dùng **Awaitility**:

```java
await().atMost(Duration.ofSeconds(5))
        .untilAsserted(() -> assertThat(outboxEventRepository.count()).isZero());
```

- **Consumer**: gửi message vào topic Testcontainers Kafka, chờ tác động trong DB. Kiểm tra cả trường hợp **gửi trùng** (cùng `eventId` hai lần → chỉ một tác động).
- **Outbox**: kiểm tra event được ghi trong cùng transaction (rollback nghiệp vụ thì outbox cũng rỗng).
- **WebSocket**: `WebSocketStompClient` kết nối tới `ws://localhost:{port}/ws`, kiểm tra CONNECT không token bị từ chối, SUBSCRIBE không có quyền bị từ chối, gửi tin thì bên kia nhận được.
- **Scheduled job**: gọi thẳng method của service trong test; đừng chờ cron chạy.

## 7. ArchUnit: ép kiến trúc bằng test

Quy tắc kiến trúc chỉ tồn tại nếu có thứ kiểm tra nó. Thêm một lớp test chạy trong CI:

```java
package com.example.backendservice.architecture;

import com.tngtech.archunit.core.importer.ImportOption;
import com.tngtech.archunit.junit.AnalyzeClasses;
import com.tngtech.archunit.junit.ArchTest;
import com.tngtech.archunit.lang.ArchRule;

import static com.tngtech.archunit.lang.syntax.ArchRuleDefinition.classes;
import static com.tngtech.archunit.lang.syntax.ArchRuleDefinition.noFields;
import static com.tngtech.archunit.lang.syntax.ArchRuleDefinition.noClasses;
import static com.tngtech.archunit.library.Architectures.layeredArchitecture;

@AnalyzeClasses(packages = "com.example.backendservice",
        importOptions = ImportOption.DoNotIncludeTests.class)
class ArchitectureTest {

    @ArchTest
    static final ArchRule layer_phu_thuoc_dung_huong = layeredArchitecture().consideringOnlyDependenciesInLayer()
            .layer("Inbound").definedBy("..controller..", "..websocket.handler..", "..messaging.consumer..", "..job..")
            .layer("Service").definedBy("..service..")
            .layer("Persistence").definedBy("..repository..")
            .layer("Converts").definedBy("..converts..")
            .whereLayer("Inbound").mayNotBeAccessedByAnyLayer()
            .whereLayer("Persistence").mayOnlyBeAccessedByLayers("Service")
            .whereLayer("Converts").mayOnlyBeAccessedByLayers("Service");

    @ArchTest
    static final ArchRule controller_khong_dung_repository = noClasses()
            .that().resideInAPackage("..controller..")
            .should().dependOnClassesThat().resideInAnyPackage("..repository..", "..entity..", "org.modelmapper..");

    @ArchTest
    static final ArchRule service_khong_biet_http = noClasses()
            .that().resideInAPackage("..service..")
            .should().dependOnClassesThat().resideInAnyPackage(
                    "org.springframework.web..", "jakarta.servlet..",
                    "org.springframework.kafka..", "org.springframework.data.redis..",
                    "org.springframework.messaging.simp..");

    @ArchTest
    static final ArchRule service_impl_phai_co_interface = classes()
            .that().resideInAPackage("..service.impl..").and().haveSimpleNameEndingWith("ServiceImpl")
            .should().implement(com.tngtech.archunit.base.DescribedPredicate.describe(
                    "một interface trong ..service..",
                    javaClass -> javaClass.getPackageName().contains(".service")));

    @ArchTest
    static final ArchRule request_nam_dung_cho = classes()
            .that().haveSimpleNameEndingWith("Request")
            .should().resideInAPackage("..model.requests..");

    @ArchTest
    static final ArchRule khong_dung_field_injection = noFields()
            .should().beAnnotatedWith("org.springframework.beans.factory.annotation.Autowired");

    @ArchTest
    static final ArchRule khong_nem_runtime_exception_tran = noClasses()
            .that().resideInAPackage("..service..")
            .should().callConstructor(RuntimeException.class);
}
```

Script `scripts/check_architecture.py` của skill này dùng để kiểm tra nhanh trước khi commit; ArchUnit là bản chính thức chạy trong CI của dự án.

## 8. Dữ liệu test & tránh test rung

- **Test data builder** (`ProductTestData.product("SKU-1", 5)`) thay vì tạo object dài dòng trong mỗi test; mặc định hợp lệ, test chỉ đặt thứ nó quan tâm.
- Mỗi test **tự chuẩn bị dữ liệu của mình** và không phụ thuộc thứ tự chạy. `@DataJpaTest` rollback mặc định; `@SpringBootTest` thì dọn dẹp tường minh.
- **Thời gian**: inject `Clock` vào service thay vì `Instant.now()` rải rác, để test cố định được thời gian.
- **Ngẫu nhiên**: inject nguồn sinh (id, token) qua interface để test tiên đoán được.
- Test rung (flaky) phải được sửa hoặc xoá ngay; một test rung làm cả đội mất niềm tin vào CI.

## 9. Ngoài JUnit

- **Contract testing** (Spring Cloud Contract, Pact) khi nhiều service/team phụ thuộc API của nhau.
- **Load test** (k6, Gatling, JMeter) trước khi ra mắt tính năng có tải lớn: đo p95/p99, tìm điểm bão hoà, kiểm tra hành vi khi quá tải (phải suy giảm có kiểm soát, không sập).
- **Chaos nhẹ**: thử tắt Redis, chặn API đối tác, giết một pod ở môi trường staging để kiểm chứng fallback và graceful shutdown thật sự hoạt động.
- **Kiểm thử bảo mật**: quét phụ thuộc trong CI, kiểm tra thủ công IDOR trên các endpoint theo id.

## 10. Checklist

- [ ] Nghiệp vụ quan trọng có unit test cho cả nhánh thành công và nhánh lỗi.
- [ ] Controller có test validation + định dạng `ApiResponse` + phân quyền.
- [ ] Query phức tạp test trên DB thật bằng Testcontainers, không phải H2.
- [ ] Luồng sống còn có integration test; consumer có test chống trùng.
- [ ] Không `Thread.sleep`; dùng Awaitility.
- [ ] Có ArchUnit kiểm tra ranh giới layer trong CI.
- [ ] `Clock` và nguồn ngẫu nhiên được inject để test tiên đoán được.
- [ ] Tính năng tải cao có load test trước khi ra mắt.