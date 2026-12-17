use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zip::ZipArchive;

pub const VIEW_LIMIT: u64 = 16 * 1024 * 1024;
/// 이진 파일을 hex 로 보여 줄 때 읽는 최대 크기.
const HEX_LIMIT: u64 = 4 * 1024 * 1024;
/// hex 한 줄에 담는 바이트 수.
const HEX_COLS: usize = 16;

/// 검색 결과 하나. `line` 은 줄 번호, `start`/`len` 은 그 줄 안의 문자 위치.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub line: usize,
    pub start: usize,
    pub len: usize,
}

pub struct ViewState {
    pub title: String,
    pub lines: Vec<String>,
    pub top: usize,
    pub hscroll: usize,
    /// 마지막 검색어. 비어 있으면 검색 중이 아니다.
    pub query: String,
    /// 검색어가 나오는 모든 위치(줄 순서, 앞에서부터).
    pub hits: Vec<Hit>,
    /// 지금 보고 있는 검색 결과의 인덱스(F3 / Shift-F3 로 움직인다).
    pub cur: usize,
    /// 이진 파일을 hex 로 보여 주는 중인지.
    pub hex: bool,
}

impl ViewState {
    /// 텍스트 파일은 그대로, 이진 파일은 hex 덤프로 읽어 보관한다.
    pub fn from_file(path: &Path) -> io::Result<ViewState> {
        let md = fs::metadata(path)?;
        if md.len() > VIEW_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("File too large ({} bytes)", md.len()),
            ));
        }
        let bytes = fs::read(path)?;
        let name = crate::fsutil::short_path(path);
        Ok(Self::from_bytes(&name, &bytes))
    }

    /// 이미 읽어 온 바이트로 뷰어 상태를 만든다(원격 파일 보기 — F2/Ctrl-V).
    pub fn from_bytes(name: &str, bytes: &[u8]) -> ViewState {
        let binary = looks_binary(bytes);
        let (lines, hex) = if binary {
            // 큰 이진 파일은 앞부분만 hex 로 보여 준다.
            let cut = bytes.len().min(HEX_LIMIT as usize);
            let mut lines = hex_lines(&bytes[..cut]);
            if cut < bytes.len() {
                lines.push(format!(
                    "... truncated: showing {cut} of {} bytes",
                    bytes.len()
                ));
            }
            (lines, true)
        } else {
            let text = String::from_utf8_lossy(bytes);
            let mut lines: Vec<String> = text.lines().map(|l| l.replace('\t', "    ")).collect();
            if lines.is_empty() {
                lines.push(String::new());
            }
            (lines, false)
        };
        ViewState {
            title: if hex {
                format!("{name} (hex)")
            } else {
                name.to_string()
            },
            lines,
            top: 0,
            hscroll: 0,
            query: String::new(),
            hits: Vec::new(),
            cur: 0,
            hex,
        }
    }

    pub fn scroll(&mut self, delta: i32, height: usize) {
        let max = self.lines.len().saturating_sub(height.max(1));
        let next = self.top as i32 + delta;
        self.top = next.clamp(0, max as i32) as usize;
    }

    pub fn hscroll(&mut self, delta: i32) {
        let next = self.hscroll as i32 + delta;
        self.hscroll = next.max(0) as usize;
    }

    pub fn goto(&mut self, end: bool, height: usize) {
        if end {
            self.top = self.lines.len().saturating_sub(height.max(1));
        } else {
            self.top = 0;
        }
    }

    /// 검색어를 정하고 결과를 다시 계산한다. 빈 검색어면 검색을 끈다.
    /// 대문자가 없는 검색어는 대소문자를 무시한다(스마트 케이스).
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
        self.hits.clear();
        self.cur = 0;
        if self.query.is_empty() {
            return;
        }
        let needle: Vec<char> = self.query.chars().collect();
        let ignore_case = !self.query.chars().any(char::is_uppercase);
        for (line_no, line) in self.lines.iter().enumerate() {
            for start in line_matches(line, &needle, ignore_case) {
                self.hits.push(Hit {
                    line: line_no,
                    start,
                    len: needle.len(),
                });
            }
        }
    }

    /// 현재 화면 위치에서 가장 가까운 검색 결과로 이동한다.
    pub fn find_from_view(&mut self, height: usize) -> bool {
        if self.hits.is_empty() {
            return false;
        }
        self.cur = self
            .hits
            .iter()
            .position(|h| h.line >= self.top)
            .unwrap_or(0);
        self.reveal(height);
        true
    }

    /// 다음(forward) / 이전 검색 결과로 이동하고 그 줄이 보이게 스크롤한다.
    pub fn find(&mut self, forward: bool, height: usize) -> bool {
        if self.hits.is_empty() {
            return false;
        }
        let len = self.hits.len();
        self.cur = if forward {
            (self.cur + 1) % len
        } else {
            (self.cur + len - 1) % len
        };
        self.reveal(height);
        true
    }

    /// 현재 결과가 화면 안에 오도록 위쪽 줄을 맞춘다.
    fn reveal(&mut self, height: usize) {
        let Some(hit) = self.hits.get(self.cur) else {
            return;
        };
        let h = height.max(1);
        if hit.line < self.top {
            self.top = hit.line;
        } else if hit.line >= self.top + h {
            self.top = hit.line + 1 - h;
        }
    }
}

/// 이진 파일로 볼지 판단한다. NUL, 제어문자 비율, 깨진 UTF-8 을 함께 본다.
fn looks_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0) {
        return true;
    }
    let control = sample
        .iter()
        .filter(|b| **b < 0x20 && !matches!(**b, b'\t' | b'\n' | b'\r' | 0x0c | 0x08))
        .count();
    if control * 10 > sample.len() {
        return true;
    }
    let text = String::from_utf8_lossy(sample);
    let chars = text.chars().count();
    let broken = text.chars().filter(|c| *c == '\u{FFFD}').count();
    broken * 100 > chars
}

/// 바이트를 16개씩 끊어 `오프셋  16진수  문자` 형태의 줄로 만든다.
fn hex_lines(bytes: &[u8]) -> Vec<String> {
    if bytes.is_empty() {
        return vec![String::new()];
    }
    let mut out = Vec::with_capacity(bytes.len().div_ceil(HEX_COLS));
    for (i, chunk) in bytes.chunks(HEX_COLS).enumerate() {
        let mut line = format!("{:08x}  ", i * HEX_COLS);
        for k in 0..HEX_COLS {
            match chunk.get(k) {
                Some(b) => line.push_str(&format!("{b:02x} ")),
                None => line.push_str("   "),
            }
            if k + 1 == HEX_COLS / 2 {
                line.push(' ');
            }
        }
        line.push(' ');
        for b in chunk {
            let c = if (0x20..0x7f).contains(b) {
                *b as char
            } else {
                '.'
            };
            line.push(c);
        }
        out.push(line);
    }
    out
}

/// 한 줄에서 바늘이 나오는 시작 위치(문자 인덱스)를 앞에서부터 모두 찾는다.
fn line_matches(line: &str, needle: &[char], ignore_case: bool) -> Vec<usize> {
    let chars: Vec<char> = line.chars().collect();
    if needle.is_empty() || needle.len() > chars.len() {
        return Vec::new();
    }
    let same = |a: char, b: char| {
        if ignore_case {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        }
    };
    let mut out = Vec::new();
    let last = chars.len() - needle.len();
    let mut i = 0;
    while i <= last {
        if needle
            .iter()
            .enumerate()
            .all(|(k, nc)| same(chars[i + k], *nc))
        {
            out.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct ZipEntry {
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    pub is_dir: bool,
}

pub struct ZipState {
    pub path: PathBuf,
    pub entries: Vec<ZipEntry>,
    pub sel: usize,
    pub offset: usize,
    /// Space로 지정된 항목 이름들
    pub marked: std::collections::HashSet<String>,
}

impl ZipState {
    /// zip 아카이브를 열어 항목 목록을 만든다.
    pub fn open(path: &Path) -> Result<ZipState, String> {
        let file = fs::File::open(path).map_err(|e| format!("Open failed: {e}"))?;
        let mut ar = ZipArchive::new(file).map_err(|e| format!("Not a zip: {e}"))?;
        let mut entries = Vec::with_capacity(ar.len());
        for i in 0..ar.len() {
            let Ok(f) = ar.by_index(i) else { continue };
            entries.push(ZipEntry {
                name: f.name().unwrap_or_default().to_string(),
                size: f.size(),
                compressed: f.compressed_size(),
                is_dir: f.is_dir(),
            });
        }
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(ZipState {
            path: path.to_path_buf(),
            entries,
            sel: 0,
            offset: 0,
            marked: std::collections::HashSet::new(),
        })
    }

    /// 현재 선택 항목을 지정/해제한다. 디렉토리는 그 하위 전체를 함께 지정한다.
    pub fn toggle_mark(&mut self) {
        let Some(e) = self.entries.get(self.sel) else {
            return;
        };
        let name = e.name.clone();
        if self.marked.contains(&name) {
            self.marked.remove(&name);
            if e.is_dir {
                let prefix = name.clone();
                let keys: Vec<String> = self
                    .marked
                    .iter()
                    .filter(|m| m.starts_with(&prefix))
                    .cloned()
                    .collect();
                for k in keys {
                    self.marked.remove(&k);
                }
            }
            return;
        }
        self.marked.insert(name.clone());
        if e.is_dir && !name.ends_with('/') {
            self.marked.remove(&name);
            self.marked.insert(format!("{name}/"));
        }
        self.move_sel(1);
    }

    /// 지정된 항목 수와 원본 크기 합계.
    pub fn marked_summary(&self) -> (usize, u64) {
        let mut count = 0usize;
        let mut bytes = 0u64;
        for e in &self.entries {
            if e.is_dir {
                continue;
            }
            if self.marked.contains(&e.name) {
                count += 1;
                bytes += e.size;
            }
        }
        if count == 0 {
            // 디렉토리만 지정된 경우도 개수에 포함한다.
            count = self.marked.len();
        }
        (count, bytes)
    }

    /// 지정된 항목만 현재 디렉토리에 풀어 준다. 지정이 없으면 전체를 푼다.
    pub fn extract_marked(&self, dir: &Path) -> Result<usize, String> {
        let file = fs::File::open(&self.path).map_err(|e| format!("Open failed: {e}"))?;
        let mut ar = ZipArchive::new(file).map_err(|e| format!("Not a zip: {e}"))?;
        let mut written = 0usize;
        for i in 0..ar.len() {
            let Ok(mut f) = ar.by_index(i) else { continue };
            let Some(rel) = f.enclosed_name() else {
                continue;
            };
            let name = f.name().unwrap_or_default().to_string();
            if !self.marked.is_empty() {
                let hit = self.marked.contains(&name)
                    || self.marked.iter().any(|m| name.starts_with(m.as_str()));
                if !hit {
                    continue;
                }
            }
            let out = dir.join(&rel);
            if f.is_dir() {
                if let Err(e) = fs::create_dir_all(&out) {
                    return Err(format!("{}: {e}", out.display()));
                }
                continue;
            }
            if let Some(parent) = out.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    return Err(format!("{}: {e}", parent.display()));
                }
            }
            let mut target = match fs::File::create(&out) {
                Ok(t) => t,
                Err(e) => return Err(format!("{}: {e}", out.display())),
            };
            if let Err(e) = std::io::copy(&mut f, &mut target) {
                return Err(format!("{}: {e}", out.display()));
            }
            written += 1;
        }
        Ok(written)
    }

    pub fn move_sel(&mut self, delta: i32) {
        if self.entries.is_empty() {
            return;
        }
        let next = self.sel as i32 + delta;
        self.sel = next.clamp(0, self.entries.len() as i32 - 1) as usize;
    }
}

pub struct MessageState {
    pub title: String,
    pub lines: Vec<String>,
    pub top: usize,
    /// 클릭하면 열리는 줄 — (줄 번호, 열 URL). 그 줄은 밑줄로 표시한다.
    pub links: Vec<(usize, String)>,
    /// 표시할 때 실제 창 폭으로 다시 접는다(긴 경로·이유를 좁은 화면에서도 자르지 않게).
    pub wrap: bool,
}

impl MessageState {
    pub fn new(title: impl Into<String>, body: &str) -> MessageState {
        MessageState {
            title: title.into(),
            lines: body.lines().map(|s| s.to_string()).collect(),
            top: 0,
            links: Vec::new(),
            wrap: false,
        }
    }

    /// 논리 줄을 주고 그리기 시점의 실제 폭으로 접히게 한다(창 크기가 바뀌어도 온전히 보인다).
    pub fn wrapped(title: impl Into<String>, lines: Vec<String>) -> MessageState {
        MessageState {
            title: title.into(),
            lines,
            top: 0,
            links: Vec::new(),
            wrap: true,
        }
    }

    /// 줄에 링크를 붙인다(그 줄을 클릭하면 `url` 을 연다).
    pub fn with_links(mut self, links: Vec<(usize, String)>) -> MessageState {
        self.links = links;
        self
    }

    /// 이 줄에 걸린 링크.
    pub fn link_at(&self, line: usize) -> Option<&str> {
        self.links
            .iter()
            .find(|(l, _)| *l == line)
            .map(|(_, u)| u.as_str())
    }

    pub fn scroll(&mut self, delta: i32) {
        let next = self.top as i32 + delta;
        self.top = next.max(0) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_shows_binary_as_hex() {
        let p = std::env::temp_dir().join("ndir_view_bin.bin");
        fs::write(&p, [0u8, 1, 2, 3]).unwrap();
        let v = ViewState::from_file(&p).unwrap();
        assert!(v.hex, "이진 파일은 hex 로 연다");
        assert!(
            v.lines[0].starts_with("00000000  00 01 02 03"),
            "{}",
            v.lines[0]
        );
        assert!(v.title.ends_with("(hex)"));
        let _ = fs::remove_file(p);
    }

    #[test]
    fn viewer_reads_text() {
        let p = std::env::temp_dir().join("ndir_view_txt.txt");
        fs::write(&p, "a\nb\n").unwrap();
        let v = ViewState::from_file(&p).unwrap();
        assert!(!v.hex);
        assert_eq!(v.lines.len(), 2);
        let _ = fs::remove_file(p);
    }

    fn search_view(lines: &[&str]) -> ViewState {
        ViewState {
            title: "t".to_string(),
            lines: lines.iter().map(|s| s.to_string()).collect(),
            top: 0,
            hscroll: 0,
            query: String::new(),
            hits: Vec::new(),
            cur: 0,
            hex: false,
        }
    }

    #[test]
    fn search_ignores_case_for_lowercase_query() {
        let mut v = search_view(&["first ERROR here", "second error here", "nothing"]);
        v.set_query("error");
        assert_eq!(v.hits.len(), 2, "소문자만 있으면 대소문자를 무시한다");
        assert_eq!(
            v.hits[0],
            Hit {
                line: 0,
                start: 6,
                len: 5
            }
        );
    }

    #[test]
    fn search_keeps_case_for_uppercase_query() {
        let mut v = search_view(&["first ERROR here", "second error here"]);
        v.set_query("Error");
        assert!(
            v.hits.is_empty(),
            "대문자가 섞이면 정확히 일치하는 것만 찾는다"
        );
    }

    #[test]
    fn find_moves_between_hits_and_wraps() {
        let mut v = search_view(&["x", "hit", "x", "hit"]);
        v.set_query("hit");
        assert_eq!(v.hits.len(), 2);
        assert_eq!(v.cur, 0);
        assert!(v.find(true, 2));
        assert_eq!(v.cur, 1, "F3 은 다음 결과로");
        assert!(v.find(true, 2));
        assert_eq!(v.cur, 0, "마지막에서 다음은 처음으로 돌아온다");
        assert!(v.find(false, 2));
        assert_eq!(v.cur, 1, "Shift-F3 은 이전 결과로");
    }

    #[test]
    fn find_scrolls_the_hit_into_view() {
        let mut v = search_view(&["a", "b", "c", "d", "e", "needle"]);
        v.set_query("needle");
        v.find_from_view(2);
        assert!(v.top <= 5 && 5 < v.top + 2, "결과 줄이 화면 안에 와야 한다");
    }

    #[test]
    fn hit_ranges_are_grouped_by_line() {
        let mut v = search_view(&["ab ab", "ab"]);
        v.set_query("ab");
        assert_eq!(v.hits.iter().filter(|h| h.line == 0).count(), 2);
        assert_eq!(v.hits.iter().filter(|h| h.line == 1).count(), 1);
    }
}
