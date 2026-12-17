use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Overwrite,
    OverwriteAll,
    Skip,
    SkipAll,
    Cancel,
}

pub enum TaskMsg {
    Progress {
        done: u64,
        total: u64,
        /// 지금까지 옮긴 바이트와 전체 바이트(용량을 셀 수 없는 작업은 0).
        done_bytes: u64,
        total_bytes: u64,
        current: String,
    },
    Conflict {
        src: PathBuf,
        dst: PathBuf,
        reply: Sender<ConflictChoice>,
    },
    Info(String),
    Done {
        summary: String,
    },
}

pub struct TaskHandle {
    pub title: String,
    pub rx: Receiver<TaskMsg>,
    pub cancel: Arc<AtomicBool>,
    pub done: u64,
    pub total: u64,
    /// 진행률을 용량으로 셀 때 쓰는 값(0 이면 갯수로 센다).
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub current: String,
}

impl TaskHandle {
    /// 진행률(0.0~1.0). 용량을 알면 바이트 기준, 모르면 갯수 기준.
    pub fn ratio(&self) -> f64 {
        if self.total_bytes > 0 {
            (self.done_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
        } else if self.total > 0 {
            (self.done as f64 / self.total as f64).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

impl TaskHandle {
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn count_items(paths: &[PathBuf], cancel: &AtomicBool) -> u64 {
    let mut n = 0u64;
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(md) = fs::symlink_metadata(&p) else {
            continue;
        };
        if md.is_dir() && !md.file_type().is_symlink() {
            if let Ok(rd) = fs::read_dir(&p) {
                for e in rd.flatten() {
                    stack.push(e.path());
                }
            }
        } else {
            n += 1;
        }
    }
    n.max(1)
}

/// 옮길 전체 용량(바이트). 디렉토리는 하위 파일까지 더한다(심볼릭 링크는 링크 크기).
fn total_bytes(paths: &[PathBuf], cancel: &AtomicBool) -> u64 {
    let mut sum = 0u64;
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(md) = fs::symlink_metadata(&p) else {
            continue;
        };
        if md.is_dir() && !md.file_type().is_symlink() {
            if let Ok(rd) = fs::read_dir(&p) {
                for e in rd.flatten() {
                    stack.push(e.path());
                }
            }
        } else {
            sum = sum.saturating_add(md.len());
        }
    }
    sum
}

/// 대상 폴더에 같은 이름이 있으면 name_1.ext, name_2.ext ... 를 찾아 돌려준다.
/// 같은 폴더로 복사(self_copy)일 때는 항상 빈 번호를 새로 만든다.
pub fn unique_target(dest: &Path, name: &Path, force_suffix: bool) -> PathBuf {
    let candidate = dest.join(name);
    if !force_suffix && !candidate.exists() {
        return candidate;
    }
    let stem = name
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string_lossy().to_string());
    let ext = name
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut n = 1u32;
    loop {
        let candidate = dest.join(format!("{stem}_{n}{ext}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
        if n > 10_000 {
            return dest.join(format!("{stem}_{n}{ext}"));
        }
    }
}

/// 한 번에 복사하는 양(1MiB). 큰 파일도 이 단위로 진행률을 알린다.
const COPY_CHUNK: usize = 1024 * 1024;
/// 진행 알림 최소 간격(밀리초). 너무 자주 보내면 화면이 오히려 느려진다.
const PROGRESS_INTERVAL_MS: u128 = 120;

struct Worker {
    tx: Sender<TaskMsg>,
    cancel: Arc<AtomicBool>,
    done: u64,
    total: u64,
    done_bytes: u64,
    total_bytes: u64,
    /// 마지막으로 진행 알림을 보낸 시각(스로틀용).
    last_report: std::time::Instant,
    /// 지금 복사 중인 파일에서 이미 옮긴 양(실패 시 이중 계산을 막는다).
    written_of_current: u64,
    overwrite_all: bool,
    skip_all: bool,
    errors: Vec<String>,
    copied: u64,
    skipped: u64,
    /// 이동에서 이미 덮어쓰기를 승인한 대상 — 복사 대체 경로에서 또 묻지 않는다.
    approved_dst: Option<PathBuf>,
}

impl Worker {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// 진행 상황을 알린다. `force` 가 아니면 정해진 간격보다 자주 보내지 않는다.
    fn report(&mut self, current: &Path, force: bool) {
        if !force && self.last_report.elapsed().as_millis() < PROGRESS_INTERVAL_MS {
            return;
        }
        self.last_report = std::time::Instant::now();
        let _ = self.tx.send(TaskMsg::Progress {
            done: self.done.min(self.total),
            total: self.total,
            done_bytes: if self.total_bytes > 0 {
                self.done_bytes.min(self.total_bytes)
            } else {
                self.done_bytes
            },
            total_bytes: self.total_bytes,
            current: current.display().to_string(),
        });
    }

    /// 항목 하나를 끝내고 그 항목의 용량을 진행률에 더한다.
    fn finish_bytes(&mut self, current: &Path, bytes: u64) {
        self.done += 1;
        self.done_bytes = self.done_bytes.saturating_add(bytes);
        self.report(current, true);
    }

    /// 복사 도중 부분 진행을 알린다(항목 수는 그대로).
    fn add_bytes(&mut self, bytes: u64, current: &Path) {
        self.done_bytes = self.done_bytes.saturating_add(bytes);
        self.report(current, false);
    }

    fn ask(&mut self, src: &Path, dst: &Path) -> ConflictChoice {
        // 이동에서 이미 승인한 충돌이면(다른 파일시스템이라 복사로 넘어온 경우) 묻지 않는다.
        if self.approved_dst.as_deref() == Some(dst) {
            return ConflictChoice::Overwrite;
        }
        if self.skip_all {
            return ConflictChoice::Skip;
        }
        if self.overwrite_all {
            return ConflictChoice::Overwrite;
        }
        let (reply_tx, reply_rx) = channel();
        let _ = self.tx.send(TaskMsg::Conflict {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            reply: reply_tx,
        });
        match reply_rx.recv() {
            Ok(choice) => {
                match choice {
                    ConflictChoice::OverwriteAll => self.overwrite_all = true,
                    ConflictChoice::SkipAll => self.skip_all = true,
                    _ => {}
                }
                choice
            }
            Err(_) => ConflictChoice::Cancel,
        }
    }

    fn copy_file(&mut self, src: &Path, dst: &Path) -> bool {
        if self.cancelled() {
            return false;
        }
        let size = fs::symlink_metadata(src).map(|m| m.len()).unwrap_or(0);
        if dst.exists() {
            match self.ask(src, dst) {
                ConflictChoice::Overwrite | ConflictChoice::OverwriteAll => {}
                ConflictChoice::Skip | ConflictChoice::SkipAll => {
                    self.skipped += 1;
                    self.finish_bytes(src, size);
                    return true;
                }
                ConflictChoice::Cancel => return false,
            }
        }
        if let Some(parent) = dst.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                self.errors.push(format!("{}: {e}", parent.display()));
                self.finish_bytes(src, size);
                return true;
            }
        }
        match self.stream_copy(src, dst) {
            Ok(written) => {
                self.copied += 1;
                // 청크로 이미 더한 양을 빼고 남은 몫만 더한다(크기가 바뀌었을 때 보정).
                let rest = size.saturating_sub(written);
                self.finish_bytes(src, rest);
                true
            }
            Err(e) => {
                // 사용자가 취소해서 생긴 Interrupted 만 조용히 넘긴다. 그 밖의 오류
                // (권한·복원 실패 등)는 취소 중이라도 반드시 알린다.
                let cancelled_here =
                    self.cancelled() && e.kind() == std::io::ErrorKind::Interrupted;
                if !cancelled_here {
                    self.errors.push(format!("{}: {e}", src.display()));
                }
                self.finish_bytes(src, size.saturating_sub(self.written_of_current));
                false
            }
        }
    }

    /// 파일을 1MiB 씩 읽어 쓰면서 진행률을 알린다. 큰 파일도 복사되는 양이 보인다.
    /// 쓰기가 끝나면 원본의 권한을 그대로 옮긴다(fs::copy 와 같은 동작).
    ///
    /// 취소·실패로 중간에 멈춰도 대상이 잘리지 않도록 **임시 파일**에 먼저 쓰고,
    /// 완주했을 때만 대상 자리로 옮긴다. 실패하면 임시 파일을 지운다.
    fn stream_copy(&mut self, src: &Path, dst: &Path) -> std::io::Result<u64> {
        use std::io::{Read, Write};
        let mut input = fs::File::open(src)?;
        // 임시 파일은 `create_new` 로 새로 만든다 — 같은 이름의 기존 파일이나
        // 심볼릭 링크가 있어도 그것을 자르거나 덮어쓰지 않는다.
        let (tmp, mut output) = create_temp(dst)?;
        let mut created = true;
        let result = (|| -> std::io::Result<u64> {
            let mut buf = vec![0u8; COPY_CHUNK];
            let mut written = 0u64;
            self.written_of_current = 0;
            loop {
                if self.cancelled() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "cancelled",
                    ));
                }
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                output.write_all(&buf[..n])?;
                written += n as u64;
                self.written_of_current += n as u64;
                self.add_bytes(n as u64, src);
            }
            output.flush()?;
            if let Ok(md) = fs::metadata(src) {
                let _ = fs::set_permissions(&tmp, md.permissions());
            }
            Ok(written)
        })();
        match result {
            Ok(written) => match replace_with(&tmp, dst) {
                Ok(()) => {
                    created = false;
                    Ok(written)
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        }
        .map_err(|e| {
            // 우리가 만든 임시 파일만 지운다(취소·쓰기·교체 실패 모두).
            if created {
                let _ = fs::remove_file(&tmp);
            }
            e
        })
    }

    fn copy_dir(&mut self, src: &Path, dst: &Path) -> bool {
        if self.cancelled() {
            return false;
        }
        // 같은 이름의 파일이 있으면 지우지 않고, 다 복사될 때까지 백업으로 보관한다.
        let existed_before = dst.exists();
        let mut backup: Option<PathBuf> = None;
        if dst.exists() && !dst.is_dir() {
            match self.ask(src, dst) {
                ConflictChoice::Overwrite | ConflictChoice::OverwriteAll => match stash(dst) {
                    Ok(path) => backup = Some(path),
                    Err(e) => {
                        self.errors.push(format!("{}: {e}", dst.display()));
                        return true;
                    }
                },
                ConflictChoice::Skip | ConflictChoice::SkipAll => {
                    self.skipped += 1;
                    return true;
                }
                ConflictChoice::Cancel => return false,
            }
        }
        let errors_before = self.errors.len();
        if let Err(e) = fs::create_dir_all(dst) {
            self.errors.push(format!("{}: {e}", dst.display()));
            self.restore_backup(backup, dst);
            return true;
        }
        let ok = self.copy_children(src, dst);
        // 조금이라도 실패했으면 백업을 되돌린다(기존 파일을 잃지 않는다).
        let clean = ok && !self.cancelled() && self.errors.len() == errors_before;
        if clean {
            if let Some(path) = backup {
                let _ = fs::remove_file(&path);
            }
        } else {
            // 우리가 새로 만든 폴더만 지운다 — 원래 있던 폴더(합치기)는 건드리지 않는다.
            if !existed_before {
                let _ = fs::remove_dir_all(dst);
            }
            self.restore_backup(backup, dst);
        }
        ok
    }

    /// 디렉터리 안 항목을 하나씩 복사한다. 열거·메타데이터 오류도 오류로 남긴다
    /// (이동이 원본을 지워도 되는지 판단하려면 실패를 숨기지 않아야 한다).
    fn copy_children(&mut self, src: &Path, dst: &Path) -> bool {
        let rd = match fs::read_dir(src) {
            Ok(rd) => rd,
            Err(e) => {
                self.errors.push(format!("{}: {e}", src.display()));
                return true;
            }
        };
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in rd {
            match entry {
                Ok(e) => children.push(e.path()),
                Err(e) => self.errors.push(format!("{}: {e}", src.display())),
            }
        }
        children.sort();
        for child in children {
            if self.cancelled() {
                return false;
            }
            let md = match fs::symlink_metadata(&child) {
                Ok(md) => md,
                Err(e) => {
                    self.errors.push(format!("{}: {e}", child.display()));
                    continue;
                }
            };
            let name = child.file_name().unwrap_or_default();
            let target = dst.join(name);
            if md.is_dir() && !md.file_type().is_symlink() {
                if !self.copy_dir(&child, &target) {
                    return false;
                }
            } else if !self.copy_file(&child, &target) {
                return false;
            }
        }
        true
    }

    /// 백업을 원래 자리로 되돌린다. 실패하면 백업을 지우지 않고 위치를 알린다.
    fn restore_backup(&mut self, backup: Option<PathBuf>, dst: &Path) {
        let Some(path) = backup else { return };
        // 백업이 있었다는 것은 원래 대상이 '파일'이었다는 뜻이다 — 그 자리에 생긴
        // 폴더는 우리가 만든 것이므로 지우고 되돌린다.
        if dst.is_dir() {
            let _ = fs::remove_dir_all(dst);
        }
        if fs::rename(&path, dst).is_err() {
            self.errors.push(format!(
                "{}: could not be restored, kept at {}",
                dst.display(),
                path.display()
            ));
        }
    }

    fn move_item(&mut self, src: &Path, dst: &Path) -> bool {
        if self.cancelled() {
            return false;
        }
        // rename 은 원본이 사라진 뒤라 크기를 못 재므로 미리 구해 둔다.
        let whole = total_bytes(&[src.to_path_buf()], &AtomicBool::new(false));
        if dst.exists() {
            match self.ask(src, dst) {
                // 기존 대상은 지우지 않는다 — rename 이 원자적으로 갈아 끼우고,
                // 그게 안 되는 경우(다른 파일시스템 등)는 아래 복사 경로가
                // 임시 파일로 새 내용을 완성한 뒤에만 교체한다.
                ConflictChoice::Overwrite | ConflictChoice::OverwriteAll => {}
                ConflictChoice::Skip | ConflictChoice::SkipAll => {
                    self.skipped += 1;
                    self.finish_bytes(src, whole);
                    return true;
                }
                ConflictChoice::Cancel => return false,
            }
        }
        if fs::rename(src, dst).is_ok() {
            self.copied += 1;
            self.finish_bytes(src, whole);
            return true;
        }
        let Ok(md) = fs::symlink_metadata(src) else {
            self.errors.push(format!("{}: missing", src.display()));
            return true;
        };
        let skipped_before = self.skipped;
        let errors_before = self.errors.len();
        // 첫 확인에서 승인했으므로 복사 대체 경로에서 같은 대상을 또 묻지 않는다.
        self.approved_dst = Some(dst.to_path_buf());
        let copied_ok = if md.is_dir() && !md.file_type().is_symlink() {
            // 폴더는 기존 폴더에 합친다(안의 파일들은 각자 임시 파일로 교체된다).
            self.copy_dir(src, dst)
        } else {
            self.copy_file(src, dst)
        };
        self.approved_dst = None;
        if !copied_ok {
            return false;
        }
        if !self.cancelled() && self.skipped == skipped_before && self.errors.len() == errors_before
        {
            let removed = if md.is_dir() && !md.file_type().is_symlink() {
                fs::remove_dir_all(src).map_err(|e| e.to_string())
            } else {
                fs::remove_file(src).map_err(|e| e.to_string())
            };
            if let Err(e) = removed {
                self.errors.push(format!("{}: {e}", src.display()));
            }
        } else if self.skipped > skipped_before {
            let _ = self.tx.send(TaskMsg::Info(format!(
                "Some files skipped; source kept: {}",
                src.display()
            )));
        }
        true
    }

    fn delete_item(&mut self, path: &Path) -> bool {
        if self.cancelled() {
            return false;
        }
        // 이미 사라진 대상은 조용히 넘어가고(다른 프로그램이 지운 경우), 권한 오류처럼
        // 실제로 지우지 못한 경우는 오류로 남긴다 — 남아 있는데 성공으로 보이면 안 된다.
        let md = match fs::symlink_metadata(path) {
            Ok(md) => md,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(e) => {
                self.errors.push(format!("{}: {e}", path.display()));
                return true;
            }
        };
        if md.is_dir() && !md.file_type().is_symlink() {
            let rd = match fs::read_dir(path) {
                Ok(rd) => rd,
                Err(e) => {
                    self.errors.push(format!("{}: {e}", path.display()));
                    return true;
                }
            };
            let mut children: Vec<PathBuf> = Vec::new();
            for entry in rd {
                match entry {
                    Ok(e) => children.push(e.path()),
                    Err(e) => self.errors.push(format!("{}: {e}", path.display())),
                }
            }
            children.sort();
            for child in children {
                if !self.delete_item(&child) {
                    return false;
                }
            }
            if let Err(e) = fs::remove_dir(path) {
                self.errors.push(format!("{}: {e}", path.display()));
            } else {
                self.copied += 1;
            }
        } else if let Err(e) = fs::remove_file(path) {
            self.errors.push(format!("{}: {e}", path.display()));
        } else {
            self.copied += 1;
        }
        self.finish_bytes(path, md.len());
        true
    }

    fn finish(self, verb: &str) {
        // 취소가 먼저, 그 다음 실패(하나도 못 옮김), 일부만 됐으면 partial, 나머지는 완료.
        let word = if self.cancelled() {
            "cancelled"
        } else if self.errors.is_empty() {
            "done"
        } else if self.copied == 0 {
            "failed"
        } else {
            "partial"
        };
        let mut summary = format!("{verb} {word}: {} item(s)", self.copied);
        if !self.errors.is_empty() {
            summary.push_str(&format!(", {} failed", self.errors.len()));
            let head: Vec<String> = self.errors.iter().take(5).cloned().collect();
            let _ = self.tx.send(TaskMsg::Info(head.join("\n")));
        }
        let _ = self.tx.send(TaskMsg::Done { summary });
    }
}

/// 임시 파일 이름을 몇 번까지 비켜 가며 시도할지.
const TEMP_TRIES: u32 = 100;

/// 대상과 같은 폴더의 임시 경로 — 같은 폴더여야 rename 이 원자적이다.
fn sibling(dst: &Path, tag: &str) -> PathBuf {
    let name = dst
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = format!(".{name}.ndir-{}-{tag}", std::process::id());
    match dst.parent() {
        Some(dir) => dir.join(tmp),
        None => PathBuf::from(tmp),
    }
}

/// 임시 파일을 **새로** 만든다. 같은 이름이 있으면 다음 번호를 쓴다.
/// `create_new` 라 기존 파일이나 심볼릭 링크를 자르지 않는다.
fn create_temp(dst: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    create_temp_tag(dst, "part")
}

/// 태그를 붙인 임시 파일을 새로 만든다(`create_new` — 기존 파일·링크를 건드리지 않는다).
fn create_temp_tag(dst: &Path, tag: &str) -> std::io::Result<(PathBuf, fs::File)> {
    for n in 0..TEMP_TRIES {
        let path = sibling(dst, &format!("{n}.{tag}"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free temporary name next to the target",
    ))
}

/// 기존 대상을 백업 자리로 옮긴다.
///
/// 백업 경로도 `create_temp` 처럼 비어 있는 이름을 먼저 차지해 두므로, 남아 있던
/// 백업 파일을 덮어쓰지 않는다(차지한 파일은 지우고 그 자리로 rename 한다).
fn stash(dst: &Path) -> std::io::Result<PathBuf> {
    let (placeholder, file) = create_temp_tag(dst, "bak")?;
    drop(file);
    // 예약한 자리로 **그대로** rename 한다. Unix 는 원자적으로 우리가 만든 빈 파일을
    // 대체하므로, 그 사이에 다른 파일이 끼어들 틈이 없다(지웠다 다시 옮기지 않는다).
    match fs::rename(dst, &placeholder) {
        Ok(()) => Ok(placeholder),
        Err(first) => {
            // Windows 의 rename 은 대상이 이미 있으면 실패한다 — **그 플랫폼에서만**
            // 자리표시자를 비우고 다시 시도한다. Unix 에서는 rename 이 예약한 자리를
            // 원자적으로 대체하므로, 실패했다면 다른 이유이므로 그대로 오류를 돌려준다.
            #[cfg(windows)]
            {
                if fs::remove_file(&placeholder).is_ok() && fs::rename(dst, &placeholder).is_ok() {
                    return Ok(placeholder);
                }
            }
            let _ = fs::remove_file(&placeholder);
            Err(first)
        }
    }
}

/// 임시 파일을 대상 자리로 옮긴다.
///
/// 기존 대상이 **디렉터리**면 손대지 않고 오류를 돌려준다(파일이 디렉터리를
/// 밀어낼 수는 없다). 파일이면 rename 을 먼저 시도하고(Unix 는 원자적 교체),
/// 실패하면 백업 이름으로 옮겨 둔 뒤 교체한다 — 두 번째 단계가 실패하면
/// 백업을 되돌리므로 기존 대상이 사라지지 않는다.
fn replace_with(tmp: &Path, dst: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(dst).is_err() {
        return fs::rename(tmp, dst);
    }
    if let Ok(md) = fs::symlink_metadata(dst) {
        if md.is_dir() && !md.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::IsADirectory,
                "a folder with that name already exists",
            ));
        }
    }
    match fs::rename(tmp, dst) {
        Ok(()) => return Ok(()),
        Err(first) => {
            // 기존 대상을 충돌 없는 백업 이름으로 옮겨 두고 교체한다(실패하면 되돌린다).
            let backup = match stash(dst) {
                Ok(path) => path,
                Err(_) => return Err(first),
            };
            match fs::rename(tmp, dst) {
                Ok(()) => {
                    let _ = fs::remove_file(&backup);
                    Ok(())
                }
                Err(e) => {
                    if fs::rename(&backup, dst).is_err() {
                        // 되돌리지 못했으면 백업을 지우지 않고 어디 있는지 알린다.
                        return Err(std::io::Error::new(
                            e.kind(),
                            format!("{e} — old file kept at {}", backup.display()),
                        ));
                    }
                    Err(e)
                }
            }
        }
    }
}

/// 복사/이동 작업을 백그라운드 스레드에서 시작한다.
pub fn spawn_transfer(sources: Vec<PathBuf>, dest: PathBuf, move_mode: bool) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    let title = if move_mode {
        "Move".to_string()
    } else {
        "Copy".to_string()
    };
    let prescan_sources = sources.clone();
    let title2 = title.clone();
    let prescan_cancel = Arc::clone(&cancel);
    std::thread::spawn(move || {
        // 개수·용량은 워커에서 센다 — 큰 트리에서도 창이 뜨고 Esc 로 취소할 수 있다.
        let _ = tx.send(TaskMsg::Progress {
            done: 0,
            total: 0,
            done_bytes: 0,
            total_bytes: 0,
            current: "Preparing…".to_string(),
        });
        let total = count_items(&prescan_sources, &prescan_cancel);
        // 진행률은 파일 갯수가 아니라 용량 기준 — 큰 파일 하나가 대부분일 때도 정확하다.
        let bytes_total = total_bytes(&prescan_sources, &prescan_cancel);
        if cancel_worker.load(Ordering::Relaxed) {
            let _ = tx.send(TaskMsg::Done {
                summary: format!("{title2} cancelled"),
            });
            return;
        }
        let mut w = Worker {
            tx: tx.clone(),
            cancel: cancel_worker,
            done: 0,
            total,
            done_bytes: 0,
            total_bytes: bytes_total,
            last_report: std::time::Instant::now(),
            written_of_current: 0,
            overwrite_all: false,
            skip_all: false,
            errors: Vec::new(),
            copied: 0,
            skipped: 0,
            approved_dst: None,
        };
        // 세어 둔 값을 화면에 알린다(그 전까지는 "Preparing…").
        w.report(Path::new(""), true);
        let mut ok = true;
        for src in &sources {
            if w.cancelled() {
                ok = false;
                break;
            }
            let name = src.file_name().map(PathBuf::from).unwrap_or_default();
            let self_copy = !move_mode && dest.join(&name) == *src;
            let target = if self_copy {
                unique_target(&dest, &name, true)
            } else {
                dest.join(&name)
            };
            if move_mode && target == *src {
                w.skipped += 1;
                let bytes = total_bytes(&[src.clone()], &AtomicBool::new(false));
                w.finish_bytes(src, bytes);
                continue;
            }
            let res = if move_mode {
                w.move_item(src, &target)
            } else if src.is_dir() {
                w.copy_dir(src, &target)
            } else {
                w.copy_file(src, &target)
            };
            if !res {
                ok = false;
                break;
            }
        }
        // 끝까지 갔거나, 오류로 멈췄거나, 취소 중에 알릴 오류(복원 실패 등)가 있으면
        // 요약과 원인을 함께 보낸다. 아무 문제 없이 취소만 한 경우에만 짧게 끝낸다.
        if ok || !w.cancelled() || !w.errors.is_empty() {
            w.finish(&title2);
        } else {
            let _ = w.tx.send(TaskMsg::Done {
                summary: format!("{title2} cancelled"),
            });
        }
    });
    TaskHandle {
        title,
        rx,
        cancel,
        done: 0,
        total: 0,
        done_bytes: 0,
        total_bytes: 0,
        current: "Preparing…".to_string(),
    }
}

/// 고른 항목들을 zip 하나로 묶는 작업을 백그라운드에서 시작한다.
/// 압축 파일 안의 이름은 항목 이름부터 시작하는 상대 경로다(디렉토리는 하위까지).
pub fn spawn_zip(sources: Vec<PathBuf>, archive: PathBuf) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let total = count_items(&sources, &worker_cancel);
    let title = "Compress".to_string();
    let title2 = title.clone();
    std::thread::spawn(move || {
        let progress = |done: u64, current: &str| TaskMsg::Progress {
            done,
            total,
            done_bytes: 0,
            total_bytes: 0,
            current: current.to_string(),
        };
        let file = match fs::File::create(&archive) {
            Ok(f) => f,
            Err(e) => {
                let _ = tx.send(TaskMsg::Done {
                    summary: format!("Compress failed: {e}"),
                });
                return;
            }
        };
        let mut zw = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut done = 0u64;
        let mut errors = 0usize;
        // (실제 경로, 압축 안에 넣을 이름) 쌍을 깊이 우선으로 처리한다.
        let mut stack: Vec<(PathBuf, String)> = Vec::new();
        for src in &sources {
            let base = src
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            stack.push((src.clone(), base));
        }
        while let Some((path, name)) = stack.pop() {
            if worker_cancel.load(Ordering::Relaxed) {
                let _ = tx.send(TaskMsg::Done {
                    summary: format!("{title2} cancelled"),
                });
                return;
            }
            let Ok(md) = fs::symlink_metadata(&path) else {
                errors += 1;
                continue;
            };
            if md.is_dir() {
                if zw.add_directory(format!("{name}/"), options).is_err() {
                    errors += 1;
                }
                if let Ok(rd) = fs::read_dir(&path) {
                    for e in rd.flatten() {
                        let child = format!("{name}/{}", e.file_name().to_string_lossy());
                        stack.push((e.path(), child));
                    }
                }
                continue;
            }
            match fs::File::open(&path) {
                Ok(mut f) => {
                    if zw.start_file(name.clone(), options).is_err()
                        || std::io::copy(&mut f, &mut zw).is_err()
                    {
                        errors += 1;
                    }
                }
                Err(_) => errors += 1,
            }
            done += 1;
            let _ = tx.send(progress(done, &name));
        }
        let finished = zw.finish();
        let summary = match finished {
            Err(e) => format!("{title2} failed: {e}"),
            Ok(_) if errors > 0 => format!(
                "{title2} done with {errors} error(s): {}",
                archive.display()
            ),
            Ok(_) => format!("{title2}ed {done} file(s) into {}", archive.display()),
        };
        let _ = tx.send(TaskMsg::Done { summary });
    });
    TaskHandle {
        title,
        rx,
        cancel,
        done: 0,
        total,
        done_bytes: 0,
        total_bytes: 0,
        current: String::new(),
    }
}

/// 삭제 작업을 백그라운드 스레드에서 시작한다.
pub fn spawn_delete(paths: Vec<PathBuf>) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    let prescan_paths = paths.clone();
    let prescan_cancel = Arc::clone(&cancel);
    std::thread::spawn(move || {
        // 항목 수 집계도 워커 안에서 한다 — 큰 트리에서도 창이 뜨고 Esc 로 취소할 수 있다.
        let _ = tx.send(TaskMsg::Progress {
            done: 0,
            total: 0,
            done_bytes: 0,
            total_bytes: 0,
            current: "Preparing…".to_string(),
        });
        let total = count_items(&prescan_paths, &prescan_cancel);
        let mut w = Worker {
            tx: tx.clone(),
            cancel: cancel_worker,
            done: 0,
            total,
            done_bytes: 0,
            total_bytes: 0,
            last_report: std::time::Instant::now(),
            written_of_current: 0,
            overwrite_all: true,
            skip_all: false,
            errors: Vec::new(),
            copied: 0,
            skipped: 0,
            approved_dst: None,
        };
        // 집계된 수를 화면에 알린다(그 전까지는 "Preparing…").
        w.report(Path::new(""), true);
        for p in &paths {
            if w.cancelled() {
                break;
            }
            if !w.delete_item(p) {
                break;
            }
        }
        // 취소로 끝나도 이미 기록한 오류·처리 건수는 finish 로 함께 알린다.
        w.finish("Delete");
    });
    TaskHandle {
        title: "Delete".to_string(),
        rx,
        cancel,
        done: 0,
        total: 0,
        done_bytes: 0,
        total_bytes: 0,
        current: "Preparing…".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("ndir_test_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    // 진행 알림을 모두 모아 (바이트 진행률 목록, 완료 요약) 으로 만든다.
    /// 폴더에 임시·백업 파일이 남아 있지 않은지 확인한다.
    fn assert_no_leftovers(dir: &Path) {
        let leftovers: Vec<String> = fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| n.ends_with(".part") || n.ends_with(".bak"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            leftovers.is_empty(),
            "임시/백업 파일이 남았다: {leftovers:?}"
        );
    }

    /// 작업이 끝날 때까지 받은 소식(요약 + 안내 문구들).
    struct Outcome {
        summary: String,
        info: Vec<String>,
    }

    /// 작업을 끝까지 돌리고 요약과 안내(오류) 문구를 모은다.
    fn run_task_full(task: TaskHandle) -> Outcome {
        run_task_answering(task, ConflictChoice::Overwrite)
    }

    /// 작업을 끝까지 돌리되, 충돌이 오면 `choice` 로 응답한다(테스트가 멈추지 않게).
    fn run_task_answering(task: TaskHandle, choice: ConflictChoice) -> Outcome {
        let mut info = Vec::new();
        let mut summary = String::new();
        for msg in task.rx.iter() {
            match msg {
                TaskMsg::Info(s) => info.push(s),
                TaskMsg::Conflict { reply, .. } => {
                    let _ = reply.send(choice);
                }
                TaskMsg::Done { summary: s } => {
                    summary = s;
                    break;
                }
                _ => {}
            }
        }
        Outcome { summary, info }
    }

    fn run_task(task: TaskHandle) -> (Vec<(u64, u64)>, String) {
        let mut progress = Vec::new();
        let mut summary = String::new();
        for msg in task.rx.iter() {
            match msg {
                TaskMsg::Progress {
                    done_bytes,
                    total_bytes,
                    current,
                    ..
                } => progress.push((done_bytes, total_bytes, current)),
                TaskMsg::Done { summary: s } => {
                    summary = s;
                    break;
                }
                _ => {}
            }
        }
        let pairs = progress.into_iter().map(|(d, t, _)| (d, t)).collect();
        (pairs, summary)
    }

    #[test]
    fn copy_progress_is_measured_in_bytes() {
        let dir = tmpdir("copybytes");
        // 작은 파일 9개 + 큰 파일 1개(전체 용량의 대부분).
        for i in 0..9 {
            fs::write(dir.join(format!("s{i}.bin")), vec![0u8; 1000]).unwrap();
        }
        fs::write(dir.join("big.bin"), vec![7u8; 4 * 1024 * 1024]).unwrap();
        let dest = dir.join("out");
        fs::create_dir_all(&dest).unwrap();
        let mut sources: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().unwrap() != "out")
            .collect();
        sources.sort();
        let expect: u64 = sources.iter().map(|p| fs::metadata(p).unwrap().len()).sum();
        let task = spawn_transfer(sources, dest.clone(), false);
        let (progress, summary) = run_task(task);
        assert!(summary.contains("Copy done"), "{summary}");
        let (done, total) = *progress.last().expect("진행 알림");
        assert_eq!(total, expect, "전체 용량은 파일 크기 합");
        assert_eq!(done, expect, "끝나면 전체 용량만큼 진행");
        // 큰 파일을 옮는 도중 중간값이 여러 번 나와야 한다(항목 단위가 아님).
        let mid: Vec<u64> = progress
            .iter()
            .map(|(d, _)| *d)
            .filter(|d| *d > 0 && *d < expect)
            .collect();
        assert!(
            mid.len() >= 2,
            "큰 파일 복사 중에도 진행률이 갱신되어야 한다: {mid:?}"
        );
        assert_eq!(
            fs::metadata(dest.join("big.bin")).unwrap().len(),
            4 * 1024 * 1024
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn copy_keeps_file_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmpdir("copymode");
        let src = dir.join("ro.bin");
        fs::write(&src, b"hello").unwrap();
        let mut perms = fs::metadata(&src).unwrap().permissions();
        perms.set_mode(0o640);
        fs::set_permissions(&src, perms).unwrap();
        let dest = dir.join("out");
        fs::create_dir_all(&dest).unwrap();
        let task = spawn_transfer(vec![src], dest.clone(), false);
        let (_p, summary) = run_task(task);
        assert!(summary.contains("Copy done"), "{summary}");
        let mode = fs::metadata(dest.join("ro.bin"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o640, "권한이 그대로 복사된다");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_by_rename_counts_the_whole_size() {
        let dir = tmpdir("movebytes");
        let src = dir.join("m.bin");
        fs::write(&src, vec![1u8; 5000]).unwrap();
        let dest = dir.join("out");
        fs::create_dir_all(&dest).unwrap();
        let task = spawn_transfer(vec![src.clone()], dest.clone(), true);
        let (progress, summary) = run_task(task);
        assert!(summary.contains("Move done"), "{summary}");
        let (done, total) = *progress.last().expect("진행 알림");
        assert_eq!(total, 5000);
        assert_eq!(done, 5000, "rename 으로 옮겨도 용량이 반영된다");
        assert!(dest.join("m.bin").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// 취소해도 기존 대상이 잘리지 않고 부분 파일이 남지 않는다.
    #[test]
    fn cancelling_a_copy_keeps_the_old_target_and_leaves_no_partial_file() {
        let dir = std::env::temp_dir().join(format!("ndir_cancel_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("out")).unwrap();
        let src = dir.join("big.bin");
        fs::write(&src, vec![7u8; 8 * 1024 * 1024]).unwrap();
        let dst = dir.join("out/big.bin");
        fs::write(&dst, b"old contents").unwrap();

        let task = spawn_transfer(vec![src.clone()], dir.join("out"), false);
        // 덮어쓰기 승인(첫 Conflict 에 Overwrite 회신) 뒤 곧바로 취소한다.
        let cancel = task.cancel.clone();
        std::thread::spawn(move || {
            for msg in task.rx.iter() {
                if let TaskMsg::Conflict { reply, .. } = msg {
                    let _ = reply.send(ConflictChoice::Overwrite);
                    cancel.store(true, Ordering::Relaxed);
                    break;
                }
            }
        });
        // 응답 스레드가 소비하므로 여기서는 잠시 기다리기만 한다.
        std::thread::sleep(std::time::Duration::from_millis(400));
        let text = fs::read(&dst).unwrap_or_default();
        assert!(
            text == b"old contents" || text.len() == 8 * 1024 * 1024,
            "기존 대상이 잘리지 않아야 한다: {} bytes",
            text.len()
        );
        // 임시 파일이 남지 않는다.
        let leftovers: Vec<String> = fs::read_dir(dir.join("out"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".part"))
            .collect();
        assert!(leftovers.is_empty(), "임시 파일이 남았다: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 쓰기 실패(대상 폴더가 없음)로 끝나도 임시 파일을 남기지 않는다.
    #[test]
    fn failed_copy_leaves_no_partial_file() {
        let dir = std::env::temp_dir().join(format!("ndir_failcopy_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.bin");
        fs::write(&src, b"data").unwrap();
        // out 폴더를 파일로 만들어 create_dir_all 이 실패하게 한다.
        fs::write(dir.join("out"), b"x").unwrap();
        let task = spawn_transfer(vec![src], dir.join("out"), false);
        let (_, summary) = run_task(task);
        assert!(summary.contains("Copy failed"), "실패로 알린다: {summary}");
        let leftovers: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".part"))
            .collect();
        assert!(leftovers.is_empty(), "임시 파일이 남았다: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 대상 자리에 비어 있지 않은 폴더가 있으면 지우지 않고 오류로 알린다.
    #[test]
    fn copying_over_a_folder_keeps_it_and_reports_failure() {
        let dir = std::env::temp_dir().join(format!("ndir_dirconf_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("out/a.bin")).unwrap();
        fs::write(dir.join("out/a.bin/keep.txt"), b"keep").unwrap();
        fs::write(dir.join("a.bin"), b"new data").unwrap();
        let task = spawn_transfer(vec![dir.join("a.bin")], dir.join("out"), false);
        let outcome = run_task_full(task);
        assert!(outcome.summary.contains("failed"), "{}", outcome.summary);
        assert!(
            dir.join("out/a.bin/keep.txt").exists(),
            "폴더를 지우면 안 된다"
        );
        assert!(
            outcome
                .info
                .iter()
                .any(|s| s.contains("folder with that name")),
            "이유를 알려야 한다: {:?}",
            outcome.info
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// 임시 파일 이름이 이미 있어도 그 파일을 자르지 않고 비켜 간다.
    #[test]
    fn existing_temp_name_is_not_truncated() {
        let dir = std::env::temp_dir().join(format!("ndir_tmpname_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("out")).unwrap();
        // 워커가 쓰려는 첫 후보 이름을 미리 점유한다.
        let taken = sibling(&dir.join("out/a.bin"), &format!("{}.part", 0));
        fs::write(&taken, b"precious").unwrap();
        fs::write(dir.join("a.bin"), b"new").unwrap();
        let task = spawn_transfer(vec![dir.join("a.bin")], dir.join("out"), false);
        let outcome = run_task_full(task);
        assert!(outcome.summary.contains("Copy done"), "{}", outcome.summary);
        assert_eq!(
            fs::read(&taken).unwrap(),
            b"precious",
            "점유된 이름은 그대로"
        );
        assert_eq!(fs::read(dir.join("out/a.bin")).unwrap(), b"new");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 복사가 오류로 멈추면 "cancelled" 가 아니라 실패와 이유를 알린다.
    #[test]
    fn write_error_is_reported_as_failure_not_cancel() {
        let dir = std::env::temp_dir().join(format!("ndir_errnotcancel_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.bin"), b"data").unwrap();
        // 대상 경로가 파일이라 폴더를 만들 수 없다.
        fs::write(dir.join("out"), b"x").unwrap();
        let task = spawn_transfer(vec![dir.join("a.bin")], dir.join("out"), false);
        let outcome = run_task_full(task);
        assert!(
            !outcome.summary.contains("cancelled"),
            "{}",
            outcome.summary
        );
        assert!(outcome.summary.contains("failed"), "{}", outcome.summary);
        assert!(!outcome.info.is_empty(), "원인을 알려야 한다");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 다른 파일시스템 이동에서 복사가 취소돼도 기존 대상은 남는다.
    /// (같은 파일시스템에서도 rename 이 실패하도록 대상을 폴더로 두고 확인한다.)
    #[test]
    fn move_with_failing_rename_keeps_the_old_target() {
        let dir = std::env::temp_dir().join(format!("ndir_movekeep_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("out/src.bin")).unwrap();
        fs::write(dir.join("out/src.bin/keep.txt"), b"keep").unwrap();
        fs::write(dir.join("src.bin"), b"new").unwrap();
        let task = spawn_transfer(vec![dir.join("src.bin")], dir.join("out"), true);
        let outcome = run_task_full(task);
        assert!(outcome.summary.contains("failed"), "{}", outcome.summary);
        assert!(
            dir.join("out/src.bin/keep.txt").exists(),
            "기존 대상 폴더가 사라지면 안 된다"
        );
        assert!(dir.join("src.bin").exists(), "원본은 그대로 남는다");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 폴더를 같은 이름의 '파일' 위로 복사: 성공하면 폴더가 되고, 실패하면 원래 파일이 돌아온다.
    #[test]
    #[cfg(unix)]
    fn folder_over_file_is_replaced_only_when_the_copy_succeeds() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ndir_dirfile_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // 성공하는 경우.
        fs::create_dir_all(dir.join("src/keep")).unwrap();
        fs::write(dir.join("src/keep/a.txt"), b"a").unwrap();
        fs::create_dir_all(dir.join("out1")).unwrap();
        fs::write(dir.join("out1/keep"), b"OLD FILE").unwrap();
        let task = spawn_transfer(vec![dir.join("src/keep")], dir.join("out1"), false);
        let outcome = run_task_full(task);
        assert!(outcome.summary.contains("Copy done"), "{}", outcome.summary);
        assert!(dir.join("out1/keep/a.txt").exists(), "폴더로 교체된다");
        assert_no_leftovers(&dir.join("out1"));

        // 실패하는 경우(안에 못 읽는 폴더가 있다) → 원래 파일이 살아 있어야 한다.
        fs::create_dir_all(dir.join("out2")).unwrap();
        fs::write(dir.join("out2/broken"), b"KEEP ME").unwrap();
        fs::create_dir_all(dir.join("src/broken/inner")).unwrap();
        fs::write(dir.join("src/broken/inner/x"), b"x").unwrap();
        let locked = dir.join("src/broken/inner");
        let mut perms = fs::metadata(&locked).unwrap().permissions();
        perms.set_mode(0o000);
        fs::set_permissions(&locked, perms).unwrap();
        let task = spawn_transfer(vec![dir.join("src/broken")], dir.join("out2"), false);
        let _ = run_task_full(task);
        let mut perms = fs::metadata(&locked).unwrap().permissions();
        perms.set_mode(0o755);
        let _ = fs::set_permissions(&locked, perms);
        assert_eq!(
            fs::read(dir.join("out2/broken")).unwrap_or_default(),
            b"KEEP ME",
            "실패하면 기존 파일이 그대로 돌아온다"
        );
        assert_no_leftovers(&dir.join("out2"));
        let _ = fs::remove_dir_all(&dir);
    }

    /// 순회 오류가 있으면 이동이 원본을 지우지 않는다.
    #[test]
    #[cfg(unix)]
    fn move_keeps_the_source_when_traversal_fails() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ndir_movekeep2_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/tree/inner")).unwrap();
        fs::write(dir.join("src/tree/inner/x"), b"x").unwrap();
        // 대상에 비어 있지 않은 같은 이름의 폴더를 두어 rename 을 실패시키고
        // 복사 대체 경로(순회 오류가 생기는 곳)를 강제한다.
        fs::create_dir_all(dir.join("out/tree")).unwrap();
        fs::write(dir.join("out/tree/existing.txt"), b"e").unwrap();
        let locked = dir.join("src/tree/inner");
        let mut perms = fs::metadata(&locked).unwrap().permissions();
        perms.set_mode(0o000);
        fs::set_permissions(&locked, perms).unwrap();
        let task = spawn_transfer(vec![dir.join("src/tree")], dir.join("out"), true);
        let outcome = run_task_full(task);
        let mut perms = fs::metadata(&locked).unwrap().permissions();
        perms.set_mode(0o755);
        let _ = fs::set_permissions(&locked, perms);
        assert!(outcome.summary.contains("failed"), "{}", outcome.summary);
        assert!(dir.join("src/tree").exists(), "원본을 지우면 안 된다");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 남아 있던 백업 파일을 덮어쓰지 않는다.
    #[test]
    fn stale_backup_file_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("ndir_bak_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/tree")).unwrap();
        fs::write(dir.join("src/tree/a.txt"), b"a").unwrap();
        fs::create_dir_all(dir.join("out")).unwrap();
        fs::write(dir.join("out/tree"), b"OLD").unwrap();
        // stash 가 가장 먼저 쓰려는 이름을 미리 점유한다.
        let stale = sibling(&dir.join("out/tree"), "0.bak");
        fs::write(&stale, b"STALE").unwrap();
        let task = spawn_transfer(vec![dir.join("src/tree")], dir.join("out"), false);
        let outcome = run_task_full(task);
        assert!(outcome.summary.contains("Copy done"), "{}", outcome.summary);
        assert_eq!(
            fs::read(&stale).unwrap(),
            b"STALE",
            "남아 있던 백업은 그대로"
        );
        assert!(dir.join("out/tree/a.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// 이동에서 승인한 충돌은 복사 대체 경로에서 다시 묻지 않는다.
    #[test]
    fn approved_conflict_is_not_asked_twice() {
        let (tx, rx) = channel();
        let asked = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&asked);
        // 워커가 질문을 보내면 응답해 준다(응답이 없으면 워커가 멈춘다).
        std::thread::spawn(move || {
            for msg in rx.iter() {
                if let TaskMsg::Conflict { reply, .. } = msg {
                    seen.store(true, Ordering::Relaxed);
                    let _ = reply.send(ConflictChoice::Cancel);
                }
            }
        });
        let mut w = Worker {
            tx,
            cancel: Arc::new(AtomicBool::new(false)),
            done: 0,
            total: 0,
            done_bytes: 0,
            total_bytes: 0,
            last_report: std::time::Instant::now(),
            written_of_current: 0,
            overwrite_all: false,
            skip_all: false,
            errors: Vec::new(),
            copied: 0,
            skipped: 0,
            approved_dst: Some(PathBuf::from("/tmp/already-ok")),
        };
        // 이미 승인한 대상은 묻지 않고 바로 덮어쓴다.
        let choice = w.ask(Path::new("/src/x"), Path::new("/tmp/already-ok"));
        assert_eq!(choice, ConflictChoice::Overwrite, "다시 묻지 않는다");
        assert!(!asked.load(Ordering::Relaxed), "질문을 보내지 않았다");
        // 다른 대상은 질문하고, 응답(취소)을 그대로 돌려준다.
        let choice = w.ask(Path::new("/src/x"), Path::new("/tmp/other"));
        assert_eq!(choice, ConflictChoice::Cancel);
        assert!(asked.load(Ordering::Relaxed), "새 대상은 묻는다");
    }

    /// 백업 이름이 이미 점유되어 있으면 비켜 가고, 남의 백업은 건드리지 않는다.
    #[test]
    fn stash_skips_names_already_taken() {
        let dir = std::env::temp_dir().join(format!("ndir_stash_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("keep.txt");
        fs::write(&victim, b"OLD").unwrap();
        let stale0 = sibling(&victim, "0.bak");
        let stale1 = sibling(&victim, "1.bak");
        fs::write(&stale0, b"STALE0").unwrap();
        fs::write(&stale1, b"STALE1").unwrap();
        let stashed = stash(&victim).expect("백업으로 옮긴다");
        assert_eq!(fs::read(&stale0).unwrap(), b"STALE0", "0번 백업은 그대로");
        assert_eq!(fs::read(&stale1).unwrap(), b"STALE1", "1번 백업은 그대로");
        assert_ne!(stashed, stale0);
        assert_ne!(stashed, stale1);
        assert_eq!(
            fs::read(&stashed).unwrap(),
            b"OLD",
            "기존 내용이 백업에 있다"
        );
        assert!(!victim.exists(), "원래 자리는 비었다");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 취소로 끝나도 알릴 오류가 있으면 요약과 원인을 보낸다(복원 실패 은폐 방지).
    #[test]
    fn cancel_with_errors_still_reports_them() {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(true)); // 취소된 상태
        let w = Worker {
            tx,
            cancel,
            done: 0,
            total: 0,
            done_bytes: 0,
            total_bytes: 0,
            last_report: std::time::Instant::now(),
            written_of_current: 0,
            overwrite_all: false,
            skip_all: false,
            errors: vec!["/tmp/x: could not be restored, kept at /tmp/x.bak".to_string()],
            copied: 1,
            skipped: 0,
            approved_dst: None,
        };
        w.finish("Copy");
        let mut summary = String::new();
        let mut info = Vec::new();
        for msg in rx.try_iter() {
            match msg {
                TaskMsg::Info(s) => info.push(s),
                TaskMsg::Done { summary: s } => summary = s,
                _ => {}
            }
        }
        assert!(summary.contains("cancelled"), "취소로 표시: {summary}");
        assert!(summary.contains("1 failed"), "실패 개수 표시: {summary}");
        assert!(
            info.iter().any(|s| s.contains("kept at")),
            "백업 위치를 알린다: {info:?}"
        );
    }

    /// 취소만 했고 알릴 오류가 없으면 짧게 취소로 끝난다.
    #[test]
    fn plain_cancel_reports_no_errors() {
        let (tx, rx) = channel();
        let w = Worker {
            tx,
            cancel: Arc::new(AtomicBool::new(true)),
            done: 0,
            total: 0,
            done_bytes: 0,
            total_bytes: 0,
            last_report: std::time::Instant::now(),
            written_of_current: 0,
            overwrite_all: false,
            skip_all: false,
            errors: Vec::new(),
            copied: 0,
            skipped: 0,
            approved_dst: None,
        };
        w.finish("Copy");
        let msgs: Vec<_> = rx.try_iter().collect();
        assert!(
            !msgs.iter().any(|m| matches!(m, TaskMsg::Info(_))),
            "오류 안내를 보내지 않는다"
        );
        assert!(msgs
            .iter()
            .any(|m| matches!(m, TaskMsg::Done { summary } if summary.contains("cancelled"))));
    }

    /// 지우지 못한 항목은 실패로 보고하고 남은 경로를 알려 준다(성공으로 속이지 않는다).
    #[test]
    #[cfg(unix)]
    fn delete_reports_permission_errors_instead_of_success() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmpdir("delperm");
        fs::create_dir_all(dir.join("locked/inner")).unwrap();
        fs::write(dir.join("locked/inner/x.txt"), "x").unwrap();
        fs::write(dir.join("ok.txt"), "ok").unwrap();
        let locked = dir.join("locked");
        let mut perms = fs::metadata(&locked).unwrap().permissions();
        perms.set_mode(0o000);
        fs::set_permissions(&locked, perms).unwrap();

        let task = spawn_delete(vec![dir.join("ok.txt"), locked.clone()]);
        let outcome = run_task_full(task);

        let mut perms = fs::metadata(&locked).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&locked, perms).unwrap();
        assert!(!dir.join("ok.txt").exists(), "지울 수 있는 것은 지워진다");
        assert!(locked.exists(), "못 지운 것은 남는다");
        assert!(
            outcome.summary.contains("partial") && outcome.summary.contains("1 failed"),
            "실패를 드러낸다: {}",
            outcome.summary
        );
        assert!(
            outcome.info.iter().any(|s| s.contains("Permission denied")),
            "원인을 알려 준다: {:?}",
            outcome.info
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// 대상 메타데이터를 읽지 못하면(권한) 성공이 아니라 오류로 남긴다.
    #[test]
    #[cfg(unix)]
    fn delete_records_a_metadata_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmpdir("delmeta");
        fs::create_dir_all(dir.join("box/target")).unwrap();
        let box_dir = dir.join("box");
        let mut perms = fs::metadata(&box_dir).unwrap().permissions();
        perms.set_mode(0o000);
        fs::set_permissions(&box_dir, perms).unwrap();

        let task = spawn_delete(vec![dir.join("box/target")]);
        let outcome = run_task_full(task);

        let mut perms = fs::metadata(&box_dir).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&box_dir, perms).unwrap();
        assert!(dir.join("box/target").exists(), "그대로 남아 있다");
        assert!(
            !outcome.summary.starts_with("Delete done"),
            "성공으로 표시하지 않는다: {}",
            outcome.summary
        );
        assert!(
            outcome.info.iter().any(|s| s.contains("Permission denied")),
            "원인을 알려 준다: {:?}",
            outcome.info
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// 취소해도 이미 기록한 오류는 함께 전달한다(`finish` 가 취소와 오류를 같이 쓴다).
    #[test]
    fn delete_cancel_is_reported_as_cancelled() {
        let dir = tmpdir("delcancel");
        for i in 0..50 {
            fs::create_dir_all(dir.join(format!("d{i}"))).unwrap();
        }
        let task = spawn_delete(vec![dir.clone()]);
        task.request_cancel();
        let outcome = run_task_full(task);
        assert!(
            outcome.summary.contains("cancelled"),
            "취소로 알린다: {}",
            outcome.summary
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// 삭제도 집계 전에 "Preparing…" 을 먼저 알린다(집계가 화면을 막지 않는다는 표시).
    #[test]
    fn delete_announces_preparing_before_scanning() {
        let dir = tmpdir("delprep");
        fs::create_dir_all(dir.join("a/b/c")).unwrap();
        fs::write(dir.join("a/b/c/f.txt"), "x").unwrap();
        let task = spawn_delete(vec![dir.clone()]);
        let first = task.rx.recv().expect("첫 소식");
        match first {
            TaskMsg::Progress { current, .. } => {
                assert!(
                    current.contains("Preparing"),
                    "첫 소식은 준비 중: {current:?}"
                );
            }
            _ => panic!("첫 소식이 Progress 가 아니다"),
        }
        let outcome = run_task_full(task);
        assert!(outcome.summary.contains("done"), "{}", outcome.summary);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawn_zip_writes_a_readable_archive() {
        let dir = tmpdir("zip");
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(dir.join("a.txt"), "aaaa").unwrap();
        fs::write(sub.join("c.txt"), "cccc").unwrap();
        let archive = dir.join("out.zip");
        let sources = vec![dir.join("a.txt"), sub.clone()];
        let task = spawn_zip(sources, archive.clone());
        // 작업이 끝날 때까지 메시지를 읽는다.
        let mut summary = String::new();
        for msg in task.rx.iter() {
            if let TaskMsg::Done { summary: s } = msg {
                summary = s;
                break;
            }
        }
        assert!(summary.contains("out.zip"), "완료 요약: {summary}");
        let file = fs::File::open(&archive).unwrap();
        let mut ar = zip::ZipArchive::new(file).unwrap();
        let mut names: Vec<String> = (0..ar.len())
            .filter_map(|i| {
                ar.by_index(i)
                    .ok()
                    .map(|f| f.name().unwrap_or_default().to_string())
            })
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["a.txt", "sub/", "sub/c.txt"],
            "항목 이름은 선택한 이름부터 시작하는 상대 경로"
        );
        let mut text = String::new();
        std::io::Read::read_to_string(&mut ar.by_name("sub/c.txt").unwrap(), &mut text).unwrap();
        assert_eq!(text, "cccc");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_target_adds_counter() {
        let root = std::env::temp_dir().join(format!("ndir_uniq_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let name = Path::new("test.txt");
        assert_eq!(unique_target(&root, name, false), root.join("test.txt"));
        fs::write(root.join("test.txt"), "a").unwrap();
        assert_eq!(unique_target(&root, name, false), root.join("test_1.txt"));
        fs::write(root.join("test_1.txt"), "a").unwrap();
        assert_eq!(unique_target(&root, name, true), root.join("test_2.txt"));
        assert_eq!(
            unique_target(&root, Path::new("noext"), true),
            root.join("noext_1")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_file_into_dest() {
        let root = tmpdir("copy");
        let src = root.join("a.txt");
        fs::write(&src, "hello").unwrap();
        let dest = root.join("out");
        fs::create_dir_all(&dest).unwrap();
        let h = spawn_transfer(vec![src.clone()], dest.clone(), false);
        let mut done = false;
        while let Ok(msg) = h.rx.recv() {
            if let TaskMsg::Done { .. } = msg {
                done = true;
                break;
            }
        }
        assert!(done);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello");
        let _ = fs::remove_dir_all(&root);
    }
}

/// 휴지통으로 이동하는 작업. 실패한 항목은 원본을 그대로 남긴다.
pub fn spawn_trash(paths: Vec<PathBuf>) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    let total = paths.len() as u64;
    std::thread::spawn(move || {
        let mut moved = 0u64;
        let mut errors: Vec<String> = Vec::new();
        let mut cancelled = false;
        for (i, p) in paths.iter().enumerate() {
            if cancel_worker.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string());
            let _ = tx.send(TaskMsg::Progress {
                done: i as u64,
                total,
                done_bytes: 0,
                total_bytes: 0,
                current: name,
            });
            match trash::delete(p) {
                Ok(_) => moved += 1,
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }
        if !errors.is_empty() {
            let head: Vec<String> = errors.iter().take(5).cloned().collect();
            let _ = tx.send(TaskMsg::Info(head.join("\n")));
        }
        let summary = if cancelled {
            format!("Move to Trash cancelled: {moved} moved")
        } else if errors.is_empty() {
            format!("Moved to Trash: {moved} item(s)")
        } else {
            format!("Moved to Trash: {moved} item(s), {} failed", errors.len())
        };
        let _ = tx.send(TaskMsg::Done { summary });
    });
    TaskHandle {
        title: "Move to Trash".to_string(),
        rx,
        cancel,
        done: 0,
        total,
        done_bytes: 0,
        total_bytes: 0,
        current: String::new(),
    }
}
