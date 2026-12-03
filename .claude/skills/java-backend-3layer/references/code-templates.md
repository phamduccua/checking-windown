# Code Templates — module mẫu Product / Category

Module mẫu: quản lý **Product** thuộc về một **Category**. Đủ các tình huống hay gặp: tạo mới có kiểm tra trùng, lấy chi tiết, tìm kiếm có lọc + phân trang, cập nhật từng phần (PATCH), xoá, quan hệ `@ManyToOne`, enum trạng thái, DTO nội bộ.

Khi làm module khác, giữ nguyên hình dạng từng file, chỉ đổi tên và field. Các file đánh dấu **[nền tảng]** chỉ tạo một lần cho cả dự án.

## Mục lục
1. Dependencies & cấu hình
2. Config — ModelMapperConfig [nền tảng]
3. Entity
4. Repository
5. model/requests
6. model/response & model/dto
7. converts
8. Service interface & impl
9. Controller
10. Checklist khi nhân bản sang module khác

---

## 1. Dependencies & cấu hình

```xml
<!-- pom.xml (trích) -->
<dependencies>
    <dependency>
        <groupId>org.springframework.boot</groupId>
        <artifactId>spring-boot-starter-web</artifactId>
    </dependency>
    <dependency>
        <groupId>org.springframework.boot</groupId>
        <artifactId>spring-boot-starter-data-jpa</artifactId>
    </dependency>
    <dependency>
        <groupId>org.springframework.boot</groupId>
        <artifactId>spring-boot-starter-validation</artifactId>
    </dependency>
    <dependency>
        <groupId>org.modelmapper</groupId>
        <artifactId>modelmapper</artifactId>
        <version>3.2.0</version> <!-- kiểm tra bản mới nhất trên Maven Central -->
    </dependency>
    <dependency>
        <groupId>org.projectlombok</groupId>
        <artifactId>lombok</artifactId>
        <optional>true</optional>
    </dependency>
    <!-- driver DB: postgresql / mysql-connector-j ... -->
</dependencies>
```

```yaml
# application.yml (trích)
spring:
  jpa:
    open-in-view: false        # buộc chuyển Entity→Response trong transaction của service
    hibernate:
      ddl-auto: validate
```

## 2. Config — ModelMapperConfig [nền tảng]

```java
package com.example.backendservice.config;

import org.modelmapper.ModelMapper;
import org.modelmapper.convention.MatchingStrategies;
import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;

@Configuration
public class ModelMapperConfig {

    @Bean
    public ModelMapper modelMapper() {
        ModelMapper modelMapper = new ModelMapper();
        modelMapper.getConfiguration()
                // STRICT: chỉ map khi tên khớp hoàn toàn -> tránh map nhầm field "gần giống"
                .setMatchingStrategy(MatchingStrategies.STRICT)
                // Bỏ qua giá trị null -> updateEntity (PATCH) không ghi đè field không gửi lên
                .setSkipNullEnabled(true);
        // Không bật field matching: Lombok đã sinh getter/setter, và đọc field trực tiếp
        // trên Hibernate proxy (lazy) sẽ ra null.
        return modelMapper;
    }
}
```

## 3. Entity

```java
package com.example.backendservice.entity;

import jakarta.persistence.Column;
import jakarta.persistence.GeneratedValue;
import jakarta.persistence.GenerationType;
import jakarta.persistence.Id;
import jakarta.persistence.MappedSuperclass;
import lombok.Getter;
import lombok.Setter;
import org.hibernate.annotations.CreationTimestamp;
import org.hibernate.annotations.UpdateTimestamp;

import java.time.LocalDateTime;

@Getter
@Setter
@MappedSuperclass
public abstract class BaseEntity {

    @Id
    @GeneratedValue(strategy = GenerationType.IDENTITY)
    private Long id;

    @CreationTimestamp
    @Column(name = "created_at", nullable = false, updatable = false)
    private LocalDateTime createdAt;

    @UpdateTimestamp
    @Column(name = "updated_at", nullable = false)
    private LocalDateTime updatedAt;
}
```

```java
package com.example.backendservice.entity.enums;

public enum ProductStatus {
    ACTIVE,
    INACTIVE,
    DISCONTINUED
}
```

```java
package com.example.backendservice.entity;

import jakarta.persistence.Column;
import jakarta.persistence.Entity;
import jakarta.persistence.Table;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

@Getter
@Setter
@NoArgsConstructor
@Entity
@Table(name = "categories")
public class Category extends BaseEntity {

    @Column(nullable = false, unique = true, length = 100)
    private String name;

    @Column(length = 500)
    private String description;
}
```

```java
package com.example.backendservice.entity;

import com.example.backendservice.entity.enums.ProductStatus;
import jakarta.persistence.Column;
import jakarta.persistence.Entity;
import jakarta.persistence.EnumType;
import jakarta.persistence.Enumerated;
import jakarta.persistence.FetchType;
import jakarta.persistence.JoinColumn;
import jakarta.persistence.ManyToOne;
import jakarta.persistence.Table;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.math.BigDecimal;

// Không dùng @Data: equals/hashCode/toString tự sinh sẽ kích hoạt lazy loading và vòng lặp quan hệ.
@Getter
@Setter
@NoArgsConstructor
@Entity
@Table(name = "products")
public class Product extends BaseEntity {

    @Column(nullable = false, length = 150)
    private String name;

    @Column(nullable = false, unique = true, length = 50)
    private String sku;

    @Column(nullable = false, precision = 15, scale = 2)
    private BigDecimal price;

    @Column(nullable = false)
    private Integer stock;

    @Enumerated(EnumType.STRING)
    @Column(nullable = false, length = 20)
    private ProductStatus status;

    @ManyToOne(fetch = FetchType.LAZY, optional = false)
    @JoinColumn(name = "category_id", nullable = false)
    private Category category;
}
```

## 4. Repository

```java
package com.example.backendservice.repository;

import com.example.backendservice.entity.Category;
import org.springframework.data.jpa.repository.JpaRepository;
import org.springframework.stereotype.Repository;

@Repository
public interface CategoryRepository extends JpaRepository<Category, Long> {
}
```

```java
package com.example.backendservice.repository;

import com.example.backendservice.entity.Product;
import org.springframework.data.domain.Page;
import org.springframework.data.domain.Pageable;
import org.springframework.data.jpa.domain.Specification;
import org.springframework.data.jpa.repository.EntityGraph;
import org.springframework.data.jpa.repository.JpaRepository;
import org.springframework.data.jpa.repository.JpaSpecificationExecutor;
import org.springframework.data.jpa.repository.Modifying;
import org.springframework.data.jpa.repository.Query;
import org.springframework.data.repository.query.Param;
import org.springframework.stereotype.Repository;

import java.util.Optional;

@Repository
public interface ProductRepository extends JpaRepository<Product, Long>, JpaSpecificationExecutor<Product> {

    boolean existsBySku(String sku);

    // Lấy luôn category trong 1 câu query (tránh lazy loading / N+1)
    @EntityGraph(attributePaths = "category")
    Optional<Product> findWithCategoryById(Long id);

    @Override
    @EntityGraph(attributePaths = "category")
    Page<Product> findAll(Specification<Product> spec, Pageable pageable);

    // Trừ tồn kho nguyên tử; trả về số dòng bị ảnh hưởng (0 = không đủ hàng)
    @Modifying(clearAutomatically = true, flushAutomatically = true)
    @Query("UPDATE Product p SET p.stock = p.stock - :quantity WHERE p.id = :id AND p.stock >= :quantity")
    int decreaseStock(@Param("id") Long id, @Param("quantity") int quantity);
}
```

Truy vấn động đặt trong `repository/specification` — vẫn thuộc layer truy vấn. Chỉ nhận tham số kiểu đơn giản, không nhận Request:

```java
package com.example.backendservice.repository.specification;

import com.example.backendservice.entity.Product;
import org.springframework.data.jpa.domain.Specification;

import java.math.BigDecimal;

public final class ProductSpecifications {

    private ProductSpecifications() {
    }

    public static Specification<Product> nameContains(String keyword) {
        return (root, query, cb) -> keyword == null || keyword.isBlank()
                ? null
                : cb.like(cb.lower(root.get("name")), "%" + keyword.trim().toLowerCase() + "%");
    }

    public static Specification<Product> hasCategory(Long categoryId) {
        return (root, query, cb) -> categoryId == null
                ? null
                : cb.equal(root.get("category").get("id"), categoryId);
    }

    public static Specification<Product> priceBetween(BigDecimal min, BigDecimal max) {
        return (root, query, cb) -> {
            if (min == null && max == null) {
                return null;
            }
            if (min == null) {
                return cb.lessThanOrEqualTo(root.get("price"), max);
            }
            if (max == null) {
                return cb.greaterThanOrEqualTo(root.get("price"), min);
            }
            return cb.between(root.get("price"), min, max);
        };
    }
}
```

## 5. model/requests

```java
package com.example.backendservice.model.requests;

import jakarta.validation.constraints.DecimalMin;
import jakarta.validation.constraints.Digits;
import jakarta.validation.constraints.NotBlank;
import jakarta.validation.constraints.NotNull;
import jakarta.validation.constraints.Pattern;
import jakarta.validation.constraints.Positive;
import jakarta.validation.constraints.PositiveOrZero;
import jakarta.validation.constraints.Size;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.math.BigDecimal;

@Getter
@Setter
@NoArgsConstructor
public class CreateProductRequest {

    @NotBlank(message = "Tên sản phẩm không được để trống")
    @Size(max = 150, message = "Tên sản phẩm tối đa 150 ký tự")
    private String name;

    @NotBlank(message = "SKU không được để trống")
    @Pattern(regexp = "^[A-Z0-9-]{3,50}$", message = "SKU gồm 3–50 ký tự: chữ in hoa, số hoặc dấu '-'")
    private String sku;

    @NotNull(message = "Giá không được để trống")
    @DecimalMin(value = "0.0", inclusive = false, message = "Giá phải lớn hơn 0")
    @Digits(integer = 13, fraction = 2, message = "Giá tối đa 13 chữ số phần nguyên và 2 chữ số thập phân")
    private BigDecimal price;

    @NotNull(message = "Tồn kho không được để trống")
    @PositiveOrZero(message = "Tồn kho không được âm")
    private Integer stock;

    @NotNull(message = "Danh mục không được để trống")
    @Positive(message = "categoryId phải là số dương")
    private Long categoryId;
}
```

```java
package com.example.backendservice.model.requests;

import com.example.backendservice.entity.enums.ProductStatus;
import jakarta.validation.constraints.AssertTrue;
import jakarta.validation.constraints.DecimalMin;
import jakarta.validation.constraints.Digits;
import jakarta.validation.constraints.Pattern;
import jakarta.validation.constraints.Positive;
import jakarta.validation.constraints.PositiveOrZero;
import jakarta.validation.constraints.Size;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.math.BigDecimal;
import java.util.stream.Stream;

// PATCH: field null = không thay đổi; field có gửi thì phải hợp lệ.
@Getter
@Setter
@NoArgsConstructor
public class UpdateProductRequest {

    @Size(min = 1, max = 150, message = "Tên sản phẩm phải từ 1 đến 150 ký tự")
    @Pattern(regexp = ".*\\S.*", message = "Tên sản phẩm không được chỉ gồm khoảng trắng")
    private String name;

    @DecimalMin(value = "0.0", inclusive = false, message = "Giá phải lớn hơn 0")
    @Digits(integer = 13, fraction = 2, message = "Giá tối đa 13 chữ số phần nguyên và 2 chữ số thập phân")
    private BigDecimal price;

    @PositiveOrZero(message = "Tồn kho không được âm")
    private Integer stock;

    @Positive(message = "categoryId phải là số dương")
    private Long categoryId;

    private ProductStatus status;

    @AssertTrue(message = "Phải gửi ít nhất một trường cần cập nhật")
    public boolean isAnyFieldPresent() {
        return Stream.of(name, price, stock, categoryId, status).anyMatch(v -> v != null);
    }
}
```

```java
package com.example.backendservice.model.requests;

import jakarta.validation.constraints.AssertTrue;
import jakarta.validation.constraints.DecimalMin;
import jakarta.validation.constraints.Max;
import jakarta.validation.constraints.Min;
import jakarta.validation.constraints.Pattern;
import jakarta.validation.constraints.Positive;
import jakarta.validation.constraints.Size;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.math.BigDecimal;

// Bind từ query string: GET /api/v1/products?keyword=ao&minPrice=100&page=0&size=20
@Getter
@Setter
@NoArgsConstructor
public class ProductSearchRequest {

    @Size(max = 100, message = "Từ khoá tối đa 100 ký tự")
    private String keyword;

    @Positive(message = "categoryId phải là số dương")
    private Long categoryId;

    @DecimalMin(value = "0.0", message = "minPrice không được âm")
    private BigDecimal minPrice;

    @DecimalMin(value = "0.0", message = "maxPrice không được âm")
    private BigDecimal maxPrice;

    @Min(value = 0, message = "page phải >= 0")
    private int page = 0;

    @Min(value = 1, message = "size phải >= 1")
    @Max(value = 100, message = "size tối đa 100")
    private int size = 20;

    @Pattern(regexp = "name|price|stock|createdAt", message = "sortBy chỉ nhận: name, price, stock, createdAt")
    private String sortBy = "createdAt";

    @Pattern(regexp = "(?i)asc|desc", message = "direction chỉ nhận: asc hoặc desc")
    private String direction = "desc";

    @AssertTrue(message = "minPrice phải nhỏ hơn hoặc bằng maxPrice")
    public boolean isPriceRangeValid() {
        return minPrice == null || maxPrice == null || minPrice.compareTo(maxPrice) <= 0;
    }
}
```

## 6. model/response & model/dto

```java
package com.example.backendservice.model.response;

import com.example.backendservice.entity.enums.ProductStatus;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.math.BigDecimal;
import java.time.LocalDateTime;

@Getter
@Setter
@NoArgsConstructor
public class ProductResponse {
    private Long id;
    private String name;
    private String sku;
    private BigDecimal price;
    private Integer stock;
    private ProductStatus status;
    private Long categoryId;
    private String categoryName;
    private LocalDateTime createdAt;
    private LocalDateTime updatedAt;
}
```

```java
package com.example.backendservice.model.response;

import lombok.AllArgsConstructor;
import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.util.List;

// [nền tảng]
@Getter
@Setter
@NoArgsConstructor
@AllArgsConstructor
public class PageResponse<T> {
    private List<T> content;
    private int page;
    private int size;
    private long totalElements;
    private int totalPages;
    private boolean first;
    private boolean last;
}
```

`ApiResponse` — dùng nguyên văn bản trong `SKILL.md`.

DTO nội bộ, ví dụ dữ liệu tồn kho mà `OrderService` cần từ `ProductService`:

```java
package com.example.backendservice.model.dto;

import lombok.Getter;
import lombok.NoArgsConstructor;
import lombok.Setter;

import java.math.BigDecimal;

@Getter
@Setter
@NoArgsConstructor
public class ProductStockDto {
    private Long id;
    private String sku;
    private BigDecimal price;
    private Integer stock;
}
```

## 7. converts

```java
package com.example.backendservice.converts;

import com.example.backendservice.entity.Category;
import com.example.backendservice.entity.Product;
import com.example.backendservice.model.dto.ProductStockDto;
import com.example.backendservice.model.requests.CreateProductRequest;
import com.example.backendservice.model.requests.UpdateProductRequest;
import com.example.backendservice.model.response.ProductResponse;
import jakarta.annotation.PostConstruct;
import lombok.RequiredArgsConstructor;
import org.modelmapper.ModelMapper;
import org.springframework.stereotype.Component;

@Component
@RequiredArgsConstructor
public class ProductConverter {

    private final ModelMapper modelMapper;

    @PostConstruct
    void configureMappings() {
        // categoryId (Long) khớp STRICT với category.id -> ModelMapper sẽ tự tạo Category rỗng.
        // Skip để service tự gán Category lấy từ DB.
        modelMapper.typeMap(CreateProductRequest.class, Product.class)
                .addMappings(m -> {
                    m.skip(Product::setId);
                    m.skip(Product::setCategory);
                    m.skip(Product::setStatus);
                });

        modelMapper.typeMap(UpdateProductRequest.class, Product.class)
                .addMappings(m -> {
                    m.skip(Product::setId);
                    m.skip(Product::setCategory);
                });

        modelMapper.typeMap(Product.class, ProductResponse.class)
                .addMappings(m -> {
                    m.map(src -> src.getCategory().getId(), ProductResponse::setCategoryId);
                    m.map(src -> src.getCategory().getName(), ProductResponse::setCategoryName);
                });
    }

    public Product toEntity(CreateProductRequest request, Category category) {
        Product product = modelMapper.map(request, Product.class);
        product.setCategory(category);
        return product;
    }

    /** Ghi các field khác null của request vào entity đang được quản lý. */
    public void updateEntity(UpdateProductRequest request, Product target) {
        modelMapper.map(request, target);
    }

    public ProductResponse toResponse(Product product) {
        return modelMapper.map(product, ProductResponse.class);
    }

    public ProductStockDto toStockDto(Product product) {
        return modelMapper.map(product, ProductStockDto.class);
    }
}
```

```java
package com.example.backendservice.converts;

import com.example.backendservice.model.response.PageResponse;
import org.springframework.data.domain.Page;
import org.springframework.stereotype.Component;

import java.util.function.Function;

// [nền tảng]
@Component
public class PageConverter {

    public <E, R> PageResponse<R> toPageResponse(Page<E> page, Function<E, R> itemMapper) {
        return new PageResponse<>(
                page.getContent().stream().map(itemMapper).toList(),
                page.getNumber(),
                page.getSize(),
                page.getTotalElements(),
                page.getTotalPages(),
                page.isFirst(),
                page.isLast()
        );
    }
}
```

## 8. Service interface & impl

```java
package com.example.backendservice.service;

import com.example.backendservice.model.dto.ProductStockDto;
import com.example.backendservice.model.requests.CreateProductRequest;
import com.example.backendservice.model.requests.ProductSearchRequest;
import com.example.backendservice.model.requests.UpdateProductRequest;
import com.example.backendservice.model.response.PageResponse;
import com.example.backendservice.model.response.ProductResponse;

public interface ProductService {

    ProductResponse create(CreateProductRequest request);

    ProductResponse getById(Long id);

    PageResponse<ProductResponse> search(ProductSearchRequest request);

    ProductResponse update(Long id, UpdateProductRequest request);

    void delete(Long id);

    /** Dùng nội bộ bởi service khác (ví dụ OrderService). */
    ProductStockDto reserveStock(Long productId, int quantity);
}
```

```java
package com.example.backendservice.service.impl;

import com.example.backendservice.converts.PageConverter;
import com.example.backendservice.converts.ProductConverter;
import com.example.backendservice.entity.Category;
import com.example.backendservice.entity.Product;
import com.example.backendservice.entity.enums.ProductStatus;
import com.example.backendservice.exceptions.BusinessException;
import com.example.backendservice.exceptions.DuplicateResourceException;
import com.example.backendservice.exceptions.ResourceNotFoundException;
import com.example.backendservice.model.dto.ProductStockDto;
import com.example.backendservice.model.requests.CreateProductRequest;
import com.example.backendservice.model.requests.ProductSearchRequest;
import com.example.backendservice.model.requests.UpdateProductRequest;
import com.example.backendservice.model.response.PageResponse;
import com.example.backendservice.model.response.ProductResponse;
import com.example.backendservice.repository.CategoryRepository;
import com.example.backendservice.repository.ProductRepository;
import com.example.backendservice.repository.specification.ProductSpecifications;
import com.example.backendservice.service.ProductService;
import lombok.RequiredArgsConstructor;
import org.springframework.data.domain.Page;
import org.springframework.data.domain.PageRequest;
import org.springframework.data.domain.Pageable;
import org.springframework.data.domain.Sort;
import org.springframework.data.jpa.domain.Specification;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;

@Service
@RequiredArgsConstructor
@Transactional(readOnly = true)
public class ProductServiceImpl implements ProductService {

    private static final String RESOURCE = "Sản phẩm";

    private final ProductRepository productRepository;
    private final CategoryRepository categoryRepository;
    private final ProductConverter productConverter;
    private final PageConverter pageConverter;

    @Override
    @Transactional
    public ProductResponse create(CreateProductRequest request) {
        if (productRepository.existsBySku(request.getSku())) {
            throw new DuplicateResourceException(RESOURCE, "sku", request.getSku());
        }
        Category category = findCategoryOrThrow(request.getCategoryId());

        Product product = productConverter.toEntity(request, category);
        product.setStatus(ProductStatus.ACTIVE); // quy tắc nghiệp vụ: sản phẩm mới luôn ACTIVE

        return productConverter.toResponse(productRepository.save(product));
    }

    @Override
    public ProductResponse getById(Long id) {
        return productConverter.toResponse(findProductOrThrow(id));
    }

    @Override
    public PageResponse<ProductResponse> search(ProductSearchRequest request) {
        Sort sort = Sort.by(Sort.Direction.fromString(request.getDirection()), request.getSortBy());
        Pageable pageable = PageRequest.of(request.getPage(), request.getSize(), sort);

        Specification<Product> spec = Specification.allOf(
                ProductSpecifications.nameContains(request.getKeyword()),
                ProductSpecifications.hasCategory(request.getCategoryId()),
                ProductSpecifications.priceBetween(request.getMinPrice(), request.getMaxPrice())
        );

        Page<Product> page = productRepository.findAll(spec, pageable);
        return pageConverter.toPageResponse(page, productConverter::toResponse);
    }

    @Override
    @Transactional
    public ProductResponse update(Long id, UpdateProductRequest request) {
        Product product = findProductOrThrow(id);

        if (product.getStatus() == ProductStatus.DISCONTINUED) {
            throw new BusinessException("Không thể cập nhật sản phẩm đã ngừng kinh doanh");
        }

        productConverter.updateEntity(request, product);
        if (request.getCategoryId() != null) {
            product.setCategory(findCategoryOrThrow(request.getCategoryId()));
        }

        // Entity đang được quản lý -> dirty checking tự flush khi commit
        return productConverter.toResponse(product);
    }

    @Override
    @Transactional
    public void delete(Long id) {
        Product product = productRepository.findById(id)
                .orElseThrow(() -> new ResourceNotFoundException(RESOURCE, "id", id));
        productRepository.delete(product);
    }

    @Override
    @Transactional
    public ProductStockDto reserveStock(Long productId, int quantity) {
        if (quantity <= 0) {
            throw new BusinessException("Số lượng đặt phải lớn hơn 0");
        }
        Product product = findProductOrThrow(productId);
        if (product.getStatus() != ProductStatus.ACTIVE) {
            throw new BusinessException("Sản phẩm hiện không được bán");
        }
        if (productRepository.decreaseStock(productId, quantity) == 0) {
            throw new BusinessException("Sản phẩm không đủ tồn kho");
        }
        return productConverter.toStockDto(findProductOrThrow(productId));
    }

    private Product findProductOrThrow(Long id) {
        return productRepository.findWithCategoryById(id)
                .orElseThrow(() -> new ResourceNotFoundException(RESOURCE, "id", id));
    }

    private Category findCategoryOrThrow(Long id) {
        return categoryRepository.findById(id)
                .orElseThrow(() -> new ResourceNotFoundException("Danh mục", "id", id));
    }
}
```

Ghi chú: `Specification.allOf(...)` có từ Spring Data JPA 3.0. Với bản cũ hơn dùng `Specification.where(a).and(b).and(c)`.

## 9. Controller

```java
package com.example.backendservice.controller;

import com.example.backendservice.model.requests.CreateProductRequest;
import com.example.backendservice.model.requests.ProductSearchRequest;
import com.example.backendservice.model.requests.UpdateProductRequest;
import com.example.backendservice.model.response.ApiResponse;
import com.example.backendservice.model.response.PageResponse;
import com.example.backendservice.model.response.ProductResponse;
import com.example.backendservice.service.ProductService;
import jakarta.validation.Valid;
import jakarta.validation.constraints.Positive;
import lombok.RequiredArgsConstructor;
import org.springframework.http.HttpStatus;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.DeleteMapping;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.ModelAttribute;
import org.springframework.web.bind.annotation.PatchMapping;
import org.springframework.web.bind.annotation.PathVariable;
import org.springframework.web.bind.annotation.PostMapping;
import org.springframework.web.bind.annotation.RequestBody;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RestController;

@RestController
@RequestMapping("/api/v1/products")
@RequiredArgsConstructor
public class ProductController {

    private final ProductService productService;

    @PostMapping
    public ResponseEntity<ApiResponse<ProductResponse>> create(
            @Valid @RequestBody CreateProductRequest request) {
        return ResponseEntity.status(HttpStatus.CREATED)
                .body(ApiResponse.success("Tạo sản phẩm thành công", productService.create(request)));
    }

    @GetMapping("/{id}")
    public ResponseEntity<ApiResponse<ProductResponse>> getById(
            @PathVariable @Positive(message = "id phải là số dương") Long id) {
        return ResponseEntity.ok(ApiResponse.success(productService.getById(id)));
    }

    @GetMapping
    public ResponseEntity<ApiResponse<PageResponse<ProductResponse>>> search(
            @Valid @ModelAttribute ProductSearchRequest request) {
        return ResponseEntity.ok(ApiResponse.success(productService.search(request)));
    }

    @PatchMapping("/{id}")
    public ResponseEntity<ApiResponse<ProductResponse>> update(
            @PathVariable @Positive(message = "id phải là số dương") Long id,
            @Valid @RequestBody UpdateProductRequest request) {
        return ResponseEntity.ok(ApiResponse.success("Cập nhật sản phẩm thành công", productService.update(id, request)));
    }

    @DeleteMapping("/{id}")
    public ResponseEntity<ApiResponse<Void>> delete(
            @PathVariable @Positive(message = "id phải là số dương") Long id) {
        productService.delete(id);
        return ResponseEntity.ok(ApiResponse.success("Xoá sản phẩm thành công", null));
    }
}
```

## 10. Checklist khi nhân bản sang module khác

1. Entity mới kế thừa `BaseEntity`; quan hệ `LAZY`.
2. Repository: `existsBy...` cho các trường unique, `@EntityGraph` cho method trả dữ liệu quan hệ.
3. Requests: `CreateXRequest` (bắt buộc đủ field), `UpdateXRequest` (PATCH, field nullable), `XSearchRequest` (nếu có danh sách).
4. Response phẳng; DTO chỉ khi service khác cần.
5. Converter: skip `id` và mọi field quan hệ ở TypeMap `Request → Entity`; map tường minh field phẳng ở `Entity → Response`.
6. Service interface + impl, `@Transactional(readOnly = true)` ở class.
7. Controller: một endpoint = một lời gọi service, bọc `ApiResponse`.
8. Loại lỗi mới (nếu có) kế thừa `AppException`.