//! 원격 업로드 엔진 — part 파일 + 이어받기 + 원자적 교체.
//!
//! 안전 규칙(요구사항):
//! - 원격의 기존 파일은 **먼저 지우지 않는다**. 새 내용은 `.{name}.ndir-part` 로만 쓰고,
//!   크기까지 확인된 뒤에만 교체(rename)한다. 중간에 실패하면 기존 파일이 그대로 남는다.
//! - 취소하거나 연결이 끊겨도 part 와 `.meta`(원본 크기·시각)가 남아 다음에 이어받는다.
//! - 덮어쓸 때는 `posix-rename@openssh.com` 이 있으면 한 번에 원자적 교체, 없으면
//!   기존 → 백업 → part → 이름 → 백업 삭제 순서(중간 실패 시 백업을 되돌린다).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc::channel, Arc};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use super::connect::{Connection, Credentials, Target};
use super::compare::{CompareResult, UploadFile};
use super::{remote_join, remote_name, remote_parent, sftp, SshError};
use crate::task::{ConflictChoice, TaskHandle, TaskMsg};

/// 한 번에 읽고 쓰는 크기(로컬 읽기 버퍼).
const COPY_CHUNK: usize = 256 * 1024;
/// 진행 상황을 보내는 최소 간격.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
/// 충돌 응답을 확인하는 간격.
const CONFLICT_POLL: Duration = Duration::from_millis(60);

/// 업로드할 계획.
#[derive(Clone, Debug)]
pub struct UploadPlan {
    /// 로컬 기준 폴더(파일 rel 은 이 폴더 기준).
    pub local_root: PathBuf,
    /// 원격 기준 폴더(절대 경로).
    pub remote_root: String,
    pub files: Vec<UploadFile>,
    /// 먼저 만들어 둘 폴더(상대 경로, 빈 폴더 포함).
    pub dirs: Vec<String>,
}

/// 업로드에 쓸 연결 정보(비밀 포함).
pub struct UploadAuth {
    pub target: Target,
    pub cred: Credentials,
    pub accept_new_host: bool,
    pub timeout_ms: u64,
}

/// 이어받기 정보 파일 내용.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct PartMeta {
    size: u64,
    mtime: Option<u64>,
}

/// 파일 하나의 처리 결과.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileOutcome {
    Uploaded,
    Skipped,
    Cancelled,
}

/// 업로드 중 누적하는 통계.
struct Stats {
    uploaded: usize,
    skipped: usize,
    uploaded_bytes: u64,
}

/// 충돌 창에서 받은 "모두" 결정을 기억한다.
#[derive(Default)]
struct ConflictRules {
    overwrite_all: bool,
    skip_all: bool,
}

impl ConflictRules {
    fn decide(&self) -> Option<ConflictChoice> {
        if self.skip_all {
            Some(ConflictChoice::Skip)
        } else if self.overwrite_all {
            Some(ConflictChoice::Overwrite)
        } else {
            None
        }
    }

    fn record(&mut self, choice: ConflictChoice) {
        match choice {
            ConflictChoice::OverwriteAll => self.overwrite_all = true,
            ConflictChoice::SkipAll => self.skip_all = true,
            _ => {}
        }
    }
}

/// 업로드를 백그라운드 스레드에서 시작한다(진행·충돌·최종 요약은 `TaskMsg` 로).
pub fn spawn_upload(auth: UploadAuth, plan: UploadPlan) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let title = "Upload".to_string();
    let title2 = title.clone();
    std::thread::spawn(move || {
        let summary = run_upload(auth, plan, tx.clone(), worker_cancel, &title2);
        let _ = tx.send(TaskMsg::Done { summary });
    });
    TaskHandle {
        title,
        rx,
        cancel,
        done: 0,
        total: 0,
        done_bytes: 0,
        total_bytes: 0,
        current: "Connecting…".to_string(),
    }
}

/// 워커 스레드 본체 — 연결을 열고 업로드를 돌린 뒤 요약 문장을 돌려준다.
fn run_upload(
    auth: UploadAuth,
    plan: UploadPlan,
    tx: std::sync::mpsc::Sender<TaskMsg>,
    cancel: Arc<AtomicBool>,
    title: &str,
) -> String {
    let total = plan.files.len() as u64;
    let total_bytes: u64 = plan.files.iter().map(|f| f.size).sum();
    let _ = tx.send(TaskMsg::Progress {
        done: 0,
        total,
        done_bytes: 0,
        total_bytes,
        current: "Connecting…".to_string(),
    });
    let conn = match Connection::open(
        &auth.target,
        &auth.cred,
        auth.accept_new_host,
        auth.timeout_ms,
    ) {
        Ok(c) => c,
        Err(e) => return format!("{title} failed: {e}"),
    };
    let session = match conn.open_sftp() {
        Ok(s) => s,
        Err(e) => {
            conn.close();
            return format!("{title} failed: {e}");
        }
    };
    let result = conn.block_on(upload_all(&session, &plan, &tx, &cancel, total, total_bytes));
    let _ = conn.block_on(session.close());
    conn.close();
    match result {
        Ok((stats, errors, cancelled)) => summarize(title, &stats, &errors, cancelled, &tx),
        Err(e) => format!("{title} failed: {e}"),
    }
}

/// 오류 목록과 통계로 요약 문장을 만들고, 오류가 있으면 앞부분을 `Info` 로 보낸다.
fn summarize(
    title: &str,
    stats: &Stats,
    errors: &[String],
    cancelled: bool,
    tx: &std::sync::mpsc::Sender<TaskMsg>,
) -> String {
    let verb = if cancelled { "cancelled" } else { "done" };
    let summary = format!(
        "{title} {verb}: {} uploaded, {} skipped, {} failed",
        stats.uploaded,
        stats.skipped,
        errors.len()
    );
    if !errors.is_empty() {
        let head: Vec<String> = errors.iter().take(5).cloned().collect();
        let _ = tx.send(TaskMsg::Info(head.join("\n")));
    }
    summary
}

/// 모든 폴더를 만들고 파일을 차례로 올린다.
async fn upload_all(
    sftp: &SftpSession,
    plan: &UploadPlan,
    tx: &std::sync::mpsc::Sender<TaskMsg>,
    cancel: &AtomicBool,
    total: u64,
    total_bytes: u64,
) -> Result<(Stats, Vec<String>, bool), SshError> {
    let mut stats = Stats {
        uploaded: 0,
        skipped: 0,
        uploaded_bytes: 0,
    };
    let mut errors: Vec<String> = Vec::new();
    let mut rules = ConflictRules::default();
    let mut cancelled = false;

    // 1) 폴더 준비 — 기준 폴더부터 만든다(처음 올리는 폴더일 수 있다).
    if let Err(e) = sftp::mkdir_all(sftp, &plan.remote_root).await {
        errors.push(format!("{}: {e}", plan.remote_root));
    }
    for rel in &plan.dirs {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let path = remote_join(&plan.remote_root, rel);
        if let Err(e) = sftp::mkdir_all(sftp, &path).await {
            errors.push(format!("{rel}: {e}"));
        }
    }

    // 2) 파일 업로드
    let mut last_report = Instant::now() - PROGRESS_INTERVAL;
    for (index, file) in plan.files.iter().enumerate() {
        if cancelled || cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        report(
            tx,
            &mut last_report,
            index as u64,
            total,
            stats.uploaded_bytes,
            total_bytes,
            &file.rel,
            false,
        );
        match upload_file(
            sftp,
            plan,
            file,
            &mut rules,
            tx,
            cancel,
            &mut stats,
            index as u64,
            total,
            total_bytes,
            &mut last_report,
        )
        .await
        {
            Ok(FileOutcome::Uploaded) => stats.uploaded += 1,
            Ok(FileOutcome::Skipped) => stats.skipped += 1,
            Ok(FileOutcome::Cancelled) => {
                cancelled = true;
                break;
            }
            Err(e) => errors.push(format!("{}: {}", file.rel, e)),
        }
        report(
            tx,
            &mut last_report,
            (index + 1) as u64,
            total,
            stats.uploaded_bytes,
            total_bytes,
            &file.rel,
            true,
        );
    }
    Ok((stats, errors, cancelled))
}

/// 진행 상황을 보낸다(자주 보내지 않도록 간격을 둔다 — `force` 면 항상 보낸다).
#[allow(clippy::too_many_arguments)]
fn report(
    tx: &std::sync::mpsc::Sender<TaskMsg>,
    last: &mut Instant,
    done: u64,
    total: u64,
    done_bytes: u64,
    total_bytes: u64,
    current: &str,
    force: bool,
) {
    if !force && last.elapsed() < PROGRESS_INTERVAL {
        return;
    }
    *last = Instant::now();
    let _ = tx.send(TaskMsg::Progress {
        done,
        total,
        done_bytes,
        total_bytes,
        current: current.to_string(),
    });
}

/// 파일 하나를 올린다(충돌 확인 → 이어받기 → part 쓰기 → 크기 확인 → 교체).
#[allow(clippy::too_many_arguments)]
async fn upload_file(
    sftp: &SftpSession,
    plan: &UploadPlan,
    file: &UploadFile,
    rules: &mut ConflictRules,
    tx: &std::sync::mpsc::Sender<TaskMsg>,
    cancel: &AtomicBool,
    stats: &mut Stats,
    index: u64,
    total: u64,
    total_bytes: u64,
    last_report: &mut Instant,
) -> Result<FileOutcome, String> {
    let local_path = local_path_of(&plan.local_root, &file.rel);
    let remote_path = remote_join(&plan.remote_root, &file.rel);
    let dir = remote_parent(&remote_path);
    let name = remote_name(&remote_path);

    // 1) 충돌 확인 — 원격에 이미 있으면 묻는다(또는 모두 결정을 따른다).
    if sftp::metadata(sftp, &remote_path)
        .await
        .map_err(|e| e.to_string())?
        .is_some()
    {
        let choice = match rules.decide() {
            Some(c) => c,
            None => ask_conflict(tx, local_path.clone(), remote_path.clone()).await,
        };
        rules.record(choice);
        match choice {
            ConflictChoice::Skip | ConflictChoice::SkipAll => {
                stats.uploaded_bytes += file.size;
                return Ok(FileOutcome::Skipped);
            }
            ConflictChoice::Cancel => return Ok(FileOutcome::Cancelled),
            _ => {}
        }
    }

    // 2) 이어받기 — part 와 meta 가 현재 원본과 맞으면 그 위치부터 쓴다.
    let part = remote_join(&dir, &sftp::part_name(&name));
    let meta_path = remote_join(&dir, &sftp::part_meta_name(&name));
    let part_size = sftp::metadata(sftp, &part)
        .await
        .map_err(|e| e.to_string())?
        .map(|m| m.size)
        .unwrap_or(0);
    let mut offset: u64 = 0;
    if part_size > 0 {
        let meta_ok = match sftp.read(&meta_path).await {
            Ok(bytes) => serde_json::from_slice::<PartMeta>(&bytes)
                .map(|m| m.size == file.size && m.mtime == file.mtime)
                .unwrap_or(false),
            Err(_) => false,
        };
        if meta_ok {
            offset = part_size.min(file.size);
        } else {
            let _ = sftp.remove_file(&part).await;
        }
    }
    let meta = PartMeta {
        size: file.size,
        mtime: file.mtime,
    };
    let meta_text = serde_json::to_string(&meta).unwrap_or_default();
    sftp.write(&meta_path, meta_text.as_bytes())
        .await
        .map_err(|e| e.to_string())?;

    // 3) part 파일에 쓴다.
    if offset < file.size {
        write_part(
            sftp,
            &part,
            &local_path,
            offset,
            file,
            cancel,
            tx,
            index,
            total,
            total_bytes,
            stats,
            last_report,
        )
        .await?;
    }

    // 4) 크기 확인 — 다 쓴 뒤에만 교체한다.
    let written = sftp::metadata(sftp, &part)
        .await
        .map_err(|e| e.to_string())?
        .map(|m| m.size)
        .unwrap_or(0);
    if written != file.size {
        return Err(format!(
            "incomplete upload kept as part file ({} of {} bytes)",
            written, file.size
        ));
    }

    // 5) 교체 — 원자적 posix-rename, 없으면 백업 3단계.
    replace_remote(sftp, &part, &remote_path, &dir, &name).await?;
    let _ = sftp.remove_file(&meta_path).await;
    if let Some(mtime) = file.mtime {
        let mut attrs = FileAttributes::empty();
        attrs.mtime = Some(mtime.min(u32::MAX as u64) as u32);
        attrs.atime = Some(mtime.min(u32::MAX as u64) as u32);
        let _ = sftp.set_metadata(&remote_path, attrs).await;
    }
    stats.uploaded_bytes += file.size;
    Ok(FileOutcome::Uploaded)
}

/// part 파일에 이어 쓴다(offset 부터 끝까지).
#[allow(clippy::too_many_arguments)]
async fn write_part(
    sftp: &SftpSession,
    part: &str,
    local_path: &Path,
    offset: u64,
    file: &UploadFile,
    cancel: &AtomicBool,
    tx: &std::sync::mpsc::Sender<TaskMsg>,
    index: u64,
    total: u64,
    total_bytes: u64,
    stats: &Stats,
    last_report: &mut Instant,
) -> Result<(), String> {
    let mut local = std::fs::File::open(local_path).map_err(|e| format!("open: {e}"))?;
    if offset > 0 {
        local
            .seek(SeekFrom::Start(offset))
            .map_err(|e| format!("seek: {e}"))?;
    }
    let flags = OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::READ;
    let mut remote = sftp
        .open_with_flags(part, flags)
        .await
        .map_err(|e| e.to_string())?;
    if offset > 0 {
        remote
            .seek(SeekFrom::Start(offset))
            .await
            .map_err(|e| format!("remote seek: {e}"))?;
    }
    let mut buf = vec![0u8; COPY_CHUNK];
    let mut written = offset;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = remote.flush().await;
            return Err("cancelled".to_string());
        }
        let n = local.read(&mut buf).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            break;
        }
        remote
            .write_all(&buf[..n])
            .await
            .map_err(|e| format!("write: {e}"))?;
        written += n as u64;
        let done_bytes = stats
            .uploaded_bytes
            .saturating_add(written.saturating_sub(offset));
        report(
            tx,
            last_report,
            index,
            total,
            done_bytes,
            total_bytes,
            &file.rel,
            false,
        );
    }
    remote.flush().await.map_err(|e| format!("flush: {e}"))?;
    remote.close().await.map_err(|e| format!("close: {e}"))?;
    Ok(())
}

/// part 를 원격 이름으로 바꾼다 — 기존 파일이 있으면 원자적/3단계 교체.
async fn replace_remote(
    sftp: &SftpSession,
    part: &str,
    remote_path: &str,
    dir: &str,
    name: &str,
) -> Result<(), String> {
    let posix = sftp
        .posix_rename(part, remote_path)
        .await
        .unwrap_or(false);
    if posix {
        return Ok(());
    }
    // 서버가 posix-rename 을 모른다: 기존 → 백업, part → 이름, 백업 삭제.
    let existing = sftp::metadata(sftp, remote_path)
        .await
        .map_err(|e| e.to_string())?
        .is_some();
    let mut backup: Option<String> = None;
    if existing {
        let bak = remote_join(dir, &sftp::backup_name(name));
        sftp::rename(sftp, remote_path, &bak)
            .await
            .map_err(|e| format!("backup: {e}"))?;
        backup = Some(bak);
    }
    if let Err(e) = sftp::rename(sftp, part, remote_path).await {
        if let Some(bak) = &backup {
            let _ = sftp::rename(sftp, bak, remote_path).await;
        }
        return Err(format!("replace: {e}"));
    }
    if let Some(bak) = backup {
        let _ = sftp::remove_file(sftp, &bak).await;
    }
    Ok(())
}

/// 충돌 창을 띄우고 답을 기다린다(런타임을 막지 않도록 폴링).
async fn ask_conflict(
    tx: &std::sync::mpsc::Sender<TaskMsg>,
    src: PathBuf,
    dst: String,
) -> ConflictChoice {
    let (reply_tx, reply_rx) = channel();
    let _ = tx.send(TaskMsg::Conflict {
        src,
        dst: PathBuf::from(dst),
        reply: reply_tx,
    });
    loop {
        match reply_rx.try_recv() {
            Ok(choice) => return choice,
            Err(std::sync::mpsc::TryRecvError::Empty) => tokio::time::sleep(CONFLICT_POLL).await,
            Err(_) => return ConflictChoice::Cancel,
        }
    }
}

/// 로컬 기준 폴더 + 상대 경로(플랫폼 구분자로 변환).
fn local_path_of(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

/// 비교 작업 결과를 UI 로 보내는 채널.
pub struct CompareJob {
    pub rx: std::sync::mpsc::Receiver<Result<CompareResult, SshError>>,
}

/// 로컬·원격 비교를 백그라운드에서 시작한다.
pub fn spawn_compare(
    auth: UploadAuth,
    local_root: PathBuf,
    remote_root: String,
    names: Option<Vec<String>>,
) -> CompareJob {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let result = run_compare(
            auth,
            local_root,
            remote_root,
            names,
            Arc::new(AtomicBool::new(false)),
        );
        let _ = tx.send(result);
    });
    CompareJob { rx }
}

/// 워커 스레드: 연결 → 양쪽 트리 수집 → 분류.
fn run_compare(
    auth: UploadAuth,
    local_root: PathBuf,
    remote_root: String,
    names: Option<Vec<String>>,
    cancel: Arc<AtomicBool>,
) -> Result<CompareResult, SshError> {
    let local_cancel = Arc::clone(&cancel);
    let mut local = super::compare::walk_local(&local_root, &local_cancel);
    if let Some(names) = &names {
        local = super::compare::filter_top_names(local, names);
    }
    let conn = Connection::open(
        &auth.target,
        &auth.cred,
        auth.accept_new_host,
        auth.timeout_ms,
    )?;
    let session = conn.open_sftp()?;
    let remote = conn.block_on(super::compare::walk_remote(
        &session,
        &remote_root,
        &cancel,
    ));
    conn.close();
    let mut remote = remote?;
    if let Some(names) = &names {
        remote = super::compare::filter_top_names(remote, names);
    }
    Ok(super::compare::compare_trees(&local, &remote))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_rules_remember_apply_to_all() {
        let mut rules = ConflictRules::default();
        assert_eq!(rules.decide(), None);
        rules.record(ConflictChoice::OverwriteAll);
        assert_eq!(rules.decide(), Some(ConflictChoice::Overwrite));
        let mut rules = ConflictRules::default();
        rules.record(ConflictChoice::SkipAll);
        assert_eq!(rules.decide(), Some(ConflictChoice::Skip));
    }

    #[test]
    fn local_path_converts_slashes_for_the_platform() {
        let p = local_path_of(Path::new("/tmp/root"), "a/b/c.txt");
        assert_eq!(p, PathBuf::from("/tmp/root").join("a").join("b").join("c.txt"));
    }

    #[test]
    fn part_meta_round_trips() {
        let meta = PartMeta {
            size: 1234,
            mtime: Some(99),
        };
        let text = serde_json::to_string(&meta).unwrap();
        let back: PartMeta = serde_json::from_str(&text).unwrap();
        assert_eq!(meta, back);
    }
}
