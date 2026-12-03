//! Phần dùng chung của mọi hệ điều hành để trang thi nhận ra ứng dụng thi: dấu hiệu trong user-agent và
//! (trên macOS) đoạn script gắn header `X-App-Token` / `username` vào request của trang thi.

/// Dấu hiệu trong user-agent để trang thi nhận ra đang mở trong ứng dụng thi.
/// aicode (trang cuộc thi use_app=YES) tìm chuỗi `app-checking-token` hoặc `electron` trong user-agent;
/// bản Electron cũ có sẵn `electron`, còn WebView2 (giống Edge) và WKWebView (giống Safari) phải gắn thêm.
/// Đây chỉ là tín hiệu cho giao diện; kiểm tra thật vẫn là X-App-Token phía server.
pub const USER_AGENT_MARKER: &str = "CheckingAIPTIT app-checking-token";

pub fn user_agent_with_marker(current: &str) -> String {
    if current.contains("app-checking-token") {
        return current.to_string();
    }
    let version = env!("CARGO_PKG_VERSION");
    format!("{} {USER_AGENT_MARKER}/{version}", current.trim_end())
}

/// User-agent mặc định của WKWebView trên macOS (WebKit giữ cố định chuỗi này từ macOS 10.15).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MACOS_WEBKIT_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";

/// Script chạy đầu mỗi trang (mọi khung) của cửa sổ thi trên macOS. WKWebView không cho sửa header của
/// request như WebView2, nên gắn `X-App-Token` và `username` ngay trong `fetch` / `XMLHttpRequest`.
/// Chỉ khung thuộc domain của ca thi mới gắn, và chỉ cho request tới domain của ca thi (giống bản Windows),
/// để token không lộ ra trang bên ngoài (vd trang đăng nhập SSO).
///
/// Khác bản Windows: request khác origin (vd API ở subdomain khác) sẽ có preflight CORS, nên server phải cho
/// phép hai header này trong `Access-Control-Allow-Headers`. Điều hướng trang (bấm link) không có header;
/// trang đầu tiên được nạp kèm header bằng `loadRequest` (xem `wkwebview.rs`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn exam_headers_script(token: &str, username: &str, allowed: &[String]) -> String {
    format!(
        r#"(function () {{
  var TOKEN = {token}, USER = {user}, ALLOWED = {allowed};
  function hostAllowed(h) {{
    h = String(h).replace(/\.$/, "").toLowerCase();
    return ALLOWED.some(function (r) {{
      r = String(r).trim().toLowerCase();
      if (r.indexOf("*.") === 0) {{ var b = r.slice(2); return h === b || h.slice(-(b.length + 1)) === "." + b; }}
      return h === r;
    }});
  }}
  function wants(url) {{
    try {{
      var u = new URL(String(url), location.href);
      return (u.protocol === "https:" || u.protocol === "http:") && hostAllowed(u.hostname);
    }} catch (e) {{ return false; }}
  }}
  if (window.__examHeadersInstalled || !wants(location.href)) return;
  Object.defineProperty(window, "__examHeadersInstalled", {{ value: true }});

  var origFetch = window.fetch;
  if (origFetch) {{
    window.fetch = function (input, init) {{
      var isReq = typeof Request !== "undefined" && input instanceof Request;
      if (!wants(isReq ? input.url : input)) return origFetch.apply(this, arguments);
      var headers = new Headers((init && init.headers) || (isReq ? input.headers : undefined));
      headers.set("X-App-Token", TOKEN);
      headers.set("username", USER);
      return origFetch.call(this, input, Object.assign({{}}, init, {{ headers: headers }}));
    }};
  }}

  var origOpen = XMLHttpRequest.prototype.open, origSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url) {{
    this.__examUrl = url;
    return origOpen.apply(this, arguments);
  }};
  XMLHttpRequest.prototype.send = function () {{
    if (wants(this.__examUrl)) {{
      try {{ this.setRequestHeader("X-App-Token", TOKEN); this.setRequestHeader("username", USER); }} catch (e) {{}}
    }}
    return origSend.apply(this, arguments);
  }};
}})();"#,
        token = js_string(token),
        user = js_string(username),
        allowed = serde_json::to_string(allowed).unwrap_or_else(|_| "[]".into()),
    )
}

/// Chuỗi JSON cũng là chuỗi JavaScript hợp lệ.
fn js_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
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

    #[test]
    fn headers_script_embeds_values_as_js_literals() {
        let js = exam_headers_script("tok\"en", "B21DCCN001", &["aicode.ptit.edu.vn".into(), "*.ptit.edu.vn".into()]);
        assert!(js.contains(r#"var TOKEN = "tok\"en", USER = "B21DCCN001", ALLOWED = ["aicode.ptit.edu.vn","*.ptit.edu.vn"];"#));
        assert!(js.contains("X-App-Token"));
        assert_eq!(js.matches('{').count(), js.matches('}').count());
    }

    #[test]
    fn macos_user_agent_gets_marker() {
        assert!(user_agent_with_marker(MACOS_WEBKIT_USER_AGENT).contains("app-checking-token"));
    }
}
