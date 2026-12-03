//! Kiểm tra URL có thuộc domain được phép của ca thi không.

use tauri::Url;

/// Host đặc biệt để thanh công cụ trong trang thi gửi lệnh về ứng dụng (trang thi không có IPC):
/// thanh công cụ điều hướng tới `https://exam-client.invalid/<lệnh>`, `on_navigation` chặn lại và xử lý.
/// TLD `.invalid` không bao giờ phân giải được (RFC 2606).
pub const CONTROL_HOST: &str = "exam-client.invalid";

/// `allowed` gồm domain chính xác (`aicode.ptit.edu.vn`) hoặc wildcard (`*.ptit.edu.vn`, khớp cả `ptit.edu.vn`).
pub fn host_allowed(host: &str, allowed: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    allowed.iter().any(|rule| {
        let rule = rule.trim().to_ascii_lowercase();
        match rule.strip_prefix("*.") {
            Some(base) => host == base || host.ends_with(&format!(".{base}")),
            None => host == rule,
        }
    })
}

pub fn url_allowed(url: &Url, allowed: &[String]) -> bool {
    match url.scheme() {
        "https" | "http" => url.host_str().is_some_and(|h| host_allowed(h, allowed)),
        // Trang trống và nội dung nội tuyến do chính trang thi tạo ra.
        "about" | "data" | "blob" => true,
        _ => false,
    }
}

/// Trang đăng nhập "Email PTIT" của trang thi: aicode -> Keycloak PTIT (`gwdu.ptit.edu.vn`) -> Microsoft 365 -> quay về.
/// Chỉ cho *điều hướng* tới, không gắn `X-App-Token`/`username` (header chỉ gắn cho domain của ca thi),
/// để token thi không lộ ra ngoài. Giữ danh sách hẹp: chỉ các host của luồng đăng nhập.
pub const SSO_HOSTS: &[&str] = &[
    "gwdu.ptit.edu.vn",
    "login.microsoftonline.com",
    "login.microsoft.com",
    "login.live.com",
];

/// URL được phép mở trong cửa sổ thi: domain của ca thi hoặc trang đăng nhập SSO (chỉ https).
pub fn navigation_allowed(url: &Url, allowed: &[String]) -> bool {
    url_allowed(url, allowed)
        || (url.scheme() == "https" && url.host_str().is_some_and(|h| SSO_HOSTS.iter().any(|s| h.eq_ignore_ascii_case(s))))
}

/// Lệnh từ thanh công cụ, vd `https://exam-client.invalid/exit` -> `Some("exit")`.
pub fn control_action(url: &Url) -> Option<String> {
    (url.host_str() == Some(CONTROL_HOST)).then(|| url.path().trim_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Vec<String> {
        vec!["aicode.ptit.edu.vn".into(), "*.cdn.ptit.edu.vn".into()]
    }

    #[test]
    fn matches_exact_and_wildcard() {
        assert!(host_allowed("aicode.ptit.edu.vn", &rules()));
        assert!(host_allowed("AICODE.ptit.edu.vn.", &rules()));
        assert!(host_allowed("a.cdn.ptit.edu.vn", &rules()));
        assert!(host_allowed("cdn.ptit.edu.vn", &rules()));
        assert!(!host_allowed("evil-aicode.ptit.edu.vn", &rules()));
        assert!(!host_allowed("aicode.ptit.edu.vn.evil.com", &rules()));
        assert!(!host_allowed("chatgpt.com", &rules()));
        assert!(!host_allowed("xcdn.ptit.edu.vn", &rules()));
    }

    #[test]
    fn checks_scheme() {
        let ok = |s: &str| url_allowed(&s.parse().unwrap(), &rules());
        assert!(ok("https://aicode.ptit.edu.vn/code/"));
        assert!(ok("about:blank"));
        assert!(!ok("file:///C:/Windows/win.ini"));
        assert!(!ok("https://chatgpt.com/"));
    }

    #[test]
    fn sso_is_navigable_but_not_an_exam_domain() {
        let nav = |s: &str| navigation_allowed(&s.parse().unwrap(), &rules());
        assert!(nav("https://aicode.ptit.edu.vn/code/"));
        assert!(nav("https://gwdu.ptit.edu.vn/sso/realms/ptit/protocol/openid-connect/auth"));
        assert!(nav("https://login.microsoftonline.com/x/oauth2/v2.0/authorize"));
        assert!(!nav("http://login.microsoftonline.com/"));
        assert!(!nav("https://chatgpt.com/"));
        assert!(!nav("https://copilot.microsoft.com/"));
        // Header thi vẫn chỉ gắn cho domain của ca.
        assert!(!url_allowed(&"https://gwdu.ptit.edu.vn/".parse().unwrap(), &rules()));
    }

    #[test]
    fn parses_control_url() {
        assert_eq!(control_action(&"https://exam-client.invalid/exit".parse().unwrap()).as_deref(), Some("exit"));
        assert_eq!(control_action(&"https://aicode.ptit.edu.vn/exit".parse().unwrap()), None);
    }
}
