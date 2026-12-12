use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use zip::ZipArchive;

const VIEW_LIMIT: u64 = 16 * 1024 * 1024;

pub struct ViewState {
    pub title: String,
    pub lines: Vec<String>,
    pub top: usize,
    pub hscroll: usize,
}

impl ViewState {
    /// 텍스트 파일을 읽어 라인 단위로 보관한다.
    pub fn from_file(path: &Path) -> io::Result<ViewState> {
        let md = fs::metadata(path)?;
        if md.len() > VIEW_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("File too large ({} bytes)", md.len()),
            ));
        }
        if !crate::fsutil::looks_text(path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Not a text file",
            ));
        }
        let bytes = fs::read(path)?;
        let text = String::from_utf8_lossy(&bytes);
        let mut lines = Vec::new();
        for line in text.lines() {
            lines.push(line.replace('\t', "    "));
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        Ok(ViewState {
            title: crate::fsutil::short_path(path),
            lines,
            top: 0,
            hscroll: 0,
        })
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
        let Some(e) = self.entries.get(self.sel) else { return };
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
            let Some(rel) = f.enclosed_name() else { continue };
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
}

impl MessageState {
    pub fn new(title: impl Into<String>, body: &str) -> MessageState {
        MessageState {
            title: title.into(),
            lines: body.lines().map(|s| s.to_string()).collect(),
            top: 0,
        }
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
    fn viewer_rejects_binary() {
        let p = std::env::temp_dir().join("ndir_view_bin.bin");
        fs::write(&p, [0u8, 1, 2, 3]).unwrap();
        let r = ViewState::from_file(&p);
        assert!(r.is_err());
        let _ = fs::remove_file(p);
    }

    #[test]
    fn viewer_reads_text() {
        let p = std::env::temp_dir().join("ndir_view_txt.txt");
        fs::write(&p, "a\nb\n").unwrap();
        let v = ViewState::from_file(&p).unwrap();
        assert_eq!(v.lines.len(), 2);
        let _ = fs::remove_file(p);
    }
}
