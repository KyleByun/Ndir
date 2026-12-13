use std::io::{self, Write};
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::Terminal;

use crate::app::App;
use crate::config::Config;

fn parse_key(spec: &str) -> Option<KeyEvent> {
    // S-, C-, A- 접두는 순서와 개수를 가리지 않는다(예: S-C-r = Ctrl+Shift+R).
    let mut mods = KeyModifiers::NONE;
    let mut name = spec;
    loop {
        if let Some(rest) = name.strip_prefix("S-") {
            mods |= KeyModifiers::SHIFT;
            name = rest;
        } else if let Some(rest) = name.strip_prefix("C-") {
            mods |= KeyModifiers::CONTROL;
            name = rest;
        } else if let Some(rest) = name.strip_prefix("A-") {
            mods |= KeyModifiers::ALT;
            name = rest;
        } else {
            break;
        }
    }
    let code = match name {
        "ModShift" => {
            return Some(KeyEvent::new(
                KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftShift),
                KeyModifiers::SHIFT,
            ))
        }
        "ModCtrl" => {
            return Some(KeyEvent::new(
                KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftControl),
                KeyModifiers::CONTROL,
            ))
        }
        "ModAlt" => {
            return Some(KeyEvent::new(
                KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftAlt),
                KeyModifiers::ALT,
            ))
        }
        "Enter" => KeyCode::Enter,
        "Esc" | "Escape" => KeyCode::Esc,
        "Tab" => KeyCode::Tab,
        "Up" => KeyCode::Up,
        "Down" => KeyCode::Down,
        "Left" => KeyCode::Left,
        "Right" => KeyCode::Right,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PgUp" => KeyCode::PageUp,
        "PgDn" => KeyCode::PageDown,
        "Space" => KeyCode::Char(' '),
        "BS" => KeyCode::Backspace,
        "Del" => KeyCode::Delete,
        "Ins" => KeyCode::Insert,
        n if n.starts_with('F') && n.len() > 1 => {
            let num: u8 = n[1..].parse().ok()?;
            KeyCode::F(num)
        }
        n if n.chars().count() == 1 => KeyCode::Char(n.chars().next()?),
        _ => return None,
    };
    Some(KeyEvent::new(code, mods))
}

fn color_debug(c: ratatui::style::Color) -> String {
    format!("{c:?}")
}

/// 테스트 백엔드로 화면을 그려 JSON 셀 덤프를 만든다.
pub fn run(args: &[String]) -> io::Result<()> {
    let mut spec = None;
    let mut dir: Option<PathBuf> = None;
    let mut keys: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" => {
                i += 1;
                dir = args.get(i).map(PathBuf::from);
            }
            "--keys" => {
                i += 1;
                if let Some(list) = args.get(i) {
                    keys = list.split(',').map(|s| s.to_string()).collect();
                }
            }
            other => spec = Some(other.to_string()),
        }
        i += 1;
    }
    let Some(spec) = spec else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "snapshot spec (WxH:out.json) missing",
        ));
    };
    let (size, out) = spec
        .split_once(':')
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "use WxH:out.json"))?;
    let (w, h) = size
        .split_once('x')
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "use WxH"))?;
    let w: u16 = w.parse().unwrap_or(100);
    let h: u16 = h.parse().unwrap_or(30);

    let mut app = App::new(Config::load(), dir);
    // 스냅샷은 최신 터미널(키티 프로토콜 지원)을 가정한다.
    app.keyboard_enhanced = true;
    // 실제 레이아웃과 같아지도록 칸 수/목록 크기를 계산한다(하드코딩 금지).
    app.hits.list_height = h.saturating_sub(4);
    app.hits.col_w = w / app.cols() as u16;
    for k in &keys {
        if let Some(ev) = parse_key(k) {
            app.handle_key(ev);
        }
    }
    let backend = TestBackend::new(w, h);
    let mut terminal = Terminal::new(backend)?;
    terminal.draw(|f| crate::ui::draw(&mut app, f))?;
    let buffer = terminal.backend().buffer();
    let mut cells = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let cell = &buffer[(x, y)];
            cells.push(serde_json::json!({
                "x": x,
                "y": y,
                "s": cell.symbol(),
                "fg": color_debug(cell.fg),
                "bg": color_debug(cell.bg),
                "b": cell.modifier.contains(ratatui::style::Modifier::BOLD),
                "r": cell.modifier.contains(ratatui::style::Modifier::REVERSED),
            }));
        }
    }
    let doc = serde_json::json!({"w": w, "h": h, "cells": cells});
    let mut f = std::fs::File::create(out)?;
    f.write_all(serde_json::to_string(&doc).unwrap_or_default().as_bytes())?;
    Ok(())
}

