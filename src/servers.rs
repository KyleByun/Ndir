//! 등록한 SFTP 서버 목록(`servers.json`).
//!
//! 비밀번호는 여기 저장하지 않는다(별도 볼트/DPAPI, `secret.rs`). 이 파일에는
//! 접속 정보와 호스트키 지문만 둔다.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 인증 방식.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    /// ssh-agent(가장 안전 — 저장할 비밀이 없다).
    #[default]
    Agent,
    /// 개인키 파일(`~/.ssh/id_ed25519` 등).
    Key,
    /// 사용자 이름 + 비밀번호.
    Password,
}

impl AuthKind {
    pub fn label(self) -> &'static str {
        match self {
            AuthKind::Agent => "agent",
            AuthKind::Key => "key",
            AuthKind::Password => "password",
        }
    }

    pub fn next(self) -> AuthKind {
        match self {
            AuthKind::Agent => AuthKind::Key,
            AuthKind::Key => AuthKind::Password,
            AuthKind::Password => AuthKind::Agent,
        }
    }
}

fn default_port() -> u16 {
    22
}

/// 등록한 서버 하나.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerDef {
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub auth: AuthKind,
    /// `key` 인증일 때 개인키 경로(비우면 흔한 기본 이름을 찾는다).
    #[serde(default)]
    pub key_file: Option<String>,
    /// 접속하면 처음 열 원격 폴더(선택).
    #[serde(default)]
    pub remote_dir: Option<String>,
    /// 신뢰한 호스트키 지문(`SHA256:...`). 다르면 연결을 거부한다.
    #[serde(default)]
    pub host_key: Option<String>,
    /// 비밀번호를 볼트에 저장할지(사용자가 켠 경우만 true).
    #[serde(default)]
    pub save_password: bool,
}

impl ServerDef {
    /// 편집 팝업에서 새로 만들 때 쓰는 기본값.
    pub fn blank() -> ServerDef {
        ServerDef {
            port: default_port(),
            auth: AuthKind::Agent,
            ..Default::default()
        }
    }

    /// 목록에 보여 줄 주소 (`user@host:port`).
    pub fn address(&self) -> String {
        let host = if self.host.is_empty() {
            "(no host)"
        } else {
            self.host.as_str()
        };
        let user = if self.user.is_empty() {
            "?"
        } else {
            &self.user
        };
        format!("{user}@{host}:{}", self.port)
    }

    /// 목록에 보여 줄 이름(비어 있으면 주소).
    pub fn display_name(&self) -> String {
        let name = self.name.trim();
        if name.is_empty() {
            self.address()
        } else {
            name.to_string()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ServersFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    servers: Vec<ServerDef>,
}

/// `servers.json` 경로(설정 폴더 안).
pub fn file_path() -> PathBuf {
    crate::config::Config::dir().join("servers.json")
}

/// 저장된 서버 목록을 읽는다. 파일이 없거나 깨졌으면 빈 목록.
pub fn load() -> Vec<ServerDef> {
    load_from(&file_path())
}

/// 경로를 지정해 서버 목록을 읽는다(테스트·백업용).
pub fn load_from(path: &std::path::Path) -> Vec<ServerDef> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let file: ServersFile = serde_json::from_str(&text).unwrap_or_default();
    file.servers
        .into_iter()
        .map(|mut s| {
            if s.port == 0 {
                s.port = 22;
            }
            s
        })
        .collect()
}

/// 서버 목록을 저장한다(임시 파일 + rename, 유닉스는 0600).
pub fn save(servers: &[ServerDef]) -> std::io::Result<()> {
    save_to(&file_path(), servers)
}

/// 경로를 지정해 서버 목록을 저장한다.
pub fn save_to(path: &std::path::Path, servers: &[ServerDef]) -> std::io::Result<()> {
    let file = ServersFile {
        version: 1,
        servers: servers.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file).unwrap_or_else(|_| "{}".to_string());
    write_private(path, &text)
}

/// 소유자만 읽을 수 있는 파일로 원자적으로 쓴다.
pub fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "ndir".to_string());
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("ndir_servers_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("servers.json");
        let mut s = ServerDef::blank();
        s.name = "nas".into();
        s.host = "10.0.0.2".into();
        s.user = "kyle".into();
        s.auth = AuthKind::Password;
        s.host_key = Some("SHA256:abc".into());
        save_to(&path, &[s.clone()]).unwrap();
        let back = load_from(&path);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0], s, "같은 값으로 돌아온다");
        // 유닉스에서는 소유자만 읽는다.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn address_shows_user_host_and_port() {
        let mut s = ServerDef::blank();
        s.host = "h".into();
        s.user = "u".into();
        s.port = 2222;
        assert_eq!(s.address(), "u@h:2222");
        assert_eq!(s.display_name(), "u@h:2222", "이름이 없으면 주소");
        s.name = "nas".into();
        assert_eq!(s.display_name(), "nas");
    }
}
