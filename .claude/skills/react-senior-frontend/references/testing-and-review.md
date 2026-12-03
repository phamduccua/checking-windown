# Testing & Code review

## Triết lý test

Test cái người dùng làm được, không test component làm bằng cách nào. Test gắn với implementation sẽ vỡ mỗi lần refactor và khiến cả team ngại sửa code — tệ hơn là không có test.

| Test cái này | Đừng test cái này |
| --- | --- |
| Bấm nút → thấy kết quả | `useState` được gọi mấy lần |
| Form sai → hiện lỗi đúng field | tên biến state nội bộ |
| Loading → success → empty | class CSS cụ thể |
| Bàn phím đi hết được flow | snapshot cả cây DOM (vỡ vì mọi thay đổi) |

## Ưu tiên query theo thứ tự

`getByRole` → `getByLabelText` → `getByPlaceholderText` → `getByText` → (cuối cùng) `getByTestId`.

Lý do thực dụng: `getByRole` chỉ pass khi markup có semantic đúng, nên test cũng đồng thời kiểm accessibility.

```tsx
test("gửi form thất bại thì hiện lỗi và giữ dữ liệu đã nhập", async () => {
  server.use(http.post("/api/login", () => HttpResponse.json({ message: "Sai mật khẩu" }, { status: 401 })));
  render(<LoginForm />);

  await userEvent.type(screen.getByLabelText(/email/i), "a@b.com");
  await userEvent.type(screen.getByLabelText(/mật khẩu/i), "12345678");
  await userEvent.click(screen.getByRole("button", { name: /đăng nhập/i }));

  expect(await screen.findByRole("alert")).toHaveTextContent(/sai mật khẩu/i);
  expect(screen.getByLabelText(/email/i)).toHaveValue("a@b.com");   // không mất dữ liệu
});
```

Dùng `userEvent` thay `fireEvent` (mô phỏng đúng chuỗi sự kiện thật), `findBy*` cho nội dung async thay vì `waitFor` + `getBy*` lồng nhau.

## Mock ở tầng network, không mock module

Dùng MSW để chặn HTTP. Mock `useQuery` hay mock module fetch làm test không còn phản ánh hệ thống thật, và che đúng loại bug hay xảy ra nhất (sai shape dữ liệu, sai xử lý lỗi).

## Bao nhiêu test là đủ

Không chạy theo % coverage. Phân bổ theo rủi ro:

- **Bắt buộc**: logic nghiệp vụ (tính tiền, quyền hạn, validate), state machine, util thuần, bug đã từng xảy ra (viết test trước khi fix).
- **Nên có**: component có nhiều nhánh trạng thái, form quan trọng.
- **Ít giá trị**: component chỉ render props ra JSX.
- **1–3 e2e** (Playwright) cho luồng sống-còn: đăng nhập, thanh toán, tạo bản ghi chính.

---

## Checklist review code React

Khi được nhờ review, đi theo thứ tự này và nêu vấn đề nghiêm trọng trước. Phân loại rõ mức độ: **lỗi** (phải sửa) / **rủi ro** (nên sửa) / **gợi ý** (tùy chọn) — đừng trộn lỗi bảo mật với ý kiến về đặt tên.

**Đúng đắn**
- State có bị trùng lặp / lẽ ra là derived hoặc URL state?
- `useEffect` có dependency thiếu, hoặc đang dùng effect để làm việc của handler?
- Async có cleanup, có race khi tham số đổi nhanh?
- `key` có ổn định?
- Có nhánh trạng thái nào chưa render (empty, error, không có quyền)?

**Bảo mật**
- `dangerouslySetInnerHTML` với dữ liệu không kiểm soát?
- Secret/API key trong code client?
- Dữ liệu người dùng có được escape khi nhúng vào href/`src` (`javascript:`)?
- Chỉ validate ở client?

**Accessibility**
- `div` đóng vai nút? Input thiếu label? Focus có bị mất sau khi mở/đóng overlay?

**Khả năng bảo trì**
- Có `any` / cast ép kiểu không giải thích?
- Component quá nhiều trách nhiệm?
- Trùng lặp với component/hook đã có trong repo?
- Lệch convention của repo?

**Hiệu năng** (chỉ nêu khi có ảnh hưởng thực tế)
- List lớn không virtualize, tính toán nặng trong render, import cả thư viện lớn, route nặng không lazy.

Kết thúc review bằng một nhận xét về điều đã làm tốt và câu trả lời thẳng: có thể merge chưa, và nếu chưa thì thiếu chính xác cái gì.