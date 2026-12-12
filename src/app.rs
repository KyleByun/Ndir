use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use ratatui::layout::Rect;

use crate::config::{Config, HotkeyKind};
use crate::fsutil::{self, Entry, SortKey};
use crate::mcd::McdState;
use crate::settings::SettingsState;
use crate::task::{ConflictChoice, TaskHandle, TaskMsg};
use crate::viewer::{MessageState, ViewState, ZipState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputKind {
    Command,
    Filter,
    PathMask,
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
    ZipExtract {
        path: PathBuf,
        selected: Vec<String>,
    },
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

pub struct ChooseDirState {
    pub move_mode: bool,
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
    Filter,
    Mask,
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
            (MenuAction::Mkdir, "New directory"),
            (MenuAction::Filter, "Filter (?)"),
            (MenuAction::Mask, "Path/mask (Ctrl-F)"),
            (MenuAction::Command, "Run command (/)"),
        ],
    ),
    (
        "View",
        &[
            (MenuAction::CycleSort, "Cycle sort (Ctrl-S)"),
            (MenuAction::Sort(SortKey::Name), "Sort by name (Ctrl-N)"),
            (MenuAction::Sort(SortKey::Ext), "Sort by ext (Ctrl-E)"),
            (MenuAction::Sort(SortKey::Size), "Sort by size"),
            (MenuAction::Sort(SortKey::Time), "Sort by date (Ctrl-T)"),
            (MenuAction::Sort(SortKey::None), "No sorting"),
            (MenuAction::ToggleDesc, "Reverse order (Ctrl--)"),
            (MenuAction::ToggleHidden, "Hidden files (Ctrl-Z)"),
            (MenuAction::ToggleAttrs, "Hidden+attrs (Ctrl-A)"),
            (MenuAction::ToggleExes, "Executables only (Ctrl-G)"),
            (MenuAction::ToggleLower, "Lowercase names (Ctrl-L)"),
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
}
