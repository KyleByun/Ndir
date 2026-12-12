use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::path::PathBuf;

use crate::app::{
    ActionHit, App, BarMod, ChooseDirState, ConfirmAction, ConflictState, DrivesState, HelpState,
    InputKind, KeyHit, MenuState, Modal, QcdState,
};
use crate::config::HotkeyKind;
use crate::fsutil::{self, SortKey};
use crate::settings::{ColorTarget, DisplayItem, SettingsTab};
use crate::task::ConflictChoice;
use crate::viewer::{MessageState, ViewState, ZipState};

/// kitty 키보드 프로토콜에서 기능키가 오는 사설영역(U+E000 대역) 코드포인트의 시작.
/// REPORT_ALL_KEYS_AS_ESCAPE_CODES 를 켜면 화살표·F1-F12·Enter 등이 `CSI <codepoint> u`
/// 로 오는데, crossterm 0.28 은 이 범위를 키로 번역하지 않아 일반 문자로 새어 들어온다.
/// 그대로 두면 F11/F12 로 QCD·Menu 를 열 수 없고 글자 점프로 소비된다.
const KITTY_PUA_BASE: u32 = 0xE000;
const KITTY_F1: u32 = 0xE014;

fn kitty_key_code(code: KeyCode) -> KeyCode {
    let KeyCode::Char(c) = code else {
        return code;
    };
    let cp = c as u32;
    match cp {
        n if n >= KITTY_PUA_BASE && n <= KITTY_PUA_BASE + 0x13 => match n - KITTY_PUA_BASE {
            0x00 => KeyCode::Esc,
            0x01 => KeyCode::Enter,
            0x02 => KeyCode::Tab,
            0x03 => KeyCode::Backspace,
            0x04 => KeyCode::Insert,
            0x05 => KeyCode::Delete,
            0x06 => KeyCode::Left,
            0x07 => KeyCode::Right,
            0x08 => KeyCode::Up,
            0x09 => KeyCode::Down,
            0x0A => KeyCode::PageUp,
            0x0B => KeyCode::PageDown,
            0x0C => KeyCode::Home,
            0x0D => KeyCode::End,
            0x0E => KeyCode::CapsLock,
            0x0F => KeyCode::ScrollLock,
            0x10 => KeyCode::NumLock,
            0x11 => KeyCode::PrintScreen,
            0x12 => KeyCode::Pause,
            _ => KeyCode::Menu,
        },
        n if (KITTY_F1..=KITTY_F1 + 34).contains(&n) => {
            KeyCode::F((n - KITTY_F1 + 1) as u8)
        }
        _ => code,
    }
}

/// 키를 누르고 있을 때 반복을 허용할 키. Enter·Esc·Space 처럼 한 번만 실행해야 하는
/// 키는 반복을 무시한다(프로그램 중복 실행, 선택 토글 꼬임 방지).
fn accepts_repeat(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::Backspace
            | KeyCode::Delete
    )
}

fn normalize_key(key: KeyEvent) -> KeyEvent {
    let code = kitty_key_code(key.code);
    if code == key.code {
        key
    } else {
        KeyEvent { code, ..key }
    }
}

fn char_index_to_byte(s: &str, idx: usize) -> usize {
    s.char_indices()
        .nth(idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

fn insert_at(s: &mut String, cursor: usize, ch: char) -> usize {
    let byte = char_index_to_byte(s, cursor);
    s.insert(byte, ch);
    cursor + 1
}

fn remove_before(s: &mut String, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }
    let start = char_index_to_byte(s, cursor - 1);
    let end = char_index_to_byte(s, cursor);
    s.replace_range(start..end, "");
    cursor - 1
}

fn remove_at(s: &mut String, cursor: usize) -> usize {
    if cursor >= s.chars().count() {
        return cursor;
    }
    let start = char_index_to_byte(s, cursor);
    let end = char_index_to_byte(s, cursor + 1);
    s.replace_range(start..end, "");
    cursor
}

impl App {
    /// 잠시 보여주던 modifier 세트를 원래대로 되돌린다. 바뀌면 true.
    pub fn expire_bar_mod(&mut self) -> bool {
        if let Some(until) = self.bar_until {
            if std::time::Instant::now() >= until {
                self.bar_until = None;
                if self.bar_mod != BarMod::Plain {
                    self.bar_mod = BarMod::Plain;
                    return true;
                }
            }
        }
        false
    }

    /// 단독 modifier 이벤트가 오지 않는 터미널(Ghostty GTK 등)에서는
    /// 조합키의 press/release 에 실린 modifier 비트로 "누르고 있음"을 추론한다.
    /// Ctrl 을 누른 채 여러 키를 누르면 그동안 세트가 유지되고,
    /// modifier 없는 키가 오면 곧바로 기본 세트로 돌아간다.
    fn track_combo_modifier(&mut self, key: &KeyEvent) {
        if self.saw_modifier_event {
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if !ctrl && !alt && !shift {
            if self.bar_until.is_some() {
                self.bar_mod = BarMod::Plain;
                self.bar_until = None;
            }
            return;
        }
        // Shift+문자(대문자 입력)는 일반 타이핑이므로 반응하지 않는다.
        if shift && !ctrl && !alt && matches!(key.code, KeyCode::Char(_)) {
            return;
        }
        self.bar_mod = if ctrl {
            BarMod::Ctrl
        } else if alt {
            BarMod::Alt
        } else {
            BarMod::Shift
        };
        self.bar_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
    }

    /// modifier 단독 press/release 는 바 세트만 바꾸고 다른 동작은 하지 않는다.
    fn consume_modifier(&mut self, key: &KeyEvent) -> bool {
        let KeyCode::Modifier(m) = key.code else {
            return false;
        };
        use crossterm::event::ModifierKeyCode as M;
        let set = match m {
            M::LeftShift | M::RightShift => BarMod::Shift,
            M::LeftControl | M::RightControl => BarMod::Ctrl,
            M::LeftAlt | M::RightAlt => BarMod::Alt,
            _ => return true,
        };
        match key.kind {
            KeyEventKind::Press => {
                self.bar_mod = set;
                self.bar_until = None;
                self.saw_modifier_event = true;
            }
            KeyEventKind::Release => {
                if self.bar_mod == set {
                    self.bar_mod = BarMod::Plain;
                }
            }
            _ => {}
        }
        true
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        self.track_combo_modifier(&key);
        let key = normalize_key(key);
        if self.consume_modifier(&key) {
            return;
        }
        // 키를 누르고 있으면 Repeat 이벤트가 이어진다. Release 만 걸러야 연속 이동이 된다.
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.kind == KeyEventKind::Repeat && !accepts_repeat(key.code) {
            return;
        }
        if self.task.is_some() && !matches!(self.modal, Modal::Conflict(_)) {
            if key.code == KeyCode::Esc {
                if let Some(t) = &self.task {
                    t.request_cancel();
                }
                self.status = "Cancelling...".to_string();
            }
            return;
        }
        let modal = std::mem::replace(&mut self.modal, Modal::None);
        let restored = match modal {
            Modal::None => {
                self.key_browse(key);
                None
            }
            Modal::Input(st) => self.key_input(st, key),
            Modal::Confirm(st) => self.key_confirm(st, key),
            Modal::ChooseDir(st) => self.key_choose_dir(st, key),
            Modal::Conflict(st) => self.key_conflict(st, key),
            Modal::View(st) => self.key_view(st, key),
            Modal::Zip(st) => self.key_zip(st, key),
            Modal::Mcd(st) => self.key_mcd(st, key),
            Modal::Qcd(st) => self.key_qcd(st, key),
            Modal::Drives(st) => self.key_drives(st, key),
            Modal::Menu(st) => self.key_menu(st, key),
            Modal::Settings(st) => self.key_settings(st, key),
            Modal::Help(st) => self.key_help(st, key),
            Modal::Message(st) => self.key_message(st, key),
        };
        if let Some(m) = restored {
            self.modal = m;
        }
        if self.status.starts_with("Ctrl-M unsupported") {
            self.status.clear();
        }
    }

    fn key_browse(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if ctrl {
            match key.code {
                KeyCode::Left => {
                    self.set_columns(self.cfg.columns.saturating_sub(1).max(2));
                    return;
                }
                KeyCode::Right => {
                    self.set_columns((self.cfg.columns + 1).min(4));
                    return;
                }
                _ => {}
            }
        }
        match key.code {
            KeyCode::Char(c) if ctrl => self.ctrl_char(c),
            KeyCode::Char('?') => {
                let text = self.filter.clone().unwrap_or_default();
                self.open_input(InputKind::Filter, "Filter (ESC to cancel)", &text);
            }
            KeyCode::Char('/') => self.open_input(InputKind::Command, "Command", ""),
            KeyCode::Char('.') => self.go_parent(),
            KeyCode::Char('\\') => self.go_root(),
            KeyCode::Char('[') => self.cycle_drive(false),
            KeyCode::Char(']') => self.cycle_drive(true),
            KeyCode::Char(' ') => self.toggle_mark(),
            // Shift-D: 드라이브/볼륨 목록. Shift 조합을 안 보내는 터미널에서는 대문자 'D' 로도 열린다.
            KeyCode::Char('D') => self.open_drives(),
            KeyCode::Char('d') if shift => self.open_drives(),
            KeyCode::Char(c) if !ctrl => self.jump_letter(c),
            KeyCode::Enter => self.open_current(),
            KeyCode::Tab => self.open_current(),
            KeyCode::Esc => {
                if self.filter.is_some() {
                    self.filter = None;
                    self.status = "Filter cleared".to_string();
                    self.rebuild_view();
                } else {
                    self.marked.clear();
                }
            }
            KeyCode::Up => self.move_sel(-1),
            KeyCode::Down => self.move_sel(1),
            KeyCode::Left => self.move_column(-1),
            KeyCode::Right => self.move_column(1),
            KeyCode::Home => self.select_first(),
            KeyCode::End => self.select_last(),
            KeyCode::PageUp => self.page_move(-1),
            KeyCode::PageDown => self.page_move(1),
            KeyCode::Delete => {
                let paths = self.sources();
                if shift {
                    // Shift-Del: 확인 없이 즉시 영구 삭제
                    self.delete_now(paths, false);
                } else {
                    self.confirm_and_delete(paths, false);
                }
            }
            KeyCode::Backspace => {
                if ctrl {
                    self.go_prev();
                } else {
                    self.go_parent();
                }
            }
            KeyCode::F(n) => self.function_key(n, shift, ctrl),
            _ => {}
        }
    }

    fn function_key(&mut self, n: u8, shift: bool, ctrl: bool) {
        match n {
            1 if shift => self.open_settings(),
            10 => self.open_mcd(),
            11 => self.open_qcd(),
            12 => {
                if ctrl {
                    self.open_settings();
                } else {
                    self.open_menu();
                }
            }
            13 => self.open_settings(),
            14..=21 => self.run_hotkey(HotkeyKind::Shift, (n - 12) as usize),
            1..=9 => {
                let kind = if ctrl {
                    HotkeyKind::Ctrl
                } else if shift {
                    HotkeyKind::Shift
                } else {
                    HotkeyKind::Plain
                };
                self.run_hotkey(kind, n as usize);
            }
            _ => {}
        }
    }

    /// Alt 계열 기능은 모두 Ctrl 조합으로 옮겼다.
    fn ctrl_char(&mut self, c: char) {
        match c.to_ascii_lowercase() {
            'c' => self.start_transfer(false),
            'm' => self.start_transfer(true),
            'r' => {
                if let Some(p) = self.current_path() {
                    self.begin_rename(p, false);
                }
            }
            'd' => {
                let paths = self.sources();
                self.confirm_and_delete(paths, false);
            }
            'v' => self.view_current(),
            'f' => {
                let text = self.filter.clone().unwrap_or_else(|| "*".to_string());
                self.open_input(InputKind::PathMask, "Path/mask", &text);
            }
            'a' => {
                self.cfg.show_hidden = !self.cfg.show_hidden;
                self.cfg.show_attrs = self.cfg.show_hidden;
                self.refresh();
            }
            'z' => {
                self.cfg.show_hidden = !self.cfg.show_hidden;
                self.refresh();
            }
            'g' => {
                self.cfg.exes_only = !self.cfg.exes_only;
                self.rebuild_view();
            }
            'u' => self.toggle_all_marks(),
            'l' => self.cfg.lowercase = !self.cfg.lowercase,
            'n' => self.sort_quick(SortKey::Name),
            'e' => self.sort_quick(SortKey::Ext),
            's' => self.cycle_sort(),
            't' => self.sort_quick(SortKey::Time),
            // Ctrl-O: 메뉴를 연다 (기존 '정렬 안 함'은 F12 메뉴 > View 에서 선택).
            'o' => self.open_menu(),
            'x' => {
                self.save_config();
                self.should_quit = true;
            }
            '-' => {
                self.cfg.descending = !self.cfg.descending;
                self.refresh();
            }
            'w' => self.start_transfer(true),
            'k' => self.begin_mkdir(self.cwd.clone(), false),
            // 맥에서는 F11 이 시스템 볼륨 키라 QCD 를 Ctrl-Q 로도 연다.
            #[cfg(target_os = "macos")]
            'q' => self.open_qcd(),
            _ => {}
        }
    }

    fn cycle_drive(&mut self, forward: bool) {
        let drives = fsutil::drives();
        if drives.is_empty() {
            return;
        }
        let cur = drives.iter().position(|d| *d == self.cwd);
        let next = match cur {
            Some(i) => {
                if forward {
                    (i + 1) % drives.len()
                } else {
                    (i + drives.len() - 1) % drives.len()
                }
            }
            None => 0,
        };
        self.chdir(drives[next].clone());
    }

    fn key_input(&mut self, mut st: crate::app::InputState, key: KeyEvent) -> Option<Modal> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                if st.kind == InputKind::Filter {
                    self.filter = None;
                    self.rebuild_view();
                }
                self.restore_return_modal();
                None
            }
            KeyCode::Enter => {
                self.apply_input(&st.kind.clone(), &st.text);
                None
            }
            KeyCode::Left => {
                st.cursor = st.cursor.saturating_sub(1);
                Some(Modal::Input(st))
            }
            KeyCode::Right => {
                if st.cursor < st.text.chars().count() {
                    st.cursor += 1;
                }
                Some(Modal::Input(st))
            }
            KeyCode::Home => {
                st.cursor = 0;
                Some(Modal::Input(st))
            }
            KeyCode::End => {
                st.cursor = st.text.chars().count();
                Some(Modal::Input(st))
            }
            KeyCode::Backspace => {
                st.cursor = remove_before(&mut st.text, st.cursor);
                self.live_filter(&st);
                Some(Modal::Input(st))
            }
            KeyCode::Delete => {
                remove_at(&mut st.text, st.cursor);
                self.live_filter(&st);
                Some(Modal::Input(st))
            }
            KeyCode::Char('y') if ctrl => {
                st.text.clear();
                st.cursor = 0;
                self.live_filter(&st);
                Some(Modal::Input(st))
            }
            KeyCode::Char('k') if ctrl => {
                st.text.truncate(char_index_to_byte(&st.text, st.cursor));
                self.live_filter(&st);
                Some(Modal::Input(st))
            }
            KeyCode::Up | KeyCode::Down => {
                if matches!(st.kind, InputKind::Command) {
                    self.history_move(&mut st, key.code == KeyCode::Up);
                }
                Some(Modal::Input(st))
            }
            KeyCode::Insert => {
                if let Some(p) = self.current_path() {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    for ch in name.chars() {
                        st.cursor = insert_at(&mut st.text, st.cursor, ch);
                    }
                }
                Some(Modal::Input(st))
            }
            KeyCode::Char(c) if !ctrl => {
                st.cursor = insert_at(&mut st.text, st.cursor, c);
                self.live_filter(&st);
                Some(Modal::Input(st))
            }
            _ => Some(Modal::Input(st)),
        }
    }

    fn live_filter(&mut self, st: &crate::app::InputState) {
        if st.kind == InputKind::Filter {
            self.filter = if st.text.trim().is_empty() {
                None
            } else {
                Some(st.text.clone())
            };
            self.sel = 0;
            self.rebuild_view();
        }
    }

    fn history_move(&mut self, st: &mut crate::app::InputState, up: bool) {
        let hist = self.cmd_history.clone();
        if hist.is_empty() {
            return;
        }
        let next = match st.hist {
            None => {
                if up {
                    Some(0usize)
                } else {
                    None
                }
            }
            Some(i) => {
                if up {
                    Some((i + 1).min(hist.len() - 1))
                } else if i == 0 {
                    None
                } else {
                    Some(i - 1)
                }
            }
        };
        st.hist = next;
        st.text = match next {
            Some(i) => hist[i].clone(),
            None => String::new(),
        };
        st.cursor = st.text.chars().count();
    }

    fn key_confirm(&mut self, st: crate::app::ConfirmState, key: KeyEvent) -> Option<Modal> {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                self.modal = Modal::Confirm(st);
                self.confirm_accept();
                None
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.restore_return_modal();
                None
            }
            _ => Some(Modal::Confirm(st)),
        }
    }

    fn key_choose_dir(&mut self, mut st: ChooseDirState, key: KeyEvent) -> Option<Modal> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.modal = Modal::None;
                None
            }
            KeyCode::Enter => {
                self.modal = Modal::ChooseDir(st);
                self.choose_dir_accept();
                None
            }
            KeyCode::Up => {
                st.sel = st.sel.saturating_sub(1);
                Some(Modal::ChooseDir(st))
            }
            KeyCode::Down => {
                if st.sel + 1 < st.choices.len() {
                    st.sel += 1;
                }
                Some(Modal::ChooseDir(st))
            }
            KeyCode::Left => {
                st.cursor = st.cursor.saturating_sub(1);
                Some(Modal::ChooseDir(st))
            }
            KeyCode::Right => {
                if st.cursor < st.input.chars().count() {
                    st.cursor += 1;
                }
                Some(Modal::ChooseDir(st))
            }
            KeyCode::Home => {
                st.cursor = 0;
                Some(Modal::ChooseDir(st))
            }
            KeyCode::End => {
                st.cursor = st.input.chars().count();
                Some(Modal::ChooseDir(st))
            }
            KeyCode::Backspace => {
                st.cursor = remove_before(&mut st.input, st.cursor);
                Some(Modal::ChooseDir(st))
            }
            KeyCode::Delete => {
                remove_at(&mut st.input, st.cursor);
                Some(Modal::ChooseDir(st))
            }
            KeyCode::Char('y') if ctrl => {
                st.input.clear();
                st.cursor = 0;
                Some(Modal::ChooseDir(st))
            }
            KeyCode::Char(c) if !ctrl => {
                st.cursor = insert_at(&mut st.input, st.cursor, c);
                Some(Modal::ChooseDir(st))
            }
            _ => Some(Modal::ChooseDir(st)),
        }
    }

    fn key_conflict(&mut self, mut st: ConflictState, key: KeyEvent) -> Option<Modal> {
        const N: usize = 5;
        match key.code {
            KeyCode::Esc => {
                let _ = st.reply.send(ConflictChoice::Cancel);
                if let Some(t) = &self.task {
                    t.request_cancel();
                }
                None
            }
            KeyCode::Up | KeyCode::Left => {
                st.sel = (st.sel + N - 1) % N;
                Some(Modal::Conflict(st))
            }
            KeyCode::Down | KeyCode::Right | KeyCode::Tab => {
                st.sel = (st.sel + 1) % N;
                Some(Modal::Conflict(st))
            }
            KeyCode::Enter => {
                let choice = match st.sel {
                    0 => ConflictChoice::Overwrite,
                    1 => ConflictChoice::OverwriteAll,
                    2 => ConflictChoice::Skip,
                    3 => ConflictChoice::SkipAll,
                    _ => ConflictChoice::Cancel,
                };
                if choice == ConflictChoice::Cancel {
                    if let Some(t) = &self.task {
                        t.request_cancel();
                    }
                }
                let _ = st.reply.send(choice);
                None
            }
            _ => Some(Modal::Conflict(st)),
        }
    }

    fn key_view(&mut self, mut st: ViewState, key: KeyEvent) -> Option<Modal> {
        let h = self.hits.list_height.max(1) as usize;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => None,
            KeyCode::Up => {
                st.scroll(-1, h);
                Some(Modal::View(st))
            }
            KeyCode::Down => {
                st.scroll(1, h);
                Some(Modal::View(st))
            }
            KeyCode::PageUp => {
                st.scroll(-(h as i32), h);
                Some(Modal::View(st))
            }
            KeyCode::PageDown => {
                st.scroll(h as i32, h);
                Some(Modal::View(st))
            }
            KeyCode::Home => {
                st.goto(false, h);
                Some(Modal::View(st))
            }
            KeyCode::End => {
                st.goto(true, h);
                Some(Modal::View(st))
            }
            KeyCode::Left => {
                st.hscroll(-4);
                Some(Modal::View(st))
            }
            KeyCode::Right => {
                st.hscroll(4);
                Some(Modal::View(st))
            }
            _ => Some(Modal::View(st)),
        }
    }

    fn key_zip(&mut self, mut st: ZipState, key: KeyEvent) -> Option<Modal> {
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Up => {
                st.move_sel(-1);
                Some(Modal::Zip(st))
            }
            KeyCode::Down => {
                st.move_sel(1);
                Some(Modal::Zip(st))
            }
            KeyCode::PageUp => {
                st.move_sel(-20);
                Some(Modal::Zip(st))
            }
            KeyCode::PageDown => {
                st.move_sel(20);
                Some(Modal::Zip(st))
            }
            KeyCode::Char(' ') => {
                st.toggle_mark();
                Some(Modal::Zip(st))
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                let all_marked = st
                    .entries
                    .iter()
                    .filter(|e| !e.is_dir)
                    .all(|e| st.marked.contains(&e.name));
                st.marked.clear();
                if !all_marked {
                    for e in &st.entries {
                        if !e.is_dir {
                            st.marked.insert(e.name.clone());
                        }
                    }
                }
                Some(Modal::Zip(st))
            }
            KeyCode::Char('x') | KeyCode::Char('X') => {
                let (count, bytes) = st.marked_summary();
                let scope = if st.marked.is_empty() {
                    format!("all {} entries", st.entries.len())
                } else {
                    format!(
                        "{} selected ({})",
                        count,
                        crate::fsutil::size_with_unit(bytes)
                    )
                };
                self.modal = Modal::Confirm(crate::app::ConfirmState {
                    title: "Extract".to_string(),
                    message: format!(
                        "Extract {scope} into the current directory?\n\n{}\n\nExisting files are overwritten.",
                        self.cwd.display()
                    ),
                    action: ConfirmAction::ZipExtract {
                        path: st.path.clone(),
                        selected: st.marked.iter().cloned().collect(),
                    },
                });
                None
            }
            _ => Some(Modal::Zip(st)),
        }
    }

    fn key_mcd(&mut self, mut st: crate::mcd::McdState, key: KeyEvent) -> Option<Modal> {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Up => {
                st.move_sel(-1);
                Some(Modal::Mcd(st))
            }
            KeyCode::Down => {
                st.move_sel(1);
                Some(Modal::Mcd(st))
            }
            KeyCode::Left => {
                st.collapse_or_parent();
                Some(Modal::Mcd(st))
            }
            KeyCode::Right => {
                st.expand_or_child();
                Some(Modal::Mcd(st))
            }
            KeyCode::Enter => {
                if let Some(p) = st.selected_path() {
                    self.chdir(p);
                }
                None
            }
            KeyCode::Home => {
                st.sel = 0;
                Some(Modal::Mcd(st))
            }
            KeyCode::End => {
                st.sel = st.visible().len().saturating_sub(1);
                Some(Modal::Mcd(st))
            }
            KeyCode::PageUp => {
                st.move_sel(-20);
                Some(Modal::Mcd(st))
            }
            KeyCode::PageDown => {
                st.move_sel(20);
                Some(Modal::Mcd(st))
            }
            KeyCode::F(2) => {
                st.rescan();
                Some(Modal::Mcd(st))
            }
            KeyCode::F(3) => {
                let drives = fsutil::drives();
                if !drives.is_empty() {
                    let cur = drives.iter().position(|d| *d == st.root).unwrap_or(0);
                    st.set_root(drives[(cur + 1) % drives.len()].clone());
                }
                Some(Modal::Mcd(st))
            }
            KeyCode::F(6) => {
                if let Some(p) = st.selected_path() {
                    self.return_modal = Some(Box::new(Modal::Mcd(st)));
                    self.begin_rename(p, true);
                }
                None
            }
            KeyCode::F(7) => {
                if let Some(p) = st.selected_path() {
                    self.return_modal = Some(Box::new(Modal::Mcd(st)));
                    self.begin_mkdir(p, true);
                }
                None
            }
            KeyCode::F(8) => {
                if let Some(p) = st.selected_path() {
                    if p == st.root || p == PathBuf::from("/") {
                        self.status = "Cannot delete the root".to_string();
                        return Some(Modal::Mcd(st));
                    }
                    self.return_modal = Some(Box::new(Modal::Mcd(st)));
                    if shift {
                        self.delete_now(vec![p], true);
                    } else {
                        self.confirm_and_delete(vec![p], true);
                    }
                }
                None
            }
            KeyCode::F(9) => {
                if let Some(p) = st.selected_path() {
                    self.info_rx = Some(crate::task::spawn_dir_stats(p));
                }
                Some(Modal::Mcd(st))
            }
            KeyCode::Char(c) if !c.is_control() => {
                st.jump_to_letter(c);
                Some(Modal::Mcd(st))
            }
            _ => Some(Modal::Mcd(st)),
        }
    }

    fn key_drives(&mut self, mut st: DrivesState, key: KeyEvent) -> Option<Modal> {
        let last = st.items.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Up => {
                st.sel = if st.sel == 0 { last } else { st.sel - 1 };
                Some(Modal::Drives(st))
            }
            KeyCode::Down => {
                st.sel = if st.sel >= last { 0 } else { st.sel + 1 };
                Some(Modal::Drives(st))
            }
            KeyCode::Home => {
                st.sel = 0;
                Some(Modal::Drives(st))
            }
            KeyCode::End => {
                st.sel = last;
                Some(Modal::Drives(st))
            }
            KeyCode::Enter => {
                if let Some(path) = st.items.get(st.sel).cloned() {
                    if path.is_dir() {
                        self.chdir(path);
                    } else {
                        self.status = format!("Not available: {}", path.display());
                    }
                }
                None
            }
            _ => Some(Modal::Drives(st)),
        }
    }

    fn key_qcd(&mut self, mut st: QcdState, key: KeyEvent) -> Option<Modal> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Up => {
                st.sel = (st.sel + 9) % 10;
                Some(Modal::Qcd(st))
            }
            KeyCode::Down => {
                st.sel = (st.sel + 1) % 10;
                Some(Modal::Qcd(st))
            }
            KeyCode::Enter if ctrl => {
                self.modal = Modal::Qcd(st);
                self.qcd_assign();
                match std::mem::replace(&mut self.modal, Modal::None) {
                    Modal::Qcd(back) => Some(Modal::Qcd(back)),
                    _ => None,
                }
            }
            KeyCode::Enter => {
                self.modal = Modal::Qcd(st);
                self.qcd_accept();
                None
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                let sel = st.sel;
                self.modal = Modal::Qcd(st);
                self.qcd_assign();
                Some(Modal::Qcd(QcdState { sel }))
            }
            KeyCode::Delete | KeyCode::Char('d') | KeyCode::Char('D') => {
                let sel = st.sel;
                self.modal = Modal::Qcd(st);
                self.qcd_clear();
                Some(Modal::Qcd(QcdState { sel }))
            }
            _ => Some(Modal::Qcd(st)),
        }
    }

    fn key_menu(&mut self, mut st: MenuState, key: KeyEvent) -> Option<Modal> {
        let cat_len = crate::app::MENU.len();
        match key.code {
            KeyCode::Esc | KeyCode::F(12) => None,
            KeyCode::Left => {
                st.cat = (st.cat + cat_len - 1) % cat_len;
                st.item = 0;
                Some(Modal::Menu(st))
            }
            KeyCode::Right => {
                st.cat = (st.cat + 1) % cat_len;
                st.item = 0;
                Some(Modal::Menu(st))
            }
            KeyCode::Up => {
                let n = crate::app::MENU[st.cat].1.len();
                st.item = (st.item + n - 1) % n;
                Some(Modal::Menu(st))
            }
            KeyCode::Down => {
                let n = crate::app::MENU[st.cat].1.len();
                st.item = (st.item + 1) % n;
                Some(Modal::Menu(st))
            }
            KeyCode::Enter => {
                let action = crate::app::MENU[st.cat].1[st.item].0;
                self.execute_menu_action(action);
                None
            }
            _ => Some(Modal::Menu(st)),
        }
    }

    fn key_settings(
        &mut self,
        mut st: crate::settings::SettingsState,
        key: KeyEvent,
    ) -> Option<Modal> {
        if let Some((target, mut idx)) = st.color_pick {
            match key.code {
                KeyCode::Esc => {
                    st.color_pick = None;
                    return Some(Modal::Settings(st));
                }
                KeyCode::Up => {
                    idx = (idx + 15) % 16;
                }
                KeyCode::Down => {
                    idx = (idx + 1) % 16;
                }
                KeyCode::Enter => {
                    let c = crate::config::ColorName::ALL[idx];
                    target.set(&mut self.cfg, c);
                    st.color_pick = None;
                    return Some(Modal::Settings(st));
                }
                _ => {}
            }
            st.color_pick = Some((target, idx));
            return Some(Modal::Settings(st));
        }
        match key.code {
            KeyCode::Esc => {
                self.close_settings();
                None
            }
            KeyCode::Tab | KeyCode::Right => {
                st.move_tab(1);
                Some(Modal::Settings(st))
            }
            KeyCode::BackTab | KeyCode::Left => {
                st.move_tab(-1);
                Some(Modal::Settings(st))
            }
            KeyCode::Up => {
                st.move_row(-1);
                Some(Modal::Settings(st))
            }
            KeyCode::Down => {
                st.move_row(1);
                Some(Modal::Settings(st))
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                match st.current_tab() {
                    SettingsTab::Display => {
                        let item = DisplayItem::ALL[st.row.min(DisplayItem::ALL.len() - 1)];
                        item.adjust(&mut self.cfg);
                        self.refresh();
                    }
                    SettingsTab::Colors => {
                        let target = ColorTarget::ALL[st.row.min(ColorTarget::ALL.len() - 1)];
                        let cur = target.get(&self.cfg);
                        let idx = crate::config::ColorName::ALL
                            .iter()
                            .position(|c| *c == cur)
                            .unwrap_or(0);
                        st.color_pick = Some((target, idx));
                    }
                    SettingsTab::Hotkeys => {
                        if st.row == 9 {
                            st.status = "Shift-F1 (settings) is fixed".to_string();
                        } else {
                            let idx = st.row;
                            let cur = self.cfg.hotkeys.get(idx).cloned().unwrap_or_default();
                            let label = st.hotkey_label(idx);
                            self.return_modal = Some(Box::new(Modal::Settings(st)));
                            self.open_input(
                                InputKind::Hotkey(idx),
                                &format!("{label} command  e.g. nano %F"),
                                &cur,
                            );
                            return None;
                        }
                    }
                    _ => {}
                }
                Some(Modal::Settings(st))
            }
            KeyCode::Delete => {
                if st.current_tab() == SettingsTab::Hotkeys {
                    if let Some(slot) = self.cfg.hotkeys.get_mut(st.row) {
                        if st.row != 9 {
                            slot.clear();
                            st.status = "Hotkey cleared".to_string();
                        }
                    }
                }
                Some(Modal::Settings(st))
            }
            _ => Some(Modal::Settings(st)),
        }
    }

    fn key_help(&mut self, mut st: HelpState, key: KeyEvent) -> Option<Modal> {
        let h = self.hits.list_height.max(1) as usize;
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Down => {
                st.top += 1;
                Some(Modal::Help(st))
            }
            KeyCode::Up => {
                st.top = st.top.saturating_sub(1);
                Some(Modal::Help(st))
            }
            KeyCode::PageDown => {
                st.top += h;
                Some(Modal::Help(st))
            }
            KeyCode::PageUp => {
                st.top = st.top.saturating_sub(h);
                Some(Modal::Help(st))
            }
            KeyCode::Home => {
                st.top = 0;
                Some(Modal::Help(st))
            }
            KeyCode::End => {
                st.top = st.top.saturating_add(1000);
                Some(Modal::Help(st))
            }
            _ => Some(Modal::Help(st)),
        }
    }

    fn key_message(&mut self, mut st: MessageState, key: KeyEvent) -> Option<Modal> {
        match key.code {
            KeyCode::Esc | KeyCode::Enter => None,
            KeyCode::Down => {
                st.scroll(1);
                Some(Modal::Message(st))
            }
            KeyCode::Up => {
                st.scroll(-1);
                Some(Modal::Message(st))
            }
            KeyCode::PageDown => {
                st.scroll(20);
                Some(Modal::Message(st))
            }
            KeyCode::PageUp => {
                st.scroll(-20);
                Some(Modal::Message(st))
            }
            _ => Some(Modal::Message(st)),
        }
    }

    /// 마우스 입력 처리. 목록 클릭/더블클릭/휠과 바 클릭을 지원한다.
    pub fn handle_mouse(&mut self, ev: MouseEvent) {
        if self.task.is_some() {
            return;
        }
        if !matches!(self.modal, Modal::None) {
            if ev.kind == MouseEventKind::Down(MouseButton::Right) {
                self.cancel_modal();
            }
            return;
        }
        match ev.kind {
            MouseEventKind::ScrollDown => self.move_sel(3),
            MouseEventKind::ScrollUp => self.move_sel(-3),
            MouseEventKind::Down(MouseButton::Right) => {
                self.marked.clear();
                self.filter = None;
                self.rebuild_view();
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.mouse_left(ev);
            }
            _ => {}
        }
    }

    fn mouse_left(&mut self, ev: MouseEvent) {
        for (rect, hit) in self.hits.fkeys.clone() {
            if contains(rect, ev.column, ev.row) {
                self.mouse_hit_key(hit);
                return;
            }
        }
        for (rect, hit) in self.hits.actions.clone() {
            if contains(rect, ev.column, ev.row) {
                self.mouse_hit_action(hit);
                return;
            }
        }
        let area = self.hits.list;
        if !contains(area, ev.column, ev.row) || self.hits.col_w == 0 {
            return;
        }
        let cols = self.cols().max(1);
        let rows = self.rows().max(1);
        let col = ((ev.column - area.x) / self.hits.col_w).min(cols as u16 - 1) as usize;
        let row = (ev.row - area.y) as usize;
        let cap = self.capacity().max(1);
        let start = (self.sel / cap) * cap;
        let idx = start + col * rows + row;
        if idx >= self.view.len() {
            return;
        }
        let now = std::time::Instant::now();
        let is_double = matches!(
            self.last_click,
            Some((t, x, y)) if now.duration_since(t) < std::time::Duration::from_millis(450)
                && x == ev.column && y == ev.row
        );
        self.last_click = Some((now, ev.column, ev.row));
        self.sel = idx;
        if is_double {
            self.open_current();
        }
    }

    fn cancel_modal(&mut self) {
        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Conflict(st) => {
                let _ = st.reply.send(ConflictChoice::Cancel);
                if let Some(t) = &self.task {
                    t.request_cancel();
                }
            }
            Modal::Input(st) => {
                if st.kind == InputKind::Filter {
                    self.filter = None;
                    self.rebuild_view();
                }
                self.restore_return_modal();
            }
            Modal::Confirm(_) => self.restore_return_modal(),
            Modal::Settings(_) => self.close_settings(),
            _ => {}
        }
    }

    fn mouse_hit_key(&mut self, hit: KeyHit) {
        match hit {
            KeyHit::Plain(n) => self.run_hotkey(HotkeyKind::Plain, n),
            KeyHit::Shift(n) => self.run_hotkey(HotkeyKind::Shift, n),
            KeyHit::Ctrl(n) => self.run_hotkey(HotkeyKind::Ctrl, n),
            KeyHit::Settings => self.open_settings(),
            KeyHit::Mcd => self.open_mcd(),
            KeyHit::Qcd => self.open_qcd(),
            KeyHit::Menu => self.open_menu(),
        }
    }

    fn mouse_hit_action(&mut self, hit: ActionHit) {
        match hit {
            ActionHit::Copy => self.start_transfer(false),
            ActionHit::Move => self.start_transfer(true),
            ActionHit::Rename => {
                if let Some(p) = self.current_path() {
                    self.begin_rename(p, false);
                }
            }
            ActionHit::Delete => {
                let paths = self.sources();
                self.confirm_and_delete(paths, false);
            }
            ActionHit::View => self.view_current(),
            ActionHit::Filter => self.open_input(InputKind::Filter, "Filter (ESC to cancel)", ""),
            ActionHit::Columns => {
                let n = if self.cfg.columns >= 4 { 2 } else { self.cfg.columns + 1 };
                self.set_columns(n);
            }
            ActionHit::Menu => self.open_menu(),
            ActionHit::Mcd => self.open_mcd(),
            ActionHit::Qcd => self.open_qcd(),
        }
    }
}

fn contains(rect: ratatui::layout::Rect, x: u16, y: u16) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn kitty_private_use_function_keys_are_translated() {
        assert_eq!(kitty_key_code(mk('\u{e014}').code), KeyCode::F(1));
        assert_eq!(kitty_key_code(mk('\u{e01e}').code), KeyCode::F(11));
        assert_eq!(kitty_key_code(mk('\u{e01f}').code), KeyCode::F(12));
        assert_eq!(kitty_key_code(mk('\u{e029}').code), KeyCode::F(22));
        assert_eq!(kitty_key_code(mk('\u{e036}').code), KeyCode::F(35));
    }

    #[test]
    fn kitty_private_use_navigation_keys_are_translated() {
        assert_eq!(kitty_key_code(mk('\u{e000}').code), KeyCode::Esc);
        assert_eq!(kitty_key_code(mk('\u{e001}').code), KeyCode::Enter);
        assert_eq!(kitty_key_code(mk('\u{e008}').code), KeyCode::Up);
        assert_eq!(kitty_key_code(mk('\u{e009}').code), KeyCode::Down);
        assert_eq!(kitty_key_code(mk('\u{e00a}').code), KeyCode::PageUp);
        assert_eq!(kitty_key_code(mk('\u{e00c}').code), KeyCode::Home);
        assert_eq!(kitty_key_code(mk('\u{e00d}').code), KeyCode::End);
    }

    #[test]
    fn normal_characters_and_other_keys_pass_through() {
        assert_eq!(kitty_key_code(KeyCode::Char('q')), KeyCode::Char('q'));
        assert_eq!(kitty_key_code(KeyCode::Char('\u{e040}')), KeyCode::Char('\u{e040}'));
        assert_eq!(kitty_key_code(KeyCode::F(12)), KeyCode::F(12));
        assert_eq!(kitty_key_code(KeyCode::Enter), KeyCode::Enter);
    }

    #[test]
    fn only_navigation_keys_repeat_when_held() {
        for code in [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::Backspace,
            KeyCode::Delete,
        ] {
            assert!(accepts_repeat(code), "{code:?} should repeat");
        }
        // 한 번만 실행해야 하는 키: 반복되면 프로그램이 여러 번 실행되거나 선택이 꼬인다.
        for code in [
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Tab,
            KeyCode::Char(' '),
            KeyCode::Char('d'),
            KeyCode::F(12),
        ] {
            assert!(!accepts_repeat(code), "{code:?} must not repeat");
        }
    }

    #[test]
    fn kitty_repeat_events_keep_their_key_code() {
        // `CSI 57353;1:2u` = Down(0xE009) + event type 2(repeat)
        let repeat = KeyEvent {
            code: KeyCode::Char('\u{e009}'),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Repeat,
            state: crossterm::event::KeyEventState::NONE,
        };
        let normalized = normalize_key(repeat);
        assert_eq!(normalized.code, KeyCode::Down);
        assert_eq!(normalized.kind, KeyEventKind::Repeat);
        assert!(accepts_repeat(normalized.code));
    }
}
