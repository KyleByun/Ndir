use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

use crate::app::{
    ActionHit, App, BarMod, ChooseDirState, ConflictState, DirFocus, DrivesState, HelpState,
    InputKind, KeyHit, MenuState, Modal, QcdState,
};
use crate::config::HotkeyKind;
use crate::find::FindState;
use crate::fsutil::{self, SortKey};
use crate::settings::{ColorTarget, DisplayItem, SettingsPane, SettingsTab};
use crate::task::ConflictChoice;
use crate::viewer::{MessageState, ViewState, ZipState};
use std::path::Path;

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
        n if (KITTY_F1..=KITTY_F1 + 34).contains(&n) => KeyCode::F((n - KITTY_F1 + 1) as u8),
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

/// Shift 를 누른 채 보낸 '기본 글자'를 실제로 입력된 기호로 바꾼다(US 배열 기준).
///
/// kitty 프로토콜의 `REPORT_ALL_KEYS`(플래그 8)에서는 Shift+8 이 `CSI 56;2;42u`
/// (키=8, 수정자=Shift, 텍스트=*)로 오고, crossterm 은 텍스트 칸을 버려
/// `Char('8') + SHIFT` 로 준다. 이걸 되살리지 않으면 `*` `?` `:` 같은 기호를 입력할 수 없다.
fn shifted_symbol(c: char) -> Option<char> {
    Some(match c {
        '`' => '~',
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        _ => return None,
    })
}

/// `typing` 은 지금 글자를 입력받는 창인가(찾기·필터·명령·이름 변경·폴더 Target).
///
/// Shift 기호 복원은 **글자 입력 창에서만** 한다. 목록 탐색처럼 글자를 읽지 않는 곳에서는
/// 기호를 되살릴 이유가 없고, 다른 키보드 배열·키패드에서 같은 조합이 다른 뜻일 수 있으므로
/// 입력이 필요한 곳으로 범위를 좁힌다.
fn normalize_key(key: KeyEvent, typing: bool) -> KeyEvent {
    let code = kitty_key_code(key.code);
    // Ctrl/Alt 조합은 그대로 둔다(Shift+글자의 대문자 변환은 아래에서만).
    let plain_shift = typing
        && key.modifiers.contains(KeyModifiers::SHIFT)
        && !key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::ALT);
    let code = match code {
        KeyCode::Char(c) if plain_shift && c.is_ascii_lowercase() => {
            KeyCode::Char(c.to_ascii_uppercase())
        }
        KeyCode::Char(c) if plain_shift => match shifted_symbol(c) {
            Some(sym) => KeyCode::Char(sym),
            None => code,
        },
        other => other,
    };
    if code == key.code {
        key
    } else {
        KeyEvent { code, ..key }
    }
}

fn char_index_to_byte(s: &str, idx: usize) -> usize {
    s.char_indices().nth(idx).map(|(b, _)| b).unwrap_or(s.len())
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

    /// 조합키를 한 번 썼으면 `[CTRL]`/`[SHIFT]` 배지를 지운다.
    /// 단독 modifier release 를 보내지 않는 터미널에서도 배지가 남지 않는다.
    fn clear_bar_mod_after_chord(&mut self, key: &KeyEvent) {
        if self.bar_mod == BarMod::Plain {
            return;
        }
        let held = match self.bar_mod {
            BarMod::Ctrl => KeyModifiers::CONTROL,
            BarMod::Shift => KeyModifiers::SHIFT,
            BarMod::Alt => KeyModifiers::ALT,
            BarMod::Plain => return,
        };
        // 조합키(글자·기능키)를 실제로 눌렀다면 그 조합은 끝난 것이다.
        let is_chord = key.modifiers.contains(held)
            && matches!(
                key.code,
                KeyCode::Char(_) | KeyCode::F(_) | KeyCode::Backspace
            );
        if is_chord {
            self.bar_mod = BarMod::Plain;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        let key = normalize_key(key, self.is_text_entry());
        if self.consume_modifier(&key) {
            return;
        }
        self.clear_bar_mod_after_chord(&key);
        // 키를 누르고 있으면 Repeat 이벤트가 이어진다. Release 만 걸러야 연속 이동이 된다.
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.kind == KeyEventKind::Repeat && !accepts_repeat(key.code) {
            return;
        }
        // 진행 중인 작업이 있어도 종료 확인창은 조작할 수 있어야 한다.
        let quit_confirm = self.quit_confirm_open();
        if self.task.is_some() && !matches!(self.modal, Modal::Conflict(_)) && !quit_confirm {
            if key.code == KeyCode::Esc {
                if let Some(t) = &self.task {
                    t.request_cancel();
                }
                self.status = "Cancelling...".to_string();
            }
            return;
        }
        // 원격 다중 삭제가 끝날 때까지는 모든 입력을 막는다 — 로컬 입력창이 열리거나
        // 원격 복사·이동이 삭제 큐와 섞이지 않게(양쪽 창 모두). 종료 확인창만 예외.
        if self.remote_deleting() && !quit_confirm {
            return;
        }
        // 네트워크 창이 열려 있고 모달이 없으면 창 영역 뷰어가 먼저 키를 받는다
        // (Tab 으로 좌우 창을 오가며 각 창의 뷰어를 따로 다룬다).
        if matches!(self.modal, Modal::None) && self.net.is_some() {
            if self.net_focus && self.net.as_ref().is_some_and(|st| st.view.is_some()) {
                self.key_pane_view(key, true);
                return;
            }
            if !self.net_focus && self.local_view.is_some() {
                self.key_pane_view(key, false);
                return;
            }
        }
        // 네트워크 창에 포커스가 있고 모달이 없으면 키는 그 창으로 간다.
        if matches!(self.modal, Modal::None) && self.net_focus && self.net.is_some() {
            self.key_net_pane(key);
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
            Modal::Find(st) => self.key_find(st, key),
            Modal::FindResults(st) => self.key_find_results(st, key),
            Modal::FindHistory(st) => self.key_find_history(st, key),
            Modal::ModifiedAsk(st) => self.key_modified_ask(st, key),
            Modal::ModifiedResults(st) => self.key_modified_results(st, key),
            Modal::ServerEdit(st) => self.key_server_edit(st, key),
            Modal::ServerPick(st) => self.key_server_pick(st, key),
            Modal::ServerAuth(st) => self.key_server_auth(st, key),
            Modal::CompareAsk(st) => self.key_compare_ask(st, key),
            Modal::Comparing => self.key_comparing(key),
            Modal::Compare(st) => self.key_compare(st, key),
            Modal::Mcd(st) => self.key_mcd(st, key),
            Modal::Qcd(st) => self.key_qcd(st, key),
            Modal::Drives(st) => self.key_drives(st, key),
            Modal::RemoteDrives(st) => self.key_remote_drives(st, key),
            Modal::RemoteTreePick(st) => self.key_remote_tree_pick(st, key),
            Modal::FileDiff(st) => self.key_filediff(st, key),
            Modal::LocalFilePick(st) => self.key_local_file_pick(st, key),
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
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        // Alt-P 비교 짝 고르기 — 이 창(로컬)에서 고른 항목과 반대쪽 항목을 비교한다.
        if let Some(pick) = self.compare_pick.clone() {
            if pick.picker_is_local() {
                match key.code {
                    KeyCode::Esc => {
                        self.cancel_compare_pick(true);
                        return;
                    }
                    KeyCode::Enter => {
                        self.accept_compare_pick_local(pick);
                        return;
                    }
                    KeyCode::Tab | KeyCode::BackTab => return,
                    _ => {}
                }
            }
        }
        // Alt+글자: Alt-F = 찾기 기록, Alt-M = 최근 수정된 파일, Alt-R = 새로 읽기. 다른 Alt 조합은 무시한다.
        if alt {
            if let KeyCode::Char(c) = key.code {
                if !ctrl {
                    if c.eq_ignore_ascii_case(&'f') {
                        self.open_find_history();
                    } else if c.eq_ignore_ascii_case(&'m') {
                        self.open_find_modified();
                    } else if c.eq_ignore_ascii_case(&'r') {
                        self.reload_view();
                    } else if c.eq_ignore_ascii_case(&'n') {
                        // Alt-N: 네트워크 창을 연다(이미 열려 있으면 그 창으로 포커스).
                        self.open_net_window();
                    } else if c.eq_ignore_ascii_case(&'p') {
                        // Alt-P: 비교 — 네트워크 창이 열려 있으면 반대쪽 선택과,
                        // 닫혀 있으면 고른 파일/폴더와 다른 로컬 항목을 비교한다.
                        self.start_compare();
                    }
                }
            }
            return;
        }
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
            // Ctrl-Shift-R 도 다시 읽기(터미널에 따라 'R'+Ctrl 로 오기도 한다).
            KeyCode::Char(c) if ctrl && shift && c.eq_ignore_ascii_case(&'r') => self.reload_view(),
            // Ctrl-Shift-F: 최근 찾기 기록.
            KeyCode::Char(c) if ctrl && shift && c.eq_ignore_ascii_case(&'f') => {
                self.open_find_history()
            }
            KeyCode::Char(c) if ctrl => self.ctrl_char(c),
            // Shift+/ 는 `?`(필터)다. kitty 플래그 8 에서는 `Char('/')+SHIFT` 로 오고,
            // 탐색 화면에서는 기호를 되살리지 않으므로(입력 창이 아님) 여기서 직접 받는다.
            KeyCode::Char('?') => {
                let text = self.filter.clone().unwrap_or_default();
                self.open_input(InputKind::Filter, "Filter (ESC to cancel)", &text);
            }
            KeyCode::Char('/') if shift => {
                let text = self.filter.clone().unwrap_or_default();
                self.open_input(InputKind::Filter, "Filter (ESC to cancel)", &text);
            }
            KeyCode::Char('/') => self.open_input(InputKind::Command, "Command", ""),
            // `.` = 숨김 항목 표시 토글(파일 목록에만 적용).
            KeyCode::Char('.') => self.toggle_hidden(),
            KeyCode::Char('\\') => self.go_root(),
            KeyCode::Char('[') => self.cycle_drive(false),
            KeyCode::Char(']') => self.cycle_drive(true),
            KeyCode::Char(' ') => self.toggle_mark(),
            // Shift+글자: 정렬·표시 토글. Shift 조합을 안 보내는 터미널에서는 대문자로 오므로 둘 다 받는다.
            KeyCode::Char(c) if c.is_ascii_uppercase() => {
                if !self.shift_char(c) {
                    self.jump_letter(c);
                }
            }
            KeyCode::Char(c) if shift && c.is_ascii_lowercase() => {
                self.shift_char(c);
            }
            // Shift-- 는 터미널에서 '_' 로 들어오거나 '-' + Shift 로 온다.
            KeyCode::Char('_') => self.toggle_desc(),
            KeyCode::Char('-') if shift => self.toggle_desc(),
            KeyCode::Char(c) if !ctrl => self.jump_letter(c),
            KeyCode::Enter => self.open_current(),
            // Tab: 네트워크 창이 열려 있으면 그 창으로 포커스를 옮기고, 아니면 두 폴더를 오간다.
            KeyCode::Tab | KeyCode::BackTab => {
                if self.compare_pick.is_some() {
                    // 비교 짝을 고르는 중에는 창을 바꾸지 않는다(Enter/Esc 로만 끝난다).
                } else if self.net.is_some() {
                    self.net_focus = true;
                } else {
                    self.toggle_dir();
                }
            }
            // 바깥 화면의 Esc: 비교가 도는 중이면 먼저 비교를 취소하고(창은 유지),
            // 걸러 보기 중이면 풀고, 아니면 메뉴를 연다(종료는 Exit 메뉴).
            KeyCode::Esc => {
                if self.compare_job.is_some() {
                    self.cancel_compare_job();
                    self.status = "Compare cancelled".to_string();
                    if let Some(p) = self.net.as_mut() {
                        p.status = "Compare cancelled".to_string();
                    }
                } else if self.filter.is_some() {
                    self.filter = None;
                    self.status = "Filter cleared".to_string();
                    self.rebuild_view();
                } else {
                    self.open_menu();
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
            2 if !shift && !ctrl => self.view_current(),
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
    /// 정렬·표시 토글은 Shift+글자로 옮겼다(2026-12-13) — 여기에는 복사·이름변경처럼
    /// 파일을 다루는 Ctrl 키만 남긴다.
    /// 대문자로 오면 Ctrl+Shift 조합이다(터미널이 shift 비트를 빼고 보내는 경우 대비).
    fn ctrl_char(&mut self, c: char) {
        if c.is_ascii_uppercase() {
            self.ctrl_shift_char(c);
            return;
        }
        match c.to_ascii_lowercase() {
            // Ctrl-C: 평소에는 로컬 복사, 네트워크 창이 열려 있으면 서버로 복사한다.
            'c' => {
                if self.net.is_some() {
                    self.begin_net_copy(false);
                } else {
                    self.start_transfer(false);
                }
            }
            // Ctrl-M(및 Ctrl-W): 평소에는 로컬 이동, 네트워크 창이 열려 있으면 서버로 이동.
            'm' => {
                if self.net.is_some() {
                    self.begin_net_copy(true);
                } else {
                    self.start_transfer(true);
                }
            }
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
            'f' => self.open_find(),
            'a' => self.toggle_all_marks(),
            // Ctrl-Z: 고른 파일을 zip 하나로 묶는다(이름 입력창을 띄운다).
            'z' => self.begin_zip_create(),
            // Ctrl-E: 현재 zip 파일의 압축을 풀 대상 폴더를 고른다.
            'e' => self.begin_zip_extract_current(),
            's' => self.cycle_sort(),
            // Ctrl-O: 메뉴를 연다 (기존 '정렬 안 함'은 F12 메뉴 > View 에서 선택).
            'o' => self.open_menu(),
            'x' => {
                self.request_quit();
            }
            'w' => {
                if self.net.is_some() {
                    self.begin_net_copy(true);
                } else {
                    self.start_transfer(true);
                }
            }
            'k' => self.begin_mkdir(self.cwd.clone(), false),
            // Ctrl-N: 새 폴더, Ctrl-T: 새 파일.
            'n' => self.begin_mkdir(self.cwd.clone(), false),
            't' => self.begin_new_file(),
            // QCD 는 F11 외에 Ctrl-Q 로도 연다(모든 플랫폼 — 맥은 F11 이 볼륨 키).
            'q' => self.open_qcd(),
            // Alt-N 의 대체 키: Option 을 Alt 로 보내지 않는 맥 터미널에서도 네트워크 창을 연다.
            'l' => self.open_net_window(),
            // Alt-P 의 대체 키: 비교(네트워크 창이 열려 있으면 짝 고르기).
            'p' => self.start_compare(),
            // 맥에서는 Option 이 Alt 로 오지 않는 터미널이 있어 찾기 기록을 Ctrl-H 로도 연다.
            #[cfg(target_os = "macos")]
            'h' => self.open_find_history(),
            _ => {}
        }
    }

    /// Ctrl+Shift+글자 동작. R(새로 읽기), F(찾기 기록) 와 Alt 대체 키 L(네트워크 창)·P(비교).
    fn ctrl_shift_char(&mut self, c: char) {
        match c.to_ascii_uppercase() {
            'R' => self.reload_view(),
            'F' => self.open_find_history(),
            'L' => self.open_net_window(),
            'P' => self.start_compare(),
            _ => {}
        }
    }

    /// Shift+글자 동작(정렬·표시 토글). 처리했으면 true, 아니면 false.
    fn shift_char(&mut self, c: char) -> bool {
        match c.to_ascii_lowercase() {
            'a' => self.toggle_attrs(),
            'd' => self.open_drives(),
            'e' => self.sort_quick(SortKey::Ext),
            'f' => self.open_mcd_pick(),
            'g' => self.toggle_exes(),
            'l' => self.toggle_lowercase(),
            'n' => self.sort_quick(SortKey::Name),
            'r' => self.reload_view(),
            's' => self.sort_quick(SortKey::Size),
            't' => self.sort_quick(SortKey::Time),
            'z' => self.toggle_hidden(),
            'h' => self.toggle_hidden(),
            _ => return false,
        }
        true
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
                // 호스트키 신뢰 확인은 지문 전체가 화면에 보일 때만 승인한다.
                if matches!(st.action, crate::app::ConfirmAction::TrustHostKey { .. }) {
                    let layout = crate::remote_ui::confirm_trust_layout(
                        self.screen.0,
                        self.screen.1,
                        &st.message,
                    );
                    if !layout.fits {
                        return Some(Modal::Confirm(st));
                    }
                }
                self.modal = Modal::Confirm(st);
                self.confirm_accept();
                None
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                // 파일 비교 저장 확인 — 아니오면 저장하지 않고 다음 쪽을 묻거나 닫는다.
                if let crate::app::ConfirmAction::DiffSave { side } = st.action {
                    self.diff_save_answer(side, false);
                    return None;
                }
                if matches!(st.action, crate::app::ConfirmAction::NetUpload) {
                    self.pending_net_upload = None;
                    self.status = "Upload cancelled".to_string();
                }
                self.restore_return_modal();
                None
            }
            _ => Some(Modal::Confirm(st)),
        }
    }

    /// 폴더 고르기 — 위쪽 트리(접기/펼치기)와 아래쪽 Target 입력줄을 Tab 으로 오간다.
    /// 트리에 포커스가 있을 때는 글자를 입력해도 Target 이 바뀌지 않는다(엉뚱한 곳에 풀리는 일 방지).
    fn key_choose_dir(&mut self, mut st: ChooseDirState, key: KeyEvent) -> Option<Modal> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            // Esc: 이 창을 연 화면으로 돌아간다(압축 내용 보기 → 그 화면, 목록 → 목록).
            // 트리 안 작업(F6/F7/F8)이 `return_modal` 을 쓰므로 복귀 대상은 창이 들고 있다.
            KeyCode::Esc => {
                self.close_choose_dir(st.back.take());
                return None;
            }
            // Enter: 지금 포커스가 있는 쪽(트리 폴더 / Target 입력)으로 시작한다.
            KeyCode::Enter => {
                self.modal = Modal::ChooseDir(st);
                self.choose_dir_accept();
                return None;
            }
            _ => {}
        }
        match st.focus {
            DirFocus::Tree => match key.code {
                KeyCode::Up => st.tree.move_sel(-1),
                KeyCode::Down => st.tree.move_sel(1),
                KeyCode::PageUp => st.tree.move_sel(-10),
                KeyCode::PageDown => st.tree.move_sel(10),
                KeyCode::Left => st.tree.collapse_or_parent(),
                KeyCode::Right => st.tree.expand_or_child(),
                KeyCode::Home => st.tree.sel = 0,
                KeyCode::End => st.tree.sel = st.tree.visible().len().saturating_sub(1),
                KeyCode::Tab | KeyCode::BackTab => {
                    st.focus = DirFocus::Input;
                    st.cursor = st.input.chars().count();
                }
                // `.` = 이 트리에서만 숨김 폴더를 보이거나 숨긴다(파일 목록과 따로).
                KeyCode::Char('.') => {
                    let show = !st.tree.show_hidden;
                    st.tree.set_show_hidden(show);
                    self.cfg.ncd_show_hidden = show;
                    self.save_view_prefs();
                }
                // 아래 기능키는 NCD 트리와 같은 동작이다 — 목적지 폴더를 고르다가
                // 바로 새 폴더를 만들거나 이름을 바꿀 수 있어야 한다.
                KeyCode::F(2) => st.tree.rescan(),
                KeyCode::F(3) => st.tree.cycle_drive(true),
                KeyCode::F(6) => {
                    if let Some(p) = st.tree.selected_path() {
                        self.return_modal = Some(Box::new(Modal::ChooseDir(st)));
                        self.begin_rename(p, true);
                        return None;
                    }
                }
                KeyCode::F(7) => {
                    if let Some(p) = st.tree.selected_path() {
                        self.return_modal = Some(Box::new(Modal::ChooseDir(st)));
                        self.begin_mkdir(p, true);
                        return None;
                    }
                }
                KeyCode::F(8) => {
                    if let Some(p) = st.tree.selected_path() {
                        if st.tree.is_drive_root(&p) {
                            st.tree.set_status("Cannot delete a drive root");
                        } else if fsutil::removes_cwd(&p, &self.cwd) {
                            // 현재 폴더(또는 그 조상)는 지울 수 없다 — 창은 그대로 둔다.
                            st.tree
                                .set_status("Cannot delete the current directory or its parents");
                        } else {
                            self.return_modal = Some(Box::new(Modal::ChooseDir(st)));
                            if shift {
                                self.delete_now(vec![p], true);
                            } else {
                                self.confirm_and_delete(vec![p], true);
                            }
                            return None;
                        }
                    }
                }
                KeyCode::F(9) => {
                    if let Some(p) = st.tree.selected_path() {
                        self.modal = Modal::ChooseDir(st);
                        self.start_measure(p);
                        return None;
                    }
                }
                // 글자는 NCD 처럼 빨리찾기로만 쓰고 Target 에는 넣지 않는다.
                KeyCode::Char(c) if !ctrl => st.tree.jump_to_letter(c),
                _ => {}
            },
            DirFocus::Input => match key.code {
                KeyCode::Tab | KeyCode::BackTab => st.focus = DirFocus::Tree,
                KeyCode::Left => st.cursor = st.cursor.saturating_sub(1),
                KeyCode::Right => {
                    if st.cursor < st.input.chars().count() {
                        st.cursor += 1;
                    }
                }
                KeyCode::Home => st.cursor = 0,
                KeyCode::End => st.cursor = st.input.chars().count(),
                KeyCode::Backspace => st.cursor = remove_before(&mut st.input, st.cursor),
                KeyCode::Delete => {
                    remove_at(&mut st.input, st.cursor);
                }
                KeyCode::Char('y') if ctrl => {
                    st.input.clear();
                    st.cursor = 0;
                }
                KeyCode::Char(c) if !ctrl => st.cursor = insert_at(&mut st.input, st.cursor, c),
                _ => {}
            },
        }
        Some(Modal::ChooseDir(st))
    }

    fn key_conflict(&mut self, mut st: ConflictState, key: KeyEvent) -> Option<Modal> {
        const N: usize = 5;
        match key.code {
            KeyCode::Esc => {
                let _ = st.reply.send(ConflictChoice::Cancel);
                if let Some(t) = &self.task {
                    t.request_cancel();
                }
                self.restore_conflict_back();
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
                self.restore_conflict_back();
                None
            }
            _ => Some(Modal::Conflict(st)),
        }
    }

    fn key_view(&mut self, mut st: ViewState, key: KeyEvent) -> Option<Modal> {
        let h = self.hits.list_height.max(1) as usize;
        match view_key_action(&mut st, key, h) {
            ViewKeyResult::Stay => Some(Modal::View(st)),
            ViewKeyResult::Close => {
                if self.restore_modified() {
                    return None;
                }
                // 폴더 비교에서 연 화면이면 그 비교 화면으로 돌아간다.
                if let Some(back) = self.compare_back.take() {
                    self.modal = Modal::Compare(*back);
                }
                None
            }
            ViewKeyResult::Notice(msg) => {
                self.status = msg;
                Some(Modal::View(st))
            }
            ViewKeyResult::Search(text) => {
                self.return_modal = Some(Box::new(Modal::View(st)));
                self.open_input(
                    crate::app::InputKind::ViewSearch {
                        pane: crate::app::ViewPane::Modal,
                    },
                    "Search  Enter find  Esc cancel",
                    &text,
                );
                None
            }
        }
    }

    /// 창 영역 뷰어(F2)의 키 처리 — Tab 으로 좌우 창을 오가고, Esc 는 그 창 뷰어만 닫는다.
    fn key_pane_view(&mut self, key: KeyEvent, net: bool) {
        use crate::app::ViewPane;
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.net_focus = !net;
            return;
        }
        let h = if net {
            self.hits.view_h_net
        } else {
            self.hits.view_h_local
        }
        .max(1) as usize;
        let Some(mut st) = (if net {
            self.net.as_mut().and_then(|pane| pane.view.take())
        } else {
            self.local_view.take()
        }) else {
            return;
        };
        let result = view_key_action(&mut st, key, h);
        if !matches!(result, ViewKeyResult::Close) {
            if net {
                if let Some(pane) = self.net.as_mut() {
                    pane.view = Some(st);
                }
            } else {
                self.local_view = Some(st);
            }
        }
        match result {
            ViewKeyResult::Stay | ViewKeyResult::Close => {}
            ViewKeyResult::Notice(msg) => self.status = msg,
            ViewKeyResult::Search(text) => {
                let pane = if net { ViewPane::Net } else { ViewPane::Local };
                self.open_input(
                    crate::app::InputKind::ViewSearch { pane },
                    "Search  Enter find  Esc cancel",
                    &text,
                );
            }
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
            // e: 고른 항목(없으면 전체)을 풀 폴더를 고른다. Enter 로 실행, Esc 면 이 화면으로 돌아온다.
            KeyCode::Char('e') | KeyCode::Char('E') => {
                let archive = st.path.clone();
                let selected: Vec<String> = st.marked.iter().cloned().collect();
                self.start_extract(archive, selected, Some(Modal::Zip(st)));
                None
            }
            _ => Some(Modal::Zip(st)),
        }
    }

    fn key_mcd(&mut self, mut st: crate::mcd::McdState, key: KeyEvent) -> Option<Modal> {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            // 측정 중이면 Esc 는 창을 닫지 않고 측정만 취소한다.
            KeyCode::Esc if self.measure.is_some() => {
                self.cancel_measure();
                st.set_status("Measuring cancelled");
                Some(Modal::Mcd(st))
            }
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
            KeyCode::Enter | KeyCode::Tab => {
                if let Some(p) = st.selected_path() {
                    // QCD 칸에 넣을 폴더를 고르는 중이면 이동하지 않고 그 칸에 저장한다.
                    let qcd_target = match self.return_modal.as_deref() {
                        Some(Modal::Qcd(q)) if q.picking => Some(q.sel),
                        _ => None,
                    };
                    if let Some(idx) = qcd_target {
                        self.qcd_store(idx, p);
                    } else if st.pick {
                        // 폴더 선택 모드: 이동하기 전 위치를 기억해 두었다가 Tab 으로 왔다갔다 한다.
                        self.chdir_to_pick(p);
                    } else {
                        self.chdir(p);
                    }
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
                // 최상단의 드라이브 항목 사이를 돈다(드라이브가 2개 이상일 때만 움직인다).
                st.cycle_drive(true);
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
                    if st.is_drive_root(&p) {
                        st.set_status("Cannot delete a drive root");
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
                // 하위 폴더 크기까지 백그라운드에서 잰다(큰 트리에서도 화면이 멈추지 않는다).
                // 진행 상황은 하단 진행 바가 보여 준다(상태 메시지를 겹쳐 쓰지 않는다).
                if let Some(p) = st.selected_path() {
                    self.modal = Modal::Mcd(st);
                    self.start_measure(p);
                    return None;
                }
                Some(Modal::Mcd(st))
            }
            // `.` = 이 트리에서만 숨김 폴더를 보이거나 숨긴다(파일 목록과 따로).
            KeyCode::Char('.') => {
                let show = !st.show_hidden;
                st.set_show_hidden(show);
                self.cfg.ncd_show_hidden = show;
                self.save_view_prefs();
                st.set_status(if show {
                    "Hidden folders: shown"
                } else {
                    "Hidden folders: hidden"
                });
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

    /// 서버 드라이브 목록(Shift-D) — Enter 로 그 드라이브(볼륨)로 이동한다.
    fn key_remote_drives(
        &mut self,
        mut st: crate::remote_ui::RemoteDrivesState,
        key: KeyEvent,
    ) -> Option<Modal> {
        let last = st.items.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Up => {
                st.sel = if st.sel == 0 { last } else { st.sel - 1 };
                Some(Modal::RemoteDrives(st))
            }
            KeyCode::Down => {
                st.sel = if st.sel >= last { 0 } else { st.sel + 1 };
                Some(Modal::RemoteDrives(st))
            }
            KeyCode::Home => {
                st.sel = 0;
                Some(Modal::RemoteDrives(st))
            }
            KeyCode::End => {
                st.sel = last;
                Some(Modal::RemoteDrives(st))
            }
            KeyCode::Enter => {
                if let Some(path) = st.items.get(st.sel).cloned() {
                    self.remote_list(&path);
                }
                None
            }
            _ => Some(Modal::RemoteDrives(st)),
        }
    }

    /// 서버 폴더 트리 고르기(Shift-F) — Enter 로 그 폴더로 원격 창을 옮긴다.
    fn key_remote_tree_pick(
        &mut self,
        mut st: crate::remote_ui::RemoteTreePickState,
        key: KeyEvent,
    ) -> Option<Modal> {
        if st.busy() {
            // 목록을 기다리는 동안 Esc 로 그만둘 수 있다(응답은 요청 번호가 맞아야 반영).
            if key.code == KeyCode::Esc {
                return None;
            }
            return Some(Modal::RemoteTreePick(st));
        }
        match key.code {
            KeyCode::Esc => return None,
            KeyCode::Up => st.tree.move_sel(-1),
            KeyCode::Down => st.tree.move_sel(1),
            KeyCode::PageUp => st.tree.move_sel(-10),
            KeyCode::PageDown => st.tree.move_sel(10),
            KeyCode::Home => st.tree.sel = 0,
            KeyCode::End => {
                let n = st.tree.visible_rows().len();
                st.tree.sel = n.saturating_sub(1);
            }
            KeyCode::Left => st.tree.collapse(),
            KeyCode::Right => {
                if let Some((node, path)) = st.tree.expand() {
                    self.remote_tree_pick_list(&mut st, node, &path);
                    return Some(Modal::RemoteTreePick(st));
                }
            }
            KeyCode::Enter => {
                if let Some(path) = st.tree.selected_path() {
                    self.net_focus = true;
                    self.remote_list(&path);
                    return None;
                }
            }
            KeyCode::Char('.') => st.tree.show_hidden = !st.tree.show_hidden,
            _ => {}
        }
        Some(Modal::RemoteTreePick(st))
    }

    /// 파일 비교(차이 화면) — F3 다음 차이, F4 이전 차이, 스크롤, Esc 닫기.
    fn key_filediff(&mut self, mut st: crate::diff::DiffState, key: KeyEvent) -> Option<Modal> {
        let h = self.hits.diff_h.max(1) as usize;
        match key.code {
            // Esc — 고친 내용이 있으면 저장할지 묻는다(양쪽이면 순서대로). 고친 것이 없으면
            // (폴더 비교에서 열었으면) 그 비교 화면으로 돌아간다.
            KeyCode::Esc | KeyCode::Char('q') => {
                if st.changed() {
                    self.begin_diff_save(st);
                    return None;
                }
                self.close_file_diff();
                return None;
            }
            KeyCode::Right | KeyCode::Left if st.copy_locked(key.code == KeyCode::Right) => {
                self.status = "That side cannot be changed".to_string();
            }
            // → 커서 줄을 왼쪽에서 오른쪽으로, ← 오른쪽에서 왼쪽으로 복사(문자열 단위).
            KeyCode::Right => {
                if st.copy_row(true, h) {
                    self.status = "Copied line to the right".to_string();
                } else {
                    self.status = "No line to copy".to_string();
                }
            }
            KeyCode::Left => {
                if st.copy_row(false, h) {
                    self.status = "Copied line to the left".to_string();
                } else {
                    self.status = "No line to copy".to_string();
                }
            }
            KeyCode::F(3) => {
                if !st.jump_hunk(true, h) {
                    self.status = "No differences".to_string();
                }
            }
            KeyCode::F(4) => {
                if !st.jump_hunk(false, h) {
                    self.status = "No differences".to_string();
                }
            }
            // 폴더 비교와 같은 스크롤 — 화면 안이면 커서만 움직이고, 화면 밖으로 나갈 때만 스크롤.
            KeyCode::Up => st.move_sel(-1, h),
            KeyCode::Down => st.move_sel(1, h),
            KeyCode::PageUp => st.move_sel(-(h as i32), h),
            KeyCode::PageDown => st.move_sel(h as i32, h),
            KeyCode::Home => st.set_sel(0, h),
            KeyCode::End => st.set_sel(usize::MAX, h),
            _ => {}
        }
        Some(Modal::FileDiff(st))
    }

    /// Alt-P(네트워크 창 닫힘) 비교할 파일 고르기.
    fn key_local_file_pick(
        &mut self,
        mut st: crate::app::LocalFilePickState,
        key: KeyEvent,
    ) -> Option<Modal> {
        let last = st.visible().len().saturating_sub(1);
        let page = st.page.max(1);
        match key.code {
            KeyCode::Esc => return None,
            KeyCode::Up => st.move_sel(-1),
            KeyCode::Down => st.move_sel(1),
            KeyCode::Home => st.set_sel(0),
            KeyCode::End => st.set_sel(last),
            KeyCode::PageUp => st.set_sel(st.sel.saturating_sub(page)),
            KeyCode::PageDown => st.set_sel((st.sel + page).min(last)),
            // `.` 숨김 파일 보기 토글(메인 목록과 같은 규칙).
            KeyCode::Char('.') => st.toggle_hidden(),
            KeyCode::Enter => {
                let chosen = st.visible().get(st.sel).map(|(_, p, _)| p.clone());
                if let Some(path) = chosen {
                    self.begin_local_file_diff(&st.source_path, &path);
                    return None;
                }
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                // 글자를 누르면 그 글자로 시작하는 파일로 커서를 옮긴다.
                st.jump_letter(c);
            }
            _ => {}
        }
        Some(Modal::LocalFilePick(st))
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
                Some(Modal::Qcd(QcdState {
                    sel,
                    picking: false,
                }))
            }
            KeyCode::Delete | KeyCode::Char('d') | KeyCode::Char('D') => {
                let sel = st.sel;
                self.modal = Modal::Qcd(st);
                self.qcd_clear();
                Some(Modal::Qcd(QcdState {
                    sel,
                    picking: false,
                }))
            }
            // 숫자 키: 그 칸으로 바로 이동. 1~9 는 그 번호, 0 은 10번.
            KeyCode::Char(c) if c.is_ascii_digit() => {
                let n = c.to_digit(10).unwrap_or(0) as usize;
                let idx = if n == 0 { 9 } else { n - 1 };
                self.modal = Modal::Qcd(QcdState {
                    sel: idx,
                    picking: false,
                });
                self.qcd_accept();
                None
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
                    self.save_view_prefs();
                    st.color_pick = None;
                    return Some(Modal::Settings(st));
                }
                _ => {}
            }
            st.color_pick = Some((target, idx));
            return Some(Modal::Settings(st));
        }
        // 두 영역 모델: 좌/우는 왼쪽 메뉴과 오른쪽 내용 사이를 옮기고,
        // 위/아래는 현재 영역 안에서만 움직인다.
        match key.code {
            KeyCode::Esc => {
                self.close_settings();
                None
            }
            KeyCode::Right => {
                if st.pane == SettingsPane::Menu {
                    st.focus_content();
                }
                Some(Modal::Settings(st))
            }
            KeyCode::Left => {
                if st.pane == SettingsPane::Content {
                    st.focus_menu();
                }
                Some(Modal::Settings(st))
            }
            KeyCode::Up => {
                st.move_up();
                Some(Modal::Settings(st))
            }
            KeyCode::Down => {
                st.move_down();
                Some(Modal::Settings(st))
            }
            // Tab 은 Enter 와 같은 역할이다.
            KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab | KeyCode::Char(' ') => {
                if st.pane == SettingsPane::Menu {
                    // 메뉴에서 결정하면 오른쪽 내용으로 들어가 실제 값을 바꾼다.
                    st.focus_content();
                    st.status.clear();
                    st.status_until = None;
                    return Some(Modal::Settings(st));
                }
                match st.current_tab() {
                    SettingsTab::Display => {
                        let item = DisplayItem::ALL[st.row.min(DisplayItem::ALL.len() - 1)];
                        item.adjust(&mut self.cfg);
                        self.save_view_prefs();
                        // 시간 형식은 목록을 그릴 때 쓰는 캐시도 같이 갱신한다.
                        self.date_fmt = crate::fsutil::resolve_date_format(&self.cfg.date_format);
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
                        if let Some(fixed) = crate::config::fixed_hotkey(st.row) {
                            st.set_status(format!(
                                "{} is fixed ({fixed})",
                                st.hotkey_label(st.row)
                            ));
                        } else {
                            let idx = st.row;
                            let cur = self.cfg.hotkeys.get(idx).cloned().unwrap_or_default();
                            let label = st.hotkey_label(idx);
                            self.return_modal = Some(Box::new(Modal::Settings(st)));
                            self.open_input(
                                InputKind::Hotkey(idx),
                                &format!("{label} shortcut"),
                                &cur,
                            );
                            return None;
                        }
                    }
                    SettingsTab::Network => {
                        // 0번 줄은 "Add server" 버튼, 그 아래가 서버 목록이다.
                        // 저장·Esc 뒤에는 Network 탭(서버 목록)으로 돌아오게 창을 보관한다.
                        if st.row == 0 {
                            self.return_modal = Some(Box::new(Modal::Settings(st)));
                            self.open_server_edit(crate::servers::ServerDef::blank(), true);
                            return None;
                        }
                        if let Some(def) = st
                            .row
                            .checked_sub(1)
                            .and_then(|i| st.servers.get(i))
                            .cloned()
                        {
                            self.return_modal = Some(Box::new(Modal::Settings(st)));
                            self.open_server_edit(def, false);
                            return None;
                        }
                    }
                    _ => {}
                }
                Some(Modal::Settings(st))
            }
            KeyCode::Char(_)
                if st.pane == SettingsPane::Content && st.current_tab() == SettingsTab::Network =>
            {
                return self.network_tab_key(st, key);
            }
            KeyCode::Delete => {
                if st.pane == SettingsPane::Content && st.current_tab() == SettingsTab::Hotkeys {
                    if crate::config::fixed_hotkey(st.row).is_none() {
                        if let Some(slot) = self.cfg.hotkeys.get_mut(st.row) {
                            slot.clear();
                            self.save_hotkeys();
                            st.set_status("Hotkey cleared");
                        }
                    }
                }
                Some(Modal::Settings(st))
            }
            _ => Some(Modal::Settings(st)),
        }
    }

    /// Alt-N 서버 선택 창 — Up/Down 이동, Enter 연결, n 새 서버, Esc 취소.
    fn key_server_pick(
        &mut self,
        mut st: crate::remote_ui::ServerPickState,
        key: KeyEvent,
    ) -> Option<Modal> {
        if st.busy {
            return Some(Modal::ServerPick(st));
        }
        match key.code {
            KeyCode::Esc => {
                self.net_conn = None;
                return None;
            }
            KeyCode::Up => st.sel = st.sel.saturating_sub(1),
            KeyCode::Down => {
                if st.sel + 1 < st.servers.len() {
                    st.sel += 1;
                }
            }
            KeyCode::Home => st.sel = 0,
            KeyCode::End => st.sel = st.servers.len().saturating_sub(1),
            KeyCode::Enter => {
                self.modal = Modal::ServerPick(st);
                self.server_pick_accept();
                return None;
            }
            KeyCode::Char('n') => {
                // 편집을 닫으면 이 창으로 돌아오도록 창을 먼저 되돌려 둔다.
                self.modal = Modal::ServerPick(st);
                self.open_server_edit(crate::servers::ServerDef::blank(), true);
                return None;
            }
            _ => {}
        }
        Some(Modal::ServerPick(st))
    }

    /// 비밀번호 인증 입력 — User/Password 칸, Enter 연결, Esc 서버 선택으로.
    fn key_server_auth(
        &mut self,
        mut st: crate::remote_ui::ServerAuthState,
        key: KeyEvent,
    ) -> Option<Modal> {
        if st.busy {
            return Some(Modal::ServerAuth(st));
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.modal = Modal::ServerPick(crate::remote_ui::ServerPickState::new());
                return None;
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                st.field = if st.field == 0 { 1 } else { 0 };
            }
            KeyCode::Enter => {
                self.server_auth_accept(st);
                return None;
            }
            KeyCode::Backspace => {
                if st.field == 0 {
                    st.user.pop();
                } else {
                    st.password.pop();
                }
            }
            KeyCode::Char('u') if ctrl => st.password.clear(),
            KeyCode::Char(c) if !ctrl => {
                if st.field == 0 {
                    st.user.push(c);
                } else {
                    st.password.push(c);
                }
            }
            _ => {}
        }
        Some(Modal::ServerAuth(st))
    }

    /// 네트워크 창(오른쪽/하단 패널)의 키 처리 — 로컬 목록과 같은 키가 원격 항목에 대해
    /// 동작한다(보기·이름 변경·삭제·새 폴더·새 파일·정렬·숨김·표시·열). 복사/이동
    /// (`Ctrl-C`/`Ctrl-M`/`Ctrl-W`)은 반대쪽 창과 주고받는다. 서버에서 할 수 없는 것
    /// (압축·풀기·찾기·셸 핫키)은 상태줄에 로컬 목록에서 하라고 알린다.
    ///
    /// 창 상태는 `self.net` 에 있다가 처리 동안만 꺼내고 끝나면 다시 넣는다. 목록·작업
    /// 응답을 기다리는 동안(`busy`)은 Esc 로 비교만 취소할 수 있다.
    fn key_net_pane(&mut self, key: KeyEvent) {
        use crate::remote_flow::remote_unsupported;
        use crate::remote_ui::RemotePrompt;
        let Some(mut st) = self.net.take() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        // Alt-P 비교 짝 고르기 — 반대쪽(원격)에서 고른 항목으로 비교한다.
        if let Some(pick) = self.compare_pick.clone() {
            if !pick.picker_is_local() {
                match key.code {
                    KeyCode::Esc => {
                        self.net = Some(st);
                        self.cancel_compare_pick(false);
                        return;
                    }
                    KeyCode::Enter => {
                        self.net = Some(st);
                        self.accept_compare_pick_remote(pick);
                        return;
                    }
                    KeyCode::Tab | KeyCode::BackTab => {
                        self.net = Some(st);
                        return;
                    }
                    _ => {}
                }
            }
        }
        // Tab = 로컬 목록으로(원격 작업이 진행 중이어도 포커스만 옮긴다).
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.net = Some(st);
            self.net_focus = false;
            return;
        }
        // Alt — Alt-R 다시 읽기(원격), Alt-N 로컬 목록으로. 다른 Alt 조합은 무시한다.
        if alt {
            if let KeyCode::Char(c) = key.code {
                if !ctrl && c.eq_ignore_ascii_case(&'m') {
                    remote_unsupported(&mut st, "Find modified files");
                } else if !ctrl && c.eq_ignore_ascii_case(&'r') {
                    let cur = st.path.clone();
                    self.net = Some(st);
                    self.remote_list(&cur);
                    return;
                }
                if !ctrl && c.eq_ignore_ascii_case(&'n') {
                    self.net = Some(st);
                    self.net_focus = false;
                    return;
                }
                if !ctrl && c.eq_ignore_ascii_case(&'p') {
                    // Alt-P: 비교 — 반대쪽에서 짝을 고르게 한다.
                    self.net = Some(st);
                    self.start_compare_pick();
                    return;
                }
            }
            self.net = Some(st);
            return;
        }
        // 이름·경로 입력 중(F7 새 폴더 / F6 이름 변경 / Ctrl-T 새 파일 / `t` 경로 이동)
        if let Some(prompt) = st.prompt.clone() {
            let mut text = match &prompt {
                RemotePrompt::Mkdir { text }
                | RemotePrompt::Rename { text, .. }
                | RemotePrompt::Go { text }
                | RemotePrompt::NewFile { text } => text.clone(),
            };
            match key.code {
                KeyCode::Esc => st.prompt = None,
                KeyCode::Backspace => {
                    text.pop();
                    st.prompt = Some(prompt_with_text(&prompt, text));
                }
                KeyCode::Char(c) if !ctrl => {
                    text.push(c);
                    st.prompt = Some(prompt_with_text(&prompt, text));
                }
                KeyCode::Enter => {
                    st.prompt = None;
                    let text = text.trim().to_string();
                    if matches!(prompt, RemotePrompt::Go { .. }) {
                        self.net = Some(st);
                        if !text.is_empty() {
                            self.remote_list(&text);
                        }
                        return;
                    }
                    self.execute_remote_prompt(&mut st, prompt, text);
                }
                _ => {}
            }
            self.net = Some(st);
            return;
        }
        // 조합키 — 복사/이동(Ctrl-C/M/W), 전체 표시(Ctrl-A), 열(Ctrl-Left/Right),
        // 보기(Ctrl-V), 종료(Ctrl-X), QCD(Ctrl-Q), 메뉴(Ctrl-O), 불가능한 것 안내.
        if ctrl {
            // Alt 대체 키(Option 을 Alt 로 못 켜는 맥 터미널에서도 동작):
            //   Ctrl-P = Alt-P(비교 짝 고르기), Ctrl-L = Alt-N(로컬 목록으로),
            //   Ctrl-Shift-R = Alt-R(원격 폴더 다시 읽기).
            if let KeyCode::Char(c) = key.code {
                let up = c.to_ascii_uppercase();
                let shifted = shift || c.is_ascii_uppercase();
                if up == 'P' {
                    self.net = Some(st);
                    self.start_compare_pick();
                    return;
                }
                if up == 'L' {
                    self.net = Some(st);
                    self.net_focus = false;
                    return;
                }
                if up == 'R' && shifted {
                    let cur = st.path.clone();
                    self.net = Some(st);
                    self.remote_list(&cur);
                    return;
                }
            }
            match key.code {
                KeyCode::Left => {
                    self.net = Some(st);
                    self.set_columns(self.cfg.columns.saturating_sub(1).max(2));
                    return;
                }
                KeyCode::Right => {
                    self.net = Some(st);
                    self.set_columns((self.cfg.columns + 1).min(4));
                    return;
                }
                KeyCode::Char(c) => match c.to_ascii_lowercase() {
                    'c' => {
                        self.net = Some(st);
                        self.begin_net_download(false);
                        return;
                    }
                    'm' | 'w' => {
                        self.net = Some(st);
                        self.begin_net_download(true);
                        return;
                    }
                    'a' => {
                        st.toggle_all_marks();
                        self.net = Some(st);
                        return;
                    }
                    'x' => {
                        self.net = Some(st);
                        self.request_quit();
                        return;
                    }
                    'q' => {
                        self.net = Some(st);
                        self.open_qcd();
                        return;
                    }
                    'o' => {
                        self.net = Some(st);
                        self.open_menu();
                        return;
                    }
                    'v' => {
                        self.net = Some(st);
                        self.view_remote_selected();
                        return;
                    }
                    'f' => remote_unsupported(&mut st, "Find"),
                    'z' => remote_unsupported(&mut st, "Compress"),
                    'e' => remote_unsupported(&mut st, "Extract"),
                    _ => {}
                },
                _ => {}
            }
        }
        if st.busy {
            // 비교 중 Esc — 비교를 취소하고 창을 다시 쓸 수 있게 한다(멈춘 것처럼 보이지 않게).
            if key.code == KeyCode::Esc && self.compare_job.is_some() {
                self.net = Some(st);
                self.cancel_compare_job();
                self.status = "Compare cancelled".to_string();
                if let Some(p) = self.net.as_mut() {
                    p.status = "Compare cancelled".to_string();
                }
                return;
            }
            self.net = Some(st);
            return;
        }
        // Esc = 창 닫기(연결 해제)
        if key.code == KeyCode::Esc {
            self.net = Some(st);
            self.close_net_window();
            return;
        }
        // 기능키 — 로컬 목록과 같은 뜻(보기·관리), 앱 전체 키(설정·NCD·QCD·메뉴)도 연다.
        // 기능키 — 로컬 목록과 같은 규칙: F2 는 (원격 파일) 보기, 나머지 F1~F9 와
        // Shift/Ctrl 조합은 설정된 hotkey 를 실행한다.
        if let KeyCode::F(n) = key.code {
            self.net = Some(st);
            self.net_function_key(n, shift, ctrl);
            return;
        }
        // 파일 목록 탐색·관리(로컬 목록과 같은 배치: Left/Right 는 열 이동, Backspace 는 상위).
        match key.code {
            KeyCode::Up => st.move_sel(-1),
            KeyCode::Down => st.move_sel(1),
            KeyCode::Left => {
                let rows = self.hits.net_rows as usize;
                st.move_column(-1, rows);
            }
            KeyCode::Right => {
                let rows = self.hits.net_rows as usize;
                st.move_column(1, rows);
            }
            KeyCode::PageUp => {
                let rows = self.hits.net_rows as usize;
                let cols = self.cols();
                st.page_move(-1, rows, cols);
            }
            KeyCode::PageDown => {
                let rows = self.hits.net_rows as usize;
                let cols = self.cols();
                st.page_move(1, rows, cols);
            }
            KeyCode::Home => st.sel = 0,
            KeyCode::End => st.sel = st.row_count().saturating_sub(1),
            KeyCode::Backspace => {
                if st.has_parent() {
                    let up = crate::remote_flow::parent_of(&st.path);
                    self.net = Some(st);
                    self.remote_list(&up);
                    return;
                }
            }
            KeyCode::Delete => self.remote_begin_delete(&mut st),
            KeyCode::Enter => {
                if st.parent_selected() {
                    let up = crate::remote_flow::parent_of(&st.path);
                    self.net = Some(st);
                    self.remote_list(&up);
                    return;
                }
                if let Some(e) = st.selected().cloned() {
                    if e.is_dir {
                        let dir = crate::ssh::remote_join(&st.path, &e.name);
                        self.net = Some(st);
                        self.remote_list(&dir);
                        return;
                    }
                    self.net = Some(st);
                    self.view_remote_selected();
                    return;
                }
            }
            // Shift+글자 — 로컬 목록과 같은 뜻: Shift-D 드라이브 목록, Shift-F 폴더 트리 고르기.
            KeyCode::Char(c) if c.is_ascii_uppercase() && !ctrl => {
                self.net = Some(st);
                self.remote_shift_char(c);
                return;
            }
            KeyCode::Char(c) if shift && c.is_ascii_lowercase() && !ctrl => {
                self.net = Some(st);
                self.remote_shift_char(c);
                return;
            }
            // 숨김 표시는 로컬 목록과 함께 바뀐다.
            KeyCode::Char('.') if !ctrl => {
                self.net = Some(st);
                self.toggle_hidden();
                return;
            }
            KeyCode::Char(' ') if !ctrl => st.toggle_mark(),
            // `t` 는 로컬처럼 이름 찾기에 쓰므로 경로 입력은 `/` 로 연다.
            KeyCode::Char('/') if !ctrl && !shift => {
                st.prompt = Some(RemotePrompt::Go {
                    text: String::new(),
                });
            }
            KeyCode::Char(c) if ctrl => match c.to_ascii_lowercase() {
                'r' => self.remote_begin_rename(&mut st),
                'd' => self.remote_begin_delete(&mut st),
                'n' | 'k' => {
                    st.prompt = Some(RemotePrompt::Mkdir {
                        text: String::new(),
                    });
                }
                't' => {
                    st.prompt = Some(RemotePrompt::NewFile {
                        text: String::new(),
                    });
                }
                's' => {
                    self.net = Some(st);
                    self.remote_sort(|app| app.cycle_sort());
                    return;
                }
                _ => {}
            },
            // Shift-- 는 `_` 로 오거나 `-` + Shift 로 온다(로컬 목록과 같다).
            KeyCode::Char(c) if c == '_' || (c == '-' && shift) => {
                self.net = Some(st);
                self.remote_sort(|app| app.toggle_desc());
                return;
            }
            KeyCode::Char(c) if !alt => st.jump_letter(c),
            _ => {}
        }
        self.net = Some(st);
    }

    /// 서버 비교 옵션 창 — ↑↓ 이동, Space 켜고 끄기, Enter 비교 시작, Esc 취소. (26-12-31)
    fn key_compare_ask(
        &mut self,
        mut st: crate::remote_ui::CompareAsk,
        key: KeyEvent,
    ) -> Option<Modal> {
        let last = st.items().len() - 1;
        match key.code {
            KeyCode::Esc => {
                self.status = "Compare cancelled".to_string();
                return None;
            }
            KeyCode::Enter => {
                self.begin_compare_names(st.local_root, st.remote_root, st.names, st.opts);
                return None;
            }
            KeyCode::Up | KeyCode::BackTab => st.sel = st.sel.checked_sub(1).unwrap_or(last),
            KeyCode::Down | KeyCode::Tab => st.sel = if st.sel >= last { 0 } else { st.sel + 1 },
            KeyCode::Home => st.sel = 0,
            KeyCode::End => st.sel = last,
            KeyCode::Char(' ') => st.toggle(),
            _ => {}
        }
        Some(Modal::CompareAsk(st))
    }

    /// 로컬 폴더 비교가 도는 동안 — Esc 로 취소만 된다. (26-12-31)
    fn key_comparing(&mut self, key: KeyEvent) -> Option<Modal> {
        if key.code != KeyCode::Esc {
            return Some(Modal::Comparing);
        }
        self.cancel_compare_job();
        self.status = "Compare cancelled".to_string();
        None
    }

    /// compare 결과 창 — 스크롤, c(다른 파일의 내용 비교), a(전체 업로드), Esc 닫기.
    fn key_compare(
        &mut self,
        mut st: crate::remote_ui::CompareState,
        key: KeyEvent,
    ) -> Option<Modal> {
        let visible = st.visible_rows();
        let len = visible.len();
        let sel = st.sel.min(len.saturating_sub(1));
        st.sel = sel;
        let selected_row = visible.get(sel).map(|v| &st.result.rows[v.row]);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let on_folder =
            visible.get(sel).is_some_and(|v| v.has_children) || selected_row_is_dir(selected_row);
        if self.compare_job.is_some() {
            // 복사 뒤 새로 고치는 중 — 둘러보기와 닫기만 된다(결과가 곧 바뀐다).
            let browse = match key.code {
                KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => true,
                KeyCode::Home | KeyCode::End | KeyCode::Esc => true,
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('.') => true,
                KeyCode::F(3) | KeyCode::F(4) => true,
                KeyCode::Enter | KeyCode::Left | KeyCode::Right => on_folder && !alt,
                _ => false,
            };
            if !browse || ctrl {
                return Some(Modal::Compare(st));
            }
            if key.code == KeyCode::Esc && self.checking_contents() {
                // `c` 로 시작한 내용 비교만 멈추고, 창과 이전 결과는 그대로 둔다.
                self.cancel_compare_job();
                self.status = "Contents compare cancelled".to_string();
                if let Some(net) = self.net.as_mut() {
                    net.status.clear();
                }
                return Some(Modal::Compare(st));
            }
        } else {
            self.status.clear();
        }
        if ctrl {
            // Ctrl-C — 포커스가 있는 쪽에서 반대쪽으로 복사한다. 다른 Ctrl 조합은 쓰지 않는다
            // (Ctrl 을 뺀 `c`·`a` 로 받으면 묻지 않고 전체를 올리게 된다).
            if matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
                let dir = if st.focus_right {
                    crate::remote_flow::CompareCopyDir::Left
                } else {
                    crate::remote_flow::CompareCopyDir::Right
                };
                if self.compare_copy_selected(&st, dir, true) {
                    return None;
                }
            }
            return Some(Modal::Compare(st));
        }
        // 이 줄에 복사 화살표가 뜨는지 — 실제로 다른 줄이거나 스페이스로 표시한 줄만 복사한다.
        let can_copy = selected_row.is_some_and(|row| {
            row.state.is_different() || st.folder_has_changes(&row.rel) || !st.marked.is_empty()
        });
        // 화살표 복사 — 파일 줄에서 → 는 오른쪽으로, ← 는 왼쪽으로(Alt+→/← 는 폴더 줄 포함).
        if alt && key.code == KeyCode::Right {
            if self.compare_copy_selected(
                &st,
                crate::remote_flow::CompareCopyDir::Right,
                !on_folder,
            ) {
                return None;
            }
            return Some(Modal::Compare(st));
        }
        if alt && key.code == KeyCode::Left {
            if self.compare_copy_selected(&st, crate::remote_flow::CompareCopyDir::Left, !on_folder)
            {
                return None;
            }
            return Some(Modal::Compare(st));
        }
        match key.code {
            KeyCode::Esc => {
                // 비교 창만 닫는다 — 네트워크 창과 로컬 목록은 그대로 남는다.
                if let Some(net) = self.net.as_mut() {
                    net.status.clear();
                }
                // 새로 고치는 중이면 멈춘다 — 늦게 온 결과를 기다리지 않게.
                self.cancel_compare_job();
                self.status.clear();
                return None;
            }
            // 커서 이동은 화면 안이면 스크롤하지 않는다 — 끝에 닿으면 그때부터 화면이 따라간다.
            KeyCode::Up => st.move_sel(-1),
            KeyCode::Down => st.move_sel(1),
            KeyCode::PageUp => {
                let page = st.page.max(1);
                st.set_sel(st.sel.saturating_sub(page));
            }
            KeyCode::PageDown => {
                let page = st.page.max(1);
                st.set_sel((st.sel + page).min(len.saturating_sub(1)));
            }
            KeyCode::Home => st.set_sel(0),
            KeyCode::End => st.set_sel(len.saturating_sub(1)),
            // `.` — 숨김 항목(이름이 `.` 으로 시작) 보이기/숨기기(기본은 감춤).
            KeyCode::Char('.') => {
                st.hidden = !st.hidden;
                st.clamp_compare_sel();
            }
            // Tab — 왼쪽(로컬)·오른쪽(원격) 칸 사이에 키보드 포커스를 옮긴다.
            KeyCode::Tab | KeyCode::BackTab => st.focus_right = !st.focus_right,
            // Space — 파일이나 폴더를 표시(선택)한다. 표시한 줄은 같아도 복사 화살표가 뜬다.
            KeyCode::Char(' ') => {
                if let Some(v) = visible.get(sel) {
                    let rel = st.result.rows[v.row].rel.clone();
                    if !st.marked.remove(&rel) {
                        st.marked.insert(rel);
                    }
                }
            }
            // Left — 폴더면 펼친 것을 접고 아니면 부모로, 파일이면 왼쪽으로 복사(←).
            KeyCode::Left => {
                if !on_folder {
                    if !can_copy {
                        self.status = "Same file — press Space to select it, then copy".to_string();
                        return Some(Modal::Compare(st));
                    }
                    if self.compare_copy_selected(
                        &st,
                        crate::remote_flow::CompareCopyDir::Left,
                        true,
                    ) {
                        return None;
                    }
                    return Some(Modal::Compare(st));
                }
                if let Some(v) = visible.get(sel) {
                    let rel = st.result.rows[v.row].rel.clone();
                    if v.expanded {
                        st.expanded.remove(&rel);
                    } else if let Some((parent, _)) = rel.rsplit_once('/') {
                        if let Some(pos) = visible
                            .iter()
                            .position(|p| st.result.rows[p.row].rel == parent)
                        {
                            st.sel = pos;
                        }
                    }
                }
            }
            // Right — 폴더면 펼치고, 파일이면 오른쪽으로 복사(→).
            KeyCode::Right => {
                if !on_folder {
                    if !can_copy {
                        self.status = "Same file — press Space to select it, then copy".to_string();
                        return Some(Modal::Compare(st));
                    }
                    if self.compare_copy_selected(
                        &st,
                        crate::remote_flow::CompareCopyDir::Right,
                        true,
                    ) {
                        return None;
                    }
                    return Some(Modal::Compare(st));
                }
                if let Some(v) = visible.get(sel) {
                    if v.has_children && !v.expanded {
                        let rel = st.result.rows[v.row].rel.clone();
                        st.expanded.insert(rel);
                    }
                }
            }
            // Enter — 폴더면 펼치기/접기, 파일이면 파일 비교(차이 화면; Esc 로 이 화면에 돌아온다).
            KeyCode::Enter => {
                if let Some(v) = visible.get(sel) {
                    let rel = st.result.rows[v.row].rel.clone();
                    if on_folder {
                        if v.has_children && !st.expanded.remove(&rel) {
                            st.expanded.insert(rel);
                        }
                        st.adjust_top();
                    } else {
                        self.modal = Modal::Compare(st);
                        self.compare_open_selected_diff();
                        return None;
                    }
                }
            }
            // F3 다음 차이, F4 이전 차이 — 같은 항목은 건너뛴다(파일 차이 화면과 같은 키).
            KeyCode::F(3) => {
                if let Some(pos) = next_compare_diff(&st.result.rows, &visible, sel, true) {
                    st.sel = pos;
                }
            }
            KeyCode::F(4) => {
                if let Some(pos) = next_compare_diff(&st.result.rows, &visible, sel, false) {
                    st.sel = pos;
                }
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                self.modal = Modal::Compare(st);
                self.compare_contents();
                return None;
            }
            KeyCode::Char('a') | KeyCode::Char('A') if st.choose_scope => {
                self.modal = Modal::Compare(st);
                self.compare_start_upload();
                return None;
            }
            // 경고 상세 — 업로드 여부와 관계없이 읽지 못한 모든 경로와 원인을 보여 준다.
            KeyCode::Char('w') | KeyCode::Char('W') if !st.result.warnings.is_empty() => {
                let count = st.result.warnings.len();
                // 논리 줄만 넘기고 실제 접기는 그리는 쪽이 한다(창 폭이 바뀌어도 안 잘림).
                let lines = crate::ssh::compare::warnings_lines(&st.result.warnings);
                self.return_modal = Some(Box::new(Modal::Compare(st)));
                self.modal = Modal::Message(crate::viewer::MessageState::wrapped(
                    &format!("Compare warnings ({count})"),
                    lines,
                ));
                return None;
            }
            _ => {}
        }
        Some(Modal::Compare(st))
    }

    /// Network 탭의 글자 키 — n 추가, e 편집, d 삭제, t 연결 테스트, i .ssh/config 가져오기.
    fn network_tab_key(
        &mut self,
        mut st: crate::settings::SettingsState,
        key: KeyEvent,
    ) -> Option<Modal> {
        let selected = st
            .row
            .checked_sub(1)
            .and_then(|i| st.servers.get(i))
            .cloned();
        match key.code {
            KeyCode::Char('n') => {
                // 저장·Esc 뒤에는 Network 탭으로 돌아오게 창을 보관한다.
                self.return_modal = Some(Box::new(Modal::Settings(st)));
                self.open_server_edit(crate::servers::ServerDef::blank(), true);
                return None;
            }
            KeyCode::Char('e') => {
                if let Some(def) = selected {
                    self.return_modal = Some(Box::new(Modal::Settings(st)));
                    self.open_server_edit(def, false);
                    return None;
                }
            }
            KeyCode::Char('d') => {
                if let Some(def) = selected {
                    self.return_modal = Some(Box::new(Modal::Settings(st)));
                    self.modal = Modal::Confirm(crate::app::ConfirmState {
                        title: "Delete server".to_string(),
                        message: format!("Delete server '{}'?", def.display_name()),
                        action: crate::app::ConfirmAction::DeleteServer { name: def.name },
                    });
                    return None;
                }
            }
            KeyCode::Char('t') => {
                if let Some(def) = selected {
                    st.set_status(format!("Testing {}...", def.display_name()));
                    self.start_probe(def, String::new());
                }
            }
            KeyCode::Char('i') => {
                let added = self.import_ssh_config(&mut st);
                st.set_status(if added > 0 {
                    format!("Imported {added} host(s) from ~/.ssh/config")
                } else {
                    "Nothing new in ~/.ssh/config".to_string()
                });
            }
            _ => {}
        }
        Some(Modal::Settings(st))
    }

    /// 서버 편집 팝업 — 필드 이동/입력, s 저장(테스트 후), t 테스트, Esc 닫기.
    fn key_server_edit(
        &mut self,
        mut st: crate::remote_ui::ServerEditState,
        key: KeyEvent,
    ) -> Option<Modal> {
        // 테스트가 도는 동안에는 결과를 기다린다(창이 결과를 받아 갱신한다).
        if st.testing {
            return Some(Modal::ServerEdit(st));
        }
        // 처음 보는 호스트키 — 지문을 확인했으면 y, 아니면 n/Esc.
        if let Some(fp) = st.pending_trust.clone() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    // 전체 지문이 화면에 보일 때만 신뢰를 승인한다(낮은 터미널에서 지문 없이 승인 금지).
                    let text = crate::remote_ui::trust_prompt_text(&st.def, &fp);
                    let layout =
                        crate::remote_ui::trust_layout(self.screen.0, self.screen.1, &text);
                    if layout.fits {
                        st.pending_trust = None;
                        st.def.host_key = Some(fp);
                        st.testing = true;
                        st.status = "Testing connection...".to_string();
                        self.start_probe(st.def.clone(), st.password.clone());
                    } else {
                        st.status = format!(
                            "Window too small to show the full host key (need {} rows) — resize first",
                            layout.needed_h
                        );
                    }
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    st.pending_trust = None;
                    st.pending_save = false;
                    st.status = "Host key not trusted".to_string();
                }
                _ => {}
            }
            return Some(Modal::ServerEdit(st));
        }
        // 키 파일 선택기(Key file 칸에서 Enter 로 연다) — Up/Down, Enter 선택, Esc 닫기.
        if st.key_picker.is_some() {
            let mut close = false;
            let mut chosen: Option<crate::remote_ui::KeyChoice> = None;
            if let Some(picker) = st.key_picker.as_mut() {
                match key.code {
                    KeyCode::Esc => close = true,
                    KeyCode::Up => picker.move_sel(-1),
                    KeyCode::Down => picker.move_sel(1),
                    KeyCode::Enter => {
                        chosen = picker.selected().cloned();
                        close = true;
                    }
                    _ => {}
                }
            }
            if close {
                st.key_picker = None;
            }
            if let Some(choice) = chosen {
                st.apply_key_choice(&choice);
            }
            return Some(Modal::ServerEdit(st));
        }
        if st.editing {
            match key.code {
                KeyCode::Esc => {
                    st.editing = false;
                    st.edit_text.clear();
                }
                KeyCode::Enter => {
                    let text = std::mem::take(&mut st.edit_text);
                    st.apply_text(text);
                    st.editing = false;
                }
                KeyCode::Backspace => {
                    st.edit_text.pop();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    st.edit_text.push(c);
                }
                _ => {}
            }
            return Some(Modal::ServerEdit(st));
        }
        match key.code {
            KeyCode::Esc => {
                self.restore_return_modal();
                return None;
            }
            KeyCode::Up => st.move_field(-1),
            KeyCode::Down => st.move_field(1),
            KeyCode::Enter => {
                if st.field() == crate::remote_ui::ServerField::KeyFile {
                    // 키 파일은 ~/.ssh 목록에서 고르거나 직접 입력한다.
                    st.key_picker = Some(crate::remote_ui::KeyPicker::load(
                        &st.def.key_file,
                        st.def.auth,
                    ));
                } else if st.field().is_text() {
                    st.edit_text = st.value_text();
                    st.editing = true;
                } else {
                    st.toggle();
                }
            }
            KeyCode::Char(c) if c.eq_ignore_ascii_case(&'s') => {
                if let Err(msg) = st.validate() {
                    st.status = msg;
                    return Some(Modal::ServerEdit(st));
                }
                st.testing = true;
                st.pending_save = true;
                st.status = "Testing connection...".to_string();
                self.start_probe(st.def.clone(), st.password.clone());
            }
            KeyCode::Char(c) if c.eq_ignore_ascii_case(&'t') => {
                st.testing = true;
                st.pending_save = false;
                st.status = "Testing connection...".to_string();
                self.start_probe(st.def.clone(), st.password.clone());
            }
            _ => {}
        }
        Some(Modal::ServerEdit(st))
    }

    /// Ctrl-F 입력창 — 무늬(이름)와 문자열, 문자열 찾기 체크박스를 다룬다.
    fn key_find(&mut self, mut st: FindState, key: KeyEvent) -> Option<Modal> {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Enter => {
                self.start_find(&st);
                None
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                st.cycle_field(!shift && key.code != KeyCode::Up);
                Some(Modal::Find(st))
            }
            KeyCode::Char(' ') if st.focus == crate::find::FindField::Toggle => {
                st.content = !st.content;
                if !st.content {
                    st.text.clear();
                }
                Some(Modal::Find(st))
            }
            KeyCode::Left => {
                st.cursor = st.cursor.saturating_sub(1);
                Some(Modal::Find(st))
            }
            KeyCode::Right => {
                let len = match st.focus {
                    crate::find::FindField::Pattern => st.pattern.chars().count(),
                    crate::find::FindField::Text => st.text.chars().count(),
                    crate::find::FindField::Toggle => 0,
                };
                st.cursor = (st.cursor + 1).min(len);
                Some(Modal::Find(st))
            }
            KeyCode::Home => {
                st.cursor = 0;
                Some(Modal::Find(st))
            }
            KeyCode::End => {
                st.cursor = match st.focus {
                    crate::find::FindField::Pattern => st.pattern.chars().count(),
                    crate::find::FindField::Text => st.text.chars().count(),
                    crate::find::FindField::Toggle => 0,
                };
                Some(Modal::Find(st))
            }
            KeyCode::Backspace => {
                if let Some((buf, cursor)) = st.buffer_mut() {
                    *cursor = remove_before(buf, *cursor);
                }
                Some(Modal::Find(st))
            }
            KeyCode::Delete => {
                if let Some((buf, cursor)) = st.buffer_mut() {
                    remove_at(buf, *cursor);
                }
                Some(Modal::Find(st))
            }
            KeyCode::Char('y') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some((buf, cursor)) = st.buffer_mut() {
                    buf.clear();
                    *cursor = 0;
                }
                Some(Modal::Find(st))
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some((buf, cursor)) = st.buffer_mut() {
                    *cursor = insert_at(buf, *cursor, c);
                }
                Some(Modal::Find(st))
            }
            _ => Some(Modal::Find(st)),
        }
    }

    /// 찾기 결과 목록 — Enter 로 그 파일이 있는 폴더로 가서 고른다.
    fn key_find_results(
        &mut self,
        mut st: crate::find::FindResultsState,
        key: KeyEvent,
    ) -> Option<Modal> {
        let h = self.hits.list_height.max(1) as usize;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                st.stop();
                None
            }
            KeyCode::Up => {
                st.sel = st.sel.saturating_sub(1);
                Some(Modal::FindResults(st))
            }
            KeyCode::Down => {
                if st.sel + 1 < st.hits.len() {
                    st.sel += 1;
                }
                Some(Modal::FindResults(st))
            }
            KeyCode::PageUp => {
                st.sel = st.sel.saturating_sub(h);
                Some(Modal::FindResults(st))
            }
            KeyCode::PageDown => {
                st.sel = (st.sel + h).min(st.hits.len().saturating_sub(1));
                Some(Modal::FindResults(st))
            }
            KeyCode::Home => {
                st.sel = 0;
                Some(Modal::FindResults(st))
            }
            KeyCode::End => {
                st.sel = st.hits.len().saturating_sub(1);
                Some(Modal::FindResults(st))
            }
            KeyCode::Enter => {
                let Some(hit) = st.hits.get(st.sel).cloned() else {
                    return Some(Modal::FindResults(st));
                };
                st.stop();
                let parent = hit.path.parent().map(Path::to_path_buf);
                let name = hit
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if let Some(parent) = parent {
                    self.chdir(parent);
                    self.select_name(&name);
                }
                None
            }
            _ => Some(Modal::FindResults(st)),
        }
    }

    /// 최근 수정된 파일 — 기간 고르기. Enter 시작, Space 빌드 폴더 건너뛰기, Esc 취소. (27-01-01)
    fn key_modified_ask(
        &mut self,
        mut st: crate::modified::ModifiedAsk,
        key: KeyEvent,
    ) -> Option<Modal> {
        let last = crate::modified::PERIODS.len() - 1;
        match key.code {
            KeyCode::Esc => return None,
            KeyCode::Enter => {
                self.start_find_modified(&st);
                return None;
            }
            KeyCode::Up | KeyCode::BackTab => st.sel = st.sel.checked_sub(1).unwrap_or(last),
            KeyCode::Down | KeyCode::Tab => st.sel = if st.sel >= last { 0 } else { st.sel + 1 },
            KeyCode::Home => st.sel = 0,
            KeyCode::End => st.sel = last,
            KeyCode::Char(' ') if !st.git => st.skip_build = !st.skip_build,
            KeyCode::Char('g' | 'G') => st.git = !st.git && st.git_ready.is_ok(),
            _ => {}
        }
        Some(Modal::ModifiedAsk(st))
    }

    /// 최근 수정된 파일 목록 — Enter 로 내용을 보고, 뷰어의 Esc 로 이 목록에 돌아온다. (27-01-01)
    fn key_modified_results(
        &mut self,
        mut st: crate::modified::ModifiedState,
        key: KeyEvent,
    ) -> Option<Modal> {
        let page = self.hits.list_height.max(1) as isize;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                st.stop();
                return None;
            }
            KeyCode::Up => st.move_sel(-1),
            KeyCode::Down => st.move_sel(1),
            KeyCode::PageUp => st.move_sel(-page),
            KeyCode::PageDown => st.move_sel(page),
            KeyCode::Home => st.move_sel(isize::MIN),
            KeyCode::End => st.move_sel(isize::MAX),
            KeyCode::Enter if st.ask.git => {
                self.open_git_diff(st);
                return None;
            }
            KeyCode::Enter => {
                let Some(path) = st.selected_path() else {
                    return Some(Modal::ModifiedResults(st));
                };
                match ViewState::from_file(&path) {
                    Ok(view) => {
                        self.modified_back = Some(Box::new(st));
                        self.modal = Modal::View(view);
                    }
                    Err(e) => {
                        let back = Modal::ModifiedResults(st);
                        self.open_message_over("Cannot view", &e.to_string(), back);
                    }
                }
                return None;
            }
            _ => {}
        }
        Some(Modal::ModifiedResults(st))
    }

    /// 찾기 기록 목록 — Enter 로 그 조건을 다시 실행한다.
    fn key_find_history(
        &mut self,
        mut st: crate::app::FindHistoryState,
        key: KeyEvent,
    ) -> Option<Modal> {
        let len = st.entries.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => None,
            KeyCode::Up => {
                st.sel = st.sel.saturating_sub(1);
                Some(Modal::FindHistory(st))
            }
            KeyCode::Down => {
                if st.sel + 1 < len {
                    st.sel += 1;
                }
                Some(Modal::FindHistory(st))
            }
            KeyCode::Home => {
                st.sel = 0;
                Some(Modal::FindHistory(st))
            }
            KeyCode::End => {
                st.sel = len.saturating_sub(1);
                Some(Modal::FindHistory(st))
            }
            KeyCode::Enter => {
                let Some(entry) = st.entries.get(st.sel).cloned() else {
                    return None;
                };
                let content = !entry.text.is_empty();
                self.start_find_with(entry.pattern, entry.text, content, entry.root);
                None
            }
            _ => Some(Modal::FindHistory(st)),
        }
    }

    fn key_help(&mut self, mut st: HelpState, key: KeyEvent) -> Option<Modal> {
        let h = self.hits.list_height.max(1) as usize;
        let max_top = crate::ui_dialogs::help_line_count().saturating_sub(h);
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Down => {
                st.top = (st.top + 1).min(max_top);
                Some(Modal::Help(st))
            }
            KeyCode::Up => {
                st.top = st.top.saturating_sub(1);
                Some(Modal::Help(st))
            }
            KeyCode::PageDown => {
                st.top = (st.top + h).min(max_top);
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
            // 아래에 복귀할 화면(트리 등)이 있으면 그리로, 없으면 닫는다.
            KeyCode::Esc | KeyCode::Enter => {
                self.restore_return_modal();
                None
            }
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
        // 원격 다중 삭제가 도는 동안은 키보드와 같은 규칙으로 마우스도 막는다 —
        // 명령 표시줄 클릭·휠·더블클릭 모두.
        if self.remote_deleting() {
            return;
        }
        if self.task.is_some() {
            return;
        }
        if self.wheel_view(ev) || self.click_view_tree(ev) {
            return;
        }
        if !matches!(self.modal, Modal::None) {
            if ev.kind == MouseEventKind::Down(MouseButton::Right) {
                self.cancel_modal();
                return;
            }
            if let Modal::ModifiedResults(st) = &mut self.modal {
                match ev.kind {
                    MouseEventKind::ScrollDown => st.move_sel(WHEEL_LINES as isize),
                    MouseEventKind::ScrollUp => st.move_sel(-WHEEL_LINES as isize),
                    _ => {}
                }
                return;
            }
            // 메시지 창(About 등)의 링크 줄은 클릭해서 연다.
            if ev.kind == MouseEventKind::Down(MouseButton::Left)
                && matches!(self.modal, Modal::Message(_))
            {
                let hit = self
                    .hits
                    .message_links
                    .iter()
                    .find(|(rect, _)| contains(*rect, ev.column, ev.row))
                    .map(|(_, url)| url.clone());
                if let Some(url) = hit {
                    // 창은 그대로 두고 링크만 연다.
                    self.open_link(&url);
                }
            }
            // 비교 화면 가운데 복사 화살표 클릭 — 폴더 비교는 그 항목을, 파일 비교는 그 줄을
            // 복사한다(커서도 그 줄로 옮긴다).
            if ev.kind == MouseEventKind::Down(MouseButton::Left)
                && matches!(self.modal, Modal::Compare(_) | Modal::FileDiff(_))
            {
                self.click_copy_arrow(ev.column, ev.row);
            }
            return;
        }
        match ev.kind {
            MouseEventKind::ScrollDown => self.move_sel(WHEEL_LINES),
            MouseEventKind::ScrollUp => self.move_sel(-WHEEL_LINES),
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

    /// 휠이면 뷰어를 스크롤한다. 뷰어가 처리했으면 true. 2026-12-22
    /// 창 영역 뷰어는 포커스와 상관없이 마우스가 올라간 쪽이 움직인다.
    fn wheel_view(&mut self, ev: MouseEvent) -> bool {
        let delta = match ev.kind {
            MouseEventKind::ScrollDown => WHEEL_LINES,
            MouseEventKind::ScrollUp => -WHEEL_LINES,
            _ => return false,
        };
        if let Modal::View(st) = &mut self.modal {
            st.scroll(delta, self.hits.list_height.max(1) as usize);
            return true;
        }
        if !matches!(self.modal, Modal::None) {
            return false;
        }
        let Some(net) = self.net.as_mut() else {
            return false;
        };
        if let Some(st) = net.view.as_mut() {
            if contains(self.hits.view_net, ev.column, ev.row) {
                st.scroll(delta, self.hits.view_h_net.max(1) as usize);
                return true;
            }
        }
        if let Some(st) = self.local_view.as_mut() {
            if contains(self.hits.view_local, ev.column, ev.row) {
                st.scroll(delta, self.hits.view_h_local.max(1) as usize);
            }
            // 로컬 목록은 뷰어에 가려져 있으므로 다른 곳의 휠로도 움직이지 않는다.
            return true;
        }
        false
    }

    /// 왼쪽 클릭이 JSON 트리의 항목이면 그 항목을 열거나 닫고 true. (2026-12-23)
    /// 창 영역 뷰어면 키보드 포커스도 누른 창으로 옮긴다.
    fn click_view_tree(&mut self, ev: MouseEvent) -> bool {
        if ev.kind != MouseEventKind::Down(MouseButton::Left) {
            return false;
        }
        let click = |st: &mut ViewState| {
            let (x, y) = st.origin;
            let area = Rect::new(x, y, st.width as u16, st.height as u16);
            let hit = st.tree_cursor().is_some() && contains(area, ev.column, ev.row);
            if hit {
                st.click_tree((ev.row - y) as usize);
            }
            hit
        };
        match &mut self.modal {
            Modal::View(st) => return click(st),
            Modal::None => {}
            _ => return false,
        }
        let Some(net) = self.net.as_mut() else {
            return false;
        };
        if net.view.as_mut().is_some_and(click) {
            self.net_focus = true;
            return true;
        }
        if self.local_view.as_mut().is_some_and(click) {
            self.net_focus = false;
            return true;
        }
        false
    }

    /// 비교 화면 가운데 복사 화살표 클릭 — 그 줄로 커서를 옮기고 복사한다.
    fn click_copy_arrow(&mut self, column: u16, row: u16) {
        let Some(hit) = self
            .hits
            .copy_arrows
            .iter()
            .find(|(rect, _)| contains(*rect, column, row))
            .map(|(_, h)| *h)
        else {
            return;
        };
        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Compare(mut st) => {
                st.set_sel(hit.row);
                let dir = if hit.to_right {
                    crate::remote_flow::CompareCopyDir::Right
                } else {
                    crate::remote_flow::CompareCopyDir::Left
                };
                // 표시한 줄의 화살표면 표시한 항목 전부, 아니면 누른 줄만 복사한다.
                let on_mark = st
                    .visible_rows()
                    .get(st.sel)
                    .is_some_and(|v| st.marked.contains(&st.result.rows[v.row].rel));
                if !self.compare_copy_selected(&st, dir, on_mark) {
                    self.modal = Modal::Compare(st);
                }
            }
            Modal::FileDiff(mut st) => {
                let h = self.hits.diff_h.max(1) as usize;
                st.set_sel(hit.row, h);
                if st.copy_row(hit.to_right, h) {
                    self.status = if hit.to_right {
                        "Copied line to the right".to_string()
                    } else {
                        "Copied line to the left".to_string()
                    };
                }
                self.modal = Modal::FileDiff(st);
            }
            other => self.modal = other,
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
                self.restore_conflict_back();
            }
            Modal::Compare(_) => {
                self.cancel_compare_job();
                self.status.clear();
            }
            Modal::Comparing => {
                self.cancel_compare_job();
                self.status = "Compare cancelled".to_string();
            }
            Modal::Input(st) => {
                if st.kind == InputKind::Filter {
                    self.filter = None;
                    self.rebuild_view();
                }
                self.restore_return_modal();
            }
            // 파일 비교 저장 확인 — 키보드 Esc/n 과 같이 "저장하지 않음"으로 답하고 다음 쪽을
            // 묻거나(수정된 비교 상태 보존) 닫는다. 일반 확인창만 아래 화면을 되살린다.
            Modal::Confirm(st) => {
                if let crate::app::ConfirmAction::DiffSave { side } = st.action {
                    self.diff_save_answer(side, false);
                } else {
                    if matches!(st.action, crate::app::ConfirmAction::CompareCopy) {
                        self.compare_copy = None;
                    }
                    self.restore_return_modal();
                }
            }
            Modal::Settings(_) => self.close_settings(),
            Modal::ModifiedResults(st) => st.stop(),
            Modal::View(_) => {
                self.restore_modified();
            }
            // 바뀐 파일 목록에서 연 비교는 Esc 와 같이 저장할지 묻고 목록으로 돌아간다.
            Modal::FileDiff(st) if self.modified_back.is_some() => self.begin_diff_save(st),
            // 메시지 창을 마우스 오른쪽으로 닫아도 Esc 와 같이 아래 화면으로 돌아간다.
            Modal::Message(_) => self.restore_return_modal(),
            _ => {}
        }
    }

    fn mouse_hit_key(&mut self, hit: KeyHit) {
        match hit {
            KeyHit::Plain(n) => self.run_hotkey(HotkeyKind::Plain, n),
            KeyHit::Shift(n) => self.run_hotkey(HotkeyKind::Shift, n),
            KeyHit::Ctrl(n) => self.run_hotkey(HotkeyKind::Ctrl, n),
            KeyHit::Settings => self.open_settings(),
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
            ActionHit::Compress => self.begin_zip_create(),
            ActionHit::Hidden => self.toggle_hidden(),
            ActionHit::Filter => self.open_input(InputKind::Filter, "Filter (ESC to cancel)", ""),
            ActionHit::Columns => {
                let n = if self.cfg.columns >= 4 {
                    2
                } else {
                    self.cfg.columns + 1
                };
                self.set_columns(n);
            }
            ActionHit::Menu => self.open_menu(),
            ActionHit::Mcd => self.open_mcd(),
            ActionHit::Qcd => self.open_qcd(),
            ActionHit::Compare => self.start_compare(),
        }
    }
}

/// 휠 한 칸에 움직이는 줄 수(목록과 뷰어 공통).
const WHEEL_LINES: i32 = 3;

fn contains(rect: ratatui::layout::Rect, x: u16, y: u16) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    /// kitty 플래그 8 에서 Shift+8 은 Char('8')+SHIFT 로 온다 — 기호로 되살려야 한다.
    #[test]
    fn shift_symbols_from_the_kitty_protocol_are_restored() {
        let shifted = |c: char| {
            normalize_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT), true).code
        };
        assert_eq!(shifted('8'), KeyCode::Char('*'));
        assert_eq!(shifted('/'), KeyCode::Char('?'));
        assert_eq!(shifted(';'), KeyCode::Char(':'));
        assert_eq!(shifted('-'), KeyCode::Char('_'));
        assert_eq!(shifted('a'), KeyCode::Char('A'), "대문자도 되살린다");
        // Ctrl/Alt 조합은 건드리지 않는다.
        let combo = normalize_key(
            KeyEvent::new(
                KeyCode::Char('f'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
            true,
        );
        assert_eq!(combo.code, KeyCode::Char('f'));
        // Shift 가 없으면 그대로.
        assert_eq!(normalize_key(mk('8'), true).code, KeyCode::Char('8'));
        // 글자 입력 창이 아니면(목록 탐색) 되살리지 않는다.
        assert_eq!(
            normalize_key(
                KeyEvent::new(KeyCode::Char('8'), KeyModifiers::SHIFT),
                false
            )
            .code,
            KeyCode::Char('8'),
            "탐색 중에는 기호를 지어내지 않는다"
        );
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
        assert_eq!(
            kitty_key_code(KeyCode::Char('\u{e040}')),
            KeyCode::Char('\u{e040}')
        );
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
        let normalized = normalize_key(repeat, false);
        assert_eq!(normalized.code, KeyCode::Down);
        assert_eq!(normalized.kind, KeyEventKind::Repeat);
        assert!(accepts_repeat(normalized.code));
    }
}

/// 뷰어 키 하나의 결과 — 모달 뷰어와 창 영역 뷰어가 같은 규칙을 쓴다.
enum ViewKeyResult {
    /// 뷰어를 연 채로 둔다.
    Stay,
    /// 뷰어를 닫는다.
    Close,
    /// 검색어 입력창을 연다(처음 채울 글자).
    Search(String),
    /// 뷰어를 연 채로 상태줄에 한 줄 알린다(찾는 결과 없음 등).
    Notice(String),
}

/// 뷰어 공통 키 처리 — 스크롤·검색·닫기.
fn view_key_action(st: &mut ViewState, key: KeyEvent, h: usize) -> ViewKeyResult {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    // JSON 트리에서는 화살표가 커서를 옮기고 항목을 열고 닫는다.
    if st.tree_key(key, h) {
        return ViewKeyResult::Stay;
    }
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') if !ctrl => ViewKeyResult::Close,
        // Ctrl-F: 검색어 입력창을 띄운다. 이전 검색어를 채워 두어 Enter 로 반복할 수 있게 한다.
        KeyCode::Char('f') if ctrl => ViewKeyResult::Search(st.query.clone()),
        // F3: 다음 결과, Shift-F3 / F4: 이전 결과. 검색어가 없으면 먼저 입력창을 연다.
        // 우분투 기본 터미널(VTE)은 Shift-F3 을 CSI 1;2R 로 보내는데 이는 커서 위치
        // 응답과 구분되지 않아 crossterm 이 버린다. 그래서 F4 를 같은 역할로 둔다.
        KeyCode::F(3) | KeyCode::F(4) => {
            if st.query.is_empty() {
                return ViewKeyResult::Search(String::new());
            }
            let forward = key.code == KeyCode::F(3) && !shift;
            if st.find(forward, h) {
                ViewKeyResult::Stay
            } else {
                ViewKeyResult::Notice(st.not_found())
            }
        }
        // F2: 마크다운의 정리 화면이나 JSON 트리와 원문을 오간다.
        KeyCode::F(2) => {
            st.toggle_view(h);
            ViewKeyResult::Stay
        }
        KeyCode::Up => {
            st.scroll(-1, h);
            ViewKeyResult::Stay
        }
        KeyCode::Down => {
            st.scroll(1, h);
            ViewKeyResult::Stay
        }
        KeyCode::PageUp => {
            st.scroll(-(h as i32), h);
            ViewKeyResult::Stay
        }
        KeyCode::PageDown => {
            st.scroll(h as i32, h);
            ViewKeyResult::Stay
        }
        KeyCode::Home => {
            st.goto(false, h);
            ViewKeyResult::Stay
        }
        KeyCode::End => {
            st.goto(true, h);
            ViewKeyResult::Stay
        }
        KeyCode::Left => {
            st.hscroll(-4);
            ViewKeyResult::Stay
        }
        KeyCode::Right => {
            st.hscroll(4);
            ViewKeyResult::Stay
        }
        _ => ViewKeyResult::Stay,
    }
}

/// 보이는 줄 중에서 다음(forward)/이전 **실제로 다른** 줄의 **보이는 줄 위치** — 같은 줄과
/// 시각만 다른 Newer 줄은 건너뛴다(끝에서 돌지 않음). 화면의 `≠` 표시와 같은 기준
/// (`CompareState::is_different`)을 쓰고, 폴더 줄은 그 안에 실제로 다른 항목이 있으면 차이로 본다.
fn next_compare_diff(
    rows: &[crate::ssh::compare::CompareRow],
    visible: &[crate::remote_ui::CompareVisibleRow],
    from: usize,
    forward: bool,
) -> Option<usize> {
    let is_diff = |i: usize| -> bool {
        let row = &rows[visible[i].row];
        if row.state.is_different() {
            return true;
        }
        let is_dir = row.local.as_ref().is_some_and(|e| e.is_dir)
            || row.remote.as_ref().is_some_and(|e| e.is_dir);
        if !is_dir {
            return false;
        }
        let prefix = format!("{}/", row.rel);
        rows.iter()
            .any(|r| r.rel.starts_with(&prefix) && r.state.is_different())
    };
    if forward {
        (from + 1..visible.len()).find(|&i| is_diff(i))
    } else {
        (0..from).rev().find(|&i| is_diff(i))
    }
}

/// 그 줄이 폴더인지(한쪽이라도 폴더면 폴더 줄).
fn selected_row_is_dir(row: Option<&crate::ssh::compare::CompareRow>) -> bool {
    row.is_some_and(|r| {
        r.local.as_ref().is_some_and(|e| e.is_dir) || r.remote.as_ref().is_some_and(|e| e.is_dir)
    })
}

/// 이름 입력 프롬프트의 글자만 바꾼다.
fn prompt_with_text(
    prompt: &crate::remote_ui::RemotePrompt,
    text: String,
) -> crate::remote_ui::RemotePrompt {
    match prompt {
        crate::remote_ui::RemotePrompt::Mkdir { .. } => {
            crate::remote_ui::RemotePrompt::Mkdir { text }
        }
        crate::remote_ui::RemotePrompt::Rename { from, .. } => {
            crate::remote_ui::RemotePrompt::Rename {
                from: from.clone(),
                text,
            }
        }
        crate::remote_ui::RemotePrompt::Go { .. } => crate::remote_ui::RemotePrompt::Go { text },
        crate::remote_ui::RemotePrompt::NewFile { .. } => {
            crate::remote_ui::RemotePrompt::NewFile { text }
        }
    }
}
