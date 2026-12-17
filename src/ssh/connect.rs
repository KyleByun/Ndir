//! SSH 연결: TCP + 호스트키 검증 → 인증(agent / 키 / 비밀번호) → SFTP 채널.
//!
//! 호스트키는 `~/.ssh/known_hosts` 와 저장된 지문(`target.known_host_key`)을 모두 검사한다.
//! 저장된 지문과 다르면 연결을 거부한다(중간자 공격 방지).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{Config as ClientConfig, Handle, Handler};
use russh::keys::agent::client::AgentClient;
use russh::keys::ssh_key::HashAlg;
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use zeroize::Zeroize;

use super::SshError;
use crate::servers::AuthKind;

/// 연결/인증 한 단계에 기다리는 기본 제한 시간(ms).
pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;
/// SFTP 채널 열기·요청 한 번에 기다리는 제한 시간(ms).
pub const SFTP_TIMEOUT_MS: u64 = 30_000;

/// 비밀 값(비밀번호/passphrase). 화면·로그에 찍히지 않고 drop 시 지운다.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(value.into())
    }

    /// 실제 값을 꺼낸다(인증 호출에만 쓴다).
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secret(***)")
    }
}

/// 연결 인증 정보(비밀번호/passphrase).
#[derive(Clone, Debug, Default)]
pub struct Credentials {
    pub password: Option<Secret>,
    pub passphrase: Option<Secret>,
}

/// 연결 대상(비밀 값 없이).
#[derive(Clone, Debug)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthKind,
    /// `key` 인증일 때 개인키 경로(비우면 흔한 기본 키를 찾는다).
    pub key_file: Option<String>,
    /// 저장한 호스트키 지문(`SHA256:...`). None 이면 known_hosts 만 본다.
    pub known_host_key: Option<String>,
}

impl Target {
    /// `servers::ServerDef` 에서 만든다.
    pub fn from_def(def: &crate::servers::ServerDef, port: u16) -> Target {
        Target {
            host: def.host.trim().to_string(),
            port,
            user: def.user.trim().to_string(),
            auth: def.auth,
            key_file: def.key_file.clone(),
            known_host_key: def.host_key.clone(),
        }
    }
}

/// 호스트키 판정 결과.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyVerdict {
    /// 저장된 지문 또는 known_hosts 와 일치.
    Trusted,
    /// 처음 보는 키 — 사용자가 신뢰해야 한다.
    Unknown,
    /// 저장된 지문과 다르다 — 거부.
    Changed,
}

/// `check_server_key` 가 남기는 관찰 결과(핸들러 밖으로 꺼내 오류를 분류한다).
#[derive(Clone, Debug, Default)]
struct Observation {
    fingerprint: Option<String>,
    verdict: Option<HostKeyVerdict>,
}

type SharedObservation = Arc<Mutex<Observation>>;

#[derive(Clone)]
struct ClientHandler {
    host: String,
    port: u16,
    expected: Option<String>,
    observed: SharedObservation,
}

impl Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fp = key_fingerprint(key);
        // 처음 보는 키는 절대 자동으로 받아들이지 않는다 — 호출자가 지문을 사용자에게
        // 보여 주고 신뢰를 확인한 뒤 `known_host_key` 로 다시 연결한다.
        let verdict = match self.expected.as_deref() {
            Some(stored) if stored == fp => HostKeyVerdict::Trusted,
            Some(_) => HostKeyVerdict::Changed,
            None => match known_hosts_verdict(&self.host, self.port, key) {
                KnownHosts::Trusted => HostKeyVerdict::Trusted,
                KnownHosts::Changed => HostKeyVerdict::Changed,
                KnownHosts::Unknown => HostKeyVerdict::Unknown,
            },
        };
        if let Ok(mut obs) = self.observed.lock() {
            obs.fingerprint = Some(fp);
            obs.verdict = Some(verdict);
        }
        Ok(matches!(verdict, HostKeyVerdict::Trusted))
    }
}

/// 호스트키의 `SHA256:...` 지문.
pub fn key_fingerprint(key: &PublicKeyOrCertificate) -> String {
    match key {
        PublicKeyOrCertificate::PublicKey { key, .. } => {
            format!("{}", key.fingerprint(HashAlg::Sha256))
        }
        PublicKeyOrCertificate::Certificate(cert) => {
            let pk = russh::keys::PublicKey::new(cert.public_key().clone(), "");
            format!("{}", pk.fingerprint(HashAlg::Sha256))
        }
    }
}

enum KnownHosts {
    Trusted,
    Unknown,
    Changed,
}

/// `~/.ssh/known_hosts` 에서 이 호스트키를 찾아본다.
fn known_hosts_verdict(host: &str, port: u16, key: &PublicKeyOrCertificate) -> KnownHosts {
    let path = match dirs::home_dir() {
        Some(home) => home.join(".ssh").join("known_hosts"),
        None => return KnownHosts::Unknown,
    };
    let owned;
    let pubkey: &russh::keys::PublicKey = match key {
        PublicKeyOrCertificate::PublicKey { key, .. } => key,
        PublicKeyOrCertificate::Certificate(cert) => {
            owned = russh::keys::PublicKey::new(cert.public_key().clone(), "");
            &owned
        }
    };
    match russh::keys::check_known_hosts_path(host, port, pubkey, &path) {
        Ok(true) => KnownHosts::Trusted,
        Ok(false) => KnownHosts::Unknown,
        Err(_) => KnownHosts::Changed,
    }
}

/// tokio 현재 스레드 런타임 — 워커 스레드 하나가 하나를 소유한다.
pub struct Runtime(tokio::runtime::Runtime);

impl Runtime {
    pub fn new() -> Result<Runtime, SshError> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map(Runtime)
            .map_err(|e| SshError::Io(e.to_string()))
    }

    pub fn block_on<F: Future>(&self, fut: F) -> F::Output {
        self.0.block_on(fut)
    }
}

/// 열린 SSH 연결. `open_sftp()` 로 SFTP 채널을 얻고 `block_on` 안에서 조작한다.
pub struct Connection {
    rt: Runtime,
    handle: Handle<ClientHandler>,
    host_key: String,
}

impl Connection {
    /// 서버에 연결하고 인증까지 마친다.
    ///
    /// 호스트키가 저장된 지문과도 `~/.ssh/known_hosts` 와도 맞지 않으면
    /// `SshError::HostKeyUnknown(지문)` 로 끝나고 **인증은 하지 않는다**(비밀번호가
    /// 확인되지 않은 서버로 가지 않게). 호출자가 지문을 사용자에게 보여 주고 신뢰를
    /// 확인한 뒤 `known_host_key` 를 채워 다시 연결한다.
    pub fn open(
        target: &Target,
        cred: &Credentials,
        timeout_ms: u64,
    ) -> Result<Connection, SshError> {
        let ms = timeout_ms.max(1000);
        let rt = Runtime::new()?;
        let cfg = Arc::new(ClientConfig {
            inactivity_timeout: None,
            ..ClientConfig::default()
        });
        let observed: SharedObservation = Arc::new(Mutex::new(Observation::default()));
        let handler = ClientHandler {
            host: target.host.clone(),
            port: target.port,
            expected: target.known_host_key.clone(),
            observed: Arc::clone(&observed),
        };
        let user = target.user.clone();
        let auth = target.auth;
        let host = target.host.clone();
        let port = target.port;
        let key_file = target
            .key_file
            .clone()
            .map(|k| super::ssh_config::expand_home(&k));
        let password = cred.password.clone();
        let passphrase = cred.passphrase.clone();

        let opened = rt.block_on(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
            // 1) 이름 풀기 — 실패를 인증 오류와 구분해 알려 준다.
            let addrs: Vec<std::net::SocketAddr> = match tokio::time::timeout_at(
                deadline,
                tokio::net::lookup_host((host.as_str(), port)),
            )
            .await
            {
                Err(_) => return Err(SshError::Timeout(ms)),
                Ok(Err(e)) => return Err(SshError::Dns(format!("{host}: {e}"))),
                Ok(Ok(it)) => it.collect(),
            };
            if addrs.is_empty() {
                return Err(SshError::Dns(host.clone()));
            }
            // 2) TCP + SSH 핸드셰이크 — 주소를 차례로 시도한다.
            let mut last: Option<SshError> = None;
            let mut handle = None;
            for addr in addrs {
                let fut = russh::client::connect(Arc::clone(&cfg), addr, handler.clone());
                match tokio::time::timeout_at(deadline, fut).await {
                    Err(_) => {
                        last = Some(SshError::Timeout(ms));
                        continue;
                    }
                    Ok(Ok(h)) => {
                        handle = Some(h);
                        break;
                    }
                    Ok(Err(e)) => {
                        last = Some(classify_handshake_error(e, &observed, &host, port));
                        // 호스트키 거부는 다른 주소에서도 같다 — 바로 멈춘다.
                        let verdict = observed.lock().ok().and_then(|o| o.verdict);
                        if matches!(
                            verdict,
                            Some(HostKeyVerdict::Unknown) | Some(HostKeyVerdict::Changed)
                        ) {
                            break;
                        }
                    }
                }
            }
            let mut handle = match handle {
                Some(h) => h,
                None => return Err(last.unwrap_or(SshError::Io("no address".into()))),
            };
            let obs = observed.lock().map(|o| o.clone()).unwrap_or_default();
            let fp = obs.fingerprint.clone().unwrap_or_default();
            match obs.verdict {
                Some(HostKeyVerdict::Changed) => return Err(SshError::HostKeyChanged(fp)),
                Some(HostKeyVerdict::Unknown) => return Err(SshError::HostKeyUnknown(fp)),
                _ => {}
            }
            // 3) 인증
            let auth_fut = authenticate(
                &mut handle,
                &user,
                auth,
                key_file.as_deref(),
                password.as_ref(),
                passphrase.as_ref(),
            );
            match tokio::time::timeout_at(deadline, auth_fut).await {
                Err(_) => return Err(SshError::Timeout(ms)),
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(e),
            }
            Ok::<(Handle<ClientHandler>, String), SshError>((handle, fp))
        })?;
        Ok(Connection {
            rt,
            handle: opened.0,
            host_key: opened.1,
        })
    }

    /// 서버 호스트키 지문(`SHA256:...`).
    pub fn host_key(&self) -> &str {
        &self.host_key
    }

    /// 이 연결의 런타임 위에서 future 를 돌린다(SFTP 조작은 여기에 넣는다).
    pub fn block_on<F: Future>(&self, fut: F) -> F::Output {
        self.rt.block_on(fut)
    }

    /// SFTP 서브시스템 채널을 열어 세션을 만든다.
    pub fn open_sftp(&self) -> Result<russh_sftp::client::SftpSession, SshError> {
        let handle = &self.handle;
        self.rt.block_on(async move {
            let chan = tokio::time::timeout(
                Duration::from_millis(SFTP_TIMEOUT_MS),
                handle.channel_open_session(),
            )
            .await
            .map_err(|_| SshError::Timeout(SFTP_TIMEOUT_MS))??;
            tokio::time::timeout(
                Duration::from_millis(SFTP_TIMEOUT_MS),
                chan.request_subsystem(true, "sftp"),
            )
            .await
            .map_err(|_| SshError::Timeout(SFTP_TIMEOUT_MS))??;
            let sftp = russh_sftp::client::SftpSession::new(chan.into_stream()).await?;
            Ok(sftp)
        })
    }

    /// 연결을 닫는다(실패해도 무시).
    pub fn close(mut self) {
        let handle = &mut self.handle;
        let _ = self.rt.block_on(async move {
            let _ = tokio::time::timeout(
                Duration::from_millis(1000),
                handle.disconnect(russh::Disconnect::ByApplication, "", "en"),
            )
            .await;
        });
    }
}

/// 핸드셰이크 오류를 우리 오류 타입으로. 호스트키 거부가 우선한다.
fn classify_handshake_error(
    e: russh::Error,
    observed: &SharedObservation,
    host: &str,
    port: u16,
) -> SshError {
    let obs = observed.lock().map(|o| o.clone()).unwrap_or_default();
    let fp = obs.fingerprint.clone().unwrap_or_default();
    match obs.verdict {
        Some(HostKeyVerdict::Changed) => return SshError::HostKeyChanged(fp),
        Some(HostKeyVerdict::Unknown) => return SshError::HostKeyUnknown(fp),
        _ => {}
    }
    match &e {
        russh::Error::IO(io) => match io.kind() {
            std::io::ErrorKind::ConnectionRefused => {
                SshError::Io(format!("connection refused ({host}:{port})"))
            }
            std::io::ErrorKind::TimedOut => SshError::Timeout(DEFAULT_TIMEOUT_MS),
            std::io::ErrorKind::WouldBlock => SshError::Timeout(DEFAULT_TIMEOUT_MS),
            _ => SshError::Io(e.to_string()),
        },
        _ => SshError::Io(e.to_string()),
    }
}

/// 인증 방식에 따라 시도한다.
async fn authenticate(
    handle: &mut Handle<ClientHandler>,
    user: &str,
    auth: AuthKind,
    key_file: Option<&str>,
    password: Option<&Secret>,
    passphrase: Option<&Secret>,
) -> Result<(), SshError> {
    match auth {
        AuthKind::Password => {
            let pw = password.ok_or(SshError::PasswordRequired)?;
            let res = handle
                .authenticate_password(user, pw.expose())
                .await
                .map_err(|e| SshError::Io(e.to_string()))?;
            if res.success() {
                Ok(())
            } else {
                Err(SshError::AuthFailed("wrong user name or password".into()))
            }
        }
        AuthKind::Agent => {
            if try_agent(handle, user).await? {
                return Ok(());
            }
            // 에이전트에 받아 줄 키가 없으면 키 파일로 시도한다 — 지정한 키, 없으면
            // ~/.ssh 의 기본 키(id_ed25519, id_ecdsa, id_rsa). 선택기의 `(auto)` 가
            // 약속하는 동작과 같다.
            let candidates: Vec<PathBuf> = match key_file {
                Some(p) => vec![PathBuf::from(p)],
                None => default_key_candidates(),
            };
            if candidates.is_empty() {
                return Err(SshError::AuthFailed(
                    "the ssh-agent has no accepted key and ~/.ssh has no default key".into(),
                ));
            }
            match first_accepted_key(handle, user, candidates, passphrase).await {
                Ok(()) => Ok(()),
                Err(SshError::AuthFailed(why)) => Err(SshError::AuthFailed(format!(
                    "the ssh-agent has no accepted key ({why})"
                ))),
                Err(e) => Err(e),
            }
        }
        AuthKind::Key => {
            let candidates: Vec<PathBuf> = match key_file {
                Some(p) => vec![PathBuf::from(p)],
                None => default_key_candidates(),
            };
            if candidates.is_empty() {
                return Err(SshError::KeyError("no private key found in ~/.ssh".into()));
            }
            first_accepted_key(handle, user, candidates, passphrase).await
        }
    }
}

/// 후보 키 파일들을 차례로 시도해 서버가 받아 주는 첫 키로 인증한다.
async fn first_accepted_key(
    handle: &mut Handle<ClientHandler>,
    user: &str,
    candidates: Vec<PathBuf>,
    passphrase: Option<&Secret>,
) -> Result<(), SshError> {
    let mut last_err: Option<SshError> = None;
    for path in candidates {
        if !path.exists() {
            continue;
        }
        match try_key(handle, user, &path, passphrase).await {
            Ok(true) => return Ok(()),
            Ok(false) => {
                last_err = Some(SshError::AuthFailed(format!(
                    "server rejected the key {}",
                    path.display()
                )))
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| SshError::KeyError("no usable private key found".into())))
}

/// `~/.ssh` 에 있는 개인키 파일 목록(서버 편집 화면의 키 선택 목록).
///
/// `.pub`, `known_hosts*`, `config`, `authorized_keys` 같은 비-키 파일은 뺀다 — 첫 줄이
/// PEM/OpenSSH **개인키** 헤더(`-----BEGIN ... PRIVATE KEY-----`)인 파일만 고른다.
/// 인증서(`BEGIN CERTIFICATE`)나 공개키(`BEGIN PUBLIC KEY`)는 개인키가 아니라 제외한다.
pub fn list_private_keys() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    list_private_keys_in(&home.join(".ssh"))
}

/// 지정한 폴더의 개인키 파일 목록(이름 순). 테스트에서 홈 대신 임시 폴더를 쓴다.
pub fn list_private_keys_in(dir: &std::path::Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".pub") {
            continue;
        }
        let Ok(md) = entry.metadata() else { continue };
        if !md.is_file() || md.len() > 1024 * 1024 {
            continue;
        }
        let Ok(head) = std::fs::read(&path) else {
            continue;
        };
        if is_private_key_header(&head) {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// 파일 앞부분의 첫 줄이 개인키 헤더인지.
///
/// OpenSSH(`BEGIN OPENSSH PRIVATE KEY`), RSA/EC/DSA(`BEGIN RSA PRIVATE KEY` …),
/// PKCS#8(`BEGIN PRIVATE KEY`, `BEGIN ENCRYPTED PRIVATE KEY`)만 개인키로 본다.
/// `BEGIN CERTIFICATE`, `BEGIN PUBLIC KEY`, `BEGIN RSA PUBLIC KEY` 는 아니다.
fn is_private_key_header(head: &[u8]) -> bool {
    let first_line = head.split(|b| *b == b'\n').next().unwrap_or(head);
    let line = String::from_utf8_lossy(first_line);
    let line = line.trim();
    line.starts_with("-----BEGIN ")
        && line.ends_with("PRIVATE KEY-----")
        && line.contains("PRIVATE KEY")
}

/// 지정한 경로가 없을 때 찾아볼 흔한 개인키 이름.
fn default_key_candidates() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let ssh = home.join(".ssh");
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| ssh.join(n))
        .filter(|p| p.exists())
        .collect()
}

/// ssh-agent 로 공개키 인증을 시도한다. agent 에 연결할 수 없으면 `Ok(false)`.
async fn try_agent(handle: &mut Handle<ClientHandler>, user: &str) -> Result<bool, SshError> {
    let mut agent = match connect_agent().await {
        Some(a) => a,
        None => return Ok(false),
    };
    let identities = match agent.request_identities().await {
        Ok(ids) => ids,
        Err(_) => return Ok(false),
    };
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten();
    for id in identities {
        let key = id.public_key().into_owned();
        match handle
            .authenticate_publickey_with(user, key, hash, &mut agent)
            .await
        {
            Ok(res) if res.success() => return Ok(true),
            Ok(_) => continue,
            Err(e) => return Err(SshError::AuthFailed(format!("agent: {e}"))),
        }
    }
    Ok(false)
}

/// 플랫폼별 ssh-agent 에 연결한다.
#[cfg(unix)]
async fn connect_agent() -> Option<AgentClient<tokio::net::UnixStream>> {
    AgentClient::connect_env().await.ok()
}

#[cfg(windows)]
async fn connect_agent(
) -> Option<AgentClient<Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin + 'static>>>
{
    if let Ok(a) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        return Some(a.dynamic());
    }
    AgentClient::connect_pageant()
        .await
        .ok()
        .map(|a| a.dynamic())
}

/// 개인키 파일로 공개키 인증을 시도한다.
async fn try_key(
    handle: &mut Handle<ClientHandler>,
    user: &str,
    path: &Path,
    passphrase: Option<&Secret>,
) -> Result<bool, SshError> {
    let key = russh::keys::load_secret_key(path, passphrase.map(|s| s.expose()))
        .map_err(|e| SshError::KeyError(format!("{}: {e}", path.display())))?;
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten();
    let with_hash = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
    let res = handle
        .authenticate_publickey(user, with_hash)
        .await
        .map_err(|e| SshError::Io(e.to_string()))?;
    Ok(res.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_hides_its_value_in_debug() {
        let s = Secret::new("hunter2");
        assert_eq!(format!("{s:?}"), "Secret(***)");
        assert_eq!(s.expose(), "hunter2");
    }

    #[test]
    fn list_private_keys_skips_public_and_other_files() {
        let dir = std::env::temp_dir().join(format!(
            "ndir_keys_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("id_ed25519"),
            "-----BEGIN OPENSSH PRIVATE KEY-----\n",
        )
        .unwrap();
        std::fs::write(dir.join("id_ed25519.pub"), "ssh-ed25519 AAAA").unwrap();
        std::fs::write(dir.join("id_rsa"), "-----BEGIN RSA PRIVATE KEY-----\n").unwrap();
        std::fs::write(dir.join("known_hosts"), "host ssh-ed25519 AAAA").unwrap();
        std::fs::write(dir.join("config"), "Host nas\n").unwrap();
        // 인증서와 PEM 공개키는 개인키가 아니다.
        std::fs::write(
            dir.join("cert.pem"),
            "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("pubkey.pem"),
            "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("rsapub.pem"),
            "-----BEGIN RSA PUBLIC KEY-----\nMIIB\n-----END RSA PUBLIC KEY-----\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("enc.key"),
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIB\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("subdir")).unwrap();
        let names: Vec<String> = list_private_keys_in(&dir)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "enc.key".to_string(),
                "id_ed25519".to_string(),
                "id_rsa".to_string()
            ],
            "개인키 헤더만 고른다(인증서·공개키 제외)"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn default_target_from_server_def_trims() {
        let mut def = crate::servers::ServerDef::blank();
        def.host = "  example.com ".into();
        def.user = " kyle ".into();
        def.auth = AuthKind::Password;
        let t = Target::from_def(&def, 2222);
        assert_eq!(t.host, "example.com");
        assert_eq!(t.user, "kyle");
        assert_eq!(t.port, 2222);
        assert_eq!(t.auth, AuthKind::Password);
    }
}
