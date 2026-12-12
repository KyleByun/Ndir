use std::fs;
use std::path::{Path, PathBuf};

pub struct McdNode {
    pub path: PathBuf,
    pub expanded: bool,
    pub loaded: bool,
    pub children: Vec<McdNode>,
}

#[derive(Clone, Debug)]
pub struct VisibleRow {
    pub path: PathBuf,
    pub depth: usize,
    pub expanded: bool,
    pub has_children: bool,
    /// 트리 연결선 접두어 (├ / └ / │)
    pub prefix: String,
}

pub struct McdState {
    pub root: PathBuf,
    pub nodes: Vec<McdNode>,
    pub sel: usize,
    pub offset: usize,
    pub status: String,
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

fn find_node_mut<'a>(nodes: &'a mut [McdNode], target: &Path) -> Option<&'a mut McdNode> {
    for n in nodes.iter_mut() {
        if n.path == target {
            return Some(n);
        }
        if target.starts_with(&n.path) {
            if let Some(found) = find_node_mut(&mut n.children, target) {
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
}

impl McdState {
    /// cwd까지의 조상 경로를 펼친 상태로 NCD를 준비한다.
    pub fn new(cwd: &Path) -> McdState {
        let root_path = if cfg!(windows) {
            cwd.ancestors()
                .last()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("C:\\"))
        } else {
            PathBuf::from("/")
        };
        let mut root = McdNode::new(root_path.clone());
        root.ensure_children();
        root.expanded = true;
        let chain: Vec<PathBuf> = cwd
            .ancestors()
            .filter(|p| p.starts_with(&root_path))
            .map(Path::to_path_buf)
            .collect();
        for anc in chain.into_iter().rev() {
            if anc == root_path {
                continue;
            }
            let parent = match anc.parent() {
                Some(p) => p.to_path_buf(),
                None => break,
            };
            let mut nodes = vec![root];
            if let Some(node) = find_node_mut(&mut nodes, &parent) {
                node.ensure_children();
                node.expanded = true;
                if let Some(child) = node.children.iter_mut().find(|c| c.path == anc) {
                    child.ensure_children();
                    if anc != cwd {
                        child.expanded = true;
                    }
                }
            }
            root = nodes.pop().expect("root");
        }
        let mut st = McdState {
            root: root_path,
            nodes: vec![root],
            sel: 0,
            offset: 0,
            status: String::new(),
        };
        let rows = st.visible();
        if let Some(idx) = rows.iter().position(|r| r.path == cwd) {
            st.sel = idx;
        } else if let Some(idx) = rows.iter().rposition(|r| cwd.starts_with(&r.path)) {
            st.sel = idx;
        }
        // 처음에는 현재 디렉토리와 그 부모가 보이도록 스크롤한다.
        let rows = st.visible();
        st.offset = rows
            .get(st.sel)
            .and_then(|r| r.path.parent().map(Path::to_path_buf))
            .and_then(|p| rows.iter().position(|r| r.path == p))
            .map(|i| i.saturating_sub(2))
            .unwrap_or(0);
        st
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
        let Some(row) = rows.get(self.sel) else { return };
        if row.has_children && row.expanded {
            let path = row.path.clone();
            if let Some(n) = find_node_mut(&mut self.nodes, &path) {
                n.expanded = false;
            }
            return;
        }
        if let Some(parent) = row.path.parent() {
            let parent = parent.to_path_buf();
            if let Some(idx) = rows.iter().position(|r| r.path == parent) {
                self.sel = idx;
            }
        }
    }

    /// 선택 노드를 펼치고 첫 자식으로 이동한다.
    pub fn expand_or_child(&mut self) {
        let rows = self.visible();
        let Some(row) = rows.get(self.sel).cloned() else { return };
        let mut has_child = false;
        if let Some(n) = find_node_mut(&mut self.nodes, &row.path) {
            n.ensure_children();
            if !n.children.is_empty() {
                n.expanded = true;
                has_child = true;
            }
        }
        if has_child {
            let rows = self.visible();
            if let Some(idx) = rows.iter().position(|r| {
                r.depth == row.depth + 1 && r.path.parent() == Some(row.path.as_path())
            }) {
                self.sel = idx;
            }
        }
    }

    /// 현재 선택 노드의 자식을 디스크에서 다시 읽는다.
    pub fn rescan(&mut self) {
        let Some(path) = self.selected_path() else { return };
        if let Some(n) = find_node_mut(&mut self.nodes, &path) {
            n.children.clear();
            n.loaded = false;
            n.ensure_children();
            n.expanded = true;
        }
        self.status = format!("Rescan done: {}", path.display());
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

    /// 다른 루트(드라이브)로 전환한다.
    pub fn set_root(&mut self, root: PathBuf) {
        let mut node = McdNode::new(root.clone());
        node.ensure_children();
        node.expanded = true;
        self.root = root;
        self.nodes = vec![node];
        self.sel = 0;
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
}

