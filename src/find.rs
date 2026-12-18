//! 폴더 아래에서 파일을 찾는다 (Ctrl-F).
//!
//! 이름 무늬(`*.log`, `report*`)로 찾고, 원하면 파일 안의 문자열까지 본다.
//! 찾는 일은 백그라운드 스레드가 하고 UI 는 결과를 받아들이기만 한다.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// 내용 검색에서 읽는 파일 크기 상한.
const CONTENT_LIMIT: u64 = 4 * 1024 * 1024;
/// 이진 파일 판별 표본 크기.
const SNIFF_LEN: usize = 8192;
/// 결과 전체 상한(메모리 폭주 방지).
const MAX_HITS: usize = 2000;
/// 한 파일에서 남기는 줄 수 상한.
const MAX_LINES_PER_FILE: usize = 50;
/// 진행 알림 주기(살펴본 항목 수).
const PROGRESS_EVERY: usize = 200;
/// 한 번에 보내는 결과 묶음 크기.
const BATCH: usize = 32;
/// 목록에 보여 줄 미리보기 길이(글자 수).
pub const PREVIEW_CHARS: usize = 90;

/// 찾은 항목 하나. `line` 이 0 이면 이름만 맞은 것이다.
#[derive(Clone, Debug)]
pub struct FindHit {
    pub path: PathBuf,
    pub line: usize,
    pub preview: String,
}

/// 찾기 스레드가 보내는 소식.
pub enum FindMsg {
    Hits(Vec<FindHit>),
    Progress(usize),
    Done { scanned: usize, truncated: bool },
}

/// 찾기 입력창에서 지금 고른 칸.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindField {
    Pattern,
    Toggle,
    Text,
}

/// 찾기 입력창 상태.
pub struct FindState {
    pub pattern: String,
    pub text: String,
    /// 파일 안의 문자열까지 볼지.
    pub content: bool,
    pub focus: FindField,
    pub cursor: usize,
}

impl FindState {
    /// 지금 칸에 알맞은 커서 위치로 옮긴다.
    pub fn focus_field(&mut self, field: FindField) {
        self.focus = field;
        self.cursor = match field {
            FindField::Pattern => self.pattern.chars().count(),
            FindField::Text => self.text.chars().count(),
            FindField::Toggle => 0,
        };
    }

    /// Tab / Shift-Tab 으로 칸을 돈다. 문자열 찾기가 꺼져 있으면 Text 칸은 건너뛴다.
    pub fn cycle_field(&mut self, forward: bool) {
        let mut order = vec![FindField::Pattern, FindField::Toggle];
        if self.content {
            order.push(FindField::Text);
        }
        let cur = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = if forward {
            (cur + 1) % order.len()
        } else {
            (cur + order.len() - 1) % order.len()
        };
        self.focus_field(order[next]);
    }

    /// 지금 칸의 글자를 고친다(문자열 찾기를 켜야 Text 칸에 넣을 수 있다).
    pub fn buffer_mut(&mut self) -> Option<(&mut String, &mut usize)> {
        match self.focus {
            FindField::Pattern => Some((&mut self.pattern, &mut self.cursor)),
            FindField::Text if self.content => Some((&mut self.text, &mut self.cursor)),
            _ => None,
        }
    }
}

/// 찾기 결과 목록 상태.
pub struct FindResultsState {
    pub root: PathBuf,
    pub pattern: String,
    pub text: String,
    pub hits: Vec<FindHit>,
    pub sel: usize,
    pub offset: usize,
    pub scanned: usize,
    pub done: bool,
    pub truncated: bool,
    pub cancel: Arc<AtomicBool>,
    pub rx: Receiver<FindMsg>,
}

impl FindResultsState {
    /// 검색을 시작하고 결과 목록 상태를 만든다.
    pub fn start(root: PathBuf, pattern: String, text: String, content: bool) -> FindResultsState {
        let query_text = if content { text } else { String::new() };
        let (rx, cancel) = spawn_find(root.clone(), pattern.clone(), query_text.clone());
        FindResultsState {
            root,
            pattern,
            text: query_text,
            hits: Vec::new(),
            sel: 0,
            offset: 0,
            scanned: 0,
            done: false,
            truncated: false,
            cancel,
            rx,
        }
    }

    /// 스레드가 보낸 소식을 지금까지 모은다. 새 소식이 있었으면 true.
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.rx.try_recv() {
                Ok(FindMsg::Hits(hits)) => {
                    self.hits.extend(hits);
                    changed = true;
                }
                Ok(FindMsg::Progress(scanned)) => {
                    self.scanned = scanned;
                    changed = true;
                }
                Ok(FindMsg::Done { scanned, truncated }) => {
                    self.scanned = scanned;
                    self.truncated = truncated;
                    self.done = true;
                    changed = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.done = true;
                    changed = true;
                    break;
                }
            }
        }
        changed
    }

    /// 검색을 그만두게 한다.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// 목록에 보여 줄 한 줄.
    pub fn line_text(&self, i: usize) -> String {
        let Some(hit) = self.hits.get(i) else {
            return String::new();
        };
        let rel = hit
            .path
            .strip_prefix(&self.root)
            .unwrap_or(&hit.path)
            .display()
            .to_string();
        if hit.line == 0 {
            rel
        } else {
            format!("{rel}:{}  {}", hit.line, hit.preview)
        }
    }
}

/// 폴더 아래를 훑어 이름(과 내용)으로 파일을 찾는다.
/// 결과는 `FindMsg` 로 흘려보내고, 취소되면 조용히 끝난다.
pub fn spawn_find(
    root: PathBuf,
    pattern: String,
    text: String,
) -> (Receiver<FindMsg>, Arc<AtomicBool>) {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    std::thread::spawn(move || {
        let want_content = !text.trim().is_empty();
        let needle = text.trim().to_lowercase();
        let pat = pattern.trim().to_string();
        let mut stack = vec![root];
        let mut scanned = 0usize;
        let mut total_hits = 0usize;
        let mut batch: Vec<FindHit> = Vec::new();
        let mut truncated = false;
        while let Some(dir) = stack.pop() {
            if cancel_worker.load(Ordering::Relaxed) {
                return;
            }
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                if cancel_worker.load(Ordering::Relaxed) {
                    return;
                }
                let path = entry.path();
                let Ok(md) = fs::symlink_metadata(&path) else {
                    continue;
                };
                scanned += 1;
                if scanned % PROGRESS_EVERY == 0 {
                    let _ = tx.send(FindMsg::Progress(scanned));
                }
                if md.is_dir() {
                    // 심볼릭 링크는 따라가지 않는다(무한 반복 방지).
                    if !md.file_type().is_symlink() {
                        stack.push(path);
                    }
                    continue;
                }
                if !md.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if !pat.is_empty() && !crate::fsutil::matches_filter(&name, &pat) {
                    continue;
                }
                if want_content {
                    if md.len() > CONTENT_LIMIT {
                        continue;
                    }
                    for (line, preview) in scan_file(&path, &needle) {
                        batch.push(FindHit {
                            path: path.clone(),
                            line,
                            preview,
                        });
                    }
                } else {
                    batch.push(FindHit {
                        path,
                        line: 0,
                        preview: String::new(),
                    });
                }
                if batch.len() >= BATCH {
                    total_hits += batch.len();
                    let _ = tx.send(FindMsg::Hits(std::mem::take(&mut batch)));
                    if total_hits >= MAX_HITS {
                        truncated = true;
                        break;
                    }
                }
            }
            if truncated {
                break;
            }
        }
        if !batch.is_empty() {
            let _ = tx.send(FindMsg::Hits(batch));
        }
        let _ = tx.send(FindMsg::Done { scanned, truncated });
    });
    (rx, cancel)
}

/// 한 파일에서 바늘이 나오는 줄을 모은다(이진 파일은 건너뛴다).
fn scan_file(path: &Path, needle: &str) -> Vec<(usize, String)> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let sniff = &bytes[..bytes.len().min(SNIFF_LEN)];
    if sniff.contains(&0) {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if out.len() >= MAX_LINES_PER_FILE {
            break;
        }
        if line.to_lowercase().contains(needle) {
            out.push((i + 1, preview(line)));
        }
    }
    out
}

/// 줄에서 앞뒤 공백을 털고 너무 길면 자른다.
fn preview(line: &str) -> String {
    let t = line.trim();
    if t.chars().count() <= PREVIEW_CHARS {
        return t.to_string();
    }
    let mut s: String = t.chars().take(PREVIEW_CHARS).collect();
    s.push('…');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("ndir_find_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("sub")).unwrap();
        p
    }

    fn collect(state: &mut FindResultsState) -> Vec<FindHit> {
        let start = std::time::Instant::now();
        while !state.done && start.elapsed() < std::time::Duration::from_secs(10) {
            state.pump();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        state.hits.clone()
    }

    #[test]
    fn finds_files_by_name_pattern() {
        let dir = tmpdir("name");
        fs::write(dir.join("a.log"), "one\n").unwrap();
        fs::write(dir.join("b.txt"), "two\n").unwrap();
        fs::write(dir.join("sub").join("c.log"), "three\n").unwrap();
        let mut st =
            FindResultsState::start(dir.clone(), "*.log".to_string(), String::new(), false);
        let hits = collect(&mut st);
        let mut names: Vec<String> = hits.iter().map(|h| h.path.display().to_string()).collect();
        names.sort();
        assert_eq!(names.len(), 2, "*.log 두 개: {names:?}");
        assert!(names[0].ends_with("a.log") || names[0].ends_with("c.log"));
        assert!(
            hits.iter().all(|h| h.line == 0),
            "내용 검색이 꺼져 있으면 줄 정보가 없다"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// `ab*.log` 처럼 앞뒤가 붙은 무늬도 그대로 맞는다.
    #[test]
    fn glob_with_prefix_and_suffix() {
        let dir = tmpdir("glob");
        fs::write(dir.join("ab1.log"), "x").unwrap();
        fs::write(dir.join("abc.log"), "y").unwrap();
        fs::write(dir.join("ab1.txt"), "z").unwrap();
        fs::write(dir.join("xab.log"), "w").unwrap();
        let mut st =
            FindResultsState::start(dir.clone(), "ab*.log".to_string(), String::new(), false);
        let hits = collect(&mut st);
        let mut names: Vec<String> = hits
            .iter()
            .map(|h| h.path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["ab1.log", "abc.log"],
            "ab 로 시작하고 .log 로 끝나는 것만"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_lines_inside_files() {
        let dir = tmpdir("content");
        fs::write(dir.join("a.log"), "first\nERROR disk\nthird\n").unwrap();
        fs::write(dir.join("b.log"), "nothing here\n").unwrap();
        let mut st =
            FindResultsState::start(dir.clone(), "*.log".to_string(), "error".to_string(), true);
        let hits = collect(&mut st);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].line, 2, "둘째 줄");
        assert!(hits[0].preview.contains("ERROR disk"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_search_skips_binary_and_ignores_case() {
        let dir = tmpdir("binary");
        fs::write(dir.join("bin.dat"), [0u8, 1, b'E', b'R', b'R']).unwrap();
        fs::write(dir.join("text.txt"), "Hello Error\n").unwrap();
        let mut st = FindResultsState::start(dir.clone(), String::new(), "error".to_string(), true);
        let hits = collect(&mut st);
        assert_eq!(hits.len(), 1, "이진 파일은 건너뛴다: {hits:?}");
        assert!(hits[0].path.ends_with("text.txt"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_text_shows_relative_path_and_line() {
        let dir = tmpdir("line");
        fs::write(dir.join("sub").join("x.log"), "boom\n").unwrap();
        let mut st =
            FindResultsState::start(dir.clone(), "*.log".to_string(), String::new(), false);
        let hits = collect(&mut st);
        assert_eq!(hits.len(), 1);
        let expected = std::path::Path::new("sub")
            .join("x.log")
            .display()
            .to_string();
        assert_eq!(st.line_text(0), expected, "OS 경로 구분자로 표시한다");
        let _ = fs::remove_dir_all(&dir);
    }
}
