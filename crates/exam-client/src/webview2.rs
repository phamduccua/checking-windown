//! Gắn header `X-App-Token` (exam token của lần làm bài) vào mọi request tới domain được phép.
//! Trang thi (aicode, aichallenge...) gửi token này lên `/api/app-tokens/check-active` để biết request đến từ
//! ứng dụng thi. Chỉ gắn cho domain được phép, để token không lộ ra trang bên ngoài.

use tauri::{Runtime, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_22, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
};
use webview2_com::{take_pwstr, WebResourceRequestedEventHandler};
use windows::core::{Interface, HSTRING, PWSTR};

use crate::domains::url_allowed;

pub fn install_app_token_header<R: Runtime>(
    window: &WebviewWindow<R>,
    token: String,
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

        let header_name = HSTRING::from("X-App-Token");
        let header_value = HSTRING::from(token.as_str());
        let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let request = args.Request()?;
            let mut uri = PWSTR::null();
            request.Uri(&mut uri)?;
            let uri = take_pwstr(uri);
            let allowed_target = uri.parse().map(|u| url_allowed(&u, &allowed)).unwrap_or(false);
            if allowed_target && uri.starts_with("http") {
                request.Headers()?.SetHeader(&header_name, &header_value)?;
            }
            Ok(())
        }));
        let mut registration = 0i64;
        if let Err(e) = core.add_WebResourceRequested(&handler, &mut registration) {
            tracing::error!("không đăng ký được WebResourceRequested: {e}");
        }
    })
}
