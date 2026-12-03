# Performance & Accessibility

## Thứ tự tối ưu (đừng đảo thứ tự)

1. **Đo trước.** React DevTools Profiler ("Highlight updates" để thấy cái gì re-render), Lighthouse, Network tab. Không có số liệu thì mọi tối ưu chỉ là mê tín.
2. **Bớt việc phải làm.** Gọi ít API hơn, trả ít dữ liệu hơn, phân trang, debounce input, đừng render 5000 dòng cùng lúc.
3. **Sửa kiến trúc.** Đẩy state xuống thấp, tách component, đưa phần tĩnh ra khỏi vùng hay đổi. Thường hiệu quả hơn memo rất nhiều.
4. **Rồi mới memo.** `useMemo`/`useCallback`/`memo` là bước cuối, cho trường hợp đã đo và còn chậm.

```tsx
// ❌ mọi ký tự gõ vào làm cả <HeavyList> re-render
function Page() {
  const [q, setQ] = useState("");
  return (<><input value={q} onChange={e => setQ(e.target.value)} /><HeavyList /></>);
}

// ✅ cô lập state vào component nhỏ — không cần memo gì cả
function Page() { return (<><SearchBox /><HeavyList /></>); }
```

## React Compiler

Nếu repo đã bật React Compiler (React 19+), phần lớn `useMemo`/`useCallback` thủ công là dư thừa — kiểm tra config trước khi rải memo. Vẫn cần tự lo: hiệu năng thuật toán, kích thước bundle, số lượng request, virtualization.

## Danh sách lớn

- Trên ~100–200 item có DOM phức tạp: virtualize (`@tanstack/react-virtual`, `react-window`).
- `key` là id ổn định từ dữ liệu, không phải index, không phải `Math.random()`.
- Tính toán per-item (format tiền, parse ngày) làm một lần ở ngoài, không gọi lại mỗi lần render từng dòng.

## Bundle

- Code-split theo route mặc định; `lazy()` + `Suspense` cho phần nặng ít dùng (editor, chart, map, modal phức tạp).
- Import có chọn lọc: `import debounce from "lodash/debounce"`, không `import _ from "lodash"`.
- Kiểm tra trước khi thêm dependency: có bao nhiêu KB, có tree-shakeable, có thể viết 20 dòng thay thế?
- Đặt ngân sách và kiểm: `npx vite-bundle-visualizer`, `@next/bundle-analyzer`.

## Core Web Vitals

- **LCP**: ảnh hero dùng `next/image` (hoặc `<img>` có `width`/`height`, `fetchpriority="high"`), preload font, tránh chặn render.
- **CLS**: mọi ảnh/iframe/skeleton có kích thước cố định; không chèn banner đẩy nội dung xuống; font dùng `font-display: swap` + fallback metric gần nhau.
- **INP**: không chạy tính toán nặng trong event handler; chia việc (`startTransition` cho update không gấp), debounce/throttle input và scroll.

## Accessibility — mức tối thiểu không thương lượng

| Hạng mục | Yêu cầu |
| --- | --- |
| Element | Dùng đúng thẻ: `button` để hành động, `a[href]` để điều hướng. Không `div` có `onClick`. |
| Label | Mọi input có `<label htmlFor>`; icon-button có `aria-label`; icon trang trí có `aria-hidden="true"`. |
| Focus | Không xóa outline mà không thay bằng style rõ hơn (`:focus-visible`). Thứ tự tab theo thứ tự đọc. |
| Modal / drawer | Focus vào trong khi mở, trap focus, Escape đóng, trả focus về trigger, `aria-modal` + `role="dialog"`, khóa scroll nền. |
| Ảnh | `alt` mô tả nội dung; ảnh trang trí để `alt=""`. |
| Thay đổi động | Thông báo toast/lỗi đặt trong vùng `aria-live="polite"` (hoặc `role="alert"` cho lỗi). |
| Màu | Contrast ≥ 4.5:1 cho text thường; không dùng **chỉ** màu để truyền thông tin (thêm icon/chữ). |
| Motion | Tôn trọng `@media (prefers-reduced-motion: reduce)`. |
| Heading | Một `h1` mỗi trang, không nhảy cấp để lấy kích thước chữ — dùng class. |

Cách kiểm nhanh, không cần tool: rút chuột ra, dùng Tab đi hết luồng chính. Nếu không hoàn thành được task hoặc không thấy focus ở đâu, chưa đạt.

## Ảnh & font

- Ảnh: định dạng hiện đại (AVIF/WebP), đúng kích thước hiển thị, `loading="lazy"` cho ảnh dưới màn đầu, luôn có `width`/`height`.
- Font: self-host hoặc dùng cơ chế của framework, giới hạn số weight, subset ký tự (quan trọng với tiếng Việt — thiếu subset `vietnamese` sẽ rơi về fallback ở các chữ có dấu).