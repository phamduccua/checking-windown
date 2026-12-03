# State, data fetching & forms

## 1. Derived state: tính, đừng lưu

```tsx
// ❌ hai nguồn sự thật, lệch nhau khi items đổi
const [total, setTotal] = useState(0);
useEffect(() => {
  setTotal(items.reduce((s, i) => s + i.price, 0));
}, [items]);

// ✅
const total = items.reduce((s, i) => s + i.price, 0);
```

Chỉ bọc `useMemo` khi phép tính thực sự đắt (nghìn phần tử, parse lớn) và đã đo.

## 2. Reset state theo prop: dùng `key`, không dùng effect

```tsx
// ❌ đồng bộ bằng effect: render một nhịp với dữ liệu cũ
useEffect(() => setDraft(post.body), [post.id]);

// ✅ đổi identity của component → state tự khởi tạo lại
<PostEditor key={post.id} post={post} />
```

## 3. Fetch an toàn khi không có query library

```tsx
useEffect(() => {
  const ac = new AbortController();
  let ignore = false;

  (async () => {
    setState({ status: "loading" });
    try {
      const res = await fetch(`/api/users/${userId}`, { signal: ac.signal });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = (await res.json()) as User;
      if (!ignore) setState({ status: "success", data });
    } catch (err) {
      if (ac.signal.aborted) return;           // hủy không phải lỗi
      if (!ignore) setState({ status: "error", error: toMessage(err) });
    }
  })();

  return () => { ignore = true; ac.abort(); };
}, [userId]);
```

Ba thứ bắt buộc: hủy request cũ, bỏ qua kết quả về muộn (race), và phân biệt abort với lỗi thật. Thiếu cái nào cũng sinh bug chỉ xuất hiện trên mạng chậm.

## 4. Có query library thì để nó lo

```tsx
const { data, isPending, isError, error, refetch } = useQuery({
  queryKey: ["orders", { status, page }],   // key phản ánh đúng mọi input
  queryFn: ({ signal }) => fetchOrders({ status, page, signal }),
  staleTime: 30_000,
});
```

- Key phải chứa **mọi** biến ảnh hưởng kết quả, nếu không sẽ thấy dữ liệu của filter khác.
- Không copy `data` vào `useState`. Cần chỉnh sửa thì tách biến nháp cục bộ, hoặc mutate rồi invalidate.
- `staleTime` là quyết định sản phẩm (dữ liệu này cũ bao lâu thì chấp nhận được), không phải con số tùy ý.

## 5. Optimistic update phải có đường lùi

```tsx
useMutation({
  mutationFn: toggleLike,
  onMutate: async (id) => {
    await qc.cancelQueries({ queryKey: ["post", id] });
    const prev = qc.getQueryData(["post", id]);
    qc.setQueryData(["post", id], optimistic);
    return { prev };                                  // snapshot để rollback
  },
  onError: (_e, id, ctx) => qc.setQueryData(["post", id], ctx?.prev),
  onSettled: (_d, _e, id) => qc.invalidateQueries({ queryKey: ["post", id] }),
});
```

Optimistic không có rollback tệ hơn là không optimistic: người dùng tin rằng đã lưu.

## 6. URL là nơi chứa state điều hướng

Filter, tab, phân trang, từ khóa tìm kiếm nên nằm trong search params. Lý do thực dụng: người dùng share được link, nút back hoạt động đúng, F5 không mất ngữ cảnh, và QA mô tả được bug bằng URL.

```tsx
const [params, setParams] = useSearchParams();
const status = params.get("status") ?? "all";
```

## 7. Forms

Mặc định: **uncontrolled** (hoặc react-hook-form) cho form nhiều field — ít re-render, code ngắn hơn. Chỉ controlled khi cần phản ứng theo từng ký tự (search-as-you-type, format tiền, field phụ thuộc nhau).

```tsx
const schema = z.object({
  email: z.string().email("Email không hợp lệ"),
  password: z.string().min(8, "Tối thiểu 8 ký tự"),
});
type FormValues = z.infer<typeof schema>;   // type suy ra từ schema, một nguồn sự thật
```

Yêu cầu chất lượng cho mọi form:

- Mỗi input có `<label htmlFor>`; lỗi gắn với input qua `aria-describedby` và `aria-invalid`.
- Submit đang chạy thì disable nút và hiện trạng thái, tránh double-submit.
- Lỗi từ server map về đúng field khi có thể, còn lại hiện ở form-level.
- Validate client là UX; **validate server là bảo mật**. Không bao giờ chỉ tin client.
- Lỗi mạng không làm mất dữ liệu đã nhập.
- Focus về lỗi đầu tiên sau khi submit thất bại.

## 8. Biểu diễn trạng thái async

Dùng union thay vì nhiều boolean rời rạc — bộ `isLoading`/`isError`/`data` cho phép tồn tại các tổ hợp vô nghĩa:

```ts
type State<T> =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "success"; data: T }
  | { status: "error"; error: string };
```

## 9. Effect vs event handler

Hỏi: việc này xảy ra vì **người dùng vừa làm gì đó** (→ đặt trong handler) hay vì **component đang hiển thị/đồng bộ với thứ bên ngoài** (→ effect)? Gửi analytics khi bấm nút là handler. Đăng ký listener `resize` là effect. Nếu một effect chỉ chạy "sau khi state đổi để làm tiếp việc của handler", nó thuộc về handler.