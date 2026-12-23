//! 로컬 `sshd` 를 임시 포트로 띄워 연결·인증·SFTP 를 실제로 검증한다.
//!
//! 이 머신에 `/usr/sbin/sshd` 와 `ssh-keygen`, `sftp-server` 가 없으면 테스트를 건너뛴다.
#![cfg(test)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// 병렬 테스트가 서로의 포트/프로세스를 밟지 않도록 sshd 테스트를 하나씩 돌린다.
static SSH_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 테스트용 sshd 한 대. drop 되면 프로세스를 죽이고 폴더를 지운다.
pub struct TestSshd {
    pub dir: PathBuf,
    pub port: u16,
    pub user: String,
    pub client_key: PathBuf,
    /// authorized_keys 에 없는 다른 키(인증 실패 시험용).
    pub wrong_key: PathBuf,
    child: Child,
    /// drop 될 때까지 다른 sshd 테스트를 막는다.
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl TestSshd {
    /// sshd 를 띄운다. 도구가 없으면 None.
    pub fn start() -> Option<TestSshd> {
        Self::start_with("")
    }

    /// sftp-server 에 옵션을 더해 띄운다(예: `-P setstat` 은 권한 변경 거부). (2026-12-23)
    pub fn start_with(sftp_options: &str) -> Option<TestSshd> {
        let guard = SSH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let sshd = which("/usr/sbin/sshd").or_else(|| which("sshd"))?;
        let keygen = which("ssh-keygen")?;
        let sftp_server = "/usr/lib/openssh/sftp-server";
        if !Path::new(sftp_server).exists() {
            return None;
        }
        let dir = std::env::temp_dir().join(format!(
            "ndir_sshd_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        let host_key = dir.join("hostkey");
        let client_key = dir.join("clientkey");
        let wrong_key = dir.join("wrongkey");
        for out in [&host_key, &client_key, &wrong_key] {
            run_ok(
                Command::new(&keygen)
                    .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                    .arg(out),
            )?;
        }
        std::fs::copy(dir.join("clientkey.pub"), dir.join("authorized_keys")).ok()?;
        let port = free_port()?;
        let user = std::env::var("USER").unwrap_or_else(|_| "root".to_string());
        let cfg_path = dir.join("sshd_config");
        let cfg = format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {h}\nPidFile {p}\nAuthorizedKeysFile {a}\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\nSubsystem sftp {s} {sftp_options}\n",
            h = host_key.display(),
            p = dir.join("sshd.pid").display(),
            a = dir.join("authorized_keys").display(),
            s = sftp_server,
        );
        std::fs::write(&cfg_path, cfg).ok()?;
        let log = std::fs::File::create(dir.join("sshd.log")).ok()?;
        let child = Command::new(&sshd)
            .arg("-D")
            .arg("-e")
            .arg("-f")
            .arg(&cfg_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .spawn()
            .ok()?;
        let harness = TestSshd {
            dir,
            port,
            user,
            client_key,
            wrong_key,
            child,
            _guard: guard,
        };
        if harness.wait_ready(Duration::from_secs(5)) {
            Some(harness)
        } else {
            None
        }
    }

    fn wait_ready(&self, limit: Duration) -> bool {
        let started = Instant::now();
        while started.elapsed() < limit {
            if std::net::TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// 이 테스트 서버에 붙는 서버 정의(서버 등록과 같은 모양).
    pub fn server_def(&self) -> crate::servers::ServerDef {
        let mut def = crate::servers::ServerDef::blank();
        def.name = "test-sshd".to_string();
        def.host = "127.0.0.1".to_string();
        def.port = self.port;
        def.user = self.user.clone();
        def.auth = crate::servers::AuthKind::Key;
        def.key_file = Some(self.client_key.to_string_lossy().to_string());
        def
    }

    /// 호스트키를 이미 신뢰한 서버 정의 — 처음 연결은 사용자 확인이 필요하므로
    /// 테스트 준비 단계에서 지문을 받아 채워 둔다(실제 Alt-N 흐름의 신뢰 확인과 같은 값).
    pub fn trusted_def(&self) -> crate::servers::ServerDef {
        let mut def = self.server_def();
        let out = crate::ssh::probe::probe_server(
            &def,
            &crate::ssh::connect::Credentials::default(),
            crate::ssh::connect::DEFAULT_TIMEOUT_MS,
        );
        assert!(
            out.trust_needed,
            "처음 보는 호스트키여야 한다: {}",
            out.message
        );
        def.host_key = out.fingerprint;
        def
    }

    /// 원격 폴더를 하나 만든다(테스트 준비).
    pub fn remote_dir(&self, name: &str) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::create_dir_all(&path).ok();
        path
    }
}

impl Drop for TestSshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn which(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() && p.exists() {
        return Some(p.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let cand = dir.join(name);
        if cand.exists() {
            return Some(cand);
        }
    }
    None
}

fn run_ok(cmd: &mut Command) -> Option<()> {
    let st = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if st.success() {
        Some(())
    } else {
        None
    }
}

fn free_port() -> Option<u16> {
    let l = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = l.local_addr().ok()?.port();
    drop(l);
    Some(port)
}
