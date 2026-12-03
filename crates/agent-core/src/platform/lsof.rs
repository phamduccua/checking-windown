//! Đọc danh sách kết nối TCP từ `lsof` (macOS). Tách riêng để test được trên mọi hệ điều hành.

use std::net::IpAddr;

/// Đọc đầu ra `lsof -F pn`: dòng `p<pid>` mở đầu một tiến trình, `n<local>-><remote>` là một kết nối.
pub fn parse_lsof(text: &str) -> Vec<(IpAddr, u32)> {
    let mut out = Vec::new();
    let mut pid: Option<u32> = None;
    for line in text.lines() {
        match line.split_at_checked(1) {
            Some(("p", rest)) => pid = rest.parse().ok(),
            Some(("n", rest)) => {
                let (Some(pid), Some((_, remote))) = (pid, rest.split_once("->")) else { continue };
                if let Some(ip) = parse_host_port(remote) {
                    out.push((ip, pid));
                }
            }
            _ => {}
        }
    }
    out
}

/// `1.2.3.4:443` hoặc `[2001:db8::1]:443` -> IP. IPv4 ánh xạ qua IPv6 đưa về IPv4.
fn parse_host_port(s: &str) -> Option<IpAddr> {
    let host = match s.strip_prefix('[') {
        Some(rest) => rest.split_once(']')?.0,
        None => s.rsplit_once(':')?.0,
    };
    let ip: IpAddr = host.parse().ok()?;
    Some(match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsof_output() {
        let text = "p123\nf10\nn10.0.0.2:50123->142.250.1.1:443\nf11\nn[fe80::1]:5000->[2606:4700::1]:443\n\
                    p456\nf3\nn[::ffff:10.0.0.2]:1->[::ffff:1.2.3.4]:443\nnbad\n";
        let got = parse_lsof(text);
        assert_eq!(
            got,
            vec![
                ("142.250.1.1".parse().unwrap(), 123),
                ("2606:4700::1".parse().unwrap(), 123),
                ("1.2.3.4".parse().unwrap(), 456),
            ]
        );
    }
}
