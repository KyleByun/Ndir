use crate::config::{ColorName, Config, HotkeyKind, HOTKEY_SLOTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    Display,
    Colors,
    Hotkeys,
    Font,
    About,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 5] = [
        SettingsTab::Display,
        SettingsTab::Colors,
        SettingsTab::Hotkeys,
        SettingsTab::Font,
        SettingsTab::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::Display => "Display",
            SettingsTab::Colors => "Colors",
            SettingsTab::Hotkeys => "Hotkeys",
            SettingsTab::Font => "Font",
            SettingsTab::About => "About",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayItem {
    ShowHidden,
    ShowAttrs,
    Lowercase,
    ExesOnly,
    Columns,
    SortKey,
    Descending,
    DirsFirst,
    ConfirmDelete,
    DeleteToTrash,
    BarModifierSwitch,
}

impl DisplayItem {
    pub const ALL: [DisplayItem; 11] = [
        DisplayItem::ShowHidden,
        DisplayItem::ShowAttrs,
        DisplayItem::Lowercase,
        DisplayItem::ExesOnly,
        DisplayItem::Columns,
        DisplayItem::SortKey,
        DisplayItem::Descending,
        DisplayItem::DirsFirst,
        DisplayItem::ConfirmDelete,
        DisplayItem::DeleteToTrash,
        DisplayItem::BarModifierSwitch,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DisplayItem::ShowHidden => "Show hidden files",
            DisplayItem::ShowAttrs => "Show attributes",
            DisplayItem::Lowercase => "Lowercase names",
            DisplayItem::ExesOnly => "Executables only",
            DisplayItem::Columns => "Columns (2-4)",
            DisplayItem::SortKey => "Sort key",
            DisplayItem::Descending => "Descending",
            DisplayItem::DirsFirst => "Directories first",
            DisplayItem::ConfirmDelete => "Confirm delete",
            DisplayItem::DeleteToTrash => "Delete to Trash",
            DisplayItem::BarModifierSwitch => "Bar follows Ctrl/Shift",
        }
    }

    pub fn value(self, cfg: &Config) -> String {
        match self {
            DisplayItem::ShowHidden => on_off(cfg.show_hidden),
            DisplayItem::ShowAttrs => on_off(cfg.show_attrs),
            DisplayItem::Lowercase => on_off(cfg.lowercase),
            DisplayItem::ExesOnly => on_off(cfg.exes_only),
            DisplayItem::Columns => cfg.columns.to_string(),
            DisplayItem::SortKey => cfg.sort.label().to_string(),
            DisplayItem::Descending => on_off(cfg.descending),
            DisplayItem::DirsFirst => on_off(cfg.dirs_first),
            DisplayItem::ConfirmDelete => on_off(cfg.confirm_delete),
            DisplayItem::DeleteToTrash => on_off(cfg.delete_to_trash),
            DisplayItem::BarModifierSwitch => on_off(cfg.bar_modifier_switch),
        }
    }

    /// 항목 값을 한 단계 바꾸고, 목록 재구성이 필요한지 돌려준다.
    pub fn adjust(self, cfg: &mut Config) -> bool {
        match self {
            DisplayItem::ShowHidden => cfg.show_hidden = !cfg.show_hidden,
            DisplayItem::ShowAttrs => cfg.show_attrs = !cfg.show_attrs,
            DisplayItem::Lowercase => cfg.lowercase = !cfg.lowercase,
            DisplayItem::ExesOnly => cfg.exes_only = !cfg.exes_only,
            DisplayItem::Columns => cfg.columns = if cfg.columns >= 4 { 2 } else { cfg.columns + 1 },
            DisplayItem::SortKey => cfg.sort = cfg.sort.cycle(1),
            DisplayItem::Descending => cfg.descending = !cfg.descending,
            DisplayItem::DirsFirst => cfg.dirs_first = !cfg.dirs_first,
            DisplayItem::ConfirmDelete => cfg.confirm_delete = !cfg.confirm_delete,
            DisplayItem::DeleteToTrash => cfg.delete_to_trash = !cfg.delete_to_trash,
            DisplayItem::BarModifierSwitch => cfg.bar_modifier_switch = !cfg.bar_modifier_switch,
        }
        true
    }
}

pub fn on_off(v: bool) -> String {
    if v {
        "On".to_string()
    } else {
        "Off".to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorTarget {
    Dir,
    Exe,
    Bat,
    Archive,
    Image,
    Media,
    Doc,
    Source,
    Link,
    Other,
    SelBg,
    Sep,
    PathBg,
    PathFg,
    StatusBg,
    StatusFg,
    FkeyBg,
    FkeyFg,
    FkeyKey,
    ActionBg,
    ActionFg,
    ActionKey,
    Hidden,
    Marked,
}

impl ColorTarget {
    pub const ALL: [ColorTarget; 24] = [
        ColorTarget::Dir,
        ColorTarget::Exe,
        ColorTarget::Bat,
        ColorTarget::Archive,
        ColorTarget::Image,
        ColorTarget::Media,
        ColorTarget::Doc,
        ColorTarget::Source,
        ColorTarget::Link,
        ColorTarget::Other,
        ColorTarget::SelBg,
        ColorTarget::Sep,
        ColorTarget::PathBg,
        ColorTarget::PathFg,
        ColorTarget::StatusBg,
        ColorTarget::StatusFg,
        ColorTarget::FkeyBg,
        ColorTarget::FkeyFg,
        ColorTarget::FkeyKey,
        ColorTarget::ActionBg,
        ColorTarget::ActionFg,
        ColorTarget::ActionKey,
        ColorTarget::Hidden,
        ColorTarget::Marked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ColorTarget::Dir => "Directory",
            ColorTarget::Exe => "Executable (EXE)",
            ColorTarget::Bat => "Batch (BAT/CMD/SH)",
            ColorTarget::Archive => "Archive",
            ColorTarget::Image => "Image",
            ColorTarget::Media => "Media",
            ColorTarget::Doc => "Document",
            ColorTarget::Source => "Source/config",
            ColorTarget::Link => "Symlink",
            ColorTarget::Other => "Other file",
            ColorTarget::SelBg => "Selection bar bg",
            ColorTarget::Sep => "Column divider",
            ColorTarget::PathBg => "Path bar bg",
            ColorTarget::PathFg => "Path bar fg",
            ColorTarget::StatusBg => "Status bar bg",
            ColorTarget::StatusFg => "Status bar fg",
            ColorTarget::FkeyBg => "Hotkey bar bg",
            ColorTarget::FkeyFg => "Hotkey bar fg",
            ColorTarget::FkeyKey => "Hotkey name color",
            ColorTarget::ActionBg => "Action bar bg",
            ColorTarget::ActionFg => "Action bar fg",
            ColorTarget::ActionKey => "Shortcut color",
            ColorTarget::Hidden => "Hidden file",
            ColorTarget::Marked => "Marked file",
        }
    }

    pub fn get(self, cfg: &Config) -> ColorName {
        let t = &cfg.theme;
        match self {
            ColorTarget::Dir => t.dir,
            ColorTarget::Exe => t.exe,
            ColorTarget::Bat => t.bat,
            ColorTarget::Archive => t.archive,
            ColorTarget::Image => t.image,
            ColorTarget::Media => t.media,
            ColorTarget::Doc => t.doc,
            ColorTarget::Source => t.source,
            ColorTarget::Link => t.link,
            ColorTarget::Other => t.other,
            ColorTarget::SelBg => t.sel_bg,
            ColorTarget::Sep => t.sep,
            ColorTarget::PathBg => t.path_bg,
            ColorTarget::PathFg => t.path_fg,
            ColorTarget::StatusBg => t.status_bg,
            ColorTarget::StatusFg => t.status_fg,
            ColorTarget::FkeyBg => t.fkey_bg,
            ColorTarget::FkeyFg => t.fkey_fg,
            ColorTarget::FkeyKey => t.fkey_key,
            ColorTarget::ActionBg => t.action_bg,
            ColorTarget::ActionFg => t.action_fg,
            ColorTarget::ActionKey => t.action_key,
            ColorTarget::Hidden => t.hidden,
            ColorTarget::Marked => t.marked,
        }
    }

    pub fn set(self, cfg: &mut Config, c: ColorName) {
        let t = &mut cfg.theme;
        match self {
            ColorTarget::Dir => t.dir = c,
            ColorTarget::Exe => t.exe = c,
            ColorTarget::Bat => t.bat = c,
            ColorTarget::Archive => t.archive = c,
            ColorTarget::Image => t.image = c,
            ColorTarget::Media => t.media = c,
            ColorTarget::Doc => t.doc = c,
            ColorTarget::Source => t.source = c,
            ColorTarget::Link => t.link = c,
            ColorTarget::Other => t.other = c,
            ColorTarget::SelBg => t.sel_bg = c,
            ColorTarget::Sep => t.sep = c,
            ColorTarget::PathBg => t.path_bg = c,
            ColorTarget::PathFg => t.path_fg = c,
            ColorTarget::StatusBg => t.status_bg = c,
            ColorTarget::StatusFg => t.status_fg = c,
            ColorTarget::FkeyBg => t.fkey_bg = c,
            ColorTarget::FkeyFg => t.fkey_fg = c,
            ColorTarget::FkeyKey => t.fkey_key = c,
            ColorTarget::ActionBg => t.action_bg = c,
            ColorTarget::ActionFg => t.action_fg = c,
            ColorTarget::ActionKey => t.action_key = c,
            ColorTarget::Hidden => t.hidden = c,
            ColorTarget::Marked => t.marked = c,
        }
    }
}

/// 설정 창의 두 영역. 어느 쪽이 키 입력을 받는지 나타낸다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPane {
    /// 왼쪽 분류 메뉴
    Menu,
    /// 오른쪽 설정 항목
    Content,
}

pub struct SettingsState {
    pub tab: usize,
    pub row: usize,
    pub pane: SettingsPane,
    pub color_pick: Option<(ColorTarget, usize)>,
    pub status: String,
}

impl SettingsState {
    pub fn new() -> SettingsState {
        SettingsState {
            tab: 0,
            row: 0,
            pane: SettingsPane::Menu,
            color_pick: None,
            status: String::new(),
        }
    }

    pub fn current_tab(&self) -> SettingsTab {
        SettingsTab::ALL[self.tab.min(SettingsTab::ALL.len() - 1)]
    }

    /// 왼쪽 메뉴로 포커스를 옮긴다.
    pub fn focus_menu(&mut self) {
        self.pane = SettingsPane::Menu;
    }

    /// 오른쪽 설정 항목으로 포커스를 옮긴다.
    pub fn focus_content(&mut self) {
        self.pane = SettingsPane::Content;
    }

    /// 위로 이동. 메뉴면 분류를, 내용이면 항목을 옮긴다.
    pub fn move_up(&mut self) {
        match self.pane {
            SettingsPane::Menu => self.move_tab(-1),
            SettingsPane::Content => self.move_row(-1),
        }
    }

    /// 아래로 이동. 메뉴면 분류를, 내용이면 항목을 옮긴다.
    pub fn move_down(&mut self) {
        match self.pane {
            SettingsPane::Menu => self.move_tab(1),
            SettingsPane::Content => self.move_row(1),
        }
    }

    pub fn rows_len(&self) -> usize {
        match self.current_tab() {
            SettingsTab::Display => DisplayItem::ALL.len(),
            SettingsTab::Colors => ColorTarget::ALL.len(),
            SettingsTab::Hotkeys => HOTKEY_SLOTS,
            SettingsTab::Font => 0,
            SettingsTab::About => 0,
        }
    }

    pub fn move_row(&mut self, delta: i32) {
        let len = self.rows_len();
        if len == 0 {
            self.row = 0;
            return;
        }
        let next = self.row as i32 + delta;
        self.row = next.clamp(0, len as i32 - 1) as usize;
    }

    pub fn move_tab(&mut self, delta: i32) {
        let n = SettingsTab::ALL.len() as i32;
        self.tab = ((self.tab as i32 + delta).rem_euclid(n)) as usize;
        self.row = 0;
    }

    pub fn hotkey_label(&self, idx: usize) -> String {
        let kind = if idx < 9 {
            HotkeyKind::Plain
        } else if idx < 18 {
            HotkeyKind::Shift
        } else {
            HotkeyKind::Ctrl
        };
        kind.label(idx % 9 + 1)
    }
}

pub fn font_help() -> Vec<String> {
    vec![
        "The app cannot change the terminal font while it is running.".to_string(),
        "Change the font/size in your terminal settings, then run ndir again.".to_string(),
        String::new(),
        "[Linux]".to_string(),
        "  GNOME Terminal : Edit > Preferences > Text/Font".to_string(),
        "  Konsole        : Settings > Edit Profile > Appearance".to_string(),
        "  kitty          : set font_family, font_size in kitty.conf".to_string(),
        "  alacritty      : [font] section in alacritty.toml".to_string(),
        "  wezterm        : config.font in wezterm.lua".to_string(),
        String::new(),
        "[macOS]".to_string(),
        "  Terminal.app   : Preferences > Profiles > Text > Change Font".to_string(),
        "  iTerm2         : Settings > Profiles > Text > Font".to_string(),
        String::new(),
        "[Windows]".to_string(),
        "  Windows Terminal : Settings > Profile > Appearance > Font".to_string(),
        "  cmd.exe          : right-click title bar > Properties > Font".to_string(),
        String::new(),
        "Recommendation: a monospace font (D2Coding, Nanum Gothic Coding, JetBrains Mono)".to_string(),
        "Use a monospace font where CJK glyphs are exactly two cells wide.".to_string(),
    ]
}

pub fn about_help(enhanced: bool, bar_switch: bool) -> Vec<String> {
    let nav_line = if cfg!(target_os = "macos") {
        "  Shift-F1    Settings (fixed)  F10 NCD  Ctrl-Q QCD  Ctrl-O Menu".to_string()
    } else {
        "  Shift-F1    Settings (fixed)  F10 NCD  F11 QCD  F12 Menu".to_string()
    };
    vec![
        format!(
            "Ndir {}  (build {})",
            crate::version_string(),
            crate::build_stamp()
        ),
        "Mdir-style terminal file manager (Rust + ratatui)".to_string(),
        String::new(),
        format!("Config file: {} (theme + hotkeys + recent + QCD)", Config::path().display()),
        format!(
            "Modifier bar: {}  (terminal protocol: {}, Ctrl/Shift switch: {})",
            if enhanced && bar_switch { "active" } else { "unavailable" },
            if enhanced { "kitty" } else { "legacy" },
            if bar_switch { "on" } else { "off" }
        ),
        String::new(),
        "Main shortcuts".to_string(),
        "  Enter       Open dir / run / view archive".to_string(),
        "  Space       Mark file (tag)".to_string(),
        "  Tab         Jump between the current folder and the picked one".to_string(),
        "  Shift-F     Select folder (NCD tree, Enter moves there)".to_string(),
        "  Ctrl+Right/Left  More/fewer columns (2-4)".to_string(),
        "  Ctrl-C      Copy            Ctrl-M  Move".to_string(),
        "  Ctrl-R      Rename          Ctrl-D  Trash (Shift-Del: delete now)".to_string(),
        "  Ctrl-V      View            Ctrl-F  Find files (name/text)".to_string(),
        "  Shift-A     Hidden+attrs    Shift-Z  Hidden files".to_string(),
        "  Ctrl-S      Cycle sort Name>Ext>Size>Date".to_string(),
        "  Shift-N/E/S/T  Sort by name/ext/size/date".to_string(),
        "  Shift-G     Executables only  Shift-L  Lowercase".to_string(),
        "  Shift--     Reverse order   Ctrl-A   Select all".to_string(),
        "  Shift-R     Refresh folder (also Ctrl-Shift-R)".to_string(),
        "  Ctrl-Z      Compress to .zip (name is editable)  Ctrl-E  Extract archive".to_string(),
        "  Alt-F       Find history (last 10), Enter runs one again".to_string(),
        "  Ctrl-BS     Previous dir    Ctrl-X  Quit".to_string(),
        "  F1-F9, Shift-F1-F9, Ctrl-F1-F9  Run hotkey".to_string(),
        "  Hold Ctrl/Shift  Top bar shows that set".to_string(),
        nav_line,
        "  /           Run command     ?   Filter".to_string(),
        "  Letter key  Jump to file starting with that letter (lowercase)".to_string(),
        "  Esc         Open the menu (Exit > Quit asks first)".to_string(),
        "  Settings    Left/Right switch pane, Up/Down move, Enter change".to_string(),
        "  NCD         F3 next drive, 2+ drives are listed at the top".to_string(),
        "  F2          Viewer (fixed) - text lines or hex dump".to_string(),
        "  Ctrl-F      In the viewer: search, F3 next, F4 previous".to_string(),
    ]
}
