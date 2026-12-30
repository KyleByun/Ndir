//! SFTP 조작 래퍼 — 목록·메타데이터·폴더 생성·이름 변경·삭제.
//!
//! 모든 함수는 `SftpSession` 을 받아 `Connection::block_on` 안에서 호출한다.

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::StatusCode;

use super::SshError;

/// 원격 항목 하나(목록 표시용).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    /// 수정 시각(유닉스 초).
    pub mtime: Option<u64>,
}

/// 원격 항목의 메타데이터.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteMeta {
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub mtime: Option<u64>,
    pub permissions: Option<u32>,
}

impl RemoteMeta {
    fn from_attrs(md: &russh_sftp::protocol::FileAttributes, symlink: bool) -> RemoteMeta {
        let ft = md.file_type();
        RemoteMeta {
            is_dir: ft.is_dir(),
            is_symlink: symlink || ft.is_symlink(),
            size: md.size.unwrap_or(0),
            mtime: md.mtime.map(u64::from),
            permissions: md.permissions,
        }
    }
}

/// 오류가 "그런 파일 없음" 인지.
pub fn is_not_found(e: &SftpError) -> bool {
    matches!(e, SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile)
}

/// 서버의 홈(기본) 폴더를 절대 경로로.
pub async fn real_home(sftp: &SftpSession) -> Result<String, SshError> {
    let p = sftp.canonicalize(".").await?;
    Ok(super::normalize_windows_root(&p))
}

/// 서버의 최상위 드라이브/볼륨 목록(트리의 최상단 행).
///
/// - **Windows 서버**(홈이 `C:/…` 또는 `/C:/…`): 실제로 있는 드라이브 문자를 `C:/` 형태로.
/// - 그 밖(리눅스·macOS·NAS): `/` 와 마운트 지점(`/Volumes/*`, `/mnt/*`, `/media/*/*`,
///   `/run/media/*/*`)을 함께 보여 준다.
pub async fn list_drives(sftp: &SftpSession, home: &str) -> Vec<String> {
    if let Some(letter) = super::windows_drive(home) {
        let mut out: Vec<String> = Vec::new();
        for c in b'A'..=b'Z' {
            let ch = c as char;
            // A:/ B:/ 는 플로피 드라이브 자리라 홈 드라이브일 때만 본다(탐색이 느릴 수 있다).
            if (ch == 'A' || ch == 'B') && ch != letter.to_ascii_uppercase() {
                continue;
            }
            let root = format!("{ch}:/");
            if let Ok(Some(_)) = metadata(sftp, &root).await {
                out.push(root);
            }
        }
        if out.is_empty() {
            out.push(format!("{letter}:/"));
        }
        return out;
    }
    let mut out: Vec<String> = vec!["/".to_string()];
    for base in ["/Volumes", "/mnt", "/media", "/run/media"] {
        let Ok(entries) = list_dir(sftp, base, true).await else {
            continue;
        };
        for entry in entries {
            if !entry.is_dir {
                continue;
            }
            let path = super::remote_join(base, &entry.name);
            out.push(path.clone());
            // /media·/run/media 는 "마운트지점/볼륨라벨" 두 단계라 한 단계 더 들어간다.
            if base == "/media" || base == "/run/media" {
                if let Ok(inner) = list_dir(sftp, &path, true).await {
                    for e2 in inner {
                        if e2.is_dir {
                            out.push(super::remote_join(&path, &e2.name));
                        }
                    }
                }
            }
        }
    }
    let mut others: Vec<String> = out.split_off(1);
    others.sort();
    others.dedup();
    out.extend(others);
    out.truncate(MAX_DRIVES);
    out
}

/// 드라이브 목록 상한(너무 많으면 트리가 가득 찬다).
pub const MAX_DRIVES: usize = 64;

/// 경로의 메타데이터. 없는 경로면 `Ok(None)`.
pub async fn metadata(sftp: &SftpSession, path: &str) -> Result<Option<RemoteMeta>, SshError> {
    match sftp.symlink_metadata(path).await {
        Ok(md) => {
            let link = md.file_type().is_symlink();
            // 심볼릭 링크면 대상을 따라가 크기·종류를 확인한다(깨진 링크는 링크 자체 정보).
            if link {
                if let Ok(target_md) = sftp.metadata(path).await {
                    let mut m = RemoteMeta::from_attrs(&target_md, true);
                    m.is_symlink = true;
                    return Ok(Some(m));
                }
            }
            Ok(Some(RemoteMeta::from_attrs(&md, link)))
        }
        Err(e) if is_not_found(&e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// 링크가 가리키는 파일·폴더의 정보. 깨졌거나 특수 파일이면 이유를 돌려준다. (2026-12-23)
pub async fn follow_link(sftp: &SftpSession, path: &str) -> Result<RemoteMeta, String> {
    let md = sftp
        .metadata(path)
        .await
        .map_err(|e| format!("broken link ({e})"))?;
    let kind = md.file_type();
    if md.permissions.is_some() && !kind.is_dir() && !kind.is_file() {
        return Err("link to a special file".to_string());
    }
    Ok(RemoteMeta::from_attrs(&md, true))
}

/// 폴더 내용(서버가 준 순서 그대로). `show_hidden=false` 면 `.` 로 시작하는 이름을 뺀다.
pub async fn list_dir(
    sftp: &SftpSession,
    path: &str,
    show_hidden: bool,
) -> Result<Vec<RemoteEntry>, SshError> {
    let mut out = Vec::new();
    for entry in sftp.read_dir(path).await? {
        let name = entry.file_name();
        let name = name.rsplit('/').next().unwrap_or(&name).to_string();
        if name == "." || name == ".." {
            continue;
        }
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let md = entry.metadata();
        let ft = md.file_type();
        out.push(RemoteEntry {
            name,
            is_dir: ft.is_dir(),
            is_symlink: ft.is_symlink(),
            size: md.size.unwrap_or(0),
            mtime: md.mtime.map(u64::from),
        });
    }
    Ok(out)
}

/// 창에 보여 줄 폴더 내용. 링크는 로컬 목록처럼 가리키는 대상의 종류·크기·시각으로 바꾼다.
/// 링크마다 서버에 물어야 하므로 `limit` 을 넘기면 나머지는 링크 정보 그대로 둔다. (26-12-30)
pub async fn list_dir_resolved(
    sftp: &SftpSession,
    path: &str,
    limit: std::time::Duration,
) -> Result<Vec<RemoteEntry>, SshError> {
    let mut out = list_dir(sftp, path, true).await?;
    let resolve = async {
        for entry in out.iter_mut().filter(|e| e.is_symlink) {
            let target = super::remote_join(path, &entry.name);
            // 깨진 링크는 링크 정보로 남긴다.
            if let Ok(md) = sftp.metadata(target).await {
                entry.is_dir = md.file_type().is_dir();
                entry.size = md.size.unwrap_or(0);
                entry.mtime = md.mtime.map(u64::from);
            }
        }
    };
    let _ = tokio::time::timeout(limit, resolve).await;
    Ok(out)
}

/// 우리가 만드는 전송 임시 파일 이름인지 — 목록·비교에서 숨긴다.
///
/// `.{name}.ndir-part`, `.{name}.ndir-part.meta`, `.{name}.ndir-bak-<pid>`.
pub fn is_temp_name(name: &str) -> bool {
    name.starts_with('.') && (name.contains(".ndir-part") || name.contains(".ndir-bak-"))
}

/// 전송 중인 임시 파일 이름.
pub fn part_name(name: &str) -> String {
    format!(".{name}.ndir-part")
}

/// 이어받기 정보(원본 크기·수정 시각)를 적는 파일 이름.
pub fn part_meta_name(name: &str) -> String {
    format!(".{name}.ndir-part.meta")
}

/// 교체 중 old 파일을 잠시 두는 백업 이름.
pub fn backup_name(name: &str) -> String {
    format!(".{name}.ndir-bak-{}", std::process::id())
}

/// `mkdir -p` — 없는 중간 폴더까지 만든다.
pub async fn mkdir_all(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    let target = super::normalize_remote(path);
    if target == "/" || is_drive_root(&target) {
        return Ok(());
    }
    let mut parts = target.split('/').filter(|s| !s.is_empty()).peekable();
    // Windows 드라이브 경로(C:/Users/…)면 `C:/` 에서, 아니면 `/` 에서 시작한다.
    let mut prefix = if super::windows_drive(&target).is_some() {
        match parts.next() {
            Some(drive) => format!("{drive}/"),
            None => return Ok(()),
        }
    } else {
        "/".to_string()
    };
    for part in parts {
        if !prefix.ends_with('/') {
            prefix.push('/');
        }
        prefix.push_str(part);
        match sftp.create_dir(&prefix).await {
            Ok(()) => {}
            Err(e) => {
                // 이미 있는 폴더면 통과.
                if let Some(md) = metadata(sftp, &prefix).await? {
                    if md.is_dir {
                        continue;
                    }
                }
                return Err(e.into());
            }
        }
    }
    Ok(())
}

/// 드라이브 루트(`C:/`)인지 — 폴더를 만들 필요가 없다.
fn is_drive_root(path: &str) -> bool {
    super::windows_drive(path).is_some() && path.len() <= 3 && path.ends_with(":/")
}

/// 파일 하나 지우기.
pub async fn remove_file(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    sftp.remove_file(path).await?;
    Ok(())
}

/// 빈 폴더 하나 지우기.
pub async fn remove_dir(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    sftp.remove_dir(path).await?;
    Ok(())
}

/// 빈 파일을 만든다 — 이미 있으면 오류(덮어쓰지 않는다).
pub async fn create_empty_file(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    if metadata(sftp, path).await?.is_some() {
        return Err(SshError::Sftp(format!(
            "already exists: {}",
            super::remote_name(path)
        )));
    }
    let flags = russh_sftp::protocol::OpenFlags::CREATE | russh_sftp::protocol::OpenFlags::WRITE;
    let file = sftp.open_with_flags(path, flags).await?;
    file.close().await?;
    Ok(())
}

/// 보기용으로 파일을 읽는다 — 보기 상한(`viewer::VIEW_LIMIT`)을 넘으면 오류.
pub async fn read_file_preview(sftp: &SftpSession, path: &str) -> Result<Vec<u8>, SshError> {
    let meta = metadata(sftp, path)
        .await?
        .ok_or_else(|| SshError::Sftp(format!("not found: {}", super::remote_name(path))))?;
    if meta.is_dir {
        return Err(SshError::Sftp("is a folder".to_string()));
    }
    if meta.size > crate::viewer::VIEW_LIMIT {
        return Err(SshError::Sftp(format!(
            "file too large ({} bytes)",
            meta.size
        )));
    }
    Ok(sftp.read(path).await?)
}

/// 사용자의 이름 변경 — 같은 이름이 이미 있으면 덮어쓰지 않고 오류로 알린다.
///
/// 확인 뒤에 다른 곳에서 같은 이름을 만들어도 덮지 않도록 일반 rename 만 쓴다.
pub async fn rename_new(sftp: &SftpSession, from: &str, to: &str) -> Result<(), SshError> {
    if metadata(sftp, to).await?.is_some() {
        // 대소문자를 가리지 않는 서버(Windows·macOS)에서 `a` → `A` 는 자기 자신이 보인다.
        // 폴더 목록에 새 이름이 따로 없을 때만 자기 자신으로 본다.
        let new_name = super::remote_name(to);
        let case_only = from != to && from.to_lowercase() == to.to_lowercase();
        let own = case_only
            && !list_dir(sftp, &super::remote_parent(to), true)
                .await?
                .iter()
                .any(|e| e.name == new_name);
        if !own {
            return Err(SshError::Sftp(format!("already exists: {new_name}")));
        }
        return rename(sftp, from, to).await;
    }
    sftp.rename(from, to).await?;
    Ok(())
}

/// 전송의 교체용 이름 변경(대상을 덮어쓸 수 있다). 서버가 `posix-rename@openssh.com` 를 지원하면 대상이 있어도 원자적으로 바뀐다.
pub async fn rename(sftp: &SftpSession, from: &str, to: &str) -> Result<(), SshError> {
    match sftp.rename(from, to).await {
        Ok(()) => Ok(()),
        Err(first) => {
            // 일반 rename 이 이미 있는 대상을 거부하면 posix-rename 을 시도한다.
            match sftp.posix_rename(from, to).await {
                Ok(true) => Ok(()),
                _ => Err(first.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_meta_reads_file_type_from_permissions() {
        let mut attrs = russh_sftp::protocol::FileAttributes::empty();
        attrs.permissions = Some(0o100644);
        attrs.size = Some(1234);
        attrs.mtime = Some(1000);
        let m = RemoteMeta::from_attrs(&attrs, false);
        assert!(!m.is_dir, "일반 파일");
        assert_eq!(m.size, 1234);
        assert_eq!(m.mtime, Some(1000));

        let mut dir_attrs = russh_sftp::protocol::FileAttributes::empty();
        dir_attrs.permissions = Some(0o040755);
        let d = RemoteMeta::from_attrs(&dir_attrs, false);
        assert!(d.is_dir, "폴더");
    }
}
