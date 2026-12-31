//! 원격 업로드 엔진 — part 파일 + 이어받기 + 원자적 교체.
//!
//! 안전 규칙(요구사항):
//! - 원격의 기존 파일은 **먼저 지우지 않는다**. 새 내용은 `.{name}.ndir-part` 로만 쓰고,
//!   크기까지 확인된 뒤에만 교체(rename)한다. 중간에 실패하면 기존 파일이 그대로 남는다.
//! - 취소하거나 연결이 끊겨도 part 와 `.meta`(원본 크기·시각)가 남아 다음에 이어받는다.
//! - 덮어쓸 때는 `posix-rename@openssh.com` 이 있으면 한 번에 원자적 교체, 없으면
//!   기존 → 백업 → part → 이름 → 백업 삭제 순서(중간 실패 시 백업을 되돌린다).

use std::io::{Read, Seek, SeekFrom, Write as IoWrite};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc::channel, Arc};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use super::compare::{CompareOptions, CompareProgress, CompareResult, UploadFile};
use super::connect::{Connection, Credentials, Target};
use super::content::{CompareIndex, SharedProgress};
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
    /// 비교 때 읽지 못한 폴더 — 결과에 함께 알린다(조용히 빼지 않는다).
    pub warnings: Vec<String>,
    /// 올리기로 고른 파일 중 로컬에서 읽지 못한 항목("이름: 이유") — 실패로 보고한다.
    pub missing: Vec<String>,
    /// 이동이면 **성공한 파일만** 로컬 원본을 지우고 빈 폴더를 정리한다(건너뜀·실패는 남긴다).
    pub move_source: bool,
    /// 이동할 때 마지막에 빈 폴더를 정리할 최상위 원본:
    /// (로컬 원본 경로, `remote_root` 기준 상대 경로 — 빈 문자열이면 `remote_root` 자신).
    pub move_top: Vec<(PathBuf, String)>,
    /// 목적지에 이미 있어도 묻지 않고 덮어쓴다(원격 파일 편집 뒤 되올리기).
    pub overwrite_existing: bool,
}

/// 업로드에 쓸 연결 정보(비밀 포함).
pub struct UploadAuth {
    pub target: Target,
    pub cred: Credentials,
    pub timeout_ms: u64,
}

/// 이어받기 정보 파일 내용(빠른 사전 확인용 — 내용 일치는 `part_matches_source` 가 본다).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct PartMeta {
    size: u64,
    mtime: Option<u64>,
}

/// 파일 하나 처리 중 나온 오류 — 취소와 실패를 구분한다(취소는 실패로 세지 않는다).
#[derive(Debug, PartialEq, Eq)]
enum UploadErr {
    Cancelled,
    Failed(String),
}

impl From<String> for UploadErr {
    fn from(msg: String) -> UploadErr {
        UploadErr::Failed(msg)
    }
}

impl From<SshError> for UploadErr {
    fn from(e: SshError) -> UploadErr {
        UploadErr::Failed(e.to_string())
    }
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
    /// 이동에서 원본을 지우지 않은 파일의 설명(목적지가 같은 파일이라 보존).
    kept_sources: Vec<String>,
}

/// 충돌 창에서 받은 "모두" 결정을 기억한다.
#[derive(Default)]
struct ConflictRules {
    overwrite_all: bool,
    skip_all: bool,
}

impl ConflictRules {
    /// 남은 충돌을 모두 건너뛰기로 했는지.
    fn skips(&self) -> bool {
        matches!(
            self.decide(),
            Some(ConflictChoice::Skip | ConflictChoice::SkipAll)
        )
    }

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
        file_bytes: (0, 0),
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
    let conn = match Connection::open(&auth.target, &auth.cred, auth.timeout_ms) {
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
    let result = conn.block_on(upload_all(
        &session,
        &plan,
        &tx,
        &cancel,
        total,
        total_bytes,
    ));
    let _ = conn.block_on(session.close());
    conn.close();
    match result {
        Ok((stats, errors, cancelled)) => summarize(
            title,
            "uploaded",
            &stats,
            &errors,
            &plan.warnings,
            cancelled,
            &tx,
        ),
        Err(e) => format!("{title} failed: {e}"),
    }
}

/// 오류·경고와 통계로 요약 문장을 만들고, 있으면 앞부분을 `Info` 로 보낸다.
#[allow(clippy::too_many_arguments)]
fn summarize(
    title: &str,
    done_word: &str,
    stats: &Stats,
    errors: &[String],
    warnings: &[String],
    cancelled: bool,
    tx: &std::sync::mpsc::Sender<TaskMsg>,
) -> String {
    let verb = if cancelled { "cancelled" } else { "done" };
    let mut summary = format!(
        "{title} {verb}: {} {done_word}, {} skipped, {} failed",
        stats.uploaded,
        stats.skipped,
        errors.len()
    );
    if !warnings.is_empty() {
        summary.push_str(&format!(
            ", {} item(s) could not be read or followed",
            warnings.len()
        ));
    }
    if !stats.kept_sources.is_empty() {
        summary.push_str(&format!(
            ", {} source(s) kept (same file as the destination)",
            stats.kept_sources.len()
        ));
    }
    // 상세 화면은 스크롤되므로 자르지 않고 전부 넘긴다(어떤 파일을 다시 보낼지 알 수 있게).
    let mut lines: Vec<String> = Vec::new();
    if !errors.is_empty() {
        lines.push(format!("Failed ({}):", errors.len()));
        lines.extend(errors.iter().cloned());
    }
    if !warnings.is_empty() {
        lines.push(format!("Not included ({}):", warnings.len()));
        lines.extend(warnings.iter().cloned());
    }
    if !stats.kept_sources.is_empty() {
        lines.push(format!("Sources kept ({}):", stats.kept_sources.len()));
        lines.extend(stats.kept_sources.iter().cloned());
    }
    if !lines.is_empty() {
        let _ = tx.send(TaskMsg::Info(lines.join("\n")));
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
        kept_sources: Vec::new(),
    };
    // 선택했지만 로컬에서 읽지 못한 파일도 실패로 센다(조용히 빼면 0 failed 로 보인다).
    let mut errors: Vec<String> = plan.missing.clone();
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
            (0, file.size),
            false,
        );
        // 이동 — 올리기 전 원본의 정체성(장치·아이노드). 올리는 동안 목적지가 원본과 같은
        // 파일을 덮어쓰면(같은 장비에서 양쪽에 같은 폴더를 연 경우·마운트 별칭) 정체성이
        // 바뀌므로 그때는 원본을 지우지 않는다.
        let src = upload_source(plan, file);
        let src_id = if plan.move_source {
            path_identity(&src)
        } else {
            None
        };
        // 끝까지 옮긴 파일만 100% 로 알린다(건너뜀·실패는 비워 둔다).
        let mut file_end = (0, 0);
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
            Ok(FileOutcome::Uploaded) => {
                file_end = (file.size, file.size);
                stats.uploaded += 1;
                // 이동 — 올리기가 확인된 파일만 원본을 지운다(건너뜀·실패·취소는 남긴다).
                // 정체성이 바뀌었으면 목적지가 원본 자신을 덮어쓴 것이므로 지우지 않는다.
                if plan.move_source {
                    // 올리기 전 정체성을 못 읽었으면 이름으로라도 견준다.
                    let dest_local = remote_join(&plan.remote_root, &file.rel);
                    let same = match src_id {
                        Some(before) => path_identity(&src) != Some(before),
                        None => same_local_file(&src, Path::new(&dest_local)),
                    };
                    if same {
                        stats.kept_sources.push(format!(
                            "{}: source kept (destination is the same file)",
                            file.rel
                        ));
                    } else if let Err(e) = std::fs::remove_file(&src) {
                        errors.push(format!("{}: source not removed: {e}", file.rel));
                    }
                }
            }
            Ok(FileOutcome::Skipped) => stats.skipped += 1,
            Ok(FileOutcome::Cancelled) => {
                cancelled = true;
                break;
            }
            // 쓰기 도중의 취소는 실패가 아니다 — 남은 파일을 멈추고 취소로 보고한다.
            Err(UploadErr::Cancelled) => {
                cancelled = true;
                break;
            }
            Err(UploadErr::Failed(e)) => errors.push(format!("{}: {}", file.rel, e)),
        }
        report(
            tx,
            &mut last_report,
            (index + 1) as u64,
            total,
            stats.uploaded_bytes,
            total_bytes,
            &file.rel,
            file_end,
            true,
        );
    }
    if plan.move_source && !cancelled {
        // 옮긴 뒤 비어 버린 원본 폴더만 정리한다 — 목적지에 같은 폴더가 실제로 있을 때만
        // 지운다(만들기 실패·오류로 옮기지 못한 폴더는 남긴다). 취소했으면 아무것도 지우지 않는다.
        for (local_top, rel) in &plan.move_top {
            prune_local_dirs_after_move(sftp, local_top, &plan.remote_root, rel).await;
        }
    }
    Ok((stats, errors, cancelled))
}

/// 파일을 놓을 자리에 폴더가 있을 때의 오류.
const FOLDER_IN_THE_WAY: &str = "a folder with that name already exists";

/// 이동 뒤 비어 버린 로컬 폴더를 지운다 — 목적지(원격)에 같은 폴더가 있을 때만.
async fn prune_local_dirs_after_move(
    sftp: &SftpSession,
    local_dir: &Path,
    remote_root: &str,
    rel: &str,
) {
    // 고른 항목이 폴더 링크면 옮기지 않았으므로 링크 너머를 정리하지 않는다.
    if crate::fsutil::is_symlink(local_dir) {
        return;
    }
    let Ok(rd) = std::fs::read_dir(local_dir) else {
        return;
    };
    let mut children: Vec<(PathBuf, String)> = Vec::new();
    for entry in rd.flatten() {
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            let name = entry.file_name().to_string_lossy().to_string();
            let child_rel = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            children.push((entry.path(), child_rel));
        }
    }
    for (path, child_rel) in children {
        Box::pin(prune_local_dirs_after_move(
            sftp,
            &path,
            remote_root,
            &child_rel,
        ))
        .await;
    }
    // 비어 있어야 지워진다(안 비면 그대로 둔다).
    let empty = std::fs::read_dir(local_dir)
        .map(|mut it| it.next().is_none())
        .unwrap_or(false);
    if !empty {
        return;
    }
    let counterpart = if rel.is_empty() {
        remote_root.to_string()
    } else {
        remote_join(remote_root, rel)
    };
    if remote_dir_exists(sftp, &counterpart).await {
        let _ = std::fs::remove_dir(local_dir);
    }
}

/// 원격에 그 폴더가 실제로 있는지.
async fn remote_dir_exists(sftp: &SftpSession, path: &str) -> bool {
    matches!(sftp::metadata(sftp, path).await, Ok(Some(meta)) if meta.is_dir)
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
    file: (u64, u64),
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
    let _ = tx.send(TaskMsg::FileProgress {
        done: file.0.min(file.1),
        total: file.1,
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
) -> Result<FileOutcome, UploadErr> {
    let local_path = upload_source(plan, file);
    let mut remote_path = remote_join(&plan.remote_root, &file.rel);

    // 1) 충돌 확인 — 원격에 이미 있으면 묻는다(또는 모두 결정을 따른다).
    let existing = sftp::metadata(sftp, &remote_path)
        .await
        .map_err(|e| e.to_string())?;
    // 파일이 폴더를 밀어낼 수는 없다 — 묻거나 보내기 전에 멈춘다.
    if existing.as_ref().is_some_and(|m| m.is_dir) && !rules.skips() {
        return Err(UploadErr::Failed(FOLDER_IN_THE_WAY.to_string()));
    }
    if existing.is_some() {
        let choice = match rules.decide() {
            Some(c) => c,
            None if plan.overwrite_existing => ConflictChoice::Overwrite,
            None => ask_conflict(tx, local_path.clone(), PathBuf::from(&remote_path)).await,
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

    // 덮어쓸 대상이 링크면 링크는 두고 가리키는 파일을 교체한다. 권한도 그대로 옮긴다.
    let mut keep_mode = None;
    if let Some(old) = &existing {
        if old.is_symlink {
            remote_path = link_target(sftp, &remote_path).await?;
        }
        if !old.is_dir {
            keep_mode = old.permissions.map(|p| p & 0o777);
        }
    }
    let dir = remote_parent(&remote_path);
    let name = remote_name(&remote_path);

    // 2) 이어받기 — meta(size·mtime)가 맞고, **part 내용이 원본 앞부분과 같을 때만** 이어 쓴다.
    //    다르면(다른 원본·변조된 part) 버리고 처음부터 보낸다.
    let part = remote_join(&dir, &sftp::part_name(&name));
    let meta_path = remote_join(&dir, &sftp::part_meta_name(&name));
    let part_size = sftp::metadata(sftp, &part)
        .await
        .map_err(|e| e.to_string())?
        .map(|m| m.size)
        .unwrap_or(0);
    let mut offset: u64 = 0;
    if part_size > 0 && part_size <= file.size {
        let meta_ok = match sftp.read(&meta_path).await {
            Ok(bytes) => serde_json::from_slice::<PartMeta>(&bytes)
                .map(|m| m.size == file.size && m.mtime == file.mtime)
                .unwrap_or(false),
            Err(_) => false,
        };
        if meta_ok && part_matches_source(sftp, &part, &local_path, part_size, cancel).await? {
            offset = part_size;
        } else {
            let _ = sftp.remove_file(&part).await;
        }
    } else if part_size > 0 {
        // part 가 원본보다 크다 — 남의 파일이거나 깨진 것이라 버린다.
        let _ = sftp.remove_file(&part).await;
    }
    let meta = PartMeta {
        size: file.size,
        mtime: file.mtime,
    };
    let meta_text = serde_json::to_string(&meta).unwrap_or_default();
    sftp.write(&meta_path, meta_text.as_bytes())
        .await
        .map_err(|e| e.to_string())?;

    // 기존 파일이 비공개일 수 있으므로 내용을 쓰기 전에 part 를 본인만 읽게 한다.
    if let Some(mode) = keep_mode {
        if let Err(e) = protect_part(sftp, &part, mode, offset == 0).await {
            // 다른 사용자에게 열린 part 를 남기지 않는다(기존 원격 파일은 그대로다).
            let _ = sftp.remove_file(&part).await;
            let _ = sftp.remove_file(&meta_path).await;
            return Err(UploadErr::Failed(e));
        }
    }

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
    } else if sftp::metadata(sftp, &part)
        .await
        .map_err(|e| e.to_string())?
        .is_none()
    {
        // 0바이트 원본 — 쓸 내용이 없어도 part 를 실제로 만들어 둬야 교체할 수 있다.
        create_empty_part(sftp, &part, None).await?;
    }

    // 4) 크기 확인 — 다 쓴 뒤에만 교체한다.
    let written = sftp::metadata(sftp, &part)
        .await
        .map_err(|e| e.to_string())?
        .map(|m| m.size)
        .unwrap_or(0);
    if written != file.size {
        return Err(UploadErr::Failed(format!(
            "incomplete upload kept as part file ({} of {} bytes)",
            written, file.size
        )));
    }

    // 5) 교체 직전 마지막 취소 확인 — 완성된 part 를 검증만 하고 지나가는 경우에도
    //    취소했으면 기존 원격 파일을 건드리지 않는다.
    if cancel.load(Ordering::Relaxed) {
        return Err(UploadErr::Cancelled);
    }
    if let Some(mode) = keep_mode {
        keep_permissions(sftp, &part, mode).await?;
    }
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

/// 원격 링크가 실제로 가리키는 파일의 경로.
async fn link_target(sftp: &SftpSession, link: &str) -> Result<String, String> {
    // stat 은 링크를 따라간다 — 가리키는 곳이 없으면 링크를 파일로 바꾸지 않고 멈춘다.
    sftp.metadata(link)
        .await
        .map_err(|e| format!("the remote link leads nowhere: {e}"))?;
    let real = sftp
        .canonicalize(link)
        .await
        .map_err(|e| format!("cannot follow the remote link: {e}"))?;
    let real = super::normalize_windows_root(&real);
    // 링크를 풀지 않는 서버면 그대로 교체할 때 링크가 사라지므로 멈춘다.
    match sftp::metadata(sftp, &real).await {
        Ok(Some(meta)) if !meta.is_symlink => Ok(real),
        _ => Err("the server does not resolve the remote link".to_string()),
    }
}

/// 원격 파일의 권한을 바꾼다.
async fn set_mode(sftp: &SftpSession, path: &str, mode: u32) -> Result<(), String> {
    let mut attrs = FileAttributes::empty();
    attrs.permissions = Some(mode);
    sftp.set_metadata(path, attrs)
        .await
        .map_err(|e| e.to_string())
}

/// 원격 파일의 권한 비트. 서버가 알려 주지 않으면 None. (2026-12-23)
async fn remote_mode(sftp: &SftpSession, path: &str) -> Option<u32> {
    let meta = sftp::metadata(sftp, path).await.ok().flatten()?;
    meta.permissions.map(|p| p & 0o777)
}

/// 내용을 쓰기 전에 part 를 본인만 읽게 하고 실제로 그런지 확인한다. 권한을 바꿀 수 없으면
/// `mode`(기존 파일의 권한)와 같아야 한다. `fresh` 면 part 를 새로 만든다. (2026-12-23)
async fn protect_part(
    sftp: &SftpSession,
    part: &str,
    mode: u32,
    fresh: bool,
) -> Result<(), String> {
    if fresh {
        // 남아 있던 빈 part 는 예전 권한을 그대로 가지므로 지우고 새로 만든다.
        if sftp::metadata(sftp, part)
            .await
            .map_err(|e| e.to_string())?
            .is_some()
        {
            sftp.remove_file(part).await.map_err(|e| e.to_string())?;
        }
        // 권한 변경을 막은 서버도 만들 때 준 권한은 따르므로 기존 권한으로 만든다.
        create_empty_part(sftp, part, Some(mode | 0o600)).await?;
    }
    let changed = set_mode(sftp, part, 0o600).await;
    // Windows 서버에는 유닉스 권한이 없다.
    if super::windows_drive(part).is_some() {
        return Ok(());
    }
    // 성공했다는 응답만 믿지 않고 실제 권한을 본다. 권한을 바꿀 수 없는 서버면 이미 기존 권한과
    // 같을 때만 쓴다. 아니면 다 올린 뒤에도 권한을 맞추지 못해 내용이 든 part 만 남는다.
    match remote_mode(sftp, part).await {
        Some(0o600) if changed.is_ok() => Ok(()),
        Some(now) if now == mode => Ok(()),
        _ => Err(format!(
            "not uploaded: the server cannot keep the file permissions ({mode:o}){}",
            changed.err().map(|e| format!(": {e}")).unwrap_or_default()
        )),
    }
}

/// 교체할 part 에 기존 파일의 권한을 준다. 맞추지 못하면 교체하지 않는다
/// (비밀 파일이 다른 사용자에게 열리거나 스크립트가 실행되지 않게 되는 것을 막는다).
async fn keep_permissions(sftp: &SftpSession, part: &str, mode: u32) -> Result<(), String> {
    let changed = set_mode(sftp, part, mode).await;
    // Windows 서버에는 유닉스 권한이 없으므로 실패해도 잃는 것이 없다.
    if super::windows_drive(part).is_some() || remote_mode(sftp, part).await == Some(mode) {
        return Ok(());
    }
    Err(format!(
        "cannot keep the file permissions ({mode:o}){}",
        changed.err().map(|e| format!(": {e}")).unwrap_or_default()
    ))
}

/// part 앞 `len` 바이트가 로컬 원본의 같은 구간과 같은지 스트리밍 비교한다.
///
/// 이어받기 전 검증 — part 가 다른 원본의 앞부분이거나 내용이 바뀌었으면 `Ok(false)`.
/// 비교 중 취소하면 `Err(UploadErr::Cancelled)`(실패로 세지 않는다).
/// 비교는 원격에서 그 구간을 다시 읽어서 한다(이어받기는 드문 경우라 정확성을 우선한다).
async fn part_matches_source(
    sftp: &SftpSession,
    part: &str,
    local_path: &Path,
    len: u64,
    cancel: &AtomicBool,
) -> Result<bool, UploadErr> {
    let mut noop = || {};
    part_matches_source_with(sftp, part, local_path, len, cancel, &mut noop).await
}

/// `after_chunk` 는 테스트에서 중간 취소를 주입하는 훅(실제 호출은 no-op).
async fn part_matches_source_with(
    sftp: &SftpSession,
    part: &str,
    local_path: &Path,
    len: u64,
    cancel: &AtomicBool,
    after_chunk: &mut dyn FnMut(),
) -> Result<bool, UploadErr> {
    if len == 0 {
        return Ok(true);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(UploadErr::Cancelled);
    }
    let Ok(mut local) = std::fs::File::open(local_path) else {
        return Ok(false);
    };
    let Ok(mut remote) = sftp.open(part).await else {
        return Ok(false);
    };
    let mut local_buf = vec![0u8; COPY_CHUNK];
    let mut remote_buf = vec![0u8; COPY_CHUNK];
    let mut remaining = len;
    let mut same = true;
    while remaining > 0 {
        if cancel.load(Ordering::Relaxed) {
            let _ = remote.close().await;
            return Err(UploadErr::Cancelled);
        }
        let want = (remaining as usize).min(COPY_CHUNK);
        if local.read_exact(&mut local_buf[..want]).is_err()
            || remote.read_exact(&mut remote_buf[..want]).await.is_err()
            || local_buf[..want] != remote_buf[..want]
        {
            same = false;
            break;
        }
        remaining -= want as u64;
        after_chunk();
    }
    let _ = remote.close().await;
    Ok(same)
}

/// 빈 part 파일을 실제로 만든다. `mode` 가 있으면 처음부터 그 권한으로 만든다.
async fn create_empty_part(
    sftp: &SftpSession,
    part: &str,
    mode: Option<u32>,
) -> Result<(), String> {
    let flags = OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::TRUNCATE;
    let mut attrs = FileAttributes::empty();
    attrs.permissions = mode;
    let file = sftp
        .open_with_flags_and_attributes(part, flags, attrs)
        .await
        .map_err(|e| e.to_string())?;
    file.close().await.map_err(|e| e.to_string())?;
    Ok(())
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
) -> Result<(), UploadErr> {
    if cancel.load(Ordering::Relaxed) {
        return Err(UploadErr::Cancelled);
    }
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
            return Err(UploadErr::Cancelled);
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
            (written, file.size),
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
    // 서버가 posix-rename 을 지원하면 한 번에 원자적 교체. 지원하지 않으면(Ok(false))
    // 3단계로 내려가고, 지원하는데 실패한 것이면(Err) 그대로 알린다 — 백업을 만들지 않는다.
    match sftp.posix_rename(part, remote_path).await {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(e) => return Err(format!("replace: {e}")),
    }
    let mut noop = |_path: &str| {};
    replace_three_step(sftp, part, remote_path, dir, name, &mut noop).await
}

/// 백업 3단계 교체(서버가 posix-rename 을 모를 때).
///
/// 기존 → 백업, part → 이름, 백업 삭제. 두 번째 단계가 실패하면 백업을 되돌리고,
/// 되돌리기까지 실패하면 **백업 경로를 오류에 남기고 백업을 지우지 않는다**(사용자가 복구할 수 있게).
/// `after_backup` 은 테스트에서 중간 상태를 주입하는 훅이다(실제 호출은 no-op).
async fn replace_three_step(
    sftp: &SftpSession,
    part: &str,
    remote_path: &str,
    dir: &str,
    name: &str,
    after_backup: &mut dyn FnMut(&str),
) -> Result<(), String> {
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
        after_backup(&bak);
        backup = Some(bak);
    }
    if let Err(e) = sftp::rename(sftp, part, remote_path).await {
        if let Some(bak) = &backup {
            return match sftp::rename(sftp, bak, remote_path).await {
                Ok(()) => Err(format!("replace failed ({e}); the old file was restored")),
                Err(restore_err) => Err(format!(
                    "replace failed ({e}) and restoring the old file failed ({restore_err}); \
                     the old file is kept at {bak}"
                )),
            };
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
    dst: PathBuf,
) -> ConflictChoice {
    let (reply_tx, reply_rx) = channel();
    let _ = tx.send(TaskMsg::Conflict {
        src,
        dst,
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

/// 올릴 로컬 파일의 경로. (2026-12-23)
fn upload_source(plan: &UploadPlan, file: &UploadFile) -> PathBuf {
    file.local
        .clone()
        .unwrap_or_else(|| local_path_of(&plan.local_root, &file.rel))
}

/// 로컬 기준 폴더 + 상대 경로(플랫폼 구분자로 변환).
pub(super) fn local_path_of(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

/// 로컬 선택(파일·폴더)을 원격 폴더로 올린다 — 워커가 로컬 트리를 훑어 계획을 만든다.
///
/// `names` 가 None 이면 `local_root` 전체, Some 이면 그 최상위 이름들만 올린다.
pub fn spawn_upload_selection(
    auth: UploadAuth,
    local_root: PathBuf,
    names: Option<Vec<String>>,
    remote_root: String,
    move_mode: bool,
) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let title = "Upload".to_string();
    let title2 = title.clone();
    std::thread::spawn(move || {
        // 고른 이름이 있으면 그 항목만 수집한다 — 고른 파일 옆의 다른 폴더는 읽지 않는다.
        let (entries, warnings, missing) = match &names {
            Some(names) => super::compare::walk_local_names(
                &local_root,
                names,
                &CompareOptions::default(),
                &worker_cancel,
            ),
            // 통째로 옮길 폴더가 링크면 링크 너머의 실제 파일을 건드리므로 시작하지 않는다.
            None if crate::fsutil::is_symlink(&local_root) => {
                let _ = tx.send(TaskMsg::Done {
                    summary: format!(
                        "{title2} failed: {}: {}",
                        local_root.display(),
                        super::compare::FOLDER_LINK
                    ),
                });
                return;
            }
            None => {
                let (entries, warnings) = super::compare::walk_local(&local_root, &worker_cancel);
                (entries, warnings, Vec::new())
            }
        };
        let mut files: Vec<UploadFile> = Vec::new();
        let mut dirs: Vec<String> = Vec::new();
        for e in &entries {
            if e.is_dir {
                dirs.push(e.rel.clone());
            } else {
                files.push(UploadFile {
                    rel: e.rel.clone(),
                    size: e.size,
                    mtime: e.mtime,
                    local: None,
                });
            }
        }
        dirs.sort();
        dirs.dedup();
        // 이동이면 마지막에 빈 폴더를 정리할 최상위 원본(로컬 경로, 목적지 기준 상대 경로).
        let move_top: Vec<(PathBuf, String)> = if move_mode {
            match &names {
                Some(list) => list
                    .iter()
                    .map(|n| (local_root.join(n), n.clone()))
                    .collect(),
                None => vec![(local_root.clone(), String::new())],
            }
        } else {
            Vec::new()
        };
        let plan = UploadPlan {
            local_root,
            remote_root,
            files,
            dirs,
            warnings: warnings.iter().map(|w| w.display_line()).collect(),
            missing,
            move_source: move_mode,
            move_top,
            overwrite_existing: false,
        };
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
        file_bytes: (0, 0),
    }
}

/// 내려받을 계획 — 원격 기준 폴더와 상대 경로들.
#[derive(Clone, Debug)]
struct DownloadPlan {
    local_root: PathBuf,
    remote_root: String,
    files: Vec<UploadFile>,
    dirs: Vec<String>,
    warnings: Vec<String>,
    /// 내려받기로 고른 항목 중 원격에서 찾지 못한 것.
    missing: Vec<String>,
    /// 이동이면 **성공한 파일만** 원격 원본을 지우고 빈 폴더를 정리한다.
    move_source: bool,
    /// 이동할 때 마지막에 빈 폴더를 정리할 최상위 원본: (원격 원본 경로, 로컬 목적지 경로).
    move_top: Vec<(String, PathBuf)>,
    /// 로컬에 이미 있어도 묻지 않고 덮어쓴다(비교 창에서 이미 확인받은 복사).
    overwrite_existing: bool,
}

/// 원격 선택(파일·폴더)을 로컬 폴더로 내려받는다(워커가 원격 트리를 훑어 계획을 만든다).
///
/// `names` 가 None 이면 `remote_root` 전체, Some 이면 그 최상위 이름들만 받는다.
pub fn spawn_download(
    auth: UploadAuth,
    remote_root: String,
    names: Option<Vec<String>>,
    local_root: PathBuf,
    move_mode: bool,
) -> TaskHandle {
    start_download(
        auth,
        remote_root,
        names,
        local_root,
        move_mode,
        false,
        CompareOptions::default(),
    )
}

/// 비교 창에서 확인받은 항목들을 내려받는다. `rels` 는 `remote_root` 기준 상대 경로이고
/// (하위 폴더 안의 파일도 된다) 같은 이름이 있으면 묻지 않고 덮어쓴다. 비교에서 뺀 것(`opts`)은
/// 화면에 보이지 않았으므로 받지 않는다. (26-12-30)
pub fn spawn_download_over(
    auth: UploadAuth,
    remote_root: String,
    rels: Vec<String>,
    local_root: PathBuf,
    opts: CompareOptions,
) -> TaskHandle {
    start_download(auth, remote_root, Some(rels), local_root, false, true, opts)
}

/// 내려받기 작업을 백그라운드 스레드에서 시작한다. (26-12-30)
fn start_download(
    auth: UploadAuth,
    remote_root: String,
    names: Option<Vec<String>>,
    local_root: PathBuf,
    move_mode: bool,
    overwrite_existing: bool,
    opts: CompareOptions,
) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let title = "Download".to_string();
    let title2 = title.clone();
    std::thread::spawn(move || {
        let summary = run_download(
            auth,
            &remote_root,
            names,
            &local_root,
            move_mode,
            overwrite_existing,
            &opts,
            tx.clone(),
            worker_cancel,
            &title2,
        );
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
        file_bytes: (0, 0),
    }
}

/// 다운로드 워커 — 연결 → 원격 트리 수집 → 파일 내려받기 → 요약.
#[allow(clippy::too_many_arguments)]
fn run_download(
    auth: UploadAuth,
    remote_root: &str,
    names: Option<Vec<String>>,
    local_root: &Path,
    move_mode: bool,
    overwrite_existing: bool,
    opts: &CompareOptions,
    tx: std::sync::mpsc::Sender<TaskMsg>,
    cancel: Arc<AtomicBool>,
    title: &str,
) -> String {
    let _ = tx.send(TaskMsg::Progress {
        done: 0,
        total: 0,
        done_bytes: 0,
        total_bytes: 0,
        current: "Connecting…".to_string(),
    });
    let conn = match Connection::open(&auth.target, &auth.cred, auth.timeout_ms) {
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
    // 고른 이름이 있으면 그 항목만 수집한다 — 고른 파일 옆의 다른 폴더는 읽지 않는다.
    let walked = match &names {
        Some(names) => conn.block_on(super::compare::walk_remote_names(
            &session,
            remote_root,
            names,
            opts,
            &cancel,
            &mut |_: u64| {},
        )),
        // 통째로 옮길 폴더가 링크면 링크 너머의 실제 파일을 건드리므로 시작하지 않는다.
        None => conn.block_on(async {
            match sftp::metadata(&session, remote_root).await? {
                Some(m) if m.is_symlink => Err(SshError::Io(format!(
                    "{remote_root}: {}",
                    super::compare::FOLDER_LINK
                ))),
                _ => super::compare::walk_remote(&session, remote_root, &cancel)
                    .await
                    .map(|(entries, warnings)| (entries, warnings, Vec::new())),
            }
        }),
    };
    let (entries, warnings, missing) = match walked {
        Ok(v) => v,
        Err(e) => {
            let _ = conn.block_on(session.close());
            conn.close();
            return format!("{title} failed: {e}");
        }
    };
    let mut files: Vec<UploadFile> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    for e in &entries {
        if e.is_dir {
            dirs.push(e.rel.clone());
        } else {
            files.push(UploadFile {
                rel: e.rel.clone(),
                size: e.size,
                mtime: e.mtime,
                local: None,
            });
        }
    }
    // 하위 폴더 안의 항목만 골랐으면 그 위 폴더도 만들어야 한다.
    for name in names.iter().flatten() {
        dirs.extend(super::compare::parent_dirs(name));
    }
    dirs.sort();
    dirs.dedup();
    let move_top: Vec<(String, PathBuf)> = if move_mode {
        let root = super::normalize_remote(remote_root);
        match &names {
            Some(list) => list
                .iter()
                .map(|n| (remote_join(&root, n), local_root.join(n)))
                .collect(),
            None => vec![(root, local_root.to_path_buf())],
        }
    } else {
        Vec::new()
    };
    let plan = DownloadPlan {
        local_root: local_root.to_path_buf(),
        remote_root: remote_root.to_string(),
        files,
        dirs,
        warnings: warnings.iter().map(|w| w.display_line()).collect(),
        missing,
        move_source: move_mode,
        move_top,
        overwrite_existing,
    };
    let total = plan.files.len() as u64;
    let total_bytes: u64 = plan.files.iter().map(|f| f.size).sum();
    let result = conn.block_on(download_all(
        &session,
        &plan,
        &tx,
        &cancel,
        total,
        total_bytes,
    ));
    let _ = conn.block_on(session.close());
    conn.close();
    match result {
        Ok((stats, errors, cancelled)) => summarize(
            title,
            "downloaded",
            &stats,
            &errors,
            &plan.warnings,
            cancelled,
            &tx,
        ),
        Err(e) => format!("{title} failed: {e}"),
    }
}

/// 폴더를 만들고 원격 파일을 차례로 내려받는다.
async fn download_all(
    sftp: &SftpSession,
    plan: &DownloadPlan,
    tx: &std::sync::mpsc::Sender<TaskMsg>,
    cancel: &AtomicBool,
    total: u64,
    total_bytes: u64,
) -> Result<(Stats, Vec<String>, bool), SshError> {
    let mut stats = Stats {
        uploaded: 0,
        skipped: 0,
        uploaded_bytes: 0,
        kept_sources: Vec::new(),
    };
    let mut errors: Vec<String> = plan.missing.clone();
    let mut rules = ConflictRules::default();
    let mut cancelled = false;

    if let Err(e) = std::fs::create_dir_all(&plan.local_root) {
        errors.push(format!("{}: {e}", plan.local_root.display()));
    }
    for rel in &plan.dirs {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let path = local_path_of(&plan.local_root, rel);
        if let Err(e) = std::fs::create_dir_all(&path) {
            errors.push(format!("{rel}: {e}"));
        }
    }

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
            (0, file.size),
            false,
        );
        // 끝까지 옮긴 파일만 100% 로 알린다(건너뜀·실패는 비워 둔다).
        let mut file_end = (0, 0);
        match download_file(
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
            Ok(FileOutcome::Uploaded) => {
                file_end = (file.size, file.size);
                stats.uploaded += 1;
                // 이동 — 내려받기가 확인된 파일만 원격 원본을 지운다. 로컬 목적지가 원격
                // 원본과 같은 실제 파일이면(같은 장비에서 같은 폴더를 양쪽에 연 경우·마운트
                // 별칭) 지우지 않는다 — 방금 내려받은 마지막 사본이 사라지기 때문이다.
                if plan.move_source {
                    let remote_path = remote_join(&plan.remote_root, &file.rel);
                    let local_path = local_path_of(&plan.local_root, &file.rel);
                    if same_local_file(Path::new(&remote_path), &local_path) {
                        stats.kept_sources.push(format!(
                            "{}: source kept (destination is the same file)",
                            file.rel
                        ));
                    } else if let Err(e) = sftp::remove_file(sftp, &remote_path).await {
                        errors.push(format!("{}: source not removed: {e}", file.rel));
                    }
                }
            }
            Ok(FileOutcome::Skipped) => stats.skipped += 1,
            Ok(FileOutcome::Cancelled) => {
                cancelled = true;
                break;
            }
            Err(UploadErr::Cancelled) => {
                cancelled = true;
                break;
            }
            Err(UploadErr::Failed(e)) => errors.push(format!("{}: {}", file.rel, e)),
        }
        report(
            tx,
            &mut last_report,
            (index + 1) as u64,
            total,
            stats.uploaded_bytes,
            total_bytes,
            &file.rel,
            file_end,
            true,
        );
    }
    if plan.move_source && !cancelled {
        // 옮긴 뒤 비어 버린 원격 폴더만 정리한다 — 로컬에 같은 폴더가 실제로 있을 때만
        // 지운다(만들기 실패·오류로 옮기지 못한 폴더는 남긴다). 취소했으면 아무것도 지우지 않는다.
        for (remote_top, local_top) in &plan.move_top {
            Box::pin(prune_remote_dirs_after_move(sftp, remote_top, local_top)).await;
        }
    }
    Ok((stats, errors, cancelled))
}

/// 이동 뒤 비어 버린 원격 폴더를 지운다 — 로컬에 같은 폴더가 있을 때만.
async fn prune_remote_dirs_after_move(sftp: &SftpSession, remote_dir: &str, local_dir: &Path) {
    if !local_dir.is_dir() {
        return;
    }
    // 고른 항목이 폴더 링크면 옮기지 않았으므로 링크 너머를 정리하지 않는다.
    if !matches!(sftp::metadata(sftp, remote_dir).await, Ok(Some(m)) if !m.is_symlink) {
        return;
    }
    let Ok(entries) = sftp::list_dir(sftp, remote_dir, true).await else {
        return;
    };
    for e in &entries {
        if e.is_dir && !e.is_symlink {
            let child_remote = remote_join(remote_dir, &e.name);
            let child_local = local_dir.join(&e.name);
            Box::pin(prune_remote_dirs_after_move(
                sftp,
                &child_remote,
                &child_local,
            ))
            .await;
        }
    }
    // 비어 있어야 지워진다(안 비면 remove_dir 가 실패한다).
    let Ok(entries) = sftp::list_dir(sftp, remote_dir, true).await else {
        return;
    };
    if entries.is_empty() {
        let _ = sftp::remove_dir(sftp, remote_dir).await;
    }
}

/// 파일 정체성 판별 값 — 유닉스는 (장치, 아이노드), Windows 는 정규 경로(소문자).
/// 심볼릭 링크는 따라간다.
#[cfg(unix)]
type FileId = (u64, u64);
#[cfg(windows)]
type FileId = String;
#[cfg(not(any(unix, windows)))]
type FileId = (u64, u64);

/// 파일의 (장치, 아이노드). 없거나 읽을 수 없으면 None.
#[cfg(unix)]
fn path_identity(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    let md = std::fs::metadata(path).ok()?;
    Some((md.dev(), md.ino()))
}

/// 파일의 정규 경로(소문자). Windows 표준 라이브러리에는 안정된 아이노드 조회가 없어
/// 정규 경로로 견준다(하드 링크의 다른 이름은 같은 파일로 보지 못한다).
#[cfg(windows)]
fn path_identity(path: &Path) -> Option<FileId> {
    std::fs::metadata(path).ok()?;
    let canon = std::fs::canonicalize(path).ok()?;
    Some(canon.to_string_lossy().to_lowercase())
}

/// 두 경로가 같은 실제 파일인지 — 장치·아이노드가 같으면 같은 파일이다.
#[cfg(any(unix, windows))]
fn same_local_file(a: &Path, b: &Path) -> bool {
    match (path_identity(a), path_identity(b)) {
        (Some(ia), Some(ib)) => ia == ib,
        _ => false,
    }
}

/// 파일 정체성을 읽을 수 없는 OS — 판별하지 못한다.
#[cfg(not(any(unix, windows)))]
fn path_identity(_path: &Path) -> Option<FileId> {
    None
}

/// 파일 정체성을 비교할 수 없는 OS — 같은 파일 판별은 이름이 완전히 같을 때만 참으로 본다.
#[cfg(not(any(unix, windows)))]
fn same_local_file(a: &Path, b: &Path) -> bool {
    a == b
}

/// 파일 하나를 내려받는다(충돌 확인 → 이어받기 → 로컬 part 쓰기 → 크기 확인 → 교체).
#[allow(clippy::too_many_arguments)]
async fn download_file(
    sftp: &SftpSession,
    plan: &DownloadPlan,
    file: &UploadFile,
    rules: &mut ConflictRules,
    tx: &std::sync::mpsc::Sender<TaskMsg>,
    cancel: &AtomicBool,
    stats: &mut Stats,
    index: u64,
    total: u64,
    total_bytes: u64,
    last_report: &mut Instant,
) -> Result<FileOutcome, UploadErr> {
    let remote_path = remote_join(&plan.remote_root, &file.rel);
    let local_path = local_path_of(&plan.local_root, &file.rel);
    let name = local_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let dir = local_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| plan.local_root.clone());

    // 파일이 폴더를 밀어낼 수는 없다 — 묻거나 받기 전에 멈춘다.
    if local_path.is_dir() && !rules.skips() {
        return Err(UploadErr::Failed(FOLDER_IN_THE_WAY.to_string()));
    }

    // 1) 충돌 확인 — 로컬에 이미 있으면 묻는다(또는 모두 결정을 따른다).
    if local_path.exists() {
        let choice = match rules.decide() {
            Some(c) => c,
            None if plan.overwrite_existing => ConflictChoice::Overwrite,
            None => ask_conflict(tx, PathBuf::from(&remote_path), local_path.clone()).await,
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

    // 2) 이어받기 — meta(size·mtime)가 맞고, part 내용이 원격 원본 앞부분과 같을 때만.
    let part = dir.join(sftp::part_name(&name));
    let meta_path = dir.join(sftp::part_meta_name(&name));
    let part_size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let mut offset: u64 = 0;
    if part_size > 0 && part_size <= file.size {
        let meta_ok = std::fs::read(&meta_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<PartMeta>(&b).ok())
            .map(|m| m.size == file.size && m.mtime == file.mtime)
            .unwrap_or(false);
        if meta_ok && part_matches_remote(sftp, &remote_path, &part, part_size, cancel).await? {
            offset = part_size;
        } else {
            let _ = std::fs::remove_file(&part);
        }
    } else if part_size > 0 {
        let _ = std::fs::remove_file(&part);
    }
    let meta = PartMeta {
        size: file.size,
        mtime: file.mtime,
    };
    std::fs::write(&meta_path, serde_json::to_string(&meta).unwrap_or_default())
        .map_err(|e| format!("meta: {e}"))?;

    // 3) part 파일에 쓴다.
    if offset < file.size {
        let result = write_local_part(
            sftp,
            &remote_path,
            &part,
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
        .await;
        if result.is_err() && std::fs::metadata(&part).map_or(true, |m| m.len() == 0) {
            // 받은 내용이 없으면 이어받을 것도 없으므로 임시 파일을 남기지 않는다.
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(&meta_path);
        }
        result?;
    } else if !part.exists() {
        std::fs::File::create(&part).map_err(|e| format!("create part: {e}"))?;
    }

    // 4) 크기 확인 — 다 받은 뒤에만 교체한다.
    let written = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if written != file.size {
        return Err(UploadErr::Failed(format!(
            "incomplete download kept as part file ({} of {} bytes)",
            written, file.size
        )));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(UploadErr::Cancelled);
    }
    replace_local(&part, &local_path, &name)?;
    let _ = std::fs::remove_file(&meta_path);
    stats.uploaded_bytes += file.size;
    Ok(FileOutcome::Uploaded)
}

/// 로컬 part 앞 `len` 바이트가 원격 원본의 같은 구간과 같은지 비교한다(이어받기 전 검증).
async fn part_matches_remote(
    sftp: &SftpSession,
    remote_path: &str,
    part: &Path,
    len: u64,
    cancel: &AtomicBool,
) -> Result<bool, UploadErr> {
    if len == 0 {
        return Ok(true);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(UploadErr::Cancelled);
    }
    let Ok(mut local) = std::fs::File::open(part) else {
        return Ok(false);
    };
    let Ok(mut remote) = sftp.open(remote_path).await else {
        return Ok(false);
    };
    let mut local_buf = vec![0u8; COPY_CHUNK];
    let mut remote_buf = vec![0u8; COPY_CHUNK];
    let mut remaining = len;
    let mut same = true;
    while remaining > 0 {
        if cancel.load(Ordering::Relaxed) {
            let _ = remote.close().await;
            return Err(UploadErr::Cancelled);
        }
        let want = (remaining as usize).min(COPY_CHUNK);
        if local.read_exact(&mut local_buf[..want]).is_err()
            || remote.read_exact(&mut remote_buf[..want]).await.is_err()
            || local_buf[..want] != remote_buf[..want]
        {
            same = false;
            break;
        }
        remaining -= want as u64;
    }
    let _ = remote.close().await;
    Ok(same)
}

/// 원격 원본을 읽어 로컬 part 파일에 offset 부터 끝까지 쓴다.
#[allow(clippy::too_many_arguments)]
async fn write_local_part(
    sftp: &SftpSession,
    remote_path: &str,
    part: &Path,
    offset: u64,
    file: &UploadFile,
    cancel: &AtomicBool,
    tx: &std::sync::mpsc::Sender<TaskMsg>,
    index: u64,
    total: u64,
    total_bytes: u64,
    stats: &Stats,
    last_report: &mut Instant,
) -> Result<(), UploadErr> {
    if cancel.load(Ordering::Relaxed) {
        return Err(UploadErr::Cancelled);
    }
    let mut remote = sftp.open(remote_path).await.map_err(|e| e.to_string())?;
    if offset > 0 {
        remote
            .seek(SeekFrom::Start(offset))
            .await
            .map_err(|e| format!("remote seek: {e}"))?;
    }
    // 이어받기(offset)로 기존 part 내용을 유지해야 하므로 truncate 하지 않는다.
    let mut local = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(part)
        .map_err(|e| format!("open part: {e}"))?;
    if offset > 0 {
        local
            .seek(SeekFrom::Start(offset))
            .map_err(|e| format!("seek: {e}"))?;
    }
    let mut buf = vec![0u8; COPY_CHUNK];
    let mut written = offset;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = local.flush();
            let _ = remote.close().await;
            return Err(UploadErr::Cancelled);
        }
        let n = remote
            .read(&mut buf)
            .await
            .map_err(|e| format!("read remote: {e}"))?;
        if n == 0 {
            break;
        }
        local
            .write_all(&buf[..n])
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
            (written, file.size),
            false,
        );
    }
    local.flush().map_err(|e| format!("flush: {e}"))?;
    let _ = remote.close().await;
    Ok(())
}

/// 로컬 part 를 실제 이름으로 바꾼다 — 기존 파일이 있으면 백업으로 옮겼다 되돌린다.
fn replace_local(part: &Path, dest: &Path, name: &str) -> Result<(), UploadErr> {
    // 받는 동안 같은 이름의 폴더가 생겼을 수도 있다.
    if dest.is_dir() {
        return Err(UploadErr::Failed(FOLDER_IN_THE_WAY.to_string()));
    }
    let existed = dest.exists();
    let mut backup: Option<PathBuf> = None;
    if existed {
        let bak = dest.with_file_name(sftp::backup_name(name));
        std::fs::rename(dest, &bak).map_err(|e| format!("backup: {e}"))?;
        backup = Some(bak);
    }
    if let Err(e) = std::fs::rename(part, dest) {
        if let Some(bak) = &backup {
            return match std::fs::rename(bak, dest) {
                Ok(()) => Err(format!("replace failed ({e}); the old file was restored").into()),
                Err(re) => Err(format!(
                    "replace failed ({e}) and restoring the old file failed ({re}); the old file is kept at {}",
                    bak.display()
                )
                .into()),
            };
        }
        return Err(format!("replace: {e}").into());
    }
    if let Some(bak) = backup {
        let _ = std::fs::remove_file(&bak);
    }
    Ok(())
}

/// 비교 작업 결과를 UI 로 보내는 채널.
pub struct CompareJob {
    pub rx: std::sync::mpsc::Receiver<Result<CompareResult, SshError>>,
    /// Esc 로 비교를 취소할 때 세운다(로컬·원격 순회가 확인한다).
    pub cancel: Arc<AtomicBool>,
    /// 진행 상황(확인한 파일 수/전체 파일 수) — 워커가 갱신하고 화면이 읽는다.
    pub progress: SharedProgress,
}

/// 서버 폴더와의 비교 하나 — 무엇을 어떻게 비교할지.
pub struct CompareRequest {
    pub local_root: PathBuf,
    pub remote_root: String,
    /// 비교할 이름들(None = 폴더 전체).
    pub names: Option<Vec<String>>,
    pub opts: CompareOptions,
    /// 옵션과 관계없이 내용을 비교할 파일들(비교 창에서 열어 본 것).
    pub viewed: std::collections::HashSet<String>,
    /// 내용 비교의 인덱스를 두는 폴더(`content::index_root`).
    pub index_root: PathBuf,
}

/// 로컬·원격 비교를 백그라운드에서 시작한다.
pub fn spawn_compare(auth: UploadAuth, req: CompareRequest) -> CompareJob {
    start_compare(move |cancel, progress| run_compare(auth, req, cancel, progress))
}

/// 로컬 폴더 두 개의 비교를 백그라운드에서 시작한다 — 파일 내용까지 견준다. (26-12-31)
pub fn spawn_local_compare(left: PathBuf, right: PathBuf) -> CompareJob {
    start_compare(move |cancel, progress| {
        let (l, mut warnings) = super::compare::walk_local(&left, &cancel);
        let (r, right_warnings) = super::compare::walk_local(&right, &cancel);
        warnings.extend(right_warnings);
        let mut result = super::compare::compare_trees(&l, &r);
        result.warnings = warnings;
        super::content::compare_local(&left, &right, &mut result, &cancel, &progress);
        result.recount();
        Ok(result)
    })
}

/// 비교 작업 하나를 워커 스레드에서 돌리고 결과·취소·진행 상황을 잇는다. (26-12-31)
fn start_compare(
    work: impl FnOnce(Arc<AtomicBool>, SharedProgress) -> Result<CompareResult, SshError>
        + Send
        + 'static,
) -> CompareJob {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let progress = Arc::new(std::sync::Mutex::new(CompareProgress {
        phase: "Scanning local",
        started: Some(std::time::Instant::now()),
        ..CompareProgress::default()
    }));
    let worker_progress = Arc::clone(&progress);
    std::thread::spawn(move || {
        let _ = tx.send(work(worker_cancel, worker_progress));
    });
    CompareJob {
        rx,
        cancel,
        progress,
    }
}

/// 워커 스레드: 연결 → 양쪽 트리 수집 → 분류. 진행 상황을 `progress` 에 남긴다.
fn run_compare(
    auth: UploadAuth,
    req: CompareRequest,
    cancel: Arc<AtomicBool>,
    progress: SharedProgress,
) -> Result<CompareResult, SshError> {
    let CompareRequest {
        local_root,
        remote_root,
        names,
        opts,
        viewed,
        index_root,
    } = req;
    let set_phase = |phase: &'static str, done: u64, total: u64| {
        if let Ok(mut p) = progress.lock() {
            p.phase = phase;
            p.done = done;
            p.total = total;
        }
    };
    // 취소됐으면 빈 결과로 끝난다 — 연결·인증을 새로 시도하지 않는다(UI 는 이미 job 을 버렸다).
    let cancelled = || CompareResult::default();
    if cancel.load(Ordering::Relaxed) {
        return Ok(cancelled());
    }
    set_phase("Scanning local", 0, 0);
    let local_cancel = Arc::clone(&cancel);
    // 고른 이름이 있으면 그 항목만 읽는다 — 나머지 폴더는 훑지 않는다.
    let (local, mut warnings) = match &names {
        Some(names) => {
            super::compare::compare_local_names(&local_root, names, &opts, &local_cancel)
        }
        None => super::compare::walk_local_with(&local_root, &opts, &local_cancel),
    };
    if cancel.load(Ordering::Relaxed) {
        return Ok(cancelled());
    }
    // 전체 파일 수 추정 — 로컬 파일 수를 기준으로 원격 순회 진행을 잰다.
    let local_files = local.iter().filter(|e| !e.is_dir).count() as u64;
    set_phase("Connecting", 0, local_files);
    let conn = Connection::open(&auth.target, &auth.cred, auth.timeout_ms)?;
    if cancel.load(Ordering::Relaxed) {
        conn.close();
        return Ok(cancelled());
    }
    let session = conn.open_sftp()?;
    if cancel.load(Ordering::Relaxed) {
        let _ = conn.block_on(session.close());
        conn.close();
        return Ok(cancelled());
    }
    set_phase("Scanning remote", 0, local_files);
    let remote_progress = Arc::clone(&progress);
    let mut on_files = |found: u64| {
        if let Ok(mut p) = remote_progress.lock() {
            // 실제로 찾은 원격 파일 수만 기록한다. total(로컬 기준 추정)은 건드리지 않는다.
            p.done = found;
        }
    };
    let remote = match &names {
        Some(names) => conn.block_on(super::compare::compare_remote_names(
            &session,
            &remote_root,
            names,
            &opts,
            &cancel,
            &mut on_files,
        )),
        None => conn.block_on(super::compare::walk_remote_with_progress(
            &session,
            &remote_root,
            &opts,
            &cancel,
            &mut on_files,
        )),
    };
    let (remote, remote_warnings) = match remote {
        Ok(found) => found,
        Err(e) => {
            conn.close();
            return Err(e);
        }
    };
    warnings.extend(remote_warnings);
    // 분류 단계 — 원격에서 실제로 찾은 파일 수는 그대로 두고, 전체 추정은 지운다(불확정 막대).
    if let Ok(mut p) = progress.lock() {
        p.phase = "Comparing";
        p.total = 0;
    }
    let mut result = super::compare::compare_trees(&local, &remote);
    result.warnings = warnings;
    let mut read = Ok(());
    if (opts.reads_contents() || !viewed.is_empty()) && !cancel.load(Ordering::Relaxed) {
        let mut index = CompareIndex::open(&index_root, &auth.target, &remote_root, &local_root);
        let complete = names.is_none() && result.warnings.is_empty();
        let wanted = |row: &super::compare::CompareRow| {
            let changed = row.state != super::compare::CompareState::Same;
            opts.contents || (opts.changed_contents && changed) || viewed.contains(&row.rel)
        };
        let session = Arc::new(session);
        read = super::content::compare_remote(
            &conn,
            &session,
            &local_root,
            &remote_root,
            &wanted,
            &mut result,
            &mut index,
            &cancel,
            &progress,
        );
        if complete && read.is_ok() && !cancel.load(Ordering::Relaxed) {
            index.prune(&result, &|rel| opts.skips_file(rel));
        }
        result.recount();
    }
    conn.close();
    read.map(|()| result)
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
        assert_eq!(
            p,
            PathBuf::from("/tmp/root").join("a").join("b").join("c.txt")
        );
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

    /// sshd 에 붙어 SFTP 세션을 돌려준다(테스트 공용).
    fn open_session(sshd: &crate::ssh::test_sshd::TestSshd) -> (Connection, SftpSession) {
        let target = Target::from_def(&sshd.trusted_def(), sshd.port);
        let conn = Connection::open(&target, &Credentials::default(), 15_000).expect("연결");
        let session = conn.open_sftp().expect("SFTP");
        (conn, session)
    }

    #[test]
    fn three_step_replace_restores_the_old_file_when_the_swap_fails() {
        let Some(sshd) = crate::ssh::test_sshd::TestSshd::start() else {
            return;
        };
        let remote = sshd.remote_dir("dest");
        std::fs::write(remote.join("a.txt"), b"old contents").unwrap();
        std::fs::write(remote.join(".a.txt.ndir-part"), b"new contents").unwrap();
        let (conn, session) = open_session(&sshd);
        let root = remote.to_string_lossy().to_string();
        let part = format!("{root}/.a.txt.ndir-part");
        let target = format!("{root}/a.txt");
        // part 를 중간에 사라지게 해서 두 번째 rename 을 실패시킨다.
        let part_local = remote.join(".a.txt.ndir-part");
        let mut hook = |_bak: &str| {
            let _ = std::fs::remove_file(&part_local);
        };
        let result = conn.block_on(replace_three_step(
            &session, &part, &target, &root, "a.txt", &mut hook,
        ));
        let err = result.expect_err("두 번째 rename 이 실패해야 한다");
        assert!(
            err.contains("the old file was restored"),
            "복원 성공을 알린다: {err}"
        );
        assert_eq!(
            std::fs::read(remote.join("a.txt")).unwrap(),
            b"old contents",
            "기존 파일이 제자리로 돌아온다"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&remote)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".ndir-bak-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "복원했으면 백업을 남기지 않는다: {leftovers:?}"
        );
        conn.close();
    }

    #[test]
    fn three_step_replace_reports_the_backup_path_when_restore_also_fails() {
        let Some(sshd) = crate::ssh::test_sshd::TestSshd::start() else {
            return;
        };
        let remote = sshd.remote_dir("dest");
        std::fs::write(remote.join("a.txt"), b"old contents").unwrap();
        std::fs::write(remote.join(".a.txt.ndir-part"), b"new contents").unwrap();
        let (conn, session) = open_session(&sshd);
        let root = remote.to_string_lossy().to_string();
        let part = format!("{root}/.a.txt.ndir-part");
        let target = format!("{root}/a.txt");
        // part 를 지우고 그 자리에 폴더를 만들어 두 rename 모두 실패하게 한다(복원도 실패).
        let part_local = remote.join(".a.txt.ndir-part");
        let target_local = remote.join("a.txt");
        let mut hook = |_bak: &str| {
            let _ = std::fs::remove_file(&part_local);
            let _ = std::fs::create_dir(&target_local);
        };
        let result = conn.block_on(replace_three_step(
            &session, &part, &target, &root, "a.txt", &mut hook,
        ));
        let err = result.expect_err("교체도 복원도 실패해야 한다");
        assert!(
            err.contains("restoring the old file failed"),
            "복원 실패를 숨기지 않는다: {err}"
        );
        assert!(
            err.contains(".ndir-bak-"),
            "복구할 백업 경로를 알려 준다: {err}"
        );
        // 백업은 지우지 않고 남긴다 — 사용자가 찾을 수 있어야 한다.
        let backups: Vec<std::path::PathBuf> = std::fs::read_dir(&remote)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().contains(".ndir-bak-"))
                    .unwrap_or(false)
            })
            .collect();
        assert_eq!(backups.len(), 1, "백업 파일이 남는다: {backups:?}");
        assert_eq!(std::fs::read(&backups[0]).unwrap(), b"old contents");
        assert!(
            err.contains(&backups[0].to_string_lossy().to_string()),
            "오류에 그 백업의 정확한 경로가 있다: {err}"
        );
        conn.close();
    }

    #[test]
    fn a_cancelled_write_is_a_cancel_not_a_failure() {
        let Some(sshd) = crate::ssh::test_sshd::TestSshd::start() else {
            return;
        };
        let local = std::env::temp_dir().join(format!(
            "ndir_ssh_cancel_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&local);
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(local.join("a.txt"), b"payload").unwrap();
        let remote = sshd.remote_dir("dest");
        let (conn, session) = open_session(&sshd);

        let plan = UploadPlan {
            local_root: local.clone(),
            remote_root: remote.to_string_lossy().to_string(),
            files: vec![UploadFile {
                rel: "a.txt".to_string(),
                size: 7,
                mtime: None,
                local: None,
            }],
            dirs: Vec::new(),
            warnings: Vec::new(),
            missing: Vec::new(),
            move_source: false,
            move_top: Vec::new(),
            overwrite_existing: false,
        };
        let (tx, _rx) = channel();
        let cancel = AtomicBool::new(true);
        let mut rules = ConflictRules::default();
        let mut stats = Stats {
            uploaded: 0,
            skipped: 0,
            uploaded_bytes: 0,
            kept_sources: Vec::new(),
        };
        let mut last = Instant::now();
        let result = conn.block_on(upload_file(
            &session,
            &plan,
            &plan.files[0],
            &mut rules,
            &tx,
            &cancel,
            &mut stats,
            0,
            1,
            7,
            &mut last,
        ));
        assert!(
            matches!(result, Err(UploadErr::Cancelled)),
            "취소는 실패가 아니라 취소로 전달된다"
        );
        assert!(!remote.join("a.txt").exists(), "아무것도 확정되지 않는다");
        conn.close();
        std::fs::remove_dir_all(&local).ok();
    }

    /// 취소된 비교는 SSH 연결을 새로 열지 않는다(아무도 안 듣는 포트라도 오류가 아니다).
    #[test]
    fn cancelled_compare_does_not_try_to_connect() {
        // 연결하면 거부될 포트 하나(바인딩했다가 닫는다).
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let local = std::env::temp_dir().join(format!(
            "ndir_cmpcancel_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&local);
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(local.join("a.txt"), b"a").unwrap();
        let auth = || UploadAuth {
            target: Target {
                host: "127.0.0.1".to_string(),
                port,
                user: "nobody".to_string(),
                auth: crate::servers::AuthKind::Key,
                key_file: None,
                known_host_key: None,
            },
            cred: Credentials::default(),
            timeout_ms: 1000,
        };

        // 취소 상태 — 연결을 시도하지 않고 빈 결과로 끝난다.
        let cancel = Arc::new(AtomicBool::new(true));
        let progress = Arc::new(std::sync::Mutex::new(CompareProgress::default()));
        let result = run_compare(
            auth(),
            CompareRequest {
                local_root: local.clone(),
                remote_root: "/".to_string(),
                names: None,
                opts: CompareOptions::default(),
                viewed: Default::default(),
                index_root: local.join("index"),
            },
            cancel,
            Arc::clone(&progress),
        );
        assert!(
            result.is_ok(),
            "취소된 비교는 연결 오류 없이 끝나야 한다: {:?}",
            result.err().map(|e| e.to_string())
        );
        assert!(result.unwrap().rows.is_empty());

        // 취소되지 않았으면 실제로 연결을 시도한다(이 포트는 아무도 안 듣는다).
        let result = run_compare(
            auth(),
            CompareRequest {
                local_root: local.clone(),
                remote_root: "/".to_string(),
                names: None,
                opts: CompareOptions::default(),
                viewed: Default::default(),
                index_root: local.join("index"),
            },
            Arc::new(AtomicBool::new(false)),
            Arc::new(std::sync::Mutex::new(CompareProgress::default())),
        );
        assert!(result.is_err(), "취소 안 됐으면 연결을 시도한다");
        std::fs::remove_dir_all(&local).ok();
    }

    #[test]
    fn part_matches_source_compares_the_written_prefix() {
        let Some(sshd) = crate::ssh::test_sshd::TestSshd::start() else {
            return;
        };
        let local = std::env::temp_dir().join(format!(
            "ndir_partcmp_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&local);
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(local.join("src.bin"), b"0123456789").unwrap();
        let remote = sshd.remote_dir("dest");
        std::fs::write(remote.join("good.part"), b"0123").unwrap();
        std::fs::write(remote.join("bad.part"), b"XXXX").unwrap();
        std::fs::write(remote.join("short.part"), b"01").unwrap();
        let (conn, session) = open_session(&sshd);
        let root = remote.to_string_lossy().to_string();
        let src = local.join("src.bin");

        let ok = AtomicBool::new(false);
        assert_eq!(
            conn.block_on(part_matches_source(
                &session,
                &format!("{root}/good.part"),
                &src,
                4,
                &ok,
            )),
            Ok(true),
            "같은 앞부분이면 이어받아도 된다"
        );
        assert_eq!(
            conn.block_on(part_matches_source(
                &session,
                &format!("{root}/bad.part"),
                &src,
                4,
                &ok,
            )),
            Ok(false),
            "내용이 다르면 이어받지 않는다"
        );
        assert_eq!(
            conn.block_on(part_matches_source(
                &session,
                &format!("{root}/short.part"),
                &src,
                4,
                &ok,
            )),
            Ok(false),
            "part 가 요청 길이보다 짧으면 이어받지 않는다"
        );
        assert_eq!(
            conn.block_on(part_matches_source(
                &session,
                &format!("{root}/nope.part"),
                &src,
                4,
                &ok,
            )),
            Ok(false),
            "part 가 없으면 이어받지 않는다"
        );
        conn.close();
        std::fs::remove_dir_all(&local).ok();
    }

    #[test]
    fn part_verification_reports_cancel_mid_compare() {
        let Some(sshd) = crate::ssh::test_sshd::TestSshd::start() else {
            return;
        };
        let local = std::env::temp_dir().join(format!(
            "ndir_partcancel_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&local);
        std::fs::create_dir_all(&local).unwrap();
        // 청크 2개 크기 — 첫 청크 뒤에 취소를 주입한다.
        let data = vec![5u8; COPY_CHUNK * 2];
        std::fs::write(local.join("src.bin"), &data).unwrap();
        let remote = sshd.remote_dir("dest");
        std::fs::write(remote.join("p.part"), &data).unwrap();
        let (conn, session) = open_session(&sshd);
        let root = remote.to_string_lossy().to_string();
        let src = local.join("src.bin");

        let cancel = AtomicBool::new(false);
        let mut hook = || cancel.store(true, Ordering::Relaxed);
        let result = conn.block_on(part_matches_source_with(
            &session,
            &format!("{root}/p.part"),
            &src,
            data.len() as u64,
            &cancel,
            &mut hook,
        ));
        assert!(
            matches!(result, Err(UploadErr::Cancelled)),
            "비교 도중 취소는 실패가 아니라 취소로 전달된다"
        );
        conn.close();
        std::fs::remove_dir_all(&local).ok();
    }

    #[test]
    fn cancelled_verification_keeps_the_existing_remote_file() {
        let Some(sshd) = crate::ssh::test_sshd::TestSshd::start() else {
            return;
        };
        let local = std::env::temp_dir().join(format!(
            "ndir_vercancel_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&local);
        std::fs::create_dir_all(&local).unwrap();
        // 이미 다 올라간 part(원본과 같은 내용·크기) + 기존 원격 파일.
        std::fs::write(local.join("a.bin"), b"0123456789").unwrap();
        let remote = sshd.remote_dir("dest");
        std::fs::write(remote.join("a.bin"), b"OLD CONTENTS").unwrap();
        std::fs::write(remote.join(".a.bin.ndir-part"), b"0123456789").unwrap();
        std::fs::write(
            remote.join(".a.bin.ndir-part.meta"),
            br#"{"size":10,"mtime":null}"#,
        )
        .unwrap();
        let (conn, session) = open_session(&sshd);

        let plan = UploadPlan {
            local_root: local.clone(),
            remote_root: remote.to_string_lossy().to_string(),
            files: vec![UploadFile {
                rel: "a.bin".to_string(),
                size: 10,
                mtime: None,
                local: None,
            }],
            dirs: Vec::new(),
            warnings: Vec::new(),
            missing: Vec::new(),
            move_source: false,
            move_top: Vec::new(),
            overwrite_existing: false,
        };
        let (tx, _rx) = channel();
        let cancel = AtomicBool::new(true);
        // 원격에 기존 파일이 있으니 충돌 창을 띄우지 않도록 미리 덮어쓰기로 정해 둔다.
        let mut rules = ConflictRules::default();
        rules.record(ConflictChoice::OverwriteAll);
        let mut stats = Stats {
            uploaded: 0,
            skipped: 0,
            uploaded_bytes: 0,
            kept_sources: Vec::new(),
        };
        let mut last = Instant::now();
        let result = conn.block_on(upload_file(
            &session,
            &plan,
            &plan.files[0],
            &mut rules,
            &tx,
            &cancel,
            &mut stats,
            0,
            1,
            10,
            &mut last,
        ));
        assert!(
            matches!(result, Err(UploadErr::Cancelled)),
            "완성된 part 를 검증만 하는 경우에도 취소는 취소로 전달된다"
        );
        assert_eq!(
            std::fs::read(remote.join("a.bin")).unwrap(),
            b"OLD CONTENTS",
            "취소했으면 기존 원격 파일이 그대로다"
        );
        conn.close();
        std::fs::remove_dir_all(&local).ok();
    }
}
