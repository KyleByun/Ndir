use std::path::PathBuf;

use ratatui::style::Color;
use serde::{Deserialize, Serialize};

use crate::fsutil::SortKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorName {
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Gray,
    DarkGray,
    LightRed,
    LightGreen,
    LightYellow,
    LightBlue,
    LightMagenta,
    LightCyan,
    White,
}

impl ColorName {
    pub const ALL: [ColorName; 16] = [
        ColorName::Black,
        ColorName::Red,
        ColorName::Green,
        ColorName::Yellow,
        ColorName::Blue,
        ColorName::Magenta,
        ColorName::Cyan,
        ColorName::Gray,
        ColorName::DarkGray,
        ColorName::LightRed,
        ColorName::LightGreen,
        ColorName::LightYellow,
        ColorName::LightBlue,
        ColorName::LightMagenta,
        ColorName::LightCyan,
        ColorName::White,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ColorName::Black => "Black",
            ColorName::Red => "Red",
            ColorName::Green => "Green",
            ColorName::Yellow => "Yellow",
            ColorName::Blue => "Blue",
            ColorName::Magenta => "Magenta",
            ColorName::Cyan => "Cyan",
            ColorName::Gray => "Gray",
            ColorName::DarkGray => "DarkGray",
            ColorName::LightRed => "LightRed",
            ColorName::LightGreen => "LightGreen",
            ColorName::LightYellow => "LightYellow",
            ColorName::LightBlue => "LightBlue",
            ColorName::LightMagenta => "LightMagenta",
            ColorName::LightCyan => "LightCyan",
            ColorName::White => "White",
        }
    }

    pub fn color(self) -> Color {
        match self {
            ColorName::Black => Color::Black,
            ColorName::Red => Color::Red,
            ColorName::Green => Color::Green,
            ColorName::Yellow => Color::Yellow,
            ColorName::Blue => Color::Blue,
            ColorName::Magenta => Color::Magenta,
            ColorName::Cyan => Color::Cyan,
            ColorName::Gray => Color::Gray,
            ColorName::DarkGray => Color::DarkGray,
            ColorName::LightRed => Color::LightRed,
            ColorName::LightGreen => Color::LightGreen,
            ColorName::LightYellow => Color::LightYellow,
            ColorName::LightBlue => Color::LightBlue,
            ColorName::LightMagenta => Color::LightMagenta,
            ColorName::LightCyan => Color::LightCyan,
            ColorName::White => Color::White,
        }
    }

}

pub fn color_dir() -> ColorName {
    ColorName::LightRed
}
pub fn color_exe() -> ColorName {
    ColorName::LightGreen
}
pub fn color_bat() -> ColorName {
    ColorName::LightYellow
}
pub fn color_archive() -> ColorName {
    ColorName::LightMagenta
}
pub fn color_image() -> ColorName {
    ColorName::LightCyan
}
pub fn color_media() -> ColorName {
    ColorName::Cyan
}
pub fn color_doc() -> ColorName {
    ColorName::White
}
pub fn color_source() -> ColorName {
    ColorName::LightBlue
}
pub fn color_link() -> ColorName {
    ColorName::LightCyan
}
pub fn color_other() -> ColorName {
    ColorName::Gray
}
pub fn color_sel_bg() -> ColorName {
    ColorName::Red
}
pub fn color_sep() -> ColorName {
    ColorName::Cyan
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Theme {
    #[serde(default = "color_dir")]
    pub dir: ColorName,
    #[serde(default = "color_exe")]
    pub exe: ColorName,
    #[serde(default = "color_bat")]
    pub bat: ColorName,
    #[serde(default = "color_archive")]
    pub archive: ColorName,
    #[serde(default = "color_image")]
    pub image: ColorName,
    #[serde(default = "color_media")]
    pub media: ColorName,
    #[serde(default = "color_doc")]
    pub doc: ColorName,
    #[serde(default = "color_source")]
    pub source: ColorName,
    #[serde(default = "color_link")]
    pub link: ColorName,
    #[serde(default = "color_other")]
    pub other: ColorName,
    #[serde(default = "color_sel_bg")]
    pub sel_bg: ColorName,
    #[serde(default = "color_sep")]
    pub sep: ColorName,
    #[serde(default = "color_path_bg")]
    pub path_bg: ColorName,
    #[serde(default = "color_path_fg")]
    pub path_fg: ColorName,
    #[serde(default = "color_status_bg")]
    pub status_bg: ColorName,
    #[serde(default = "color_status_fg")]
    pub status_fg: ColorName,
    #[serde(default = "color_fkey_bg")]
    pub fkey_bg: ColorName,
    #[serde(default = "color_fkey_fg")]
    pub fkey_fg: ColorName,
    #[serde(default = "color_fkey_key")]
    pub fkey_key: ColorName,
    #[serde(default = "color_action_bg")]
    pub action_bg: ColorName,
    #[serde(default = "color_action_fg")]
    pub action_fg: ColorName,
    #[serde(default = "color_action_key")]
    pub action_key: ColorName,
    #[serde(default = "color_hidden")]
    pub hidden: ColorName,
    #[serde(default = "color_marked")]
    pub marked: ColorName,
}

pub fn color_path_bg() -> ColorName {
    ColorName::Gray
}
pub fn color_path_fg() -> ColorName {
    ColorName::Black
}
pub fn color_status_bg() -> ColorName {
    ColorName::Gray
}
pub fn color_status_fg() -> ColorName {
    ColorName::Black
}
pub fn color_fkey_bg() -> ColorName {
    ColorName::Black
}
pub fn color_fkey_fg() -> ColorName {
    ColorName::White
}
pub fn color_fkey_key() -> ColorName {
    ColorName::LightYellow
}
pub fn color_action_bg() -> ColorName {
    ColorName::Black
}
pub fn color_action_fg() -> ColorName {
    ColorName::White
}
pub fn color_action_key() -> ColorName {
    ColorName::LightYellow
}
pub fn color_hidden() -> ColorName {
    ColorName::Magenta
}
pub fn color_marked() -> ColorName {
    ColorName::LightMagenta
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            dir: color_dir(),
            exe: color_exe(),
            bat: color_bat(),
            archive: color_archive(),
            image: color_image(),
            media: color_media(),
            doc: color_doc(),
            source: color_source(),
            link: color_link(),
            other: color_other(),
            sel_bg: color_sel_bg(),
            sep: color_sep(),
            path_bg: color_path_bg(),
            path_fg: color_path_fg(),
            status_bg: color_status_bg(),
            status_fg: color_status_fg(),
            fkey_bg: color_fkey_bg(),
            fkey_fg: color_fkey_fg(),
            fkey_key: color_fkey_key(),
            action_bg: color_action_bg(),
            action_fg: color_action_fg(),
            action_key: color_action_key(),
            hidden: color_hidden(),
            marked: color_marked(),
        }
    }
}

pub const HOTKEY_SLOTS: usize = 27;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyKind {
    Plain,
    Shift,
    Ctrl,
}

impl HotkeyKind {
    pub fn label(self, n: usize) -> String {
        match self {
            HotkeyKind::Plain => format!("F{n}"),
            HotkeyKind::Shift => format!("Shift-F{n}"),
            HotkeyKind::Ctrl => format!("Ctrl-F{n}"),
        }
    }
}

pub fn slot_index(kind: HotkeyKind, n: usize) -> usize {
    let base = match kind {
        HotkeyKind::Plain => 0,
        HotkeyKind::Shift => 9,
        HotkeyKind::Ctrl => 18,
    };
    base + n.saturating_sub(1)
}

#[cfg(test)]
pub fn slot_from_index(idx: usize) -> (HotkeyKind, usize) {
    match idx / 9 {
        0 => (HotkeyKind::Plain, idx % 9 + 1),
        1 => (HotkeyKind::Shift, idx % 9 + 1),
        _ => (HotkeyKind::Ctrl, idx % 9 + 1),
    }
}

pub fn default_hotkeys() -> Vec<String> {
    let mut v = vec![String::new(); HOTKEY_SLOTS];
    v[0] = "help".to_string();
    v
}

fn default_columns() -> usize {
    3
}

fn default_dirs_first() -> bool {
    true
}

fn default_bar_modifier_switch() -> bool {
    true
}

fn default_delete_to_trash() -> bool {
    true
}

fn default_confirm_delete() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub version: u32,
    #[serde(default = "default_columns")]
    pub columns: usize,
    #[serde(default)]
    pub show_hidden: bool,
    #[serde(default)]
    pub show_attrs: bool,
    #[serde(default)]
    pub lowercase: bool,
    #[serde(default)]
    pub exes_only: bool,
    #[serde(default)]
    pub sort: SortKey,
    #[serde(default)]
    pub descending: bool,
    #[serde(default = "default_dirs_first")]
    pub dirs_first: bool,
    #[serde(default = "default_confirm_delete")]
    pub confirm_delete: bool,
    #[serde(default = "default_delete_to_trash")]
    pub delete_to_trash: bool,
    /// 상단 핫키 바가 Ctrl/Shift 를 따라 바뀔지 여부.
    #[serde(default = "default_bar_modifier_switch")]
    pub bar_modifier_switch: bool,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default = "default_hotkeys")]
    pub hotkeys: Vec<String>,
    #[serde(default)]
    pub recent_dest: Vec<PathBuf>,
    #[serde(default)]
    pub qcd: Vec<Option<PathBuf>>,
    #[serde(default)]
    pub last_dir: Option<PathBuf>,
    #[serde(default = "default_cmd_history")]
    pub cmd_history: Vec<String>,
}

fn default_cmd_history() -> Vec<String> {
    Vec::new()
}

/// 설정 구조가 바뀔 때 올린다. 낮은 버전은 테마를 새 기본값으로 되돌린다.
pub const CONFIG_VERSION: u32 = 2;

impl Default for Config {
    fn default() -> Self {
        Config {
            version: CONFIG_VERSION,
            columns: default_columns(),
            show_hidden: false,
            show_attrs: false,
            lowercase: false,
            exes_only: false,
            sort: SortKey::Name,
            descending: false,
            dirs_first: true,
            confirm_delete: true,
            delete_to_trash: true,
            bar_modifier_switch: true,
            theme: Theme::default(),
            hotkeys: default_hotkeys(),
            recent_dest: Vec::new(),
            qcd: vec![None; 10],
            last_dir: None,
            cmd_history: Vec::new(),
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("ndir").join("config.json")
    }

    pub fn load() -> Config {
        let path = Config::path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Config::default();
        };
        let mut cfg: Config = serde_json::from_str(&text).unwrap_or_default();
        if cfg.version < CONFIG_VERSION {
            cfg.theme = Theme::default();
            cfg.version = CONFIG_VERSION;
        }
        cfg.columns = cfg.columns.clamp(2, 4);
        if cfg.hotkeys.len() < HOTKEY_SLOTS {
            cfg.hotkeys.resize(HOTKEY_SLOTS, String::new());
        }
        cfg.hotkeys.truncate(HOTKEY_SLOTS);
        if cfg.qcd.len() < 10 {
            cfg.qcd.resize(10, None);
        }
        cfg.qcd.truncate(10);
        if cfg.recent_dest.len() > 15 {
            cfg.recent_dest.truncate(15);
        }
        cfg
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Config::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string());
        std::fs::write(&path, text)
    }

    pub fn push_recent(&mut self, dir: &std::path::Path) {
        self.recent_dest.retain(|p| p != dir);
        self.recent_dest.insert(0, dir.to_path_buf());
        self.recent_dest.truncate(15);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_mapping_roundtrip() {
        assert_eq!(slot_index(HotkeyKind::Plain, 1), 0);
        assert_eq!(slot_index(HotkeyKind::Plain, 9), 8);
        assert_eq!(slot_index(HotkeyKind::Shift, 1), 9);
        assert_eq!(slot_index(HotkeyKind::Ctrl, 9), 26);
        for idx in 0..HOTKEY_SLOTS {
            let (kind, n) = slot_from_index(idx);
            assert_eq!(slot_index(kind, n), idx);
        }
    }

    #[test]
    fn config_defaults_are_clamped() {
        let cfg = Config::default();
        assert!((2..=4).contains(&cfg.columns));
        assert_eq!(cfg.hotkeys.len(), HOTKEY_SLOTS);
        assert_eq!(cfg.qcd.len(), 10);
    }
}
