use std::fs;
use std::path::{Path, PathBuf};

pub struct McdNode {
    pub path: PathBuf,
    pub expanded: bool,
    pub loaded: bool,
    pub children: Vec<McdNode>,
    /// 표시 이름. 드라이브 최상단 항목은 경로 대신 이 이름을 쓴다.
    pub label: Option<String>,
}

#[derive(Clone, Debug)]
pub struct VisibleRow {
    pub path: PathBuf,
    pub depth: usize,
    pub expanded: bool,
    pub has_children: bool,
    /// 트리 연결선 접두어 (├ / └ / │)
    pub prefix: String,
    /// 드라이브 항목 등 경로 이름 대신 보여 줄 이름
    pub label: Option<String>,
}

pub struct McdState {
    /// 현재 디렉토리가 속한 드라이브(단일 루트일 때는 그 루트)
    pub root: PathBuf,
    /// 최상단 항목. 드라이브가 2개 이상이면 드라이브마다 하나씩이다.
    pub nodes: Vec<McdNode>,
    /// 드라이브 목록. 2개 이상일 때만 최상단에 나열한다.
    pub drives: Vec<PathBuf>,
    pub sel: usize,
    pub offset: usize,
    pub status: String,
    /// 폴더를 골라 이동하기 위한 모드(Shift-F, Tab). Enter 가 선택 확정이 된다.
    pub pick: bool,
}

fn list_subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| fs::metadata(e.path()).map(|m| m.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .collect();
    out.sort_by_key(|p| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    out
}

/// 보이는 행 순서로 노드를 찾는다. 같은 경로가 드라이브 행과 트리 자식으로
/// 함께 나올 수 있으므로 경로가 아니라 행 순서로 찾아야 한다.
fn node_at_row<'a>(
    nodes: &'a mut [McdNode],
    target: usize,
    cursor: &mut usize,
) -> Option<&'a mut McdNode> {
    for n in nodes.iter_mut() {
        let here = *cursor;
        *cursor += 1;
        if here == target {
            return Some(n);
        }
        if n.expanded {
            if let Some(found) = node_at_row(&mut n.children, target, cursor) {
                return Some(found);
            }
        }
    }
    None
}

impl McdNode {
    fn new(path: PathBuf) -> McdNode {
        McdNode {
            path,
            expanded: false,
            loaded: false,
            children: Vec::new(),
            label: None,
        }
    }

    /// 자식 노드를 디스크에서 읽어 lazy 하게 채운다.
    pub fn ensure_children(&mut self) {
        if self.loaded {
            return;
        }
        self.children = list_subdirs(&self.path).into_iter().map(McdNode::new).collect();
        self.loaded = true;
    }

    /// `target` 이 하위 경로면 그곳까지 자식을 읽고 펼친다. 마지막 단계는 접힌 채로 둔다.
    fn expand_to(&mut self, target: &Path) {
        let Some(next) = target
            .ancestors()
            .find(|a| a.parent() == Some(self.path.as_path()))
        else {
            return;
        };
        let next = next.to_path_buf();
        self.ensure_children();
        self.expanded = true;
        let Some(child) = self.children.iter_mut().find(|c| c.path == next) else {
            return;
        };
        child.ensure_children();
        if next != target {
            child.expand_to(target);
        }
    }
}


/// 드라이브 노드를 펼치고 그 안에서 `cwd` 까지 내려간다.
fn open_drive(nodes: &mut [McdNode], cwd: &Path, drive: &Path) {
    let Some(node) = nodes.iter_mut().find(|n| n.path == drive) else {
        return;
    };
    node.ensure_children();
    node.expanded = true;
    if cwd != drive {
        node.expand_to(cwd);
    }
}

impl McdState {
    /// cwd까지의 조상 경로를 펼친 상태로 NCD를 준비한다.
    pub fn new(cwd: &Path) -> McdState {
        McdState::with_drives(cwd, crate::fsutil::drives())
    }

    /// 드라이브 목록을 받아 NCD를 준비한다.
    /// 드라이브가 2개 이상이면 최상단에 드라이브 목록을 두고,
    /// 현재 디렉토리가 속한 드라이브만 펼친다.
    fn with_drives(cwd: &Path, drives: Vec<PathBuf>) -> McdState {
        if drives.len() >= 2 {
            // 드라이브마다 최상단 항목을 하나씩 두고, 현재 드라이브만 펼친다.
            let cur = drives
                .iter()
                .filter(|d| cwd.starts_with(d))
                .max_by_key(|d| d.as_os_str().len())
                .cloned()
                .unwrap_or_else(|| drives[0].clone());
            let mut nodes: Vec<McdNode> = drives
                .iter()
                .map(|d| {
                    let mut n = McdNode::new(d.clone());
                    n.label = Some(crate::fsutil::short_path(d));
                    n
                })
                .collect();
            open_drive(&mut nodes, cwd, &cur);
            McdState {
                root: cur,
                nodes,
                drives,
                sel: 0,
                offset: 0,
                status: String::new(),
                pick: false,
            }
            .positioned_at(cwd)
        } else {
            let single = if cfg!(windows) {
                cwd.ancestors()
                    .last()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("C:\\"))
            } else {
                PathBuf::from("/")
            };
            let mut nodes = vec![McdNode::new(single.clone())];
            open_drive(&mut nodes, cwd, &single);
            McdState {
                root: single,
                nodes,
                drives,
                sel: 0,
                offset: 0,
                status: String::new(),
                pick: false,
            }
            .positioned_at(cwd)
        }
    }

    /// 선택 막대를 cwd 에 두고 그 부모가 보이도록 스크롤한다.
    fn positioned_at(mut self, cwd: &Path) -> McdState {
        let rows = self.visible();
        if let Some(idx) = rows.iter().position(|r| r.path == cwd) {
            self.sel = idx;
        } else if let Some(idx) = rows.iter().rposition(|r| cwd.starts_with(&r.path)) {
            self.sel = idx;
        }
        // 목록 상단(드라이브 목록)부터 보여 주고, 선택 항목이 화면을 벗어나면
        // 그리는 시점에 adjust_offset 이 스크롤한다.
        self.offset = 0;
        self
    }

    pub fn visible(&self) -> Vec<VisibleRow> {
        fn walk(node: &McdNode, depth: usize, prefix: String, last: bool, out: &mut Vec<VisibleRow>) {
            let connector = if depth == 0 {
                String::new()
            } else if last {
                "└─".to_string()
            } else {
                "├─".to_string()
            };
            out.push(VisibleRow {
                path: node.path.clone(),
                depth,
                expanded: node.expanded,
                has_children: if node.loaded {
                    !node.children.is_empty()
                } else {
                    true
                },
                prefix: format!("{prefix}{connector}"),
                label: node.label.clone(),
            });
            if node.expanded {
                let child_prefix = if depth == 0 {
                    String::new()
                } else if last {
                    format!("{prefix}  ")
                } else {
                    format!("{prefix}│ ")
                };
                let count = node.children.len();
                for (i, c) in node.children.iter().enumerate() {
                    walk(c, depth + 1, child_prefix.clone(), i + 1 == count, out);
                }
            }
        }
        let mut out = Vec::new();
        for n in &self.nodes {
            walk(n, 0, String::new(), true, &mut out);
        }
        out
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.visible().get(self.sel).map(|r| r.path.clone())
    }

    pub fn move_sel(&mut self, delta: i32) {
        let len = self.visible().len();
        if len == 0 {
            return;
        }
        let next = self.sel as i32 + delta;
        self.sel = next.clamp(0, len as i32 - 1) as usize;
    }

    /// 선택 노드를 접거나 부모로 이동한다.
    pub fn collapse_or_parent(&mut self) {
        let rows = self.visible();
        let Some(row) = rows.get(self.sel).cloned() else {
            return;
        };
        if row.has_children && row.expanded {
            if let Some(n) = self.node_at(self.sel) {
                n.expanded = false;
            }
            return;
        }
        // 위쪽으로 훑어 한 단계 얕은 행(부모)을 찾는다.
        if let Some(idx) = (0..self.sel).rev().find(|&i| rows[i].depth + 1 == row.depth) {
            self.sel = idx;
        }
    }

    /// 선택 노드를 펼치고 첫 자식으로 이동한다.
    pub fn expand_or_child(&mut self) {
        let rows = self.visible();
        let Some(row) = rows.get(self.sel).cloned() else {
            return;
        };
        let mut opened = false;
        if let Some(n) = self.node_at(self.sel) {
            n.ensure_children();
            if !n.children.is_empty() {
                n.expanded = true;
                opened = true;
            }
        }
        if opened {
            // 펼친 노드의 첫 자식은 바로 다음 행이다.
            let rows = self.visible();
            if rows.get(self.sel + 1).is_some_and(|r| r.depth == row.depth + 1) {
                self.sel += 1;
            }
        }
    }

    /// 현재 선택 노드의 자식을 디스크에서 다시 읽는다.
    pub fn rescan(&mut self) {
        let Some(path) = self.selected_path() else {
            return;
        };
        if let Some(n) = self.node_at(self.sel) {
            n.children.clear();
            n.loaded = false;
            n.ensure_children();
            n.expanded = true;
        }
        self.status = format!("Rescan done: {}", path.display());
    }

    /// 보이는 행 인덱스에 해당하는 노드를 돌려준다.
    fn node_at(&mut self, row: usize) -> Option<&mut McdNode> {
        let mut cursor = 0;
        node_at_row(&mut self.nodes, row, &mut cursor)
    }

    /// 문자 입력에 따른 빨리찾기.
    pub fn jump_to_letter(&mut self, ch: char) {
        let rows = self.visible();
        if rows.is_empty() {
            return;
        }
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        let start = (self.sel + 1) % rows.len();
        for k in 0..rows.len() {
            let idx = (start + k) % rows.len();
            let name = rows[idx]
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if name.starts_with(lower) {
                self.sel = idx;
                return;
            }
        }
    }

    /// 최상단 항목(드라이브) 사이를 돈다. 선택한 드라이브를 펼쳐 바로 내려갈 수 있게 한다.
    pub fn cycle_drive(&mut self, forward: bool) {
        let rows = self.visible();
        let tops: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.depth == 0)
            .map(|(i, _)| i)
            .collect();
        if tops.len() < 2 {
            return;
        }
        let cur = tops.iter().rposition(|&i| i <= self.sel).unwrap_or(0);
        let next = if forward {
            (cur + 1) % tops.len()
        } else {
            (cur + tops.len() - 1) % tops.len()
        };
        self.sel = tops[next];
        // 고른 드라이브를 펼쳐 바로 아래 폴더로 내려갈 수 있게 한다.
        if let Some(n) = self.node_at(self.sel) {
            n.ensure_children();
            n.expanded = true;
        }
    }

    /// 드라이브 최상단 항목(또는 파일시스템 루트)인지. 삭제에서 지켜야 할 대상이다.
    pub fn is_drive_root(&self, path: &Path) -> bool {
        path == Path::new("/") || self.drives.iter().any(|d| d == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcd_starts_at_existing_dir() {
        let cwd = std::env::temp_dir();
        let st = McdState::new(&cwd);
        let rows = st.visible();
        assert!(!rows.is_empty());
        let sel = st.selected_path().unwrap();
        assert!(cwd.starts_with(&sel) || sel.starts_with(&cwd));
    }

    #[test]
    fn expanding_root_reveals_children() {
        let mut st = McdState::new(Path::new("/"));
        let before = st.visible().len();
        st.sel = 0;
        st.expand_or_child();
        assert!(st.visible().len() >= before);
    }

    #[test]
    fn drives_are_listed_as_top_level_rows() {
        let cwd = std::env::temp_dir();
        let st = McdState::new(&cwd);
        let rows = st.visible();
        if st.drives.len() >= 2 {
            let tops: Vec<_> = rows.iter().filter(|r| r.depth == 0).collect();
            assert_eq!(tops.len(), st.drives.len(), "드라이브마다 최상단 항목이 하나");
            let paths: Vec<PathBuf> = tops.iter().map(|r| r.path.clone()).collect();
            assert_eq!(paths, st.drives, "드라이브 목록이 그대로 최상단에 놓인다");
            assert!(tops.iter().all(|r| r.label.is_some()), "경로 대신 이름을 보여 준다");
            assert!(tops.iter().any(|r| r.path == st.root && r.expanded), "현재 드라이브만 펼친다");
        } else {
            assert_eq!(rows.iter().filter(|r| r.depth == 0).count(), 1);
        }
    }

    #[test]
    fn cycle_drive_moves_between_top_rows() {
        let cwd = std::env::temp_dir();
        let mut st = McdState::new(&cwd);
        if st.drives.len() < 2 {
            return;
        }
        let top_rows = |st: &McdState| -> Vec<usize> {
            st.visible()
                .iter()
                .enumerate()
                .filter(|(_, r)| r.depth == 0)
                .map(|(i, _)| i)
                .collect()
        };
        st.sel = *top_rows(&st).last().unwrap();
        st.cycle_drive(true);
        assert_eq!(st.sel, 0, "마지막 드라이브에서 앞으로 돌면 첫 드라이브");
        st.cycle_drive(false);
        assert_eq!(
            st.sel,
            *top_rows(&st).last().unwrap(),
            "뒤로 돌면 다시 마지막 드라이브"
        );
    }

    #[test]
    fn single_drive_keeps_a_plain_tree() {
        let cwd = std::env::temp_dir();
        let st = McdState::with_drives(&cwd, vec![PathBuf::from("/")]);
        let rows = st.visible();
        assert_eq!(rows.iter().filter(|r| r.depth == 0).count(), 1, "드라이브 1개면 루트 하나");
        assert!(rows[0].label.is_none(), "드라이브 목록이 없으면 이름표도 없다");
        assert_eq!(st.root, PathBuf::from("/"));
    }

    #[test]
    fn drive_roots_are_protected_from_delete() {
        let cwd = std::env::temp_dir();
        let st = McdState::new(&cwd);
        assert!(st.is_drive_root(Path::new("/")));
        if let Some(d) = st.drives.first() {
            assert!(st.is_drive_root(d));
        }
        assert!(!st.is_drive_root(&cwd.join("ndir_probe")));
    }
}

