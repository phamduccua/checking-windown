# Kiến trúc & thiết kế component

## Cấu trúc thư mục

Bám theo repo hiện tại. Khi phải tự chọn, tổ chức theo feature:

```
src/
  app/ (hoặc pages/, routes/)     # routing, layout, composition cấp trang
  features/
    checkout/
      components/                 # chỉ dùng trong checkout
      hooks/
      api.ts
      types.ts
      utils.ts
  components/ui/                  # primitive dùng chung: Button, Input, Dialog
  lib/                            # fetch client, format, guard — không phụ thuộc UI
  hooks/                          # hook dùng chung thật sự
```

Nguyên tắc phụ thuộc: `features/*` được dùng `components/ui` và `lib`, nhưng `components/ui` **không** được import từ `features/*`. Hai feature không import trực tiếp lẫn nhau — phần dùng chung nâng lên `lib`/`components`.

Đừng tạo sẵn cấu trúc này cho một app 10 file. Bắt đầu phẳng, tách khi bắt đầu đau.

## Thiết kế component API

**Extend element gốc** để không phải khai lại prop HTML:

```tsx
type ButtonProps = React.ComponentProps<"button"> & {
  variant?: "primary" | "ghost" | "danger";
  loading?: boolean;
};

export function Button({ variant = "primary", loading, children, ...rest }: ButtonProps) {
  return (
    <button
      {...rest}
      disabled={rest.disabled ?? loading}
      aria-busy={loading || undefined}
      className={cn(styles.base, styles[variant], rest.className)}
    >
      {loading ? <Spinner aria-hidden /> : null}
      {children}
    </button>
  );
}
```

Điểm đáng chú ý: `...rest` đặt trước để caller override được, `className` được merge chứ không bị ghi đè, và `loading` tự kéo theo `disabled` + `aria-busy` để không ai phải nhớ.

**Boolean prop tăng theo hàm mũ.** `isCompact` + `hasIcon` + `showFooter` = 8 tổ hợp phải kiểm. Khi đến prop boolean thứ ba, chuyển sang slot:

```tsx
// ❌
<Card title="A" subtitle="B" hasAvatar showActions actionsAlign="right" />

// ✅
<Card>
  <Card.Header avatar={<Avatar src={u.src} />}>
    <Card.Title>A</Card.Title>
  </Card.Header>
  <Card.Footer align="right"><Button>Lưu</Button></Card.Footer>
</Card>
```

**Compound component** dùng khi các phần cần chia sẻ state ngầm (Tabs, Accordion, Select). Giữ state trong một Context nội bộ của component đó — đây là ca dùng Context đúng đắn, vì phạm vi nhỏ và state ít đổi.

## Khi nào tách component

Tách khi có **một** trong các dấu hiệu sau, không tách chỉ vì file dài:

- Một phần có state riêng mà phần còn lại không quan tâm (tách xong bớt re-render).
- Một phần được dùng ở chỗ thứ hai.
- Bạn phải cuộn lên cuộn xuống để hiểu một nhánh JSX.
- Có thể đặt tên cho nó bằng một danh từ miền nghiệp vụ (`OrderSummary`, `SeatPicker`) — nếu chỉ nghĩ ra được `Wrapper2`, có lẽ chưa nên tách.

Đừng tách thành `<UserCardTop>` / `<UserCardBottom>`: chia theo vị trí chứ không theo trách nhiệm là abstraction rỗng.

## Tách logic ra hook

```tsx
function useDisclosure(initial = false) {
  const [isOpen, setOpen] = useState(initial);
  return {
    isOpen,
    open: useCallback(() => setOpen(true), []),
    close: useCallback(() => setOpen(false), []),
    toggle: useCallback(() => setOpen((v) => !v), []),
  };
}
```

Hook tốt: tên bắt đầu bằng `use`, trả về API ổn định, không render gì, không phụ thuộc vào một component cụ thể. Nếu hook chứa JSX hoặc chỉ dùng được ở đúng một chỗ, giữ logic tại chỗ thay vì tạo abstraction.

## Error & Suspense boundary theo vùng

Chia boundary theo mức độ quan trọng: cả trang nên chết vì lỗi checkout, nhưng không nên chết vì widget "sản phẩm gợi ý".

```tsx
<ErrorBoundary fallback={<SectionError onRetry={reset} />}>
  <Suspense fallback={<RecommendationsSkeleton />}>
    <Recommendations />
  </Suspense>
</ErrorBoundary>
```

Skeleton nên có cùng kích thước với nội dung thật, nếu không sẽ gây layout shift (ảnh hưởng CLS và cảm giác "trang nhảy").

## Server Components (Next App Router)

- Mặc định là Server Component. Chỉ thêm `"use client"` ở lá cây, nơi thật sự cần state/effect/event — đừng đặt ở layout rồi client-hóa cả nhánh.
- Fetch dữ liệu ở server, truyền xuống dữ liệu đã serialize được (không truyền function, class, Date phức tạp qua boundary).
- Secret, SDK server-side chỉ tồn tại trong Server Component / route handler.
- `use client` không có nghĩa là "không SSR" — component đó vẫn được render trên server rồi hydrate; đừng đọc `window` khi render.