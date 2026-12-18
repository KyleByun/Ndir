use crate::config::{ColorName, Config, HotkeyKind, HOTKEY_SLOTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    Display,
    Colors,
    Hotkeys,
    Network,
    Font,
    About,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 6] = [
        SettingsTab::Display,
        SettingsTab::Colors,
        SettingsTab::Hotkeys,
        SettingsTab::Network,
        SettingsTab::Font,
        SettingsTab::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::Display => "Display",
            SettingsTab::Colors => "Colors",
            SettingsTab::Hotkeys => "Shortcut",
            SettingsTab::Network => "Network",
            SettingsTab::Font => "Font",
            SettingsTab::About => "About",
        }
    }

    /// 탭 번호(대소문자/이름으로 찾을 때). 지금은 테스트에서만 쓴다 — 메뉴의
    /// Network servers 는 설정 탭이 아니라 네트워크 창을 연다.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn index(self) -> usize {
        SettingsTab::ALL
            .iter()
            .position(|t| *t == self)
            .unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayItem {
    ShowHidden,
    ShowAttrs,
    Lowercase,
    ExesOnly,
    Columns,
    DateFormat,
    SortKey,
    Descending,
    DirsFirst,
    ConfirmDelete,
    DeleteToTrash,
    BarModifierSwitch,
}

impl DisplayItem {
    pub const ALL: [DisplayItem; 12] = [
        DisplayItem::ShowHidden,
        DisplayItem::ShowAttrs,
        DisplayItem::Lowercase,
        DisplayItem::ExesOnly,
        DisplayItem::Columns,
        DisplayItem::DateFormat,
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
            DisplayItem::DateFormat => "Date format",
            DisplayItem::SortKey => "Sort key",
            DisplayItem::Descending => "Descending",
            DisplayItem::DirsFirst => "Directories first",
            DisplayItem::ConfirmDelete => "Confirm delete",
            DisplayItem::DeleteToTrash => "Delete to Trash",
            DisplayItem::BarModifierSwitch => "Bar shows held Ctrl/Shift",
        }
    }

    pub fn value(self, cfg: &Config) -> String {
        match self {
            DisplayItem::ShowHidden => on_off(cfg.show_hidden),
            DisplayItem::ShowAttrs => on_off(cfg.show_attrs),
            DisplayItem::Lowercase => on_off(cfg.lowercase),
            DisplayItem::ExesOnly => on_off(cfg.exes_only),
            DisplayItem::Columns => cfg.columns.to_string(),
            DisplayItem::DateFormat => date_format_label(&cfg.date_format),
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
            DisplayItem::Columns => {
                cfg.columns = if cfg.columns >= 4 { 2 } else { cfg.columns + 1 }
            }
            DisplayItem::DateFormat => cfg.date_format = next_date_format(&cfg.date_format),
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

/// 설정 값을 사람이 읽을 이름으로. `auto` 는 실제 적용 형식까지 함께 보여 준다.
pub fn date_format_label(setting: &str) -> String {
    let setting = setting.trim();
    for (value, label) in crate::fsutil::DATE_FORMATS {
        if (setting.is_empty() && value == "auto") || setting == value {
            if value == "auto" {
                return format!("{label} = {}", crate::fsutil::resolve_date_format(setting));
            }
            return label.to_string();
        }
    }
    setting.to_string()
}

/// 다음 시간 형식(auto → 26-12-12 → 2026-12-12 → 12-12 → 날짜만 → 시각만 → auto).
pub fn next_date_format(setting: &str) -> String {
    let setting = setting.trim();
    let current = if setting.is_empty() { "auto" } else { setting };
    let idx = crate::fsutil::DATE_FORMATS
        .iter()
        .position(|(value, _)| *value == current)
        .unwrap_or(0);
    let next = (idx + 1) % crate::fsutil::DATE_FORMATS.len();
    let value = crate::fsutil::DATE_FORMATS[next].0;
    // auto 는 빈 문자열로 저장한다(설정 파일이 간결해진다).
    if value == "auto" {
        String::new()
    } else {
        value.to_string()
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

#[derive(Clone)]
pub struct SettingsState {
    pub tab: usize,
    pub row: usize,
    pub pane: SettingsPane,
    pub color_pick: Option<(ColorTarget, usize)>,
    pub status: String,
    /// 상태 메시지를 언제까지 보여 줄지(지나면 안내문으로 돌아간다).
    pub status_until: Option<std::time::Instant>,
    /// Network 탭에 보여 줄 서버 목록(servers.json 에서 읽어 둔 것).
    pub servers: Vec<crate::servers::ServerDef>,
}

/// 설정 창 상태 메시지를 보여 주는 시간(초).
const STATUS_SECONDS: u64 = 4;

impl SettingsState {
    /// 상태 메시지를 띄운다(몇 초 뒤 사라지고 안내문이 돌아온다).
    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
        self.status_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(STATUS_SECONDS));
    }

    /// 지금 보여 줄 상태 메시지 — 만료됐으면 지우고 None.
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

    pub fn new() -> SettingsState {
        SettingsState {
            tab: 0,
            row: 0,
            pane: SettingsPane::Menu,
            color_pick: None,
            status: String::new(),
            status_until: None,
            servers: crate::servers::load(),
        }
    }

    /// 디스크에서 서버 목록을 다시 읽는다.
    pub fn reload_servers(&mut self) {
        self.servers = crate::servers::load();
        let len = self.servers.len() + 1;
        if self.row >= len {
            self.row = len - 1;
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
            // 0번 줄은 "Add server" 버튼, 그 아래가 서버 목록이다.
            SettingsTab::Network => 1 + self.servers.len(),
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
        "Recommendation: a monospace font (D2Coding, Nanum Gothic Coding, JetBrains Mono)"
            .to_string(),
        "Use a monospace font where CJK glyphs are exactly two cells wide.".to_string(),
    ]
}

/// About 창에 적는 저자 정보.
pub const AUTHOR_NAME: &str = "Kyle Byun";
pub const AUTHOR_EMAIL: &str = "byunhy69@gmail.com";
pub const AUTHOR_SITE: &str = "https://geeknnerd.com/";
pub const AUTHOR_GITHUB: &str = "https://github.com/KyleByun/Ndir";

/// About 본문에서 클릭할 수 있는 줄을 찾는다 — (줄 번호, 열 URL).
/// 주소는 `https://…` 그대로, 전자우편은 `mailto:` 로 연다.
pub fn about_links(lines: &[String]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        for token in line.split_whitespace() {
            let t = token.trim_matches(|c: char| "<>()[],;".contains(c));
            if t.starts_with("https://") || t.starts_with("http://") {
                out.push((i, t.to_string()));
                break;
            }
            if t == AUTHOR_EMAIL {
                out.push((i, format!("mailto:{t}")));
                break;
            }
        }
    }
    out
}

pub fn about_help(enhanced: bool, bar_switch: bool, saw_modifier: bool) -> Vec<String> {
    // Windows 콘솔은 modifier 단독 이벤트가 없어 OS 상태를 폴링한다.
    let polled = cfg!(windows);
    let bar_on = (enhanced || polled) && bar_switch;
    let protocol = if enhanced {
        "kitty"
    } else if polled {
        "console poll"
    } else {
        "legacy"
    };
    // 단축키 목록은 F1 Help 에 있다 — 여기서는 중복을 피하고 프로그램 정보만 적는다.
    vec![
        format!(
            "Ndir {}  (build {})",
            crate::version_string(),
            crate::build_stamp()
        ),
        "Mdir-style terminal file manager (Rust + ratatui)".to_string(),
        String::new(),
        "Author".to_string(),
        format!("  {AUTHOR_NAME} <{AUTHOR_EMAIL}>"),
        format!("  Homepage   {AUTHOR_SITE}"),
        format!("  GitHub     {AUTHOR_GITHUB}"),
        String::new(),
        format!("Config file: {}", Config::path().display()),
        "  theme + hotkeys + recent + QCD + find history".to_string(),
        format!(
            "Modifier bar: {}  (protocol: {}, bare Ctrl/Shift events: {})",
            if bar_on { "on" } else { "off" },
            protocol,
            if !bar_on {
                "off"
            } else if saw_modifier {
                "seen"
            } else {
                "not seen yet"
            }
        ),
        String::new(),
        "Keys and commands: F1 Help, F12 Menu > Help".to_string(),
        "This window: click a coloured line to open it, Esc closes".to_string(),
    ]
}
