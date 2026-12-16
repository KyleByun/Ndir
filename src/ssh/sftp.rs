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
    Ok(super::normalize_remote(&p))
}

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

/// 폴더 내용(이름 순 정렬). `show_hidden=false` 면 `.` 로 시작하는 이름을 뺀다.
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
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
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
    if target == "/" {
        return Ok(());
    }
    let mut prefix = String::new();
    for part in target.split('/').filter(|s| !s.is_empty()) {
        prefix.push('/');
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

/// 이름 변경. 서버가 `posix-rename@openssh.com` 를 지원하면 대상이 있어도 원자적으로 바뀐다.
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
