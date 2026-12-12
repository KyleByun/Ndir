//! 키 입력 진단 도구. 터미널이 실제로 무엇을 보내는지 화면에 그대로 보여준다.
//!
//! 사용법:
//!   keytest              # crossterm 파싱 결과 (ndir 와 동일 경로)
//!   keytest --raw        # 들어온 바이트를 16진수로 그대로 표시
//!   keytest --flags 11   # 직접 플래그 지정 (기본 11 = disambiguate|events|all-keys)
//!   keytest --no-flags   # 강화 플래그를 켜지 않음
//!   keytest --log PATH   # 이벤트를 PATH 에도 기록
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use crossterm::event::{
    self, DisableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Terminal;

struct Opts {
    raw: bool,
    flags: Option<u8>,
    log: Option<String>,
}

fn build_stamp() -> String {
    let secs: u64 = env!("NDIR_BUILD_EPOCH").parse().unwrap_or(0);
    let dt = chrono::DateTime::<chrono::Local>::from(
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs),
    );
    dt.format("%Y-%m-%d %H:%M:%S").to_string()
}

fn parse_opts() -> Opts {
    let mut o = Opts {
        raw: false,
        flags: Some(11),
        log: None,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--raw" => o.raw = true,
            "--no-flags" => o.flags = None,
            "--flags" => {
                i += 1;
                o.flags = args.get(i).and_then(|v| v.parse().ok());
            }
            "--log" => {
                i += 1;
                o.log = args.get(i).cloned();
            }
            _ => {}
        }
        i += 1;
    }
    o
}

fn flag_names(flags: u8) -> String {
    let mut parts = Vec::new();
    if flags & 1 != 0 {
        parts.push("disambiguate");
    }
    if flags & 2 != 0 {
        parts.push("events");
    }
    if flags & 4 != 0 {
        parts.push("alternates");
    }
    if flags & 8 != 0 {
        parts.push("all-keys");
    }
    if flags & 16 != 0 {
        parts.push("text");
    }
    if parts.is_empty() {
        "none".to_string()
    } else {
        parts.join("+")
    }
}

fn env_lines() -> Vec<String> {
    let mut v = Vec::new();
    for key in [
        "TERM",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "KITTY_WINDOW_ID",
        "GHOSTTY_RESOURCES_DIR",
        "WEZTERM_EXECUTABLE",
        "ALACRITTY_LOG",
        "TMUX",
        "ZELLIJ",
    ] {
        if let Ok(val) = std::env::var(key) {
            v.push(format!("{key}={val}"));
        }
    }
    v
}

/// crossterm 의 지원 확인 경로(ndir 와 동일)로 터미널 지원 여부를 본다.
fn probe_support() -> (bool, String) {
    match crossterm::terminal::supports_keyboard_enhancement() {
        Ok(true) => (true, "kitty protocol detected".to_string()),
        Ok(false) => (false, "device attributes answered, no kitty flags".to_string()),
        Err(e) => (false, format!("no answer ({e})")),
    }
}

fn key_line(ev: &KeyEvent) -> (String, bool) {
    let is_mod = matches!(ev.code, KeyCode::Modifier(_));
    let kind = match ev.kind {
        KeyEventKind::Press => "press",
        KeyEventKind::Release => "release",
        KeyEventKind::Repeat => "repeat",
    };
    let text = format!(
        "{:?} mods={:?} {}",
        ev.code, ev.modifiers, kind
    );
    (text, is_mod)
}

fn main() -> io::Result<()> {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!(
            "keytest {}.{}.{} (build {})",
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
            env!("NDIR_BUILD_NUM"),
            build_stamp()
        );
        return Ok(());
    }
    let opts = parse_opts();
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, DisableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let (supported, probe_msg) = probe_support();
    let mut pushed = false;
    if let Some(flags) = opts.flags {
        let f = KeyboardEnhancementFlags::from_bits_truncate(flags);
        if execute!(
            terminal.backend_mut(),
            PushKeyboardEnhancementFlags(f)
        )
        .is_ok()
        {
            pushed = true;
        }
    }

    let mut log_file = opts.log.as_ref().and_then(|p| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .ok()
    });
    if let Some(f) = log_file.as_mut() {
        let _ = writeln!(
            f,
            "# keytest start raw={} flags={:?} kitty_supported={} probe={}",
            opts.raw, opts.flags, supported, probe_msg
        );
    }

    let mut events: Vec<String> = Vec::new();
    let mut bytes: Vec<String> = Vec::new();
    let mut mod_count = 0u32;
    let mut quit = false;
    let started = Instant::now();

    let mut stdin = io::stdin();
    let mut raw_buf = [0u8; 512];

    while !quit {
        let mod_seen = mod_count;
        terminal.draw(|frame| {
            let area = frame.area();
            let chunks = Layout::vertical([
                Constraint::Length(7),
                Constraint::Min(4),
            ])
            .split(area);
            let header_style = Style::default().fg(Color::LightCyan);
            let mut head = vec![
                Line::from(Span::styled(
                    format!(
                        " keytest  mode={}  pushed_flags={:?} ({})",
                        if opts.raw { "raw-bytes" } else { "crossterm" },
                        opts.flags,
                        opts.flags.map(flag_names).unwrap_or_else(|| "off".to_string())
                    ),
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::LightCyan)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    format!(
                        " build {} | probe:{supported} {probe_msg} | bare modifiers: {}",
                        build_stamp(),
                        if mod_seen > 0 { "YES" } else { "none yet" }
                    ),
                    header_style,
                )),
            ];
            for line in env_lines() {
                head.push(Line::from(Span::styled(format!(" {line}"), header_style)));
            }
            head.push(Line::from(Span::styled(
                format!(
                    " modifier events seen: {mod_count}   elapsed: {}s   [Esc] quit",
                    started.elapsed().as_secs()
                ),
                Style::default().fg(Color::Yellow),
            )));
            frame.render_widget(
                Paragraph::new(head).block(Block::default().borders(Borders::ALL)),
                chunks[0],
            );

            let body = if opts.raw { &bytes } else { &events };
            let title = if opts.raw {
                " raw bytes (hex | ascii) "
            } else {
                " parsed key events "
            };
            let lines: Vec<Line> = body
                .iter()
                .rev()
                .take(chunks[1].height.saturating_sub(2) as usize)
                .map(|l| Line::from(Span::styled(l.clone(), Style::default().fg(Color::White))))
                .collect();
            frame.render_widget(
                Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title)),
                chunks[1],
            );
        })?;

        if opts.raw {
            let ready = {
                let mut set = libc_pollfd {
                    fd: 0,
                    events: 1,
                    revents: 0,
                };
                poll_one(&mut set, 120)
            };
            if ready {
                if let Ok(n) = stdin.read(&mut raw_buf) {
                    if n > 0 {
                        let chunk = &raw_buf[..n];
                        let hex: String = chunk
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        let ascii: String = chunk
                            .iter()
                            .map(|b| {
                                if *b == 0x1b {
                                    '·'
                                } else if b.is_ascii_graphic() || *b == b' ' {
                                    *b as char
                                } else {
                                    '.'
                                }
                            })
                            .collect();
                        let line = format!("{hex:<48} | {ascii}");
                        if let Some(f) = log_file.as_mut() {
                            let _ = writeln!(f, "raw {line}");
                        }
                        bytes.push(line);
                        if bytes.len() > 200 {
                            bytes.remove(0);
                        }
                    }
                }
            }
        } else if event::poll(Duration::from_millis(120))? {
            match event::read()? {
                Event::Key(key) => {
                    let (text, is_mod) = key_line(&key);
                    if is_mod {
                        mod_count += 1;
                    }
                    if let Some(f) = log_file.as_mut() {
                        let _ = writeln!(f, "{text}");
                    }
                    if key.code == KeyCode::Esc && key.modifiers.is_empty() {
                        quit = true;
                    }
                    events.push(text);
                    if events.len() > 200 {
                        events.remove(0);
                    }
                }
                Event::Resize(w, h) => {
                    events.push(format!("Resize({w}x{h})"));
                }
                other => {
                    events.push(format!("{other:?}"));
                }
            }
        }
    }

    if pushed {
        let _ = execute!(terminal.backend_mut(), PopKeyboardEnhancementFlags);
    }
    let _ = disable_raw_mode();
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    Ok(())
}

#[repr(C)]
struct libc_pollfd {
    fd: i32,
    events: i16,
    revents: i16,
}

extern "C" {
    fn poll(fds: *mut libc_pollfd, nfds: u64, timeout: i32) -> i32;
}

fn poll_one(pfd: &mut libc_pollfd, timeout_ms: i32) -> bool {
    let rc = unsafe { poll(pfd as *mut libc_pollfd, 1, timeout_ms) };
    rc > 0
}
