//! Gắn header `X-App-Token` (exam token của lần làm bài) và `username` (mã sinh viên đã đăng nhập ứng dụng)
//! vào mọi request tới domain được phép, giống bản Electron cũ. aicode đối chiếu hai header này với nhau
//! (thiếu `username` thì aicode trả 403 "Username không hợp lệ với X-App-Token").
//! Trang thi (aicode, aichallenge...) gửi token này lên `/api/app-tokens/check-active` để biết request đến từ
//! ứng dụng thi. Chỉ gắn cho domain được phép, để token không lộ ra trang bên ngoài.

use tauri::{Runtime, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_22, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
};
use webview2_com::{take_pwstr, WebResourceRequestedEventHandler};
use windows::core::{Interface, HSTRING, PWSTR};

use crate::domains::url_allowed;

pub fn install_exam_headers<R: Runtime>(
    window: &WebviewWindow<R>,
    token: String,
    username: String,
    allowed: Vec<String>,
) -> tauri::Result<()> {
    window.with_webview(move |pw| unsafe {
        let core = match pw.controller().CoreWebView2() {
            Ok(core) => core,
            Err(e) => {
                tracing::error!("không lấy được CoreWebView2: {e}");
                return;
            }
        };
        mark_user_agent(&core);

        let filter = HSTRING::from("*");
        // Bản WebView2 mới: lọc cả request của iframe và worker; bản cũ chỉ lọc request của trang chính.
        let added = match core.cast::<ICoreWebView2_22>() {
            Ok(core22) => core22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                &filter,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            ),
            Err(_) => core.AddWebResourceRequestedFilter(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL),
        };
        if let Err(e) = added {
            tracing::error!("không thêm được bộ lọc request: {e}");
            return;
        }

        let token_name = HSTRING::from("X-App-Token");
        let token_value = HSTRING::from(token.as_str());
        let user_name = HSTRING::from("username");
        let user_value = HSTRING::from(username.as_str());
        let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let request = args.Request()?;
            let mut uri = PWSTR::null();
            request.Uri(&mut uri)?;
            let uri = take_pwstr(uri);
            let allowed_target = uri.parse().map(|u| url_allowed(&u, &allowed)).unwrap_or(false);
            if allowed_target && uri.starts_with("http") {
                let headers = request.Headers()?;
                headers.SetHeader(&token_name, &token_value)?;
                headers.SetHeader(&user_name, &user_value)?;
            }
            Ok(())
        }));
        let mut registration = 0i64;
        if let Err(e) = core.add_WebResourceRequested(&handler, &mut registration) {
            tracing::error!("không đăng ký được WebResourceRequested: {e}");
        }
    })
}

/// Dấu hiệu trong user-agent để trang thi nhận ra đang mở trong ứng dụng thi.
/// aicode (trang cuộc thi use_app=YES) tìm chuỗi `app-checking-token` hoặc `electron` trong user-agent;
/// bản Electron cũ có sẵn `electron`, còn WebView2 có user-agent giống Edge nên phải gắn thêm.
/// Đây chỉ là tín hiệu cho giao diện; kiểm tra thật vẫn là X-App-Token phía server.
pub const USER_AGENT_MARKER: &str = "CheckingAIPTIT app-checking-token";

pub fn user_agent_with_marker(current: &str) -> String {
    if current.contains("app-checking-token") {
        return current.to_string();
    }
    let version = env!("CARGO_PKG_VERSION");
    format!("{} {USER_AGENT_MARKER}/{version}", current.trim_end())
}

unsafe fn mark_user_agent(core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings2;
    let result = (|| -> windows::core::Result<()> {
        let settings: ICoreWebView2Settings2 = core.Settings()?.cast()?;
        let mut current = PWSTR::null();
        settings.UserAgent(&mut current)?;
        let ua = user_agent_with_marker(&take_pwstr(current));
        settings.SetUserAgent(&HSTRING::from(ua.as_str()))
    })();
    if let Err(e) = result {
        tracing::error!("không gắn được user-agent của ứng dụng thi: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_is_appended_once() {
        let edge = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
        let ua = user_agent_with_marker(edge);
        assert!(ua.starts_with(edge));
        assert!(ua.to_lowercase().contains("app-checking-token"));
        assert_eq!(user_agent_with_marker(&ua), ua);
    }
}
