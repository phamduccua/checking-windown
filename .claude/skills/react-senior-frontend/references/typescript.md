# TypeScript trong React

Mục tiêu không phải "gõ nhiều type", mà là làm cho **trạng thái sai không compile được**.

## Một nguồn sự thật cho type

Suy ra type từ nơi định nghĩa dữ liệu, đừng khai lại song song:

```ts
const userSchema = z.object({ id: z.string(), name: z.string(), role: z.enum(["admin", "member"]) });
type User = z.infer<typeof userSchema>;        // schema đổi → type đổi theo
```

Tương tự: `type Theme = keyof typeof tokens.colors`, `type Status = (typeof STATUSES)[number]`.

## Discriminated union thay cho boolean rời rạc

```ts
// ❌ cho phép { isLoading: true, error: "..." , data: {...} } — vô nghĩa
type Bad = { isLoading: boolean; error?: string; data?: User };

// ✅ compiler chặn tổ hợp sai, và narrow giúp bạn trong JSX
type Result =
  | { status: "loading" }
  | { status: "error"; error: string }
  | { status: "success"; data: User };
```

Áp dụng cho cả props: một component vừa nhận `href` vừa nhận `onClick` nên chia thành hai nhánh union thay vì để cả hai optional.

## Props: extend, đừng khai lại

```tsx
type InputProps = Omit<React.ComponentProps<"input">, "size"> & { size?: "sm" | "md" };
type LinkProps = React.ComponentProps<typeof Link> & { variant?: "inline" | "block" };
```

`React.FC` không cần thiết (và làm generic component khó viết) — khai props trực tiếp trên tham số hàm.

## Generic component khi cần giữ quan hệ type

```tsx
type SelectProps<T> = {
  items: readonly T[];
  getKey: (item: T) => string;
  renderItem: (item: T) => React.ReactNode;
  onSelect: (item: T) => void;                 // T ở đây khớp với items, không phải any
};

export function Select<T>({ items, getKey, renderItem, onSelect }: SelectProps<T>) { /* ... */ }
```

## Thay vì `any`

| Tình huống | Cách làm |
| --- | --- |
| Dữ liệu từ API | validate bằng zod ở biên, bên trong app dùng type đã parse |
| Giá trị chưa biết | `unknown` + type guard, không `any` |
| Thư viện thiếu type | khai `declare module` hẹp cho phần đang dùng |
| Cast cho nhanh | sửa type gốc; `as unknown as X` là ghi nhận nợ, phải kèm comment lý do |

## Narrow hữu ích

```ts
function assertNever(x: never): never {
  throw new Error(`Unhandled case: ${JSON.stringify(x)}`);
}

switch (result.status) {
  case "loading": return <Skeleton />;
  case "error":   return <Error message={result.error} />;
  case "success": return <List data={result.data} />;
  default:        return assertNever(result);   // thêm case mới → lỗi compile ngay
}
```

## Vài thói quen nhỏ có ích

- `satisfies` để vừa kiểm tra vừa giữ literal type: `const config = {...} satisfies Config`.
- Bật `noUncheckedIndexedAccess` nếu repo cho phép: `arr[0]` sẽ là `T | undefined`, đúng với thực tế.
- Event handler: `React.ChangeEvent<HTMLInputElement>`, `React.FormEvent<HTMLFormElement>` — không `(e: any)`.
- Ref: `useRef<HTMLDivElement>(null)`; ref cho giá trị mutable dùng `useRef<number>(0)`.
- `ReactNode` cho "bất cứ thứ gì render được"; `ReactElement` chỉ khi thật sự cần một element.