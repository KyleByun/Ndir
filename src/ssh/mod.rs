//! SFTP 서버 전송: SSH 연결(`connect`), SFTP 조작(`sftp`), `~/.ssh/config` 파서(`ssh_config`).
//!
//! 모든 네트워크 호출은 워커 스레드에서 현재 스레드 tokio 런타임으로 돈다
//! (UI 는 기존처럼 `mpsc` 를 폴링만 하고 블로킹되지 않는다).

pub mod compare;
pub mod connect;
pub mod content;
#[cfg(test)]
mod flow_tests;
pub mod local;
pub mod probe;
pub mod session;
pub mod sftp;
pub mod ssh_config;
#[cfg(test)]
mod ssh_tests;
#[cfg(test)]
mod test_sshd;
pub mod transfer;
#[cfg(test)]
mod upload_tests;

use std::fmt;

/// SSH/SFTP 작업이 실패한 이유. UI 에는 `Display` 문장을 그대로 보여 준다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshError {
    /// 호스트 이름을 풀지 못했다.
    Dns(String),
    /// 연결/응답이 제한 시간 안에 오지 않았다.
    Timeout(u64),
    /// 서버 호스트 키를 처음 본다 — 지문을 보여 주고 사용자가 신뢰해야 한다.
    HostKeyUnknown(String),
    /// 저장된 지문과 서버의 키가 다르다(중간자 공격 가능).
    HostKeyChanged(String),
    /// 인증 실패(또는 시도할 자격증명이 없다).
    AuthFailed(String),
    /// 비밀번호 인증인데 비밀번호가 없다(입력 단계가 필요하다).
    PasswordRequired,
    /// 키 파일을 읽지 못했거나 passphrase 가 필요하다.
    KeyError(String),
    /// SFTP 서브시스템/프로토콜 오류.
    Sftp(String),
    /// 그 밖의 입출력/네트워크 오류.
    Io(String),
}

impl fmt::Display for SshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SshError::Dns(h) => write!(f, "cannot resolve {h}"),
            SshError::Timeout(ms) => write!(f, "connection timed out after {}s", ms / 1000),
            SshError::HostKeyUnknown(fp) => write!(f, "unknown host key {fp}"),
            SshError::HostKeyChanged(fp) => {
                write!(f, "host key changed ({fp}) — refusing to connect")
            }
            SshError::AuthFailed(why) => write!(f, "authentication failed: {why}"),
            SshError::PasswordRequired => write!(f, "password required"),
            SshError::KeyError(why) => write!(f, "key error: {why}"),
            SshError::Sftp(why) => write!(f, "SFTP error: {why}"),
            SshError::Io(why) => write!(f, "network error: {why}"),
        }
    }
}

impl std::error::Error for SshError {}

impl From<russh::Error> for SshError {
    fn from(e: russh::Error) -> Self {
        SshError::Io(e.to_string())
    }
}

impl From<russh_sftp::client::error::Error> for SshError {
    fn from(e: russh_sftp::client::error::Error) -> Self {
        SshError::Sftp(e.to_string())
    }
}

impl From<std::io::Error> for SshError {
    fn from(e: std::io::Error) -> Self {
        SshError::Io(e.to_string())
    }
}

/// 원격 경로를 정규화한다 — 중복 `/` 를 합치고 뒤의 `/` 를 뺀다.
///
/// 공백은 이름의 일부라 자르지 않는다(`foo ` 와 `foo` 는 다른 폴더다). 사용자가 입력한
/// 경로의 앞뒤 공백은 입력을 받는 쪽에서 뺀다.
///
/// 루트는 `/` 로, Windows 드라이브 루트는 `C:/` 로 남긴다(드라이브 루트는 뒤의 `/` 를
/// 유지해야 `list_dir("C:/")` 가 모든 SFTP 서버에서 동작한다).
pub fn normalize_remote(path: &str) -> String {
    let mut out = String::new();
    let mut prev_slash = false;
    for c in path.chars() {
        if c == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(c);
            prev_slash = false;
        }
    }
    if out.is_empty() {
        return "/".to_string();
    }
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    // `C:` 만 남으면 Windows 드라이브 루트 `C:/` 로 되돌린다.
    if is_windows_drive_root(&out) {
        out.push('/');
    }
    out
}

/// `C:` 처럼 드라이브 문자 + 콜론만 있는 문자열인지(루트 표기는 `C:/`).
pub fn is_windows_drive_root(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// `C:/Users/...` 또는 Win32 OpenSSH 가 주는 `/C:/Users/...` 에서 드라이브 문자를 돌려준다.
pub fn windows_drive(path: &str) -> Option<char> {
    let p = path.trim();
    let p = p.strip_prefix('/').unwrap_or(p);
    let mut chars = p.chars();
    let letter = chars.next()?;
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    if chars.next()? != ':' {
        return None;
    }
    Some(letter)
}

/// Win32 OpenSSH 가 홈을 `/C:/Users/...` 처럼 앞에 `/` 를 붙여 줄 때 `C:/Users/...` 로 맞춘다.
pub fn normalize_windows_root(path: &str) -> String {
    let p = path;
    if let Some(rest) = p.strip_prefix('/') {
        if windows_drive(rest).is_some() {
            return normalize_remote(rest);
        }
    }
    normalize_remote(p)
}

/// 원격 부모 폴더(`/a/b/c` → `/a/b`, `/a` → `/`, `C:/Users/a` → `C:/Users`).
pub fn remote_parent(path: &str) -> String {
    let p = normalize_remote(path);
    match p.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => normalize_remote(&p[..i]),
        None => "/".to_string(),
    }
}

/// 원격 경로의 마지막 이름(`/a/b/c` → `c`).
pub fn remote_name(path: &str) -> String {
    let p = normalize_remote(path);
    if p == "/" || (p.len() == 3 && p.ends_with(":/") && windows_drive(&p).is_some()) {
        return p;
    }
    match p.rfind('/') {
        Some(i) => p[i + 1..].to_string(),
        None => p,
    }
}

/// 원격 경로 두 개를 잇는다.
pub fn remote_join(dir: &str, name: &str) -> String {
    let d = normalize_remote(dir);
    if name.is_empty() {
        return d;
    }
    if d.ends_with('/') {
        format!("{d}{name}")
    } else {
        format!("{d}/{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_collapses_slashes() {
        assert_eq!(normalize_remote("//a//b/"), "/a/b");
        assert_eq!(normalize_remote("/"), "/");
        assert_eq!(normalize_remote(""), "/");
        assert_eq!(normalize_remote("/a"), "/a");
    }

    /// 이름 끝의 공백을 자르면 `foo ` 를 지울 때 `foo` 가 지워진다.
    #[test]
    fn spaces_in_names_are_kept() {
        assert_eq!(normalize_remote("/a/foo "), "/a/foo ");
        assert_eq!(remote_join("/a/foo ", "x"), "/a/foo /x");
        assert_eq!(remote_parent("/a/foo /x"), "/a/foo ");
        assert_eq!(remote_name("/a/ foo "), " foo ");
    }

    #[test]
    fn parent_and_name_split_the_last_part() {
        assert_eq!(remote_parent("/a/b/c"), "/a/b");
        assert_eq!(remote_parent("/a"), "/");
        assert_eq!(remote_name("/a/b/c"), "c");
        assert_eq!(remote_join("/", "x"), "/x");
        assert_eq!(remote_join("/a/", "x"), "/a/x");
    }

    #[test]
    fn windows_drive_paths_keep_their_root_slash() {
        assert_eq!(normalize_remote("C:/"), "C:/");
        assert_eq!(normalize_remote("C:"), "C:/");
        assert_eq!(normalize_remote("C:/Users/kyle/"), "C:/Users/kyle");
        assert_eq!(remote_join("C:/", "Users"), "C:/Users");
        assert_eq!(remote_join("C:/Users", "kyle"), "C:/Users/kyle");
        assert_eq!(remote_parent("C:/Users/kyle"), "C:/Users");
        assert_eq!(remote_parent("C:/Users"), "C:/");
        assert_eq!(remote_name("C:/Users/kyle"), "kyle");
        assert_eq!(remote_name("C:/"), "C:/");
        assert_eq!(windows_drive("C:/Users"), Some('C'));
        assert_eq!(windows_drive("/C:/Users"), Some('C'));
        assert_eq!(windows_drive("/home/kyle"), None);
        assert_eq!(normalize_windows_root("/C:/Users/kyle"), "C:/Users/kyle");
        assert_eq!(normalize_windows_root("/home/kyle"), "/home/kyle");
    }
}
