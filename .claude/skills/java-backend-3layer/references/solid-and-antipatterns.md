# SOLID & Anti-patterns

Dùng file này khi review/refactor code, hoặc khi phân vân một đoạn logic nên đặt ở đâu.

## Mục lục
1. SOLID áp vào kiến trúc này
2. Bảng "logic này đặt ở đâu?"
3. Anti-patterns thường gặp (sai → đúng)
4. Quy trình refactor code cũ về chuẩn

---

## 1. SOLID áp vào kiến trúc này

**S — Single Responsibility.** Mỗi class một lý do thay đổi.
- Controller đổi khi hợp đồng HTTP đổi; Service đổi khi nghiệp vụ đổi; Repository đổi khi cách truy vấn đổi; Converter đổi khi hình dạng dữ liệu đổi; Handler đổi khi chính sách trả lỗi đổi.
- Request tách theo use case (`CreateXRequest`, `UpdateXRequest`) thay vì một class dùng chung với validation groups.
- Service quá lớn (> ~300 dòng hoặc nhiều nhóm nghiệp vụ không liên quan) → tách thành nhiều service theo nhóm nghiệp vụ (ví dụ `OrderService` và `OrderPaymentService`).

**O — Open/Closed.**
- Loại lỗi mới = class mới kế thừa `AppException`; handler không đổi.
- Điều kiện lọc mới = thêm method vào `XxxSpecifications`; không sửa query cũ.
- Nhiều chiến lược cho cùng một nghiệp vụ (tính phí ship, cổng thanh toán) → interface + nhiều implementation (Strategy), chọn qua `Map<String, Strategy>` được Spring inject, không dùng chuỗi `if/else`/`switch` dài trong service.

**L — Liskov Substitution.**
- Mọi `XxxServiceImpl` phải tuân đúng hợp đồng của interface: không ném exception loại khác ngoài `AppException` cho các lỗi nghiệp vụ, không trả `null` ở chỗ hợp đồng trả object.
- Exception con của `AppException` luôn dùng được ở chỗ handler xử lý `AppException`.

**I — Interface Segregation.**
- Interface service nhỏ, theo nhóm client sử dụng. Nếu một phần method chỉ service nội bộ dùng (ví dụ `reserveStock`) và danh sách lớn dần, tách thành interface riêng (`ProductStockService`) để controller không phụ thuộc vào method nó không dùng.
- Repository chỉ kế thừa những interface cần (`JpaSpecificationExecutor` chỉ khi có lọc động).

**D — Dependency Inversion.**
- Controller phụ thuộc `ProductService` (interface), không phụ thuộc `ProductServiceImpl`.
- Constructor injection với `final` field (`@RequiredArgsConstructor`) → phụ thuộc tường minh, dễ test bằng mock, không có trạng thái nửa khởi tạo.
- ModelMapper là bean do config cung cấp, không tự `new`.

## 2. Bảng "logic này đặt ở đâu?"

| Logic | Đặt ở |
|---|---|
| Field bắt buộc, độ dài, regex, min/max | Request (Jakarta Validation) |
| So sánh giữa hai field của cùng request | Request (`@AssertTrue`) |
| Kiểm tra id trên URL là số dương | Controller (`@PathVariable @Positive`) |
| Email/SKU đã tồn tại chưa | Service (gọi `existsBy...`) |
| Tài nguyên có tồn tại không | Service (`findById().orElseThrow`) |
| Người dùng có sở hữu tài nguyên không | Service |
| Giá trị mặc định mang ý nghĩa nghiệp vụ (status = ACTIVE) | Service |
| Giá trị mặc định kỹ thuật (page = 0, size = 20) | Request |
| Tính tổng tiền, áp khuyến mãi | Service (hoặc Strategy do service gọi) |
| Chuẩn hoá chuỗi (trim, lowercase email) | Service trước khi lưu / hoặc Converter nếu chỉ là định dạng |
| Ghép `Pageable`, `Sort` | Service |
| JPQL, native SQL, Specification, `@EntityGraph` | Repository |
| Entity → Response, Request → Entity, Page → PageResponse | Converts |
| Chọn HTTP status thành công (200/201) | Controller |
| Chọn HTTP status lỗi, định dạng body lỗi | GlobalExceptionHandler |
| Mở/đóng transaction | Service (`@Transactional`) |

## 3. Anti-patterns thường gặp

### 3.1 Controller chứa logic / gọi repository

Sai:
```java
@PostMapping
public ApiResponse<Product> create(@RequestBody CreateProductRequest req) {
    if (productRepository.existsBySku(req.getSku())) {
        return ApiResponse.fail("SKU trùng", null);
    }
    Product p = modelMapper.map(req, Product.class);
    return ApiResponse.success(productRepository.save(p));
}
```
Vấn đề: thiếu `@Valid`, controller làm việc của service + converter + repository, trả Entity, tự xử lý lỗi.

Đúng:
```java
@PostMapping
public ResponseEntity<ApiResponse<ProductResponse>> create(@Valid @RequestBody CreateProductRequest request) {
    return ResponseEntity.status(HttpStatus.CREATED)
            .body(ApiResponse.success("Tạo sản phẩm thành công", productService.create(request)));
}
```

### 3.2 Service map thủ công hoặc gọi ModelMapper trực tiếp

Sai:
```java
ProductResponse res = new ProductResponse();
res.setId(p.getId());
res.setName(p.getName());
// ... 10 dòng
// hoặc: modelMapper.map(p, ProductResponse.class) ngay trong service
```
Đúng: `productConverter.toResponse(p)`.

### 3.3 Service trả ResponseEntity / ApiResponse

Sai: `public ApiResponse<ProductResponse> getById(Long id)` trong service.
Vấn đề: service bị trói vào HTTP, không tái sử dụng được từ scheduler/consumer.
Đúng: service trả `ProductResponse`; controller bọc `ApiResponse`.

### 3.4 Repository chứa nghiệp vụ hoặc nhận Request

Sai:
```java
default Product createIfNotExists(CreateProductRequest req) { ... }
Page<Product> search(ProductSearchRequest req, Pageable pageable);
```
Đúng: repository chỉ nhận kiểu đơn giản/Entity/`Pageable`/`Specification`; quyết định "nếu chưa có thì tạo" nằm ở service.

### 3.5 Dùng exception chung chung

Sai: `throw new RuntimeException("Not found");` → handler trả 500.
Đúng: `throw new ResourceNotFoundException("Sản phẩm", "id", id);` → 404.

### 3.6 Field injection

Sai:
```java
@Autowired
private ProductService productService;
```
Đúng: `private final ProductService productService;` + `@RequiredArgsConstructor`.

### 3.7 Request dùng chung cho create/update với validation groups

Sai: `ProductRequest` có `@NotNull(groups = Create.class)` và `@Null(groups = Update.class)`...
Đúng: `CreateProductRequest` và `UpdateProductRequest` riêng.

### 3.8 ModelMapper tự tạo entity quan hệ

Sai: không skip `category` khi map `CreateProductRequest → Product` → ModelMapper tạo `new Category()` với `id = categoryId`; Hibernate có thể ném `TransientObjectException` hoặc gán nhầm category không tồn tại.
Đúng: skip trong TypeMap, service lấy `Category` từ repository và truyền vào `toEntity(request, category)`.

### 3.9 Lazy loading ngoài transaction / N+1

Sai: service trả Entity, controller/Jackson serialize → `LazyInitializationException`, hoặc bật `open-in-view` rồi mỗi dòng danh sách bắn thêm một query.
Đúng: `open-in-view: false`, chuyển sang Response trong service, repository dùng `@EntityGraph`.

### 3.10 `@Data` trên entity, `record` cho request

- `@Data` sinh `equals/hashCode/toString` duyệt quan hệ → vòng lặp vô hạn, kích hoạt lazy load. Dùng `@Getter @Setter`.
- ModelMapper không map vào `record` (không có setter/no-args constructor). Dùng class Lombok.

## 4. Quy trình refactor code cũ về chuẩn

1. Chạy `scripts/check_architecture.py` để liệt kê vi phạm.
2. Tạo nền tảng còn thiếu: `ApiResponse`, `ModelMapperConfig`, `ErrorCode`, `AppException`, các exception, `GlobalExceptionHandler`, `PageResponse`, `PageConverter`.
3. Với từng module: tách interface service → chuyển logic từ controller vào service impl → chuyển mapping vào converter → chuyển query vào repository → thay `return fail`/`try-catch` bằng `throw` exception cụ thể → tách request theo use case, thêm validation.
4. Giữ nguyên URL và định dạng JSON thành công nếu API đã có client dùng; ghi rõ những thay đổi phá vỡ tương thích (ví dụ status 200 → 201, định dạng lỗi mới).
5. Chạy lại script đến khi sạch.