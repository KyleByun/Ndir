use std::fs;
use std::path::{Path, PathBuf};

/// NCD 상태 메시지를 보여 주는 시간(초).
const STATUS_SECONDS: u64 = 4;

pub struct McdNode {
    pub path: PathBuf,
    pub expanded: bool,
    pub loaded: bool,
    pub children: Vec<McdNode>,
    /// 표시 이름. 드라이브 최상단 항목은 경로 대신 이 이름을 쓴다.
    pub label: Option<String>,
    /// F9 로 잰 하위 포함 크기(바이트). 아직 안 쟀으면 None.
    pub size: Option<u64>,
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
    /// F9 로 잰 하위 포함 크기(바이트).
    pub size: Option<u64>,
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
    /// 상태 메시지를 언제까지 보여 줄지. 지나면 지우고 하단 안내로 돌아간다.
    pub status_until: Option<std::time::Instant>,
    /// 폴더를 골라 이동하기 위한 모드(Shift-F, Tab). Enter 가 선택 확정이 된다.
    pub pick: bool,
    /// 숨김(.으로 시작) 폴더를 트리에 보여 줄지.
    pub show_hidden: bool,
    /// 목적지 고르기(copy/move/QCD 등록)로 연 것이면 커서 쪽에 붙여 띄운다.
    pub anchored: bool,
}

fn list_subdirs(dir: &Path, show_hidden: bool) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| show_hidden || !e.file_name().to_string_lossy().starts_with('.'))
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
            size: None,
        }
    }

    /// 자식 노드를 디스크에서 읽어 lazy 하게 채운다.
    pub fn ensure_children(&mut self, show_hidden: bool) {
        if self.loaded {
            return;
        }
        self.children = list_subdirs(&self.path, show_hidden)
            .into_iter()
            .map(McdNode::new)
            .collect();
        self.loaded = true;
    }

    /// 읽어 둔 자식을 버려 다음에 다시 읽게 한다(숨김 표시를 바꿀 때).
    fn drop_children(&mut self) {
        self.children.clear();
        self.loaded = false;
    }

    /// `target` 이 하위 경로면 그곳까지 자식을 읽고 펼친다. 마지막 단계는 접힌 채로 둔다.
    fn expand_to(&mut self, target: &Path, show_hidden: bool) {
        let Some(next) = target
            .ancestors()
            .find(|a| a.parent() == Some(self.path.as_path()))
        else {
            return;
        };
        let next = next.to_path_buf();
        self.ensure_children(show_hidden);
        self.expanded = true;
        let Some(child) = self.children.iter_mut().find(|c| c.path == next) else {
            return;
        };
        child.ensure_children(show_hidden);
        if next != target {
            child.expand_to(target, show_hidden);
        }
    }
}

/// 드라이브 노드를 펼치고 그 안에서 `cwd` 까지 내려간다.
fn open_drive(nodes: &mut [McdNode], cwd: &Path, drive: &Path, show_hidden: bool) {
    let Some(node) = nodes.iter_mut().find(|n| n.path == drive) else {
        return;
    };
    node.ensure_children(show_hidden);
    node.expanded = true;
    if cwd != drive {
        node.expand_to(cwd, show_hidden);
    }
}

impl McdState {
    /// cwd까지의 조상 경로를 펼친 상태로 NCD를 준비한다.
    /// 상태 메시지를 띄운다. 몇 초 뒤 자동으로 사라지고 하단 키 안내가 돌아온다.
    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
        self.status_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(STATUS_SECONDS));
    }

    /// 지금 보여 줄 상태 메시지. 시간이 지났으면 지우고 None(하단 안내로 복귀).
    pub fn active_status(&mut self) -> Option<&str> {
        if self.status.is_empty() {
            return None;
        }
        if let Some(until) = self.status_until {
            if std::time::Instant::now() >= until {
                self.status.clear();
                self.status_until = None;
                return None;
            }
        }
        Some(&self.status)
    }

    /// 트리를 만든다. 숨김 폴더 표시는 앱 설정(`cfg.show_hidden`)을 그대로 넘긴다.
    pub fn new(cwd: &Path, show_hidden: bool) -> McdState {
        let mut st = McdState::with_drives(cwd, crate::fsutil::drives(), show_hidden);
        st.apply_saved_sizes();
        st
    }

    /// 저장된 크기 인덱스를 트리에 채운다(아직 안 잰 항목은 그대로).
    pub fn apply_saved_sizes(&mut self) {
        self.fill_sizes(false);
    }

    /// 다시 잰 값으로 트리의 크기를 **덮어쓴다**(F9 재측정 뒤).
    pub fn refresh_sizes(&mut self) {
        self.fill_sizes(true);
    }

    /// 인덱스 값을 노드에 채운다. `overwrite` 면 이미 값이 있어도 새 값으로 바꾼다.
    fn fill_sizes(&mut self, overwrite: bool) {
        // 캐시된 맵(Arc)을 그대로 본다 — 파일을 다시 읽거나 복사하지 않는다.
        let saved = crate::size_index::load();
        if saved.is_empty() {
            return;
        }
        fn walk(
            nodes: &mut [McdNode],
            saved: &std::collections::BTreeMap<PathBuf, (u64, u64)>,
            overwrite: bool,
        ) {
            for n in nodes.iter_mut() {
                if overwrite || n.size.is_none() {
                    if let Some((bytes, _)) = saved.get(&n.path) {
                        n.size = Some(*bytes);
                    }
                }
                walk(&mut n.children, saved, overwrite);
            }
        }
        walk(&mut self.nodes, &saved, overwrite);
    }

    /// 드라이브 목록을 받아 NCD를 준비한다.
    /// 드라이브가 2개 이상이면 최상단에 드라이브 목록을 두고,
    /// 현재 디렉토리가 속한 드라이브만 펼친다.
    fn with_drives(cwd: &Path, drives: Vec<PathBuf>, show_hidden: bool) -> McdState {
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
            open_drive(&mut nodes, cwd, &cur, show_hidden);
            McdState {
                root: cur,
                nodes,
                drives,
                sel: 0,
                offset: 0,
                status: String::new(),
                status_until: None,
                pick: false,
                show_hidden,
                anchored: false,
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
            open_drive(&mut nodes, cwd, &single, show_hidden);
            McdState {
                root: single,
                nodes,
                drives,
                sel: 0,
                offset: 0,
                status: String::new(),
                status_until: None,
                pick: false,
                show_hidden,
                anchored: false,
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
        fn walk(
            node: &McdNode,
            depth: usize,
            prefix: String,
            last: bool,
            out: &mut Vec<VisibleRow>,
        ) {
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
                size: node.size,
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

    /// 선택한 폴더를 펼치기만 한다(선택은 그대로). 폴더 고르기 창에서 시작 위치를 보여 줄 때 쓴다.
    pub fn expand_here(&mut self) {
        let show = self.show_hidden;
        if let Some(n) = self.node_at(self.sel) {
            n.ensure_children(show);
            n.expanded = true;
            self.apply_saved_sizes();
        }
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
        if let Some(idx) = (0..self.sel)
            .rev()
            .find(|&i| rows[i].depth + 1 == row.depth)
        {
            self.sel = idx;
        }
    }

    /// 선택 노드를 펼치고 첫 자식으로 이동한다.
    pub fn expand_or_child(&mut self) {
        let rows = self.visible();
        let Some(row) = rows.get(self.sel).cloned() else {
            return;
        };
        let show_hidden = self.show_hidden;
        let mut opened = false;
        if let Some(n) = self.node_at(self.sel) {
            n.ensure_children(show_hidden);
            if !n.children.is_empty() {
                n.expanded = true;
                opened = true;
            }
        }
        if opened {
            // 새로 읽은 자식에게 저장된 크기를 붙인다.
            self.apply_saved_sizes();
            // 펼친 노드의 첫 자식은 바로 다음 행이다.
            let rows = self.visible();
            if rows
                .get(self.sel + 1)
                .is_some_and(|r| r.depth == row.depth + 1)
            {
                self.sel += 1;
            }
        }
    }

    /// 숨김 표시를 바꾸고 트리를 다시 읽는다(펼쳐 둔 상태는 유지).
    pub fn set_show_hidden(&mut self, show_hidden: bool) {
        if self.show_hidden == show_hidden {
            return;
        }
        self.show_hidden = show_hidden;
        // 새로 읽으면 노드가 새로 만들어지므로, 펼쳐 둔 경로를 먼저 모아 둔다.
        fn collect_open(nodes: &[McdNode], open: &mut Vec<PathBuf>) {
            for n in nodes {
                if n.expanded {
                    open.push(n.path.clone());
                    collect_open(&n.children, open);
                }
            }
        }
        fn drop_all(nodes: &mut [McdNode]) {
            for n in nodes.iter_mut() {
                n.drop_children();
            }
        }
        fn reopen(nodes: &mut [McdNode], open: &[PathBuf], show_hidden: bool) {
            for n in nodes.iter_mut() {
                if !open.iter().any(|p| *p == n.path) {
                    continue;
                }
                n.ensure_children(show_hidden);
                n.expanded = true;
                reopen(&mut n.children, open, show_hidden);
            }
        }
        // 선택도 경로로 기억해야 한다 — 목록 길이가 달라지면 같은 번호가 다른 폴더를 가리킨다.
        let keep = self.selected_path();
        let mut open = Vec::new();
        collect_open(&self.nodes, &mut open);
        drop_all(&mut self.nodes);
        reopen(&mut self.nodes, &open, show_hidden);
        let rows = self.visible();
        self.sel = match keep {
            Some(path) => rows.iter().position(|r| r.path == path).unwrap_or(0),
            None => 0,
        };
        self.apply_saved_sizes();
    }

    /// 선택한 폴더와 그 하위 폴더들의 크기를
    /// 현재 선택 노드의 자식을 디스크에서 다시 읽는다.
    pub fn rescan(&mut self) {
        let Some(path) = self.selected_path() else {
            return;
        };
        let show = self.show_hidden;
        if let Some(n) = self.node_at(self.sel) {
            n.children.clear();
            n.loaded = false;
            n.ensure_children(show);
            n.expanded = true;
            self.apply_saved_sizes();
        }
        self.set_status(format!("Rescan done: {}", path.display()));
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
        let show = self.show_hidden;
        if let Some(n) = self.node_at(self.sel) {
            n.ensure_children(show);
            n.expanded = true;
            self.apply_saved_sizes();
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
    fn multi_drive_hidden_toggle_keeps_the_open_chain() {
        let base = std::env::temp_dir().join(format!("ndir_chain2_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a").join("b")).unwrap();
        let drives = vec![PathBuf::from("/"), base.clone()];
        let mut st = McdState::with_drives(&base.join("a").join("b"), drives, true);
        // 경로 끝은 OS 구분자 형식을 따른다(Windows `a\b`).
        let chain_end = Path::new("a").join("b");
        assert!(
            st.visible().iter().any(|r| r.path.ends_with(&chain_end)),
            "처음부터 펼쳐져야: {:?}",
            st.visible().iter().map(|r| &r.path).collect::<Vec<_>>()
        );
        st.set_show_hidden(false);
        assert!(
            st.visible().iter().any(|r| r.path.ends_with(&chain_end)),
            "토글 뒤에도 펼쳐져야: {:?}",
            st.visible().iter().map(|r| &r.path).collect::<Vec<_>>()
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn hidden_toggle_keeps_the_selection_on_the_same_folder() {
        let base = std::env::temp_dir().join(format!("ndir_selsel_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for d in [".aaa", "bbb", "ccc"] {
            fs::create_dir_all(base.join(d)).unwrap();
        }
        let mut st = McdState::with_drives(&base, vec![PathBuf::from("/")], true);
        st.expand_here();
        // ccc 를 고른 뒤 숨김을 끈다(목록 길이가 줄어든다).
        let idx = st
            .visible()
            .iter()
            .position(|r| r.path == base.join("ccc"))
            .expect("ccc 행");
        st.sel = idx;
        st.set_show_hidden(false);
        assert_eq!(
            st.selected_path().as_deref(),
            Some(base.join("ccc").as_path()),
            "토글 뒤에도 같은 폴더가 선택돼 있어야 한다"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn hidden_toggle_keeps_the_open_chain() {
        let base = std::env::temp_dir().join(format!("ndir_chain_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a").join("b")).unwrap();
        let mut st =
            McdState::with_drives(&base.join("a").join("b"), vec![PathBuf::from("/")], true);
        st.set_show_hidden(false);
        // 경로 끝은 OS 구분자 형식을 따른다(Windows `a\b`).
        let chain_end = Path::new("a").join("b");
        assert!(
            st.visible().iter().any(|r| r.path.ends_with(&chain_end)),
            "cwd 까지 펼쳐진 채로 보여야 한다: {:?}",
            st.visible().iter().map(|r| &r.path).collect::<Vec<_>>()
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn remeasured_size_replaces_the_old_value() {
        crate::size_index::isolated_index_test(|| {
            let base = std::env::temp_dir().join(format!("ndir_refresh_{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(base.join("sub")).unwrap();
            fs::write(base.join("sub/f.bin"), vec![0u8; 1000]).unwrap();
            let mut st = McdState::new(&base, false);
            st.expand_here();
            // 첫 측정값을 인덱스에 넣고 행에 반영한다.
            crate::size_index::store_many(&[(base.join("sub"), 1000)]);
            st.apply_saved_sizes();
            let size_of = |st: &McdState| {
                st.visible()
                    .into_iter()
                    .find(|r| r.path == base.join("sub"))
                    .and_then(|r| r.size)
            };
            assert_eq!(size_of(&st), Some(1000));
            // 파일이 늘어난 뒤 다시 재면 행도 새 값이어야 한다.
            fs::write(base.join("sub/g.bin"), vec![0u8; 500]).unwrap();
            crate::size_index::store_many(&[(base.join("sub"), 1500)]);
            st.refresh_sizes();
            assert_eq!(size_of(&st), Some(1500), "재측정 값으로 덮어쓴다");
            let _ = fs::remove_dir_all(&base);
        });
    }

    #[test]
    fn hidden_folders_follow_the_toggle() {
        let base = std::env::temp_dir().join(format!("ndir_hid_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("vis/sub")).unwrap();
        fs::create_dir_all(base.join(".hid/inner")).unwrap();
        // 기본(보임) 상태에서 .hid 가 보인다.
        let mut st = McdState::new(&base, true);
        st.expand_here();
        let has = |st: &McdState, name: &str| {
            st.visible()
                .iter()
                .any(|r| r.path.file_name().is_some_and(|n| n == name))
        };
        assert!(has(&st, ".hid"), "기본은 숨김 폴더도 보인다");
        // 끄면 사라지고, 켜면 다시 나온다.
        st.set_show_hidden(false);
        assert!(!has(&st, ".hid"), "숨김을 끄면 .hid 가 사라진다");
        assert!(has(&st, "vis"), "일반 폴더는 그대로");
        st.set_show_hidden(true);
        assert!(has(&st, ".hid"), "다시 켜면 돌아온다");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn mcd_starts_at_existing_dir() {
        let cwd = std::env::temp_dir();
        let st = McdState::new(&cwd, true);
        let rows = st.visible();
        assert!(!rows.is_empty());
        let sel = st.selected_path().unwrap();
        assert!(cwd.starts_with(&sel) || sel.starts_with(&cwd));
    }

    #[test]
    fn expanding_root_reveals_children() {
        let mut st = McdState::new(Path::new("/"), true);
        let before = st.visible().len();
        st.sel = 0;
        st.expand_or_child();
        assert!(st.visible().len() >= before);
    }

    #[test]
    fn drives_are_listed_as_top_level_rows() {
        let cwd = std::env::temp_dir();
        let st = McdState::new(&cwd, true);
        let rows = st.visible();
        if st.drives.len() >= 2 {
            let tops: Vec<_> = rows.iter().filter(|r| r.depth == 0).collect();
            assert_eq!(
                tops.len(),
                st.drives.len(),
                "드라이브마다 최상단 항목이 하나"
            );
            let paths: Vec<PathBuf> = tops.iter().map(|r| r.path.clone()).collect();
            assert_eq!(paths, st.drives, "드라이브 목록이 그대로 최상단에 놓인다");
            assert!(
                tops.iter().all(|r| r.label.is_some()),
                "경로 대신 이름을 보여 준다"
            );
            assert!(
                tops.iter().any(|r| r.path == st.root && r.expanded),
                "현재 드라이브만 펼친다"
            );
        } else {
            assert_eq!(rows.iter().filter(|r| r.depth == 0).count(), 1);
        }
    }

    #[test]
    fn cycle_drive_moves_between_top_rows() {
        let cwd = std::env::temp_dir();
        let mut st = McdState::new(&cwd, true);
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
    fn f9_measures_nested_size_and_shows_it_on_the_row() {
        crate::size_index::isolated_index_test(|| {
            let base = std::env::temp_dir().join(format!("ndir_mcdsize_{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(base.join("big/nested")).unwrap();
            fs::write(base.join("big/f1.bin"), vec![0u8; 1500]).unwrap();
            fs::write(base.join("big/nested/f2.bin"), vec![0u8; 2500]).unwrap();
            let mut st = McdState::new(&base, true);
            // 현재 폴더(base)에서 big 으로 내려간다.
            st.expand_here();
            let at = st
                .visible()
                .iter()
                .position(|r| r.path == base.join("big"))
                .expect("big 행");
            st.sel = at;
            // F9 는 백그라운드로 재고 결과를 인덱스에 쓴다 — 여기서는 그 결과를 직접 적용해 확인한다.
            let measured = crate::size_index::measure_tree(&base.join("big"));
            let total = measured
                .iter()
                .find(|(p, _)| *p == base.join("big"))
                .map(|(_, b)| *b)
                .expect("측정");
            assert_eq!(total, 4000, "하위 폴더까지 더한다");
            crate::size_index::store_many(&measured);
            st.apply_saved_sizes();
            // 그 행에 크기가 실린다.
            let row = st
                .visible()
                .into_iter()
                .find(|r| r.path == base.join("big"))
                .unwrap();
            assert_eq!(row.size, Some(4000), "행에 크기가 표시된다");
            // 하위 폴더(nested)의 크기도 함께 저장된다.
            let saved = crate::size_index::load();
            assert_eq!(saved.get(&base.join("big")).map(|e| e.0), Some(4000));
            assert_eq!(
                saved.get(&base.join("big/nested")).map(|e| e.0),
                Some(2500),
                "하위 폴더 크기도 인덱스에 저장된다"
            );
            // 테스트가 실제 설정 폴더에 남기지 않도록 지운다.
            crate::size_index::forget(&base.join("big"));
            crate::size_index::forget(&base.join("big/nested"));
            let _ = fs::remove_dir_all(&base);
        });
    }

    #[test]
    fn opening_ncd_shows_saved_sizes_without_measuring() {
        crate::size_index::isolated_index_test(|| {
            let base = std::env::temp_dir().join(format!("ndir_mcdopen_{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(base.join("cached")).unwrap();
            // 미리 저장해 둔 크기(다시 재지 않고 그대로 보여야 한다).
            crate::size_index::store(&base.join("cached"), 777);
            let mut st = McdState::new(&base, true);
            st.expand_here();
            let row = st
                .visible()
                .into_iter()
                .find(|r| r.path == base.join("cached"))
                .expect("cached 행");
            assert_eq!(row.size, Some(777), "NCD 를 열면 저장된 크기가 바로 보인다");
            crate::size_index::forget(&base.join("cached"));
            let _ = fs::remove_dir_all(&base);
        });
    }

    #[test]
    fn status_message_expires_and_the_key_hint_returns() {
        let dir = std::env::temp_dir();
        let mut st = McdState::new(&dir, true);
        st.set_status("Rescan done: /tmp");
        assert_eq!(
            st.active_status(),
            Some("Rescan done: /tmp"),
            "처음엔 보인다"
        );
        // 시간이 지난 상태로 만든다.
        st.status_until = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        assert_eq!(st.active_status(), None, "시간이 지나면 사라진다");
        assert!(st.status.is_empty(), "메시지도 지운다");
    }

    #[test]
    fn single_drive_keeps_a_plain_tree() {
        let cwd = std::env::temp_dir();
        let st = McdState::with_drives(&cwd, vec![PathBuf::from("/")], true);
        let rows = st.visible();
        assert_eq!(
            rows.iter().filter(|r| r.depth == 0).count(),
            1,
            "드라이브 1개면 루트 하나"
        );
        assert!(
            rows[0].label.is_none(),
            "드라이브 목록이 없으면 이름표도 없다"
        );
        // 루트는 시스템 형식을 따른다 — Windows 는 현재 드라이브(`C:\`), Unix 는 `/`.
        let expected_root = if cfg!(windows) {
            cwd.ancestors().last().unwrap().to_path_buf()
        } else {
            PathBuf::from("/")
        };
        assert_eq!(st.root, expected_root);
    }

    #[test]
    fn drive_roots_are_protected_from_delete() {
        let cwd = std::env::temp_dir();
        let st = McdState::new(&cwd, true);
        assert!(st.is_drive_root(Path::new("/")));
        if let Some(d) = st.drives.first() {
            assert!(st.is_drive_root(d));
        }
        assert!(!st.is_drive_root(&cwd.join("ndir_probe")));
    }
}
