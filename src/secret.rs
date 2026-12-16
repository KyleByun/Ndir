//! 비밀번호 볼트 — 서버 비밀번호를 AES-256-GCM 으로 암호화해 보관한다.
//!
//! - 기본은 저장하지 않는다(사용자가 "Save password" 를 켠 서버만).
//! - 암호화 키는 설정 폴더의 `vault.key`(0600, 32바이트 랜덤). 암호문은 `secrets.vault`.
//! - 같은 계정으로 도는 다른 프로그램까지 막지는 못한다 — 파일 유출은 막는다.
//!   자세한 한계는 README 에 적는다.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{Aead, OsRng};
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce};
use serde::{Deserialize, Serialize};

/// 볼트 파일 경로.
fn vault_path(dir: &std::path::Path) -> PathBuf {
    dir.join("secrets.vault")
}

/// 암호화 키 파일 경로.
fn key_path(dir: &std::path::Path) -> PathBuf {
    dir.join("vault.key")
}

#[derive(Default, Serialize, Deserialize)]
struct VaultFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, String>,
}

fn load_entries(dir: &std::path::Path) -> BTreeMap<String, String> {
    match std::fs::read_to_string(vault_path(dir)) {
        Ok(text) => serde_json::from_str::<VaultFile>(&text)
            .map(|f| f.entries)
            .unwrap_or_default(),
        Err(_) => BTreeMap::new(),
    }
}

fn save_entries(
    dir: &std::path::Path,
    entries: &BTreeMap<String, String>,
) -> io::Result<()> {
    let file = VaultFile {
        version: 1,
        entries: entries.clone(),
    };
    let text = serde_json::to_string_pretty(&file).unwrap_or_else(|_| "{}".to_string());
    crate::servers::write_private(&vault_path(dir), &text)
}

/// 키를 읽는다(없으면 `create` 일 때 새로 만든다).
fn load_key(dir: &std::path::Path, create: bool) -> io::Result<Option<[u8; 32]>> {
    if let Ok(bytes) = std::fs::read(key_path(dir)) {
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(Some(key));
        }
    }
    if !create {
        return Ok(None);
    }
    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    write_key(dir, &key)?;
    Ok(Some(key))
}

/// 키 파일을 0600 으로 쓴다(원자적 rename).
fn write_key(dir: &std::path::Path, key: &[u8]) -> io::Result<()> {
    let path = key_path(dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(".vault.key.tmp-{}", std::process::id()));
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(key)?;
        file.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path)
}

/// 서버 비밀번호를 볼트에 저장한다.
pub fn save_password(server: &str, password: &str) -> io::Result<()> {
    save_password_in(&crate::config::Config::dir(), server, password)
}

/// 지정한 설정 폴더의 볼트에 저장한다(테스트에서 환경변수 없이 쓰려고 분리).
fn save_password_in(dir: &std::path::Path, server: &str, password: &str) -> io::Result<()> {
    let key = load_key(dir, true)?.ok_or_else(|| io::Error::other("no vault key"))?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let sealed = cipher
        .encrypt(nonce, password.as_bytes())
        .map_err(|e| io::Error::other(e.to_string()))?;
    let mut blob = nonce_bytes.to_vec();
    blob.extend_from_slice(&sealed);
    let mut entries = load_entries(dir);
    entries.insert(server.to_string(), hex_encode(&blob));
    save_entries(dir, &entries)
}

/// 저장된 비밀번호를 읽는다(없거나 복호화 실패면 None).
pub fn load_password(server: &str) -> Option<String> {
    load_password_in(&crate::config::Config::dir(), server)
}

fn load_password_in(dir: &std::path::Path, server: &str) -> Option<String> {
    let key = load_key(dir, false).ok()??;
    let entries = load_entries(dir);
    let blob = hex_decode(entries.get(server)?)?;
    if blob.len() < 12 {
        return None;
    }
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let plain = cipher
        .decrypt(Nonce::from_slice(&blob[..12]), &blob[12..])
        .ok()?;
    String::from_utf8(plain).ok()
}

/// 저장된 비밀번호를 지운다(없어도 오류 아님).
pub fn remove_password(server: &str) -> io::Result<()> {
    remove_password_in(&crate::config::Config::dir(), server)
}

fn remove_password_in(dir: &std::path::Path, server: &str) -> io::Result<()> {
    let mut entries = load_entries(dir);
    if entries.remove(server).is_some() {
        save_entries(dir, &entries)?;
    }
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips() {
        let data = vec![0u8, 1, 15, 16, 127, 128, 255];
        assert_eq!(hex_decode(&hex_encode(&data)).unwrap(), data);
    }

    #[test]
    fn password_is_encrypted_and_removable() {
        // 전역 환경변수를 바꾸지 않는다 — 병렬 테스트의 설정 경로를 흔들지 않게 폴더를 직접 준다.
        let dir = std::env::temp_dir().join(format!(
            "ndir_vault_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        save_password_in(&dir, "nas", "s3cret").unwrap();
        assert_eq!(load_password_in(&dir, "nas").as_deref(), Some("s3cret"));
        assert_eq!(load_password_in(&dir, "other"), None);
        // 볼트 파일에는 평문이 없다.
        let vault = std::fs::read_to_string(vault_path(&dir)).unwrap();
        assert!(!vault.contains("s3cret"), "평문이 남으면 안 된다");
        remove_password_in(&dir, "nas").unwrap();
        assert_eq!(load_password_in(&dir, "nas"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
