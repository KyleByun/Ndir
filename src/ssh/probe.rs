//! 연결 테스트 — 서버에 실제로 붙어 인증하고 SFTP 홈 폴더를 읽어 본다.

use std::time::Instant;

use super::connect::{Connection, Credentials, Target};
use super::SshError;
use crate::remote_ui::ProbeOutcome;
use crate::servers::ServerDef;

/// 서버 정의로 연결·인증·SFTP 목록을 확인하고 한 줄 결과를 돌려준다.
///
/// 처음 보는 호스트키면 인증 전에 멈추고 `trust_needed=true` 와 지문을 돌려준다 —
/// 호출자가 사용자에게 지문을 보여 주고 신뢰를 확인한 뒤 `def.host_key` 를 채워 다시 부른다.
pub fn probe_server(def: &ServerDef, cred: &Credentials, timeout_ms: u64) -> ProbeOutcome {
    let target = Target::from_def(def, if def.port == 0 { 22 } else { def.port });
    let started = Instant::now();
    let conn = match Connection::open(&target, cred, timeout_ms) {
        Ok(c) => c,
        Err(SshError::HostKeyUnknown(fp)) => {
            return ProbeOutcome {
                ok: false,
                trust_needed: true,
                message: format!("unknown host key {fp}"),
                fingerprint: Some(fp),
            }
        }
        Err(e) => {
            return ProbeOutcome {
                ok: false,
                trust_needed: false,
                message: e.to_string(),
                fingerprint: None,
            }
        }
    };
    let fingerprint = conn.host_key().to_string();
    let check = check_sftp(&conn);
    let elapsed = started.elapsed().as_millis();
    conn.close();
    match check {
        Ok(home) => ProbeOutcome {
            ok: true,
            trust_needed: false,
            message: format!(
                "OK  {}@{}:{}  home {}  {}ms",
                target.user, target.host, target.port, home, elapsed
            ),
            fingerprint: Some(fingerprint),
        },
        Err(e) => ProbeOutcome {
            ok: false,
            trust_needed: false,
            message: e.to_string(),
            fingerprint: Some(fingerprint),
        },
    }
}

/// SFTP 를 열어 홈을 읽고 목록을 한 번 받아 본다.
fn check_sftp(conn: &Connection) -> Result<String, SshError> {
    let sftp = conn.open_sftp()?;
    let home = conn.block_on(super::sftp::real_home(&sftp))?;
    let entries = conn.block_on(super::sftp::list_dir(&sftp, &home, false))?;
    Ok(format!("{home} ({} items)", entries.len()))
}
