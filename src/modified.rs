//! 최근에 수정된 파일 찾기 (File > Find modified files). (27-01-01)
//!
//! 고른 기간 안에 수정된 파일을 폴더별로 묶어 보여 준다. 훑는 일은 백그라운드 스레드가 한다.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::{DateTime, Days, Local, Months, NaiveTime, TimeZone};

/// 결과 상한(메모리 폭주 방지).
const MAX_FILES: usize = 20_000;
/// 진행 알림 주기(살펴본 항목 수).
const PROGRESS_EVERY: usize = 200;

/// 찾을 기간.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Days(u64),
    Months(u32),
}

/// 옵션 창에 보이는 기간들.
pub const PERIODS: [(&str, Period); 5] = [
    ("Today", Period::Days(0)),
    ("Last 1 week", Period::Days(7)),
    ("Last 2 weeks", Period::Days(14)),
    ("Last 1 month", Period::Months(1)),
    ("Last 2 months", Period::Months(2)),
];

impl Period {
    /// 이 기간이 시작하는 시각 — 그날의 0시(현지 시각). (27-01-01)
    pub fn since(self, now: DateTime<Local>) -> DateTime<Local> {
        let today = now.date_naive();
        let day = match self {
            Period::Days(n) => today.checked_sub_days(Days::new(n)),
            Period::Months(n) => today.checked_sub_months(Months::new(n)),
        };
        let midnight = day.unwrap_or(today).and_time(NaiveTime::MIN);
        // 서머타임으로 0시가 없는 날은 한 시간 뒤부터 센다.
        let at = |t| Local.from_local_datetime(&t).earliest();
        at(midnight)
            .or_else(|| at(midnight + chrono::Duration::hours(1)))
            .unwrap_or(now)
    }
}

/// 기간을 고르는 창의 상태.
#[derive(Clone)]
pub struct ModifiedAsk {
    /// 찾을 폴더들(표시한 폴더, 커서의 폴더, 또는 현재 폴더).
    pub roots: Vec<PathBuf>,
    pub sel: usize,
    /// 빌드·캐시 폴더와 `.git` 을 건너뛸지.
    pub skip_build: bool,
    /// 마지막 커밋과 비교할 수 있는지 — 안 되면 그 까닭.
    pub git_ready: Result<(), &'static str>,
    /// 기간 대신 마지막 커밋과 비교할지.
    pub git: bool,
}

impl ModifiedAsk {
    /// 창을 처음 열 때의 값 — git 이 있고 저장소 안인지 살펴 둔다. (27-01-01)
    pub fn new(roots: Vec<PathBuf>) -> ModifiedAsk {
        ModifiedAsk {
            git_ready: crate::git::check(&roots),
            roots,
            sel: 0,
            skip_build: true,
            git: false,
        }
    }
}

/// 찾은 파일 하나.
#[derive(Clone, Debug)]
pub struct ModFile {
    pub dir: PathBuf,
    /// 원래 이름 그대로 — UTF-8 이 아닌 이름도 그 파일을 열 수 있게.
    pub name: OsString,
    pub size: u64,
    /// 지워진 파일이면 None.
    pub modified: Option<SystemTime>,
    /// 파일 시스템이 알려 주지 않으면 None.
    pub created: Option<SystemTime>,
    /// 마지막 커밋과 비교해 찾았으면 무엇이 달라졌는지.
    pub git: Option<GitFile>,
}

/// 마지막 커밋과 비교해 찾은 파일의 정보.
#[derive(Clone, Debug)]
pub struct GitFile {
    /// 찾기 시작한 폴더.
    pub root: PathBuf,
    /// 비교한 커밋.
    pub commit: Arc<crate::git::Commit>,
    pub change: crate::git::Change,
}

/// 결과 창의 한 줄.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// 폴더 줄 — (그 폴더의 첫 파일, 파일 수).
    Dir(usize, usize),
    File(usize),
}

/// 훑은 결과 — 폴더 순서, 폴더 안에서는 최근에 수정된 것부터.
#[derive(Default)]
struct Found {
    files: Vec<ModFile>,
    scanned: usize,
    unreadable: usize,
    truncated: bool,
    /// git 이 실패한 까닭.
    error: Option<String>,
}

enum Msg {
    /// (살펴본 항목 수, 찾은 파일 수).
    Progress(usize, usize),
    Done(Found),
}

/// 결과 창 상태.
pub struct ModifiedState {
    /// 폴더 이름을 이 폴더부터 적는다.
    pub base: PathBuf,
    pub label: &'static str,
    pub since: DateTime<Local>,
    /// 찾은 조건 — 다시 찾을 때도 쓴다.
    pub ask: ModifiedAsk,
    pub files: Vec<ModFile>,
    pub rows: Vec<Row>,
    /// 고른 파일(`files` 의 자리).
    pub sel: usize,
    pub offset: usize,
    pub scanned: usize,
    pub found: usize,
    pub unreadable: usize,
    pub truncated: bool,
    /// git 이 실패한 까닭.
    pub error: Option<String>,
    pub done: bool,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Msg>,
}

impl ModifiedState {
    /// 찾기를 시작한다. `base` 는 폴더 이름을 줄여 적을 기준 폴더. (27-01-01)
    pub fn start(ask: &ModifiedAsk, base: PathBuf) -> ModifiedState {
        let (label, period) = PERIODS[ask.sel.min(PERIODS.len() - 1)];
        let since = period.since(Local::now());
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancel);
        let (roots, skip, git) = (ask.roots.clone(), ask.skip_build, ask.git);
        std::thread::spawn(move || {
            let progress = |scanned, found| {
                let _ = tx.send(Msg::Progress(scanned, found));
            };
            let found = if git {
                scan_git(&roots, &stop)
            } else {
                scan(roots, since.into(), skip, &stop, progress)
            };
            if let Some(found) = found {
                let _ = tx.send(Msg::Done(found));
            }
        });
        ModifiedState {
            base,
            label,
            since,
            ask: ask.clone(),
            files: Vec::new(),
            rows: Vec::new(),
            sel: 0,
            offset: 0,
            scanned: 0,
            found: 0,
            unreadable: 0,
            truncated: false,
            error: None,
            done: false,
            cancel,
            rx,
        }
    }

    /// 스레드가 보낸 소식을 받아들인다. (27-01-01)
    pub fn pump(&mut self) {
        while !self.done {
            match self.rx.try_recv() {
                Ok(Msg::Progress(scanned, found)) => (self.scanned, self.found) = (scanned, found),
                Ok(Msg::Done(found)) => {
                    self.rows = rows_of(&found.files);
                    self.found = found.files.len();
                    self.files = found.files;
                    self.scanned = found.scanned;
                    self.unreadable = found.unreadable;
                    self.truncated = found.truncated;
                    self.error = found.error;
                    self.sel = self.sel.min(self.files.len().saturating_sub(1));
                    self.done = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.done = true,
            }
        }
    }

    /// 같은 조건으로 다시 찾는다(고른 자리는 그대로). (27-01-01)
    pub fn refresh(&mut self) {
        self.stop();
        let sel = self.sel;
        *self = ModifiedState::start(&self.ask, self.base.clone());
        self.sel = sel;
    }

    /// 찾기를 그만두게 한다.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// 고른 파일을 `delta` 만큼 옮긴다(양 끝에서 멈춘다).
    pub fn move_sel(&mut self, delta: isize) {
        let last = self.files.len().saturating_sub(1);
        self.sel = self.sel.saturating_add_signed(delta).min(last);
    }

    /// 고른 파일의 경로.
    pub fn selected_path(&self) -> Option<PathBuf> {
        self.files.get(self.sel).map(|f| f.dir.join(&f.name))
    }

    /// 폴더 줄에 적을 이름 — 기준 폴더 자신은 `.`. (27-01-01)
    pub fn dir_label(&self, dir: &Path) -> String {
        match dir.strip_prefix(&self.base) {
            Ok(rel) if rel.as_os_str().is_empty() => ".".to_string(),
            Ok(rel) => rel.display().to_string(),
            Err(_) => crate::fsutil::short_path(dir),
        }
    }
}

/// 폴더가 바뀔 때마다 폴더 줄을 넣는다. (27-01-01)
fn rows_of(files: &[ModFile]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut at = 0;
    for group in files.chunk_by(|a, b| a.dir == b.dir) {
        rows.push(Row::Dir(at, group.len()));
        rows.extend((at..at + group.len()).map(Row::File));
        at += group.len();
    }
    rows
}

/// `roots` 아래에서 `since` 이후에 수정된 파일을 모은다. 취소되면 None. (27-01-01)
fn scan(
    roots: Vec<PathBuf>,
    since: SystemTime,
    skip_build: bool,
    cancel: &AtomicBool,
    progress: impl Fn(usize, usize),
) -> Option<Found> {
    let mut out = Found::default();
    let mut stack = roots;
    'walk: while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            out.unreadable += 1;
            continue;
        };
        for entry in entries.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            out.scanned += 1;
            if out.scanned % PROGRESS_EVERY == 0 {
                progress(out.scanned, out.files.len());
            }
            // 링크는 따라가지 않는다(무한 반복 방지).
            let path = entry.path();
            let Ok(md) = fs::symlink_metadata(&path) else {
                continue;
            };
            let name = entry.file_name();
            if md.is_dir() {
                let text = name.to_string_lossy();
                let skip =
                    skip_build && (text == ".git" || crate::ssh::compare::is_generated_dir(&text));
                if !skip {
                    stack.push(path);
                }
                continue;
            }
            let Some(modified) = md.modified().ok().filter(|t| *t >= since) else {
                continue;
            };
            if !md.is_file() {
                continue;
            }
            if out.files.len() >= MAX_FILES {
                out.truncated = true;
                break 'walk;
            }
            out.files.push(ModFile {
                dir: dir.clone(),
                name,
                size: md.len(),
                modified: Some(modified),
                created: created(&path, &md),
                git: None,
            });
        }
    }
    sort_files(&mut out.files);
    Some(out)
}

/// 폴더 순서, 폴더 안에서는 최근에 수정된 것부터(지워진 파일은 끝). (27-01-01)
fn sort_files(files: &mut [ModFile]) {
    files.sort_by(|a, b| {
        let newest = b.modified.cmp(&a.modified);
        a.dir.cmp(&b.dir).then(newest).then(a.name.cmp(&b.name))
    });
}

/// `roots` 아래에서 마지막 커밋과 달라진 파일을 모은다. 취소되면 None. (27-01-01)
fn scan_git(roots: &[PathBuf], cancel: &AtomicBool) -> Option<Found> {
    let mut out = Found::default();
    for root in roots {
        let changes = crate::git::last_commit(root, cancel).and_then(|commit| {
            let list = crate::git::changes(root, &commit.id, cancel)?;
            Ok((Arc::new(commit), list))
        });
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let (commit, changes) = match changes {
            Ok(found) => found,
            Err(e) => {
                out.error = Some(e);
                continue;
            }
        };
        out.scanned += changes.len();
        for change in changes {
            if out.files.len() >= MAX_FILES {
                out.truncated = true;
                break;
            }
            let path = root.join(&change.path);
            let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            let md = fs::symlink_metadata(&path).ok();
            out.files.push(ModFile {
                dir: dir.to_path_buf(),
                name: name.to_os_string(),
                size: md.as_ref().map_or(0, |m| m.len()),
                modified: md.as_ref().and_then(|m| m.modified().ok()),
                created: md.as_ref().and_then(|m| created(&path, m)),
                git: Some(GitFile {
                    root: root.clone(),
                    commit: Arc::clone(&commit),
                    change,
                }),
            });
        }
    }
    sort_files(&mut out.files);
    Some(out)
}

/// 파일을 만든 시각. 배포용(musl) 빌드의 표준 라이브러리는 알려 주지 않아 커널에 직접 묻는다.
#[cfg(target_os = "linux")]
fn created(path: &Path, _md: &fs::Metadata) -> Option<SystemTime> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st = std::mem::MaybeUninit::<libc::statx>::zeroed();
    // SAFETY: path 는 NUL 로 끝나고 st 는 statx 하나를 담을 수 있다. 모두 0 인 값도 올바른 statx 다.
    let st = unsafe {
        let flags = libc::AT_SYMLINK_NOFOLLOW;
        let want = libc::STATX_BTIME;
        if libc::statx(libc::AT_FDCWD, path.as_ptr(), flags, want, st.as_mut_ptr()) != 0 {
            return None;
        }
        st.assume_init()
    };
    if st.stx_mask & libc::STATX_BTIME == 0 {
        return None;
    }
    let secs = u64::try_from(st.stx_btime.tv_sec).ok()?;
    let time = std::time::Duration::new(secs, st.stx_btime.tv_nsec);
    SystemTime::UNIX_EPOCH.checked_add(time)
}

/// 파일을 만든 시각. (27-01-01)
#[cfg(not(target_os = "linux"))]
fn created(_path: &Path, md: &fs::Metadata) -> Option<SystemTime> {
    md.created().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 기간은 그날 0시부터다 — 달은 날짜가 없으면 그 달의 마지막 날.
    #[test]
    fn periods_start_at_local_midnight() {
        let now = Local.with_ymd_and_hms(2026, 4, 30, 15, 20, 0).unwrap();
        let day = |p: Period| p.since(now).format("%Y-%m-%d %H:%M").to_string();
        let got: Vec<String> = PERIODS.iter().map(|(_, p)| day(*p)).collect();
        assert_eq!(
            got,
            [
                "2026-04-30 00:00",
                "2026-04-23 00:00",
                "2026-04-16 00:00",
                "2026-03-30 00:00",
                "2026-02-28 00:00",
            ]
        );
    }

    /// 기간 안의 파일만, 폴더별로 묶어 최근 것부터. 빌드 폴더와 링크는 들어가지 않는다.
    #[test]
    fn groups_recent_files_by_folder() {
        let root = std::env::temp_dir().join(format!("ndir_modified_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let now = SystemTime::now();
        let write = |rel: &str, age: u64| {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "abc").unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            let time = now - std::time::Duration::from_secs(age);
            file.set_modified(time).unwrap();
        };
        write("old.txt", 5000);
        write("new.txt", 50);
        write("newer.txt", 5);
        write("sub/deep/x.rs", 10);
        write("sub/old.rs", 9000);
        write("target/o.bin", 1);
        write(".git/index", 1);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let run = |skip| {
            let since = now - std::time::Duration::from_secs(1000);
            let cancel = AtomicBool::new(false);
            scan(vec![root.clone()], since, skip, &cancel, |_, _| {}).unwrap()
        };
        let names = |f: &Found| -> Vec<String> {
            let rel = |f: &ModFile| f.dir.join(&f.name).strip_prefix(&root).unwrap().to_owned();
            let all = f.files.iter().map(|f| rel(f).display().to_string());
            all.map(|n| n.replace('\\', "/")).collect()
        };
        let found = run(true);
        assert_eq!(names(&found), ["newer.txt", "new.txt", "sub/deep/x.rs"]);
        assert_eq!(
            rows_of(&found.files),
            [
                Row::Dir(0, 2),
                Row::File(0),
                Row::File(1),
                Row::Dir(2, 1),
                Row::File(2)
            ]
        );
        let all = names(&run(false));
        assert!(all.contains(&"target/o.bin".to_string()) && all.len() == 5);
        // 만든 시각은 방금이다(알려 주는 파일 시스템이면). 수정 시각을 바꿔도 따라가지 않는다.
        if let Some(created) = found.files[1].created {
            assert!(created + std::time::Duration::from_secs(40) > now);
        }
        let _ = fs::remove_dir_all(&root);
    }
}
