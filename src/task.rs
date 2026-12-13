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
    pub current: String,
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
        let Ok(md) = fs::symlink_metadata(&p) else { continue };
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

struct Worker {
    tx: Sender<TaskMsg>,
    cancel: Arc<AtomicBool>,
    done: u64,
    total: u64,
    overwrite_all: bool,
    skip_all: bool,
    errors: Vec<String>,
    copied: u64,
    skipped: u64,
}

impl Worker {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn tick(&mut self, current: &Path) {
        self.done += 1;
        let _ = self.tx.send(TaskMsg::Progress {
            done: self.done.min(self.total),
            total: self.total,
            current: current.display().to_string(),
        });
    }

    fn ask(&mut self, src: &Path, dst: &Path) -> ConflictChoice {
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
        if dst.exists() {
            match self.ask(src, dst) {
                ConflictChoice::Overwrite | ConflictChoice::OverwriteAll => {}
                ConflictChoice::Skip | ConflictChoice::SkipAll => {
                    self.skipped += 1;
                    self.tick(src);
                    return true;
                }
                ConflictChoice::Cancel => return false,
            }
        }
        if let Some(parent) = dst.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                self.errors.push(format!("{}: {e}", parent.display()));
                self.tick(src);
                return true;
            }
        }
        match fs::copy(src, dst) {
            Ok(_) => {
                self.copied += 1;
            }
            Err(e) => self.errors.push(format!("{}: {e}", src.display())),
        }
        self.tick(src);
        true
    }

    fn copy_dir(&mut self, src: &Path, dst: &Path) -> bool {
        if self.cancelled() {
            return false;
        }
        if dst.exists() && !dst.is_dir() {
            match self.ask(src, dst) {
                ConflictChoice::Overwrite | ConflictChoice::OverwriteAll => {
                    if let Err(e) = fs::remove_file(dst) {
                        self.errors.push(format!("{}: {e}", dst.display()));
                        return true;
                    }
                }
                ConflictChoice::Skip | ConflictChoice::SkipAll => {
                    self.skipped += 1;
                    return true;
                }
                ConflictChoice::Cancel => return false,
            }
        }
        if let Err(e) = fs::create_dir_all(dst) {
            self.errors.push(format!("{}: {e}", dst.display()));
            return true;
        }
        let Ok(rd) = fs::read_dir(src) else {
            self.errors.push(format!("{}: read failed", src.display()));
            return true;
        };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort();
        for child in children {
            if self.cancelled() {
                return false;
            }
            let Ok(md) = fs::symlink_metadata(&child) else {
                continue;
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

    fn move_item(&mut self, src: &Path, dst: &Path) -> bool {
        if self.cancelled() {
            return false;
        }
        if dst.exists() {
            match self.ask(src, dst) {
                ConflictChoice::Overwrite | ConflictChoice::OverwriteAll => {
                    remove_any(dst);
                }
                ConflictChoice::Skip | ConflictChoice::SkipAll => {
                    self.skipped += 1;
                    self.tick(src);
                    return true;
                }
                ConflictChoice::Cancel => return false,
            }
        }
        if fs::rename(src, dst).is_ok() {
            self.copied += 1;
            self.tick(src);
            return true;
        }
        let Ok(md) = fs::symlink_metadata(src) else {
            self.errors.push(format!("{}: missing", src.display()));
            return true;
        };
        let skipped_before = self.skipped;
        let errors_before = self.errors.len();
        if md.is_dir() && !md.file_type().is_symlink() {
            if !self.copy_dir(src, dst) {
                return false;
            }
        } else if !self.copy_file(src, dst) {
            return false;
        }
        if !self.cancelled() && self.skipped == skipped_before && self.errors.len() == errors_before {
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
        let Ok(md) = fs::symlink_metadata(path) else {
            return true;
        };
        if md.is_dir() && !md.file_type().is_symlink() {
            let Ok(rd) = fs::read_dir(path) else {
                self.errors.push(format!("{}: read failed", path.display()));
                return true;
            };
            let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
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
        self.tick(path);
        true
    }

    fn finish(self, verb: &str) {
        let mut summary = format!("{verb} done: {} item(s)", self.copied);
        if !self.errors.is_empty() {
            summary.push_str(&format!(", {} failed", self.errors.len()));
            let head: Vec<String> = self.errors.iter().take(5).cloned().collect();
            let _ = self.tx.send(TaskMsg::Info(head.join("\n")));
        }
        let _ = self.tx.send(TaskMsg::Done { summary });
    }
}

fn remove_any(path: &Path) {
    if let Ok(md) = fs::symlink_metadata(path) {
        if md.is_dir() && !md.file_type().is_symlink() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

/// 복사/이동 작업을 백그라운드 스레드에서 시작한다.
pub fn spawn_transfer(sources: Vec<PathBuf>, dest: PathBuf, move_mode: bool) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    let total = count_items(&sources, &cancel_worker);
    let title = if move_mode {
        "Move".to_string()
    } else {
        "Copy".to_string()
    };
    let title2 = title.clone();
    std::thread::spawn(move || {
        let mut w = Worker {
            tx: tx.clone(),
            cancel: cancel_worker,
            done: 0,
            total,
            overwrite_all: false,
            skip_all: false,
            errors: Vec::new(),
            copied: 0,
            skipped: 0,
        };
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
                w.tick(src);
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
        if ok {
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
        total,
        current: String::new(),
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
            Ok(_) => format!(
                "{title2}ed {done} file(s) into {}",
                archive.display()
            ),
        };
        let _ = tx.send(TaskMsg::Done { summary });
    });
    TaskHandle {
        title,
        rx,
        cancel,
        done: 0,
        total,
        current: String::new(),
    }
}

/// 삭제 작업을 백그라운드 스레드에서 시작한다.
pub fn spawn_delete(paths: Vec<PathBuf>) -> TaskHandle {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    let total = count_items(&paths, &cancel_worker);
    std::thread::spawn(move || {
        let mut w = Worker {
            tx: tx.clone(),
            cancel: cancel_worker,
            done: 0,
            total,
            overwrite_all: true,
            skip_all: false,
            errors: Vec::new(),
            copied: 0,
            skipped: 0,
        };
        let mut ok = true;
        for p in &paths {
            if w.cancelled() {
                ok = false;
                break;
            }
            if !w.delete_item(p) {
                ok = false;
                break;
            }
        }
        if ok {
            w.finish("Delete");
        } else {
            let _ = w.tx.send(TaskMsg::Done {
                summary: "Delete cancelled".to_string(),
            });
        }
    });
    TaskHandle {
        title: "Delete".to_string(),
        rx,
        cancel,
        done: 0,
        total,
        current: String::new(),
    }
}

/// 디렉토리 통계를 별도 스레드에서 계산한다.
pub fn spawn_dir_stats(dir: PathBuf) -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let (files, dirs, bytes) = crate::fsutil::dir_stats(&dir, &cancel);
        let msg = format!(
            "{}\n\nFiles: {}\nDirectories: {}\nTotal size: {}",
            dir.display(),
            files,
            dirs,
            crate::fsutil::size_with_unit(bytes)
        );
        let _ = tx.send(msg);
    });
    rx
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
            .filter_map(|i| ar.by_index(i).ok().map(|f| f.name().unwrap_or_default().to_string()))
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
        current: String::new(),
    }
}
