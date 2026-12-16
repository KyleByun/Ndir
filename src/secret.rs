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
pub fn vault_path() -> PathBuf {
    crate::config::Config::dir().join("secrets.vault")
}

/// 암호화 키 파일 경로.
pub fn key_path() -> PathBuf {
    crate::config::Config::dir().join("vault.key")
}

#[derive(Default, Serialize, Deserialize)]
struct VaultFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, String>,
}

fn load_entries() -> BTreeMap<String, String> {
    match std::fs::read_to_string(vault_path()) {
        Ok(text) => serde_json::from_str::<VaultFile>(&text)
            .map(|f| f.entries)
            .unwrap_or_default(),
        Err(_) => BTreeMap::new(),
    }
}

fn save_entries(entries: &BTreeMap<String, String>) -> io::Result<()> {
    let file = VaultFile {
        version: 1,
        entries: entries.clone(),
    };
    let text = serde_json::to_string_pretty(&file).unwrap_or_else(|_| "{}".to_string());
    crate::servers::write_private(&vault_path(), &text)
}

/// 키를 읽는다(없으면 `create` 일 때 새로 만든다).
fn load_key(create: bool) -> io::Result<Option<[u8; 32]>> {
    if let Ok(bytes) = std::fs::read(key_path()) {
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
    write_key(&key)?;
    Ok(Some(key))
}

/// 키 파일을 0600 으로 쓴다(원자적 rename).
fn write_key(key: &[u8]) -> io::Result<()> {
    let path = key_path();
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
    let key = load_key(true)?.ok_or_else(|| io::Error::other("no vault key"))?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let sealed = cipher
        .encrypt(nonce, password.as_bytes())
        .map_err(|e| io::Error::other(e.to_string()))?;
    let mut blob = nonce_bytes.to_vec();
    blob.extend_from_slice(&sealed);
    let mut entries = load_entries();
    entries.insert(server.to_string(), hex_encode(&blob));
    save_entries(&entries)
}

/// 저장된 비밀번호를 읽는다(없거나 복호화 실패면 None).
pub fn load_password(server: &str) -> Option<String> {
    let key = load_key(false).ok()??;
    let entries = load_entries();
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
    let mut entries = load_entries();
    if entries.remove(server).is_some() {
        save_entries(&entries)?;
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
        let dir = std::env::temp_dir().join(format!("ndir_vault_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 테스트 동안 설정 폴더를 이 임시 폴더로 바꾼다(다른 테스트와 겹치지 않게).
        let prev = std::env::var("NDIR_CONFIG_DIR").ok();
        std::env::set_var("NDIR_CONFIG_DIR", &dir);

        save_password("nas", "s3cret").unwrap();
        assert_eq!(load_password("nas").as_deref(), Some("s3cret"));
        assert_eq!(load_password("other"), None);
        // 볼트 파일에는 평문이 없다.
        let vault = std::fs::read_to_string(vault_path()).unwrap();
        assert!(!vault.contains("s3cret"), "평문이 남으면 안 된다");
        remove_password("nas").unwrap();
        assert_eq!(load_password("nas"), None);

        match prev {
            Some(v) => std::env::set_var("NDIR_CONFIG_DIR", v),
            None => std::env::remove_var("NDIR_CONFIG_DIR"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
