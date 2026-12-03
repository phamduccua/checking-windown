//! macOS (WKWebView): nạp trang thi đầu tiên kèm header `X-App-Token` và `username`.
//!
//! WKWebView không có API sửa header cho mọi request như WebView2 (`WebResourceRequested`), nên trên macOS:
//! - trang đầu tiên được nạp bằng `loadRequest` với `NSURLRequest` có sẵn hai header (file này);
//! - request `fetch` / `XMLHttpRequest` của trang thi được gắn header bằng script (`marker::exam_headers_script`);
//! - user-agent có dấu hiệu ứng dụng thi được đặt khi tạo cửa sổ (`marker::MACOS_WEBKIT_USER_AGENT`).

use objc2_foundation::{NSMutableURLRequest, NSString, NSURL};
use objc2_web_kit::WKWebView;
use tauri::{Runtime, Url, WebviewWindow};

/// Nạp `url` trong cửa sổ thi; gắn header chỉ khi `with_headers` (URL thuộc domain của ca thi).
pub fn load_exam_page<R: Runtime>(
    window: &WebviewWindow<R>,
    url: &Url,
    token: String,
    username: String,
    with_headers: bool,
) -> tauri::Result<()> {
    let url = url.to_string();
    window.with_webview(move |pw| {
        // SAFETY: trên macOS `inner()` là con trỏ WKWebView còn sống; closure chạy trên luồng chính.
        let webview: &WKWebView = unsafe { &*pw.inner().cast::<WKWebView>() };
        let Some(ns_url) = NSURL::URLWithString(&NSString::from_str(&url)) else {
            tracing::error!("URL trang thi không hợp lệ với WKWebView: {url}");
            return;
        };
        let request = NSMutableURLRequest::requestWithURL(&ns_url);
        if with_headers {
            request.setValue_forHTTPHeaderField(Some(&NSString::from_str(&token)), &NSString::from_str("X-App-Token"));
            request.setValue_forHTTPHeaderField(Some(&NSString::from_str(&username)), &NSString::from_str("username"));
        }
        // SAFETY: request hợp lệ; WKWebView giữ tham chiếu riêng.
        if unsafe { webview.loadRequest(&request) }.is_none() {
            tracing::error!("WKWebView không nạp được trang thi");
        }
    })
}
