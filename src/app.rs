use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use ratatui::layout::Rect;

use crate::config::{Config, HotkeyKind};
use crate::find::{FindResultsState, FindState};
use crate::fsutil::{self, Entry, SortKey};
use crate::mcd::McdState;
use crate::settings::SettingsState;
use crate::task::{ConflictChoice, TaskHandle, TaskMsg};
use crate::viewer::{MessageState, ViewState, ZipState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputKind {
    Command,
    Filter,
    /// 내부 뷰어의 검색어 입력 (Ctrl-F)
    ViewSearch,
    /// zip 으로 묶을 이름 입력 (Ctrl-Z). 화면 가운데에 뜬다.
    ZipName { sources: Vec<PathBuf> },
    Rename { path: PathBuf, mcd: bool },
    Mkdir { parent: PathBuf, mcd: bool },
    Hotkey(usize),
}

pub struct InputState {
    pub kind: InputKind,
    pub text: String,
    pub cursor: usize,
    pub hist: Option<usize>,
    pub title: String,
}

impl InputState {
    pub fn new(kind: InputKind, title: impl Into<String>, text: impl Into<String>) -> InputState {
        let text = text.into();
        let cursor = text.chars().count();
        InputState {
            kind,
            text,
            cursor,
            hist: None,
            title: title.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum ConfirmAction {
    Delete {
        paths: Vec<PathBuf>,
        mcd: bool,
        permanent: bool,
    },
    /// 바깥 화면에서 Esc — Enter 를 누르면 프로그램을 끝낸다.
    Quit,
}

pub struct ConfirmState {
    pub title: String,
    pub message: String,
    pub action: ConfirmAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceKind {
    Recent,
    Drive,
}

#[derive(Clone, Debug)]
pub struct DirChoice {
    pub path: PathBuf,
    pub kind: ChoiceKind,
}

/// 폴더를 고르는 창이 무엇을 하려는지.
#[derive(Clone, Debug)]
pub enum ChooseDirMode {
    Copy,
    Move,
    /// zip 풀기: 고른 폴더에 푼다.
    ExtractZip {
        archive: PathBuf,
        selected: Vec<String>,
    },
}

pub struct ChooseDirState {
    pub mode: ChooseDirMode,
    pub sources: Vec<PathBuf>,
    pub choices: Vec<DirChoice>,
    pub sel: usize,
    pub input: String,
    pub cursor: usize,
}

pub struct ConflictState {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub reply: std::sync::mpsc::Sender<ConflictChoice>,
    pub sel: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Copy,
    Move,
    Rename,
    Delete,
    View,
    Mkdir,
    Sort(SortKey),
    CycleSort,
    ToggleDesc,
    ToggleHidden,
    ToggleAttrs,
    ToggleExes,
    ToggleLower,
    Columns(usize),
    Compress,
    Extract,
    Find,
    FindHistory,
    Filter,
    Mcd,
    Qcd,
    Drives,
    Parent,
    Root,
    PrevDir,
    Refresh,
    Command,
    Settings,
    Help,
    About,
    Quit,
}

#[cfg(target_os = "macos")]
const QCD_LABEL: &str = "QCD (Ctrl-Q)";
#[cfg(not(target_os = "macos"))]
const QCD_LABEL: &str = "QCD (F11)";

pub const MENU: [(&str, &[(MenuAction, &str)]); 5] = [
    (
        "File",
        &[
            (MenuAction::Copy, "Copy (Ctrl-C)"),
            (MenuAction::Move, "Move (Ctrl-M)"),
            (MenuAction::Rename, "Rename (Ctrl-R)"),
            (MenuAction::Delete, "Delete (Ctrl-D)"),
            (MenuAction::View, "View (Ctrl-V)"),
            (MenuAction::Compress, "Compress to zip (Ctrl-Z)"),
            (MenuAction::Extract, "Extract archive (Ctrl-E)"),
            (MenuAction::Mkdir, "New directory"),
            (MenuAction::Find, "Find files (Ctrl-F)"),
            (MenuAction::FindHistory, "Find history (Alt-F)"),
            (MenuAction::Filter, "Filter (?)"),
            (MenuAction::Command, "Run command (/)"),
        ],
    ),
    (
        "View",
        &[
            (MenuAction::CycleSort, "Cycle sort (Ctrl-S)"),
            (MenuAction::Sort(SortKey::Name), "Sort by name (Shift-N)"),
            (MenuAction::Sort(SortKey::Ext), "Sort by ext (Shift-E)"),
            (MenuAction::Sort(SortKey::Size), "Sort by size (Shift-S)"),
            (MenuAction::Sort(SortKey::Time), "Sort by date (Shift-T)"),
            (MenuAction::Sort(SortKey::None), "No sorting"),
            (MenuAction::ToggleDesc, "Reverse order (Shift--)"),
            (MenuAction::ToggleHidden, "Hidden files (Shift-Z)"),
            (MenuAction::ToggleAttrs, "Hidden+attrs (Shift-A)"),
            (MenuAction::ToggleExes, "Executables only (Shift-G)"),
            (MenuAction::ToggleLower, "Lowercase names (Shift-L)"),
            (MenuAction::Columns(2), "2 columns (Ctrl-Left)"),
            (MenuAction::Columns(3), "3 columns"),
            (MenuAction::Columns(4), "4 columns"),
        ],
    ),
    (
        "Go",
        &[
            (MenuAction::Mcd, "Directory tree (F10 NCD)"),
            (MenuAction::Qcd, QCD_LABEL),
            (MenuAction::Drives, "Drives / volumes (Shift-D)"),
            (MenuAction::Parent, "Parent dir (.)"),
            (MenuAction::Root, "Root (backslash)"),
            (MenuAction::PrevDir, "Previous dir (Ctrl-BS)"),
            (MenuAction::Refresh, "Refresh (F5)"),
        ],
    ),
    (
        "Tools",
        &[
            (MenuAction::Settings, "Settings (Shift-F1)"),
            (MenuAction::Help, "Help (F1)"),
            (MenuAction::About, "About"),
        ],
    ),
    ("Exit", &[(MenuAction::Quit, "Quit (Ctrl-X)")]),
];

pub struct MenuState {
    pub cat: usize,
    pub item: usize,
}

/// 상단 기능키 바가 보여줄 세트. 터미널이 modifier 단독 입력을 알려주면 바뀐다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BarMod {
    #[default]
    Plain,
    Shift,
    Ctrl,
    Alt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyHit {
    Plain(usize),
    Shift(usize),
    Ctrl(usize),
    Settings,
    Mcd,
    Qcd,
    Menu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionHit {
    Copy,
    Move,
    Rename,
    Delete,
    View,
    Compress,
    Filter,
    Columns,
    Menu,
    Mcd,
    Qcd,
}

#[derive(Clone, Debug, Default)]
pub struct Hits {
    pub list: Rect,
    pub col_w: u16,
    pub list_height: u16,
    pub fkeys: Vec<(Rect, KeyHit)>,
    pub actions: Vec<(Rect, ActionHit)>,
}

pub struct QcdState {
    pub sel: usize,
}

/// 이동 가능한 드라이브/볼륨 목록. Shift-D 로 열고 Enter 로 바로 이동한다.
pub struct DrivesState {
    pub items: Vec<PathBuf>,
    pub sel: usize,
}

pub struct HelpState {
    pub top: usize,
}

pub enum Modal {
    None,
    Input(InputState),
    Confirm(ConfirmState),
    ChooseDir(ChooseDirState),
    Conflict(ConflictState),
    View(ViewState),
    Zip(ZipState),
    Mcd(McdState),
    Qcd(QcdState),
    Drives(DrivesState),
    Menu(MenuState),
    Settings(SettingsState),
    Help(HelpState),
    Message(MessageState),
    /// Ctrl-F: 찾기 입력창.
    Find(FindState),
    /// 찾기 결과 목록.
    FindResults(FindResultsState),
    /// Alt-F: 최근 찾기 기록.
    FindHistory(FindHistoryState),
}

/// 찾기 기록 목록 상태.
pub struct FindHistoryState {
    pub entries: Vec<crate::config::FindHistoryEntry>,
    pub sel: usize,
}

/// 지금 시각을 유닉스 초로 돌려준다(기록용).
fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct RunRequest {
    pub cmd: String,
    pub capture: bool,
}

pub struct App {
    pub cfg: Config,
    pub cwd: PathBuf,
    pub all: Vec<Entry>,
    pub view: Vec<usize>,
    pub sel: usize,
    pub marked: HashSet<PathBuf>,
    pub filter: Option<String>,
    pub status: String,
    pub modal: Modal,
    pub return_modal: Option<Box<Modal>>,
    pub task: Option<TaskHandle>,
    pub task_info: Vec<String>,
    pub prev_dirs: Vec<PathBuf>,
    pub last_jump: Option<(char, usize)>,
    pub cmd_history: Vec<String>,
    pub should_quit: bool,
    pub run_request: Option<RunRequest>,
    pub info_rx: Option<Receiver<String>>,
    pub bar_mod: BarMod,
    /// modifier 조합 키를 눌렀을 때 그 세트를 유지할 시각(터미널이 단독 modifier 를
    /// 보내지 않는 경우의 대체 표시).
    pub bar_until: Option<std::time::Instant>,
    /// 현재까지 단독 modifier 이벤트를 한 번이라도 받았는지.
    pub saw_modifier_event: bool,
    /// 터미널이 키티 키보드 프로토콜을 지원한다고 응답했는지.
    pub keyboard_enhanced: bool,
    pub hits: Hits,
    pub free: Option<u64>,
    pub total: Option<u64>,
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    pub last_click: Option<(std::time::Instant, u16, u16)>,
    /// Tab 으로 왔다갔다 하는 상대 폴더. 없으면 Tab 이 폴더 선택(NCD)을 연다.
    pub alt_dir: Option<PathBuf>,
}

impl App {
    pub fn new(cfg: Config, start: Option<PathBuf>) -> App {
        let cwd = start
            .or_else(|| cfg.last_dir.clone())
            .or_else(|| std::env::current_dir().ok())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let cmd_history = cfg.cmd_history.clone();
        let mut app = App {
            cfg,
            cwd,
            all: Vec::new(),
            view: Vec::new(),
            sel: 0,
            marked: HashSet::new(),
            filter: None,
            status: String::new(),
            modal: Modal::None,
            return_modal: None,
            task: None,
            task_info: Vec::new(),
            prev_dirs: Vec::new(),
            last_jump: None,
            cmd_history,
            should_quit: false,
            run_request: None,
            info_rx: None,
            bar_mod: BarMod::Plain,
            bar_until: None,
            saw_modifier_event: false,
            keyboard_enhanced: false,
            hits: Hits::default(),
            free: None,
            total: None,
            files: 0,
            dirs: 0,
            bytes: 0,
            last_click: None,
            alt_dir: None,
        };
        app.refresh();
        app
    }

    pub fn refresh(&mut self) {
        match fsutil::scan_dir(&self.cwd, self.cfg.show_hidden) {
            Ok(mut list) => {
                fsutil::sort_entries(&mut list, self.cfg.sort, self.cfg.dirs_first, self.cfg.descending);
                self.all = list;
                self.rebuild_view();
                self.marked.retain(|p| p.exists());
            }
            Err(e) => {
                self.status = format!("{}: {e}", self.cwd.display());
                self.all.clear();
                self.view.clear();
                self.sel = 0;
                self.recompute_stats();
            }
        }
    }

    pub fn rebuild_view(&mut self) {
        let filter = self.filter.clone();
        let exes_only = self.cfg.exes_only;
        self.view = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                if e.is_parent {
                    return true;
                }
                if exes_only && !(e.is_dir || e.is_exec) {
                    return false;
                }
                match filter.as_deref() {
                    Some(f) if !f.is_empty() => fsutil::matches_filter(&e.lower, f),
                    _ => true,
                }
            })
            .map(|(i, _)| i)
            .collect();
        if self.sel >= self.view.len() {
            self.sel = self.view.len().saturating_sub(1);
        }
        self.recompute_stats();
    }

    fn recompute_stats(&mut self) {
        let mut files = 0;
        let mut dirs = 0;
        let mut bytes = 0u64;
        for idx in &self.view {
            let e = &self.all[*idx];
            if e.is_parent {
                continue;
            }
            if e.is_dir {
                dirs += 1;
            } else {
                files += 1;
                bytes += e.size;
            }
        }
        self.files = files;
        self.dirs = dirs;
        self.bytes = bytes;
        self.free = fsutil::free_space(&self.cwd);
        self.total = fsutil::total_space(&self.cwd);
    }

    pub fn current_entry(&self) -> Option<&Entry> {
        let idx = *self.view.get(self.sel)?;
        self.all.get(idx)
    }

    pub fn current_path(&self) -> Option<PathBuf> {
        self.current_entry().map(|e| e.path.clone())
    }

    pub fn rows(&self) -> usize {
        (self.hits.list_height as usize).max(1)
    }

    pub fn cols(&self) -> usize {
        self.cfg.columns.clamp(2, 4)
    }

    pub fn capacity(&self) -> usize {
        self.rows() * self.cols()
    }

    pub fn move_sel(&mut self, delta: i32) {
        if self.view.is_empty() {
            return;
        }
        let next = self.sel as i32 + delta;
        self.sel = next.clamp(0, self.view.len() as i32 - 1) as usize;
        self.last_jump = None;
    }

    pub fn move_column(&mut self, delta: i32) {
        if self.view.is_empty() {
            return;
        }
        let step = self.rows() as i32 * delta;
        let next = self.sel as i32 + step;
        self.sel = next.clamp(0, self.view.len() as i32 - 1) as usize;
    }

    pub fn page_move(&mut self, delta: i32) {
        let step = self.capacity().max(1) as i32 * delta;
        self.move_sel(step);
    }

    pub fn select_first(&mut self) {
        self.sel = 0;
    }

    /// 목록에서 이름이 같은 항목을 골라 화면에 보이게 한다.
    pub fn select_name(&mut self, name: &str) {
        if let Some(pos) = self
            .view
            .iter()
            .position(|i| self.all[*i].name == name)
        {
            self.sel = pos;
        }
    }

    pub fn select_last(&mut self) {
        self.sel = self.view.len().saturating_sub(1);
    }

    pub fn jump_letter(&mut self, ch: char) {
        if self.view.is_empty() {
            return;
        }
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        let (start, same) = match self.last_jump {
            Some((c, idx)) if c == lower => ((idx + 1) % self.view.len(), true),
            _ => (self.sel, false),
        };
        let n = self.view.len();
        let mut found = None;
        for k in 0..n {
            let idx = (start + k) % n;
            let e = &self.all[self.view[idx]];
            if !e.is_parent && e.lower.starts_with(lower) {
                found = Some(idx);
                break;
            }
        }
        if let Some(idx) = found {
            self.sel = idx;
            self.last_jump = Some((lower, idx));
        } else if !same {
            self.status = format!("No file starts with '{ch}'");
        }
    }

    pub fn chdir(&mut self, path: PathBuf) {
        if path == self.cwd {
            return;
        }
        if !path.is_dir() {
            self.status = format!("Not a directory: {}", path.display());
            return;
        }
        if std::fs::read_dir(&path).is_err() {
            self.status = format!("Permission denied: {}", path.display());
            return;
        }
        self.prev_dirs.push(self.cwd.clone());
        if self.prev_dirs.len() > 40 {
            self.prev_dirs.remove(0);
        }
        self.cwd = path;
        self.filter = None;
        self.sel = 0;
        self.last_jump = None;
        self.marked.clear();
        self.refresh();
    }

    pub fn go_parent(&mut self) {
        if let Some(p) = self.cwd.parent() {
            let p = p.to_path_buf();
            self.chdir(p);
        }
    }

    pub fn go_root(&mut self) {
        let root = if cfg!(windows) {
            self.cwd
                .ancestors()
                .last()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("C:\\"))
        } else {
            PathBuf::from("/")
        };
        self.chdir(root);
    }

    pub fn go_prev(&mut self) {
        if let Some(p) = self.prev_dirs.pop() {
            let cur = self.cwd.clone();
            self.cwd = p;
            self.prev_dirs.push(cur);
            self.sel = 0;
            self.filter = None;
            self.refresh();
        }
    }

    pub fn toggle_mark(&mut self) {
        let Some(cur) = self.current_entry() else { return };
        if cur.is_parent {
            return;
        }
        let path = cur.path.clone();
        if !self.marked.insert(path.clone()) {
            self.marked.remove(&path);
        }
        self.move_sel(1);
    }

    pub fn toggle_all_marks(&mut self) {
        let all_marked = self
            .view
            .iter()
            .filter(|i| !self.all[**i].is_parent)
            .all(|i| self.marked.contains(&self.all[*i].path));
        let paths: Vec<PathBuf> = self
            .view
            .iter()
            .filter(|i| !self.all[**i].is_parent)
            .map(|i| self.all[*i].path.clone())
            .collect();
        if all_marked {
            self.marked.clear();
        } else {
            for p in paths {
                self.marked.insert(p);
            }
        }
    }

    pub fn sources(&self) -> Vec<PathBuf> {
        if !self.marked.is_empty() {
            let mut v: Vec<PathBuf> = self.marked.iter().cloned().collect();
            v.sort();
            return v;
        }
        match self.current_entry() {
            Some(e) if !e.is_parent => vec![e.path.clone()],
            _ => Vec::new(),
        }
    }

    pub fn set_sort(&mut self, key: SortKey) {
        self.cfg.sort = key;
        self.refresh();
    }

    pub fn set_columns(&mut self, n: usize) {
        self.cfg.columns = n.clamp(2, 4);
        self.clamp_selection_to_page();
    }

    fn clamp_selection_to_page(&mut self) {
        if self.sel >= self.view.len() {
            self.sel = self.view.len().saturating_sub(1);
        }
    }

    pub fn open_settings(&mut self) {
        self.return_modal = None;
        self.modal = Modal::Settings(SettingsState::new());
    }

    pub fn close_settings(&mut self) {
        let _ = self.cfg.save();
        self.modal = Modal::None;
        self.refresh();
    }

    pub fn open_mcd(&mut self) {
        self.modal = Modal::Mcd(McdState::new(&self.cwd));
    }

    /// 폴더 선택 모드로 NCD 를 연다(Shift-F). 고른 폴더로 이동한다.
    pub fn open_mcd_pick(&mut self) {
        let mut st = McdState::new(&self.cwd);
        st.pick = true;
        self.modal = Modal::Mcd(st);
    }

    /// 폴더 선택 모드에서 폴더를 골랐을 때: 이동하고 이전 위치를 기억한다.
    pub fn chdir_to_pick(&mut self, path: PathBuf) {
        let old = self.cwd.clone();
        self.chdir(path);
        if self.cwd != old {
            self.alt_dir = Some(old);
            self.status = format!("Folder: {}", fsutil::short_path(&self.cwd));
        }
    }

    /// Tab: 짝이 되는 폴더가 있으면 서로 맞바꾸고, 없으면 NCD 로 폴더를 고르게 한다.
    pub fn toggle_dir(&mut self) {
        let Some(alt) = self.alt_dir.take() else {
            self.status = "Pick a folder to toggle with".to_string();
            self.open_mcd_pick();
            return;
        };
        if !alt.is_dir() {
            self.status = format!("Folder no longer exists: {}", fsutil::short_path(&alt));
            self.open_mcd_pick();
            return;
        }
        let old = self.cwd.clone();
        self.chdir(alt);
        self.alt_dir = Some(old);
        self.status = format!("Folder: {}", fsutil::short_path(&self.cwd));
    }

    pub fn open_qcd(&mut self) {
        self.modal = Modal::Qcd(QcdState { sel: 0 });
    }

    pub fn open_drives(&mut self) {
        let items = fsutil::drives();
        if items.is_empty() {
            self.status = "No drives found".to_string();
            return;
        }
        self.modal = Modal::Drives(DrivesState { items, sel: 0 });
    }

    pub fn open_menu(&mut self) {
        self.modal = Modal::Menu(MenuState { cat: 0, item: 0 });
    }

    pub fn open_help(&mut self) {
        self.modal = Modal::Help(HelpState { top: 0 });
    }

    /// Ctrl-F: 이 폴더 아래에서 파일을 찾는 입력창을 연다.
    pub fn open_find(&mut self) {
        let mut st = FindState {
            pattern: String::new(),
            text: String::new(),
            content: false,
            focus: crate::find::FindField::Pattern,
            cursor: 0,
        };
        st.focus_field(crate::find::FindField::Pattern);
        self.modal = Modal::Find(st);
    }

    /// 찾기 입력창의 값으로 검색을 시작하고 결과 목록을 연다.
    /// 시작할 때 조건을 설정에 기록해 Alt-F 로 다시 꺼내 볼 수 있게 한다.
    pub fn start_find(&mut self, st: &FindState) {
        let pattern = st.pattern.trim().to_string();
        if pattern.is_empty() && !(st.content && !st.text.trim().is_empty()) {
            self.status = "Type a name pattern (for example *.log) or a text to look for".to_string();
            return;
        }
        self.start_find_with(pattern, st.text.clone(), st.content, self.cwd.clone());
    }

    /// 조건을 지정해 찾기를 시작한다(기록에서 다시 열 때도 같은 길을 쓴다).
    pub fn start_find_with(&mut self, pattern: String, text: String, content: bool, root: PathBuf) {
        let text = if content { text } else { String::new() };
        self.cfg.push_find(crate::config::FindHistoryEntry {
            pattern: pattern.clone(),
            text: text.clone(),
            root: root.clone(),
            at: now_epoch(),
            hits: 0,
        });
        let _ = self.cfg.save();
        self.modal = Modal::FindResults(FindResultsState::start(root, pattern, text, content));
    }

    /// 결과 목록이 다 채워졌을 때 기록의 결과 수를 갱신한다.
    pub fn sync_find_hits(&mut self, st: &FindResultsState) {
        let hits = st.hits.len();
        let mut changed = false;
        if let Some(entry) = self
            .cfg
            .find_history
            .iter_mut()
            .find(|e| e.root == st.root && e.pattern == st.pattern && e.text == st.text)
        {
            if entry.hits != hits {
                entry.hits = hits;
                changed = true;
            }
        }
        if changed {
            let _ = self.cfg.save();
        }
    }

    /// Alt-F: 최근 찾기 기록 10건을 보여 준다.
    pub fn open_find_history(&mut self) {
        if self.cfg.find_history.is_empty() {
            self.status = "No find history yet (Ctrl-F runs one)".to_string();
            return;
        }
        self.modal = Modal::FindHistory(FindHistoryState {
            entries: self.cfg.find_history.clone(),
            sel: 0,
        });
    }

    pub fn open_message(&mut self, title: &str, body: &str) {
        self.modal = Modal::Message(MessageState::new(title, body));
    }

    pub fn hotkey_command(&self, kind: HotkeyKind, n: usize) -> String {
        let idx = crate::config::slot_index(kind, n);
        self.cfg.hotkeys.get(idx).cloned().unwrap_or_default()
    }

    pub fn run_hotkey(&mut self, kind: HotkeyKind, n: usize) {
        if kind == HotkeyKind::Shift && n == 1 {
            self.open_settings();
            return;
        }
        // F2 는 내부 뷰어로 고정되어 있다(설정에서 바꿀 수 없다).
        if kind == HotkeyKind::Plain && n == 2 {
            self.view_current();
            return;
        }
        let cmd = self.hotkey_command(kind, n);
        if cmd.trim().is_empty() {
            // 미지정 핫키는 바로 명령을 입력할 수 있게 한다.
            let idx = crate::config::slot_index(kind, n);
            self.open_input(
                crate::app::InputKind::Hotkey(idx),
                &format!("{} command  e.g. nano %F", kind.label(n)),
                "",
            );
            self.status = format!("{} has no command yet - type one", kind.label(n));
            return;
        }
        if cmd.trim() == "help" {
            self.open_help();
            return;
        }
        let cmd = self.expand_command(&cmd);
        self.run_request = Some(RunRequest { cmd, capture: false });
    }

    pub fn expand_command(&self, cmd: &str) -> String {
        let cur = self.current_path().unwrap_or_else(|| self.cwd.clone());
        cmd.replace("%F", &fsutil::quote_arg(&cur))
            .replace("%f", &cur.display().to_string())
            .replace("%D", &fsutil::quote_arg(&self.cwd))
            .replace("%d", &self.cwd.display().to_string())
    }

    pub fn execute_command_line(&mut self, cmd: &str) {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        self.push_history(trimmed);
        let expanded = self.expand_command(trimmed);
        self.run_request = Some(RunRequest {
            cmd: expanded,
            capture: true,
        });
    }

    fn push_history(&mut self, cmd: &str) {
        self.cmd_history.retain(|c| c != cmd);
        self.cmd_history.insert(0, cmd.to_string());
        self.cmd_history.truncate(50);
        self.cfg.cmd_history = self.cmd_history.clone();
    }

    pub fn poll_task(&mut self) {
        let Some(task) = self.task.as_mut() else { return };
        let mut messages = Vec::new();
        while let Ok(msg) = task.rx.try_recv() {
            messages.push(msg);
        }
        for msg in messages {
            match msg {
                TaskMsg::Progress {
                    done,
                    total,
                    current,
                } => {
                    task.done = done;
                    task.total = total;
                    task.current = current;
                }
                TaskMsg::Conflict { src, dst, reply } => {
                    self.modal = Modal::Conflict(ConflictState {
                        src,
                        dst,
                        reply,
                        sel: 0,
                    });
                }
                TaskMsg::Info(s) => self.task_info.push(s),
                TaskMsg::Done { summary } => {
                    self.status = summary;
                    self.task = None;
                    self.modal = Modal::None;
                    self.refresh();
                    let info = self.task_info.join("\n\n");
                    self.task_info.clear();
                    if !info.is_empty() {
                        self.open_message("Task result", &info);
                    }
                    return;
                }
            }
        }
        if matches!(self.modal, Modal::Conflict(_)) && self.task.is_some() {
            // 충돌 응답을 기다리는 동안은 다른 모달을 열지 않는다.
        }
    }

    /// 찾기 결과 목록이 아직 결과를 받는 중인지(그리는 동안 화면을 계속 새로 고친다).
    pub fn find_running(&self) -> bool {
        match &self.modal {
            Modal::FindResults(st) => !st.done,
            _ => false,
        }
    }

    pub fn poll_info(&mut self) {
        let Some(rx) = self.info_rx.as_ref() else { return };
        match rx.try_recv() {
            Ok(msg) => {
                self.info_rx = None;
                self.open_message("Directory info", &msg);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(_) => self.info_rx = None,
        }
    }

    pub fn save_config(&mut self) {
        self.cfg.last_dir = Some(self.cwd.clone());
        let _ = self.cfg.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_app(tag: &str) -> App {
        let dir = std::env::temp_dir().join(format!("ndir_app_{tag}_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir));
        app.hits.list_height = 10;
        app.hits.col_w = 20;
        if let Some(i) = app.view.iter().position(|i| app.all[*i].name == "a.txt") {
            app.sel = i;
        }
        app
    }

    #[test]
    fn expand_command_substitutes_variables() {
        let app = demo_app("expand");
        let cwd = app.cwd.display().to_string();
        let file = format!("{cwd}/a.txt");
        let out = app.expand_command("nano %F");
        assert_eq!(out, format!("nano '{}'", file));
        assert_eq!(app.expand_command("cd %D"), format!("cd '{}'", cwd));
        assert_eq!(app.expand_command("echo %f"), format!("echo {}", file));
        assert_eq!(app.expand_command("echo %d"), format!("echo {}", cwd));
        let _ = std::fs::remove_dir_all(&app.cwd);
    }

    #[test]
    fn toggle_mark_skips_parent_and_marks_file() {
        let mut app = demo_app("mark");
        app.sel = 0;
        assert!(app.current_entry().is_some_and(|e| e.is_parent));
        app.toggle_mark();
        assert!(app.marked.is_empty());
        let idx = app
            .view
            .iter()
            .position(|i| app.all[*i].name == "a.txt")
            .expect("a.txt listed");
        app.sel = idx;
        app.toggle_mark();
        assert_eq!(app.marked.len(), 1);
        assert_eq!(
            app.marked.iter().next().map(|p| p.file_name().unwrap().to_string_lossy().to_string()),
            Some("a.txt".to_string())
        );
        let _ = std::fs::remove_dir_all(&app.cwd);
    }

    #[test]
    fn viewer_f3_and_f4_walk_the_matches() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("viewkeys");
        app.hits.list_height = 2;
        let mut st = crate::viewer::ViewState {
            title: "t".to_string(),
            lines: vec!["hit".to_string(), "x".to_string(), "hit".to_string()],
            top: 0,
            hscroll: 0,
            query: String::new(),
            hits: Vec::new(),
            cur: 0,
            hex: false,
        };
        st.set_query("hit");
        app.modal = Modal::View(st);
        let cur = |app: &App| match &app.modal {
            Modal::View(v) => v.cur,
            _ => usize::MAX,
        };
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(cur(&app), 1, "F3 = 다음 결과");
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(cur(&app), 0, "F3 은 끝에서 처음으로 돌아온다");
        app.handle_key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE));
        assert_eq!(cur(&app), 1, "F4 = 이전 결과");
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::SHIFT));
        assert_eq!(cur(&app), 0, "Shift-F3 = 이전 결과");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn shift_letters_sort_and_old_ctrl_letters_are_gone() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("shiftsort");
        // 대문자는 Shift 조합이 없는 터미널의 표현이다.
        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::NONE));
        assert_eq!(app.cfg.sort, SortKey::Ext, "Shift-E = 확장자 정렬");
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::SHIFT));
        assert_eq!(app.cfg.sort, SortKey::Size, "Shift-S = 크기 정렬");
        app.handle_key(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE));
        assert_eq!(app.cfg.sort, SortKey::Time, "Shift-T = 날짜 정렬");
        // 예전 Ctrl 조합은 이제 아무 일도 하지 않는다.
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(app.cfg.sort, SortKey::Time, "Ctrl-N 은 더 이상 정렬하지 않는다");
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert_eq!(app.cfg.sort, SortKey::Time, "Ctrl-E 도 더 이상 정렬하지 않는다");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn shift_r_and_ctrl_shift_r_refresh_the_folder() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("refresh");
        // 다른 곳에서 파일이 생긴 상황을 만든다.
        std::fs::write(app.cwd.join("new.txt"), "x").unwrap();
        app.status.clear();
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::SHIFT));
        assert!(app.status.starts_with("Refreshed"), "Shift-R = 새로 읽기: {}", app.status);
        assert!(
            app.view.iter().any(|i| app.all[*i].name == "new.txt"),
            "새 파일이 목록에 들어와야 한다"
        );
        // Ctrl-Shift-R 도 같은 일을 하고, Ctrl-R 은 여전히 이름 변경이다.
        app.status.clear();
        app.modal = Modal::None;
        app.handle_key(KeyEvent::new(
            KeyCode::Char('r'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert!(app.status.starts_with("Refreshed"), "Ctrl-Shift-R 도 새로 읽기");
        app.status.clear();
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(
            matches!(app.modal, Modal::Input(_)),
            "Ctrl-R 은 그대로 이름 변경"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn shift_letters_flip_display_toggles() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("shiftview");
        app.handle_key(KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::NONE));
        assert!(app.cfg.show_hidden, "Shift-Z = 숨김 파일 표시");
        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE));
        assert!(app.cfg.show_attrs, "Shift-A = 속성 표시");
        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        assert!(app.cfg.exes_only, "Shift-G = 실행 파일만");
        app.handle_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::NONE));
        assert!(app.cfg.lowercase, "Shift-L = 소문자 표시");
        app.handle_key(KeyEvent::new(KeyCode::Char('_'), KeyModifiers::NONE));
        assert!(app.cfg.descending, "Shift-- = 역순 (터미널은 '_' 로 보낸다)");
        // 예전 Ctrl 조합은 이제 상태를 바꾸지 않는다.
        let (hidden, lower) = (app.cfg.show_hidden, app.cfg.lowercase);
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
        assert_eq!(app.cfg.show_hidden, hidden, "Ctrl-Z 는 더 이상 표시를 바꾸지 않는다");
        assert_eq!(app.cfg.lowercase, lower, "Ctrl-L 도 더 이상 바꾸지 않는다");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn esc_opens_the_menu_and_exit_quits() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("escquit");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            matches!(app.modal, Modal::Menu(_)),
            "Esc 는 종료 확인창이 아니라 메뉴를 연다"
        );
        assert!(!app.should_quit);
        // Esc 로 메뉴를 닫으면 그대로 남는다.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        assert!(!app.should_quit);
        // 메뉴에서 Exit > Quit 은 확인창을 띄우고, Enter 로 끝난다.
        app.open_menu();
        for _ in 0..4 {
            app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::Confirm(_)), "Quit 은 먼저 묻는다");
        assert!(!app.should_quit);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.should_quit, "Enter 는 종료");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn ctrl_f_opens_the_find_box() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("findbox");
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, Modal::Find(_)), "Ctrl-F 는 찾기 입력창을 연다");
        // *.log 를 치고 Enter → 결과 목록.
        for ch in "*.log".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.modal {
            Modal::FindResults(st) => assert_eq!(st.pattern, "*.log"),
            _ => panic!("Enter 는 결과 목록을 연다"),
        }
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn find_is_remembered_and_alt_f_replays_it() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("findhist");
        app.cfg.find_history.clear();
        // 한 번 찾고 나면 기록이 하나 생긴다.
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        for ch in "*.log".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.cfg.find_history.len(), 1, "찾기 한 번 = 기록 한 건");
        assert_eq!(app.cfg.find_history[0].pattern, "*.log");
        assert_eq!(app.cfg.find_history[0].root, app.cwd);
        // 결과 화면을 닫고 Alt-F 로 기록을 연다.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert!(
            matches!(&app.modal, Modal::FindHistory(st) if st.entries.len() == 1),
            "Alt-F 는 기록 목록을 연다"
        );
        // Enter 로 같은 조건을 다시 실행한다.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.modal {
            Modal::FindResults(st) => {
                assert_eq!(st.pattern, "*.log");
                assert_eq!(st.root, app.cwd);
            }
            _ => panic!("Enter 는 그 찾기를 다시 실행한다"),
        }
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn alt_f_opens_history_instead_of_jumping() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("altf");
        // Alt-F 는 'f' 점프가 아니라 찾기 기록이어야 한다(기록이 없으면 안내만).
        app.status.clear();
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert!(
            app.status.contains("find history"),
            "Alt-F 는 점프하지 않는다: {}",
            app.status
        );
        assert!(matches!(app.modal, Modal::None));
        // 기록이 있으면 목록이 열린다.
        app.cfg.push_find(crate::config::FindHistoryEntry {
            pattern: "*.log".to_string(),
            text: String::new(),
            root: app.cwd.clone(),
            at: 1,
            hits: 2,
        });
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert!(
            matches!(&app.modal, Modal::FindHistory(st) if st.entries.len() == 1),
            "Alt-F 는 기록 목록을 연다"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn ctrl_a_selects_all_and_ctrl_u_is_gone() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("selectall");
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert!(app.marked.is_empty(), "Ctrl-U 는 더 이상 전체 선택이 아니다");
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(!app.marked.is_empty(), "Ctrl-A = 전체 선택");
        // 한 번 더 누르면 해제된다.
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(app.marked.is_empty(), "Ctrl-A 를 다시 누르면 전체 해제");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn ctrl_z_opens_the_zip_name_box() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("zipname");
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        match &app.modal {
            Modal::Input(st) => {
                assert!(matches!(st.kind, InputKind::ZipName { .. }));
                assert_eq!(st.text, "a.zip", "첫 항목 이름에서 딴 기본 이름");
            }
            _ => panic!("Ctrl-Z 는 압축 이름 입력창을 연다"),
        }
        // Esc 로 닫으면 아무 일도 일어나지 않는다.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        assert!(app.task.is_none());
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    /// zip 하나를 만들고 그 경로를 돌려준다.
    fn make_zip(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ndir_zip_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pack.zip");
        let file = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("one.txt", opts).unwrap();
        std::io::Write::write_all(&mut zw, b"hello").unwrap();
        zw.finish().unwrap();
        (dir, path)
    }

    #[test]
    fn zip_viewer_e_picks_a_folder_and_esc_returns() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (dir, path) = make_zip("viewer");
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.modal = Modal::Zip(crate::viewer::ZipState::open(&path).unwrap());
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        match &app.modal {
            Modal::ChooseDir(st) => {
                assert!(
                    matches!(st.mode, ChooseDirMode::ExtractZip { .. }),
                    "e 는 zip 풀기용 폴더 선택창을 연다"
                );
            }
            _ => panic!("e 는 폴더 선택창을 연다"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            matches!(app.modal, Modal::Zip(_)),
            "Esc 는 압축 내용 화면으로 돌아간다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_e_on_a_zip_picks_a_folder_and_esc_returns_to_the_list() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (dir, _path) = make_zip("extract");
        std::fs::write(dir.join("note.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let idx = app
            .view
            .iter()
            .position(|i| app.all[*i].name == "pack.zip")
            .expect("pack.zip 이 목록에 있다");
        app.sel = idx;
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert!(
            matches!(&app.modal, Modal::ChooseDir(st) if matches!(st.mode, ChooseDirMode::ExtractZip { .. })),
            "Ctrl-E 는 그 zip 의 풀기 폴더를 묻는다"
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None), "Esc 는 파일 목록으로 돌아온다");
        // zip 이 아닌 항목에서는 안내만 한다.
        let idx = app
            .view
            .iter()
            .position(|i| !app.all[*i].is_parent && app.all[*i].ext != "zip")
            .expect("다른 파일이 있다");
        app.sel = idx;
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, Modal::None));
        assert!(app.status.contains(".zip"), "zip 이 아니면 안내: {}", app.status);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 두 폴더(first, second)를 만들고 first 에서 시작하는 App 을 준비한다.
    fn two_folder_app(tag: &str) -> (App, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("ndir_toggle_{tag}_{}", std::process::id()));
        let first = base.join("first");
        let second = base.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let first = std::fs::canonicalize(&first).unwrap();
        let second = std::fs::canonicalize(&second).unwrap();
        (App::new(Config::default(), Some(first.clone())), first, second)
    }

    #[test]
    fn toggle_dir_alternates_between_two_folders() {
        let (mut app, first, second) = two_folder_app("swap");
        app.chdir(second.clone());
        app.alt_dir = Some(first.clone());
        app.toggle_dir();
        assert_eq!(app.cwd, first, "첫 Tab 은 짝 폴더로 이동");
        assert_eq!(app.alt_dir.as_ref(), Some(&second), "원래 폴더가 새 짝이 된다");
        app.toggle_dir();
        assert_eq!(app.cwd, second, "다시 Tab 하면 원래 폴더로 돌아온다");
        let _ = std::fs::remove_dir_all(app.cwd.parent().unwrap());
    }

    #[test]
    fn chdir_to_pick_remembers_the_previous_folder() {
        let (mut app, first, second) = two_folder_app("pick");
        app.chdir_to_pick(second.clone());
        assert_eq!(app.cwd, second);
        assert_eq!(app.alt_dir.as_ref(), Some(&first));
        assert!(app.status.contains("Folder:"), "상태 표시줄에 이동 결과를 남긴다");
        let _ = std::fs::remove_dir_all(app.cwd.parent().unwrap());
    }

    #[test]
    fn first_tab_opens_the_folder_picker() {
        let (mut app, _first, _second) = two_folder_app("open");
        app.toggle_dir();
        match &app.modal {
            Modal::Mcd(st) => assert!(st.pick, "짝 폴더가 없으면 선택 모드로 연다"),
            _ => panic!("짝 폴더가 없으면 NCD 가 열려야 한다"),
        }
        let _ = std::fs::remove_dir_all(app.cwd.parent().unwrap());
    }
}
