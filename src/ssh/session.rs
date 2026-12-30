//! 원격 세션 워커 — 한 연결을 유지하며 목록·생성·이름 변경·삭제 명령을 처리한다.
//!
//! UI 스레드는 명령만 보내고 결과는 `RemoteEvent` 로 받아 폴링한다(네트워크로 UI 가 멈추지 않는다).

use std::sync::mpsc::{channel, Receiver, Sender};

use super::connect::Connection;
use super::sftp::{self, RemoteEntry};
use super::transfer::UploadAuth;
use super::{remote_join, SshError};

/// 원격 세션에 보내는 명령.
pub enum RemoteCmd {
    /// 폴더 목록(숨김 포함). `id` 는 응답을 짝지을 번호.
    List {
        id: u64,
        path: String,
    },
    Mkdir {
        path: String,
    },
    Rename {
        from: String,
        to: String,
    },
    Delete {
        path: String,
    },
    /// 빈 파일을 만든다(Ctrl-T). 이미 있으면 오류.
    CreateFile {
        path: String,
    },
    /// 파일 내용을 읽어 온다(F2/Ctrl-V 보기 — 임시로 받아 내부 뷰어로 보여 준다).
    ReadFile {
        path: String,
    },
    /// 연결을 닫는다(스레드 종료).
    Close,
}

/// 원격 세션이 보내는 결과.
pub enum RemoteEvent {
    /// 연결 완료. 성공하면 홈 경로를 담는다.
    Connected(Result<RemoteInfo, SshError>),
    Listed {
        id: u64,
        result: Result<Vec<RemoteEntry>, SshError>,
    },
    /// 생성·이름 변경·새 파일 결과(성공 시 한 줄 설명).
    Op(Result<String, SshError>),
    /// Delete 명령 결과 — 다른 작업(Op)과 구분한다(여러 항목 삭제 큐가 섞이지 않게).
    Deleted(Result<String, SshError>),
    /// ReadFile 결과 — 보기 상한을 넘으면 오류.
    Read(Result<Vec<u8>, SshError>),
}

/// 연결된 원격의 기본 정보.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteInfo {
    pub home: String,
    pub host_key: String,
    /// 최상위 드라이브/볼륨(`/` 또는 `C:/`, `D:/`, `/Volumes/…`).
    pub drives: Vec<String>,
}

/// 원격 세션 핸들. drop 하면 워커 스레드가 끝난다.
pub struct RemoteSession {
    pub tx: Sender<RemoteCmd>,
    pub rx: Receiver<RemoteEvent>,
    /// 창이 닫혀 세션이 버려졌는지 — 워커가 남은 대기 명령을 건너뛰고 바로 끝난다.
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl RemoteSession {
    /// 백그라운드 스레드에서 연결을 열고 명령을 기다린다.
    pub fn spawn(auth: UploadAuth) -> RemoteSession {
        let (ctx, crx) = channel();
        let (etx, erx) = channel();
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_closed = std::sync::Arc::clone(&closed);
        std::thread::spawn(move || worker(auth, crx, etx, worker_closed));
        RemoteSession {
            tx: ctx,
            rx: erx,
            closed,
        }
    }

    pub fn list(&self, id: u64, path: &str) {
        let _ = self.tx.send(RemoteCmd::List {
            id,
            path: path.to_string(),
        });
    }

    pub fn mkdir(&self, path: &str) {
        let _ = self.tx.send(RemoteCmd::Mkdir {
            path: path.to_string(),
        });
    }

    pub fn rename(&self, from: &str, to: &str) {
        let _ = self.tx.send(RemoteCmd::Rename {
            from: from.to_string(),
            to: to.to_string(),
        });
    }

    pub fn delete(&self, path: &str) {
        let _ = self.tx.send(RemoteCmd::Delete {
            path: path.to_string(),
        });
    }

    pub fn create_file(&self, path: &str) {
        let _ = self.tx.send(RemoteCmd::CreateFile {
            path: path.to_string(),
        });
    }

    pub fn read_file(&self, path: &str) {
        let _ = self.tx.send(RemoteCmd::ReadFile {
            path: path.to_string(),
        });
    }
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        self.closed
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.tx.send(RemoteCmd::Close);
    }
}

/// 워커 스레드 본체 — 연결을 열고 명령을 하나씩 처리한다.
fn worker(
    auth: UploadAuth,
    crx: Receiver<RemoteCmd>,
    etx: Sender<RemoteEvent>,
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let conn = match Connection::open(&auth.target, &auth.cred, auth.timeout_ms) {
        Ok(c) => c,
        Err(e) => {
            let _ = etx.send(RemoteEvent::Connected(Err(e)));
            return;
        }
    };
    let sftp = match conn.open_sftp() {
        Ok(s) => s,
        Err(e) => {
            let _ = etx.send(RemoteEvent::Connected(Err(e)));
            conn.close();
            return;
        }
    };
    let home = conn
        .block_on(sftp::real_home(&sftp))
        .unwrap_or_else(|_| "/".to_string());
    // 최상위 드라이브 목록 — Windows 서버면 C:/, D:/ …, 아니면 / 와 마운트 지점.
    let drives = conn.block_on(sftp::list_drives(&sftp, &home));
    let info = RemoteInfo {
        home,
        host_key: conn.host_key().to_string(),
        drives,
    };
    let _ = etx.send(RemoteEvent::Connected(Ok(info)));

    while let Ok(cmd) = crx.recv() {
        // 창이 닫혔으면 남아 있는 명령은 실행하지 않고 연결을 닫는다.
        if closed.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        match cmd {
            RemoteCmd::Close => break,
            RemoteCmd::List { id, path } => {
                let result = conn.block_on(sftp::list_dir_resolved(&sftp, &path, LINK_LIMIT));
                let _ = etx.send(RemoteEvent::Listed { id, result });
            }
            RemoteCmd::Mkdir { path } => {
                let result = conn
                    .block_on(sftp::mkdir_all(&sftp, &path))
                    .map(|_| format!("Created {}", super::remote_name(&path)));
                let _ = etx.send(RemoteEvent::Op(result));
            }
            RemoteCmd::Rename { from, to } => {
                let result = conn.block_on(sftp::rename_new(&sftp, &from, &to)).map(|_| {
                    format!(
                        "Renamed {} -> {}",
                        super::remote_name(&from),
                        super::remote_name(&to)
                    )
                });
                let _ = etx.send(RemoteEvent::Op(result));
            }
            RemoteCmd::Delete { path } => {
                let result = conn
                    .block_on(delete_tree(&sftp, &path))
                    .map(|_| format!("Deleted {}", super::remote_name(&path)));
                let _ = etx.send(RemoteEvent::Deleted(result));
            }
            RemoteCmd::CreateFile { path } => {
                let result = conn
                    .block_on(sftp::create_empty_file(&sftp, &path))
                    .map(|_| format!("Created file {}", super::remote_name(&path)));
                let _ = etx.send(RemoteEvent::Op(result));
            }
            RemoteCmd::ReadFile { path } => {
                let result = conn.block_on(sftp::read_file_preview(&sftp, &path));
                let _ = etx.send(RemoteEvent::Read(result));
            }
        }
    }
    let _ = conn.block_on(sftp.close());
    conn.close();
}

/// 목록 하나에서 링크가 가리키는 대상을 확인하는 데 쓰는 최대 시간.
const LINK_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// 폴더면 하위까지 지우고, 파일이면 지운다(되돌릴 수 없다).
pub async fn delete_tree(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
) -> Result<(), SshError> {
    enum Item {
        Visit(String),
        RemoveDir(String),
    }
    let mut stack = vec![Item::Visit(path.to_string())];
    while let Some(item) = stack.pop() {
        match item {
            Item::RemoveDir(p) => sftp::remove_dir(sftp, &p).await?,
            Item::Visit(p) => {
                let Some(meta) = sftp::metadata(sftp, &p).await? else {
                    continue;
                };
                if meta.is_dir && !meta.is_symlink {
                    stack.push(Item::RemoveDir(p.clone()));
                    for entry in sftp::list_dir(sftp, &p, true).await? {
                        stack.push(Item::Visit(remote_join(&p, &entry.name)));
                    }
                } else {
                    sftp::remove_file(sftp, &p).await?;
                }
            }
        }
    }
    Ok(())
}
