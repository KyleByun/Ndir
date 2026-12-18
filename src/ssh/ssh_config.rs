//! `~/.ssh/config` 최소 파서 — Host 별칭에서 호스트/사용자/포트/키 경로를 가져온다.
//!
//! OpenSSH 의 모든 문법을 다루지는 않는다. 서버 등록 화면에서 후보를 채우는 용도라
//! `Host` 블록과 `HostName`/`User`/`Port`/`IdentityFile` 만 읽는다(`Include` 는 무시).

use std::path::PathBuf;

/// `~/.ssh/config` 한 블록.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshHostEntry {
    /// `Host` 뒤의 별칭(첫 번째 패턴).
    pub pattern: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
}

impl SshHostEntry {
    /// 실제 접속 호스트(별칭과 HostName 이 다를 수 있다).
    pub fn host(&self) -> &str {
        self.hostname.as_deref().unwrap_or(&self.pattern)
    }

    /// `~` 를 홈 폴더로 편 키 경로.
    pub fn key_file(&self) -> Option<String> {
        self.identity_file.as_deref().map(expand_home)
    }
}

/// `~` 로 시작하는 경로를 홈 폴더 기준으로 편다.
pub fn expand_home(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    path.to_string()
}

/// `~/.ssh/config` 경로.
pub fn config_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".ssh")
        .join("config")
}

/// `~/.ssh/config` 를 읽어 별칭 목록을 돌려준다(와일드카드만 있는 블록은 뺀다).
pub fn load_entries() -> Vec<SshHostEntry> {
    load_from(&config_path())
}

/// 경로를 지정해 읽는다(테스트용).
pub fn load_from(path: &std::path::Path) -> Vec<SshHostEntry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    parse(&text)
        .into_iter()
        .filter(|e| is_concrete_alias(&e.pattern))
        .collect()
}

/// `*`/`?`/`!` 가 없는 실제 별칭인지.
fn is_concrete_alias(pattern: &str) -> bool {
    !pattern.is_empty()
        && !pattern.contains('*')
        && !pattern.contains('?')
        && !pattern.starts_with('!')
}

/// `Host *` 같은 전역 기본값 블록인지.
fn is_default_block(pattern: &str) -> bool {
    pattern == "*"
}

/// 설정 텍스트를 블록 목록으로 파싱한다. `Host *` 기본값은 뒤엣것이 이긴다.
pub fn parse(text: &str) -> Vec<SshHostEntry> {
    let mut entries: Vec<SshHostEntry> = Vec::new();
    let mut defaults = SshHostEntry::default();
    let mut cur: Option<SshHostEntry> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // `Key=Value` 와 `Key Value` 둘 다 받는다.
        let (key, value) = match line.find(|c: char| c.is_whitespace() || c == '=') {
            Some(i) => {
                let key = &line[..i];
                let value = line[i..].trim_start_matches(|c: char| c.is_whitespace() || c == '=');
                (key, value.trim())
            }
            None => continue,
        };
        let key = key.to_ascii_lowercase();
        if key == "host" {
            if let Some(done) = cur.take() {
                if is_default_block(&done.pattern) {
                    merge_defaults(&mut defaults, &done);
                } else {
                    entries.push(done);
                }
            }
            let pattern = value.split_whitespace().next().unwrap_or("").to_string();
            cur = Some(SshHostEntry {
                pattern,
                ..Default::default()
            });
            continue;
        }
        let Some(entry) = cur.as_mut() else {
            continue;
        };
        match key.as_str() {
            "hostname" if !value.is_empty() => entry.hostname = Some(value.to_string()),
            "user" if !value.is_empty() => entry.user = Some(value.to_string()),
            "port" => {
                if let Ok(p) = value.parse::<u16>() {
                    if p > 0 {
                        entry.port = Some(p);
                    }
                }
            }
            "identityfile" if !value.is_empty() => entry.identity_file = Some(value.to_string()),
            _ => {}
        }
    }
    if let Some(done) = cur.take() {
        if is_default_block(&done.pattern) {
            merge_defaults(&mut defaults, &done);
        } else {
            entries.push(done);
        }
    }
    // 기본값 블록의 값으로 비어 있는 항목을 채운다.
    for e in entries.iter_mut() {
        if e.hostname.is_none() {
            e.hostname = defaults.hostname.clone();
        }
        if e.user.is_none() {
            e.user = defaults.user.clone();
        }
        if e.port.is_none() {
            e.port = defaults.port;
        }
        if e.identity_file.is_none() {
            e.identity_file = defaults.identity_file.clone();
        }
    }
    entries
}

/// 기본값 블록의 지정된 필드만 빈 곳에 채워 넣는다.
fn merge_defaults(defaults: &mut SshHostEntry, block: &SshHostEntry) {
    if defaults.hostname.is_none() {
        defaults.hostname = block.hostname.clone();
    }
    if defaults.user.is_none() {
        defaults.user = block.user.clone();
    }
    if defaults.port.is_none() {
        defaults.port = block.port;
    }
    if defaults.identity_file.is_none() {
        defaults.identity_file = block.identity_file.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# comment
Host nas
  HostName 192.168.0.10
  User kyle
  Port 2222
  IdentityFile ~/.ssh/id_ed25519

Host github.com ghu
  HostName github.com
  User git

Host *
  User defaultuser
  Port 2200
";

    #[test]
    fn parses_host_aliases_and_defaults() {
        let list = parse(SAMPLE);
        assert_eq!(
            list.len(),
            2,
            "별칭 블록 2개(Host * 는 기본값으로만 쓰인다)"
        );
        assert_eq!(list[0].pattern, "nas");
        assert_eq!(list[0].hostname.as_deref(), Some("192.168.0.10"));
        assert_eq!(list[0].user.as_deref(), Some("kyle"));
        assert_eq!(list[0].port, Some(2222));
        let expected_key = std::path::Path::new(".ssh").join("id_ed25519");
        assert!(
            std::path::Path::new(&list[0].key_file().unwrap()).ends_with(&expected_key),
            "기본 키 경로는 OS 구분자 형식을 따른다: {:?}",
            list[0].key_file()
        );
        // 기본값 블록이 빈 필드를 채운다.
        assert_eq!(list[1].pattern, "github.com", "첫 패턴만 이름으로 쓴다");
        assert_eq!(list[1].user.as_deref(), Some("git"));
        assert_eq!(list[1].port, Some(2200), "Host * 의 Port 를 물려받는다");
    }

    #[test]
    fn concrete_aliases_only() {
        let names: Vec<String> = load_from_text(SAMPLE)
            .into_iter()
            .map(|e| e.pattern)
            .collect();
        assert_eq!(names, vec!["nas".to_string(), "github.com".to_string()]);
    }

    fn load_from_text(text: &str) -> Vec<SshHostEntry> {
        parse(text)
            .into_iter()
            .filter(|e| is_concrete_alias(&e.pattern))
            .collect()
    }

    #[test]
    fn default_block_fills_missing_user() {
        let list = parse("Host box\n  HostName box.local\n\nHost *\n  User defaultuser\n");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].user.as_deref(), Some("defaultuser"));
    }

    #[test]
    fn key_equals_value_syntax_is_accepted() {
        let list = parse("Host box\n  HostName=box.local\n  User=root\n  Port=22\n");
        assert_eq!(list[0].hostname.as_deref(), Some("box.local"));
        assert_eq!(list[0].user.as_deref(), Some("root"));
        assert_eq!(list[0].port, Some(22));
    }
}
