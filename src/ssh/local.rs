//! 접속 대상이 이 컴퓨터 자신인지 판별한다.
//!
//! 같은 장비에 SFTP 로 접속하면 로컬 목록과 원격 목록이 같은 파일을 양쪽에 보여 주게 되어
//! (같은 폴더를 양쪽에 열면) 이동·삭제가 위험하다. 그래서 접속 전에 "같은 곳"임을 알리고
//! 연결하지 않는다.

use std::net::{IpAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

/// 이름 풀이(DNS)를 기다리는 최대 시간 — 입력 처리 중 화면이 멈추지 않게 짧게 끊는다.
const RESOLVE_TIMEOUT: Duration = Duration::from_millis(300);

/// `host` 가 이 컴퓨터 자신을 가리키는지 — 루프백 이름(`localhost`), 루프백·미지정 주소,
/// 이 컴퓨터의 이름, 또는 이 컴퓨터의 주소로 풀리는 이름이면 true.
pub fn is_local_host(host: &str, port: u16) -> bool {
    let host = host.trim().trim_matches(|c| c == '[' || c == ']');
    if host.is_empty() {
        return false;
    }
    let lower = host.to_ascii_lowercase();
    if is_localhost_name(&lower) {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip.is_loopback() || ip.is_unspecified() || ip_is_ours(ip, port);
    }
    if let Some(name) = local_hostname() {
        let name = name.to_ascii_lowercase();
        let short = name.split('.').next().unwrap_or("");
        if lower == name || (!short.is_empty() && lower == short) {
            return true;
        }
    }
    resolve_with_timeout(host, port)
        .into_iter()
        .any(|ip| ip.is_loopback() || ip.is_unspecified() || ip_is_ours(ip, port))
}

/// 이름이 루프백을 뜻하는지(`localhost`, `localhost.localdomain`, IPv6 루프백 이름).
fn is_localhost_name(lower: &str) -> bool {
    matches!(
        lower,
        "localhost" | "localhost.localdomain" | "ip6-localhost" | "ip6-loopback" | "0.0.0.0" | "::"
    )
}

/// 그 주소가 이 컴퓨터의 것인지 — 같은 주소로 UDP 소켓을 "연결"해 보면 운영체제가 고르는
/// 출발지 주소가 그 주소면 이 컴퓨터의 주소다(패킷은 보내지 않는다).
fn ip_is_ours(ip: IpAddr, port: u16) -> bool {
    let bind = match ip {
        IpAddr::V4(_) => "0.0.0.0:0",
        IpAddr::V6(_) => "[::]:0",
    };
    let Ok(sock) = UdpSocket::bind(bind) else {
        return false;
    };
    if sock.connect((ip, port)).is_err() {
        return false;
    }
    sock.local_addr().map(|a| a.ip() == ip).unwrap_or(false)
}

/// 이 컴퓨터의 이름(짧은 이름일 수도 있다). 알 수 없으면 None.
fn local_hostname() -> Option<String> {
    // Linux 는 커널이 알려 준다.
    if let Ok(name) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        let name = name.trim().to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    // Windows(`COMPUTERNAME`)·일부 셸(`HOSTNAME`).
    for var in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(name) = std::env::var(var) {
            let name = name.trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    // 그 밖의 OS — 외부 명령(실패하면 None).
    let out = std::process::Command::new("hostname").output().ok()?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// 이름을 주소로 풀어 본다(최대 `RESOLVE_TIMEOUT`). 못 풀면 빈 목록.
fn resolve_with_timeout(host: &str, port: u16) -> Vec<IpAddr> {
    let (tx, rx) = std::sync::mpsc::channel();
    let host_owned = host.to_string();
    std::thread::spawn(move || {
        let addrs: Vec<IpAddr> = (host_owned.as_str(), port)
            .to_socket_addrs()
            .map(|it| it.map(|a| a.ip()).collect())
            .unwrap_or_default();
        let _ = tx.send(addrs);
    });
    rx.recv_timeout(RESOLVE_TIMEOUT).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_names_and_addresses_are_local() {
        for host in [
            "localhost",
            "LOCALHOST",
            "localhost.localdomain",
            "127.0.0.1",
            "127.0.1.1",
            "::1",
            "[::1]",
            "0.0.0.0",
            " ip6-localhost ",
        ] {
            assert!(is_local_host(host, 22), "{host} 는 이 컴퓨터다");
        }
    }

    #[test]
    fn this_machines_name_is_local() {
        if let Some(name) = local_hostname() {
            assert!(is_local_host(&name, 22), "이 컴퓨터 이름: {name}");
            let short = name.split('.').next().unwrap_or(&name).to_string();
            assert!(is_local_host(&short, 22), "짧은 이름: {short}");
        }
    }

    #[test]
    fn foreign_addresses_and_unknown_names_are_not_local() {
        // 문서용 예약 주소(TEST-NET-3) — 이 컴퓨터 주소일 수 없다.
        assert!(!is_local_host("203.0.113.7", 22));
        assert!(!is_local_host("not-a-real-host.invalid", 22));
        assert!(!is_local_host("", 22));
    }
}
