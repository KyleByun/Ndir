mod app;
mod config;
mod fileops;
mod fsutil;
mod input;
mod mcd;
mod settings;
mod snap;
mod task;
mod ui;
mod ui_dialogs;
mod viewer;

use std::io::{self, Stdout};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use app::App;
use config::Config;

type Tui = Terminal<CrosstermBackend<Stdout>>;

/// 현재 터미널에 적용된 키티 키보드 플래그. 0 이면 비활성.
static KEY_FLAGS: AtomicU8 = AtomicU8::new(0);

/// NDIR_KEYLOG=경로 를 지정하면 키 이벤트와 플래그 변화를 파일에 남긴다.
fn keylog(msg: &str) {
    let Ok(path) = std::env::var("NDIR_KEYLOG") else {
        return;
    };
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{msg}");
    }
}

/// 기본 세트. Ctrl/Shift 단독 입력을 받으려면 REPORT_ALL_KEYS 가 반드시 필요하다.
const FLAGS_BASE: u8 =
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES.bits()
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES.bits();
const FLAG_ALL_KEYS: u8 = KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES.bits();

fn init_terminal() -> io::Result<Tui> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    Terminal::new(backend)
}

/// 원하는 플래그 조합으로 터미널 키보드 모드를 맞춘다.
/// 텍스트 입력(IME) 중에는 all-keys 를 끄는 등 상태에 따라 바뀔 수 있다.
fn apply_keyboard_flags(terminal: &mut Tui, flags: u8) {
    if KEY_FLAGS.load(Ordering::Relaxed) == flags {
        return;
    }
    pop_keyboard_flags(terminal.backend_mut());
    if flags != 0 {
        let f = KeyboardEnhancementFlags::from_bits_truncate(flags);
        if execute!(
            terminal.backend_mut(),
            PushKeyboardEnhancementFlags(f)
        )
        .is_ok()
        {
            KEY_FLAGS.store(flags, Ordering::Relaxed);
            keylog(&format!("push flags=0b{flags:04b}"));
        }
    }
}

fn pop_keyboard_flags(out: &mut impl io::Write) {
    if KEY_FLAGS.swap(0, Ordering::Relaxed) != 0 {
        keylog("pop flags");
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
}

/// CSI u 질의가 실패해도 널리 알려진 kitty 호환 터미널이면 지원으로 본다.
fn env_supports_kitty() -> bool {
    let term = std::env::var("TERM").unwrap_or_default().to_lowercase();
    let program = std::env::var("TERM_PROGRAM").unwrap_or_default().to_lowercase();
    if ["kitty", "ghostty", "wezterm", "foot", "alacritty", "rio", "contour"]
        .iter()
        .any(|t| term.contains(t) || program.contains(t))
    {
        return true;
    }
    if ["iterm.app", "warpterminal", "warp"]
        .iter()
        .any(|t| program.contains(t))
    {
        return true;
    }
    // 각 터미널이 남기는 고유 환경변수
    ["KITTY_WINDOW_ID", "WEZTERM_EXECUTABLE", "GHOSTTY_RESOURCES_DIR", "ALACRITTY_LOG"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
}

/// 지금 상태에서 필요한 플래그. 텍스트 입력창에서는 IME 입력을 방해하지 않도록
/// all-keys(플래그 8)를 잠시 뺀다.
fn desired_key_flags(app: &App) -> u8 {
    if !app.keyboard_enhanced {
        return 0;
    }
    let typing = matches!(
        app.modal,
        app::Modal::Input(_) | app::Modal::ChooseDir(_)
    );
    if typing || !app.cfg.bar_modifier_switch {
        FLAGS_BASE
    } else {
        FLAGS_BASE | FLAG_ALL_KEYS
    }
}

fn restore_terminal(terminal: &mut Tui) {
    pop_keyboard_flags(terminal.backend_mut());
    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    );
    let _ = terminal.show_cursor();
}

/// 외부 프로그램 실행을 위해 잠시 터미널을 원래 상태로 돌린다.
/// CSI-u 모드를 켠 채 자식 프로세스를 띄우면 Ctrl 조합이 시퀀스 문자열로 찍히므로
/// 실행 전에 반드시 해제하고 돌아온 뒤 다시 켠다.
fn suspend<F: FnOnce()>(terminal: &mut Tui, f: F) {
    pop_keyboard_flags(terminal.backend_mut());
    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    );
    let _ = terminal.show_cursor();
    f();
    let _ = enable_raw_mode();
    let _ = execute!(terminal.backend_mut(), EnterAlternateScreen, EnableMouseCapture);
    let _ = terminal.clear();
}

/// 표시용 버전: 메이저.마이너(릴리스에서만 증가).패치(빌드마다 증가).
pub fn version_string() -> String {
    format!(
        "{}.{}.{}",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("NDIR_BUILD_NUM")
    )
}

/// 빌드 시각 (build.rs 가 넣는다). 실행 중인 바이너리가 최신인지 확인용.
pub fn build_stamp() -> String {
    let secs: u64 = env!("NDIR_BUILD_EPOCH").parse().unwrap_or(0);
    let dt = chrono::DateTime::<chrono::Local>::from(
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs),
    );
    dt.format("%Y-%m-%d %H:%M:%S").to_string()
}

fn print_help() {
    let msg = format!(
        "ndir {} - Mdir-style terminal file manager

Usage: ndir [directory]

Options:
  -h, --help     this help
  -V, --version  version

Main keys:
  Enter open/run    Space mark    Ctrl-Right/Left columns
  Ctrl-C copy       Ctrl-M move (Ctrl-W fallback)
  Ctrl-R rename     Ctrl-D delete   Ctrl-V view
  F10 NCD           F11 QCD         F12 menu
  Shift-F1 settings / command       ? filter
  Ctrl-X quit",
        env!("CARGO_PKG_VERSION")
    );
    println!("{msg}");
}

fn parse_start_dir() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for a in args {
        if a.starts_with('-') {
            continue;
        }
        let p = PathBuf::from(&a);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("ndir {} (build {})", version_string(), build_stamp());
        return Ok(());
    }
    if let Some(pos) = args.iter().position(|a| a == "--snapshot") {
        return snap::run(&args[pos + 1..]);
    }
    let cfg = Config::load();
    let start = parse_start_dir();
    let mut app = App::new(cfg, start);
    let mut terminal = init_terminal()?;
    if let Ok(true) = crossterm::terminal::supports_keyboard_enhancement() {
        app.keyboard_enhanced = true;
    }
    if !app.keyboard_enhanced && env_supports_kitty() {
        app.keyboard_enhanced = true;
    }
    keylog(&format!(
        "start TERM={:?} TERM_PROGRAM={:?} enhanced={}",
        std::env::var("TERM").unwrap_or_default(),
        std::env::var("TERM_PROGRAM").unwrap_or_default(),
        app.keyboard_enhanced
    ));
    if !app.keyboard_enhanced {
        app.status = "Legacy keyboard: Ctrl-M unavailable (use Ctrl-W), bar switch off".to_string();
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let mut out = io::stdout();
        pop_keyboard_flags(&mut out);
        let _ = execute!(out, LeaveAlternateScreen, DisableMouseCapture);
        default_hook(info);
    }));

    let mut quit = false;
    let mut dirty = true;
    let mut last_sec = 0u64;
    while !quit {
        app.poll_task();
        app.poll_info();
        apply_keyboard_flags(&mut terminal, desired_key_flags(&app));
        if app.run_request.is_some() {
            run_pending(&mut app, &mut terminal);
            dirty = true;
        }
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if now_sec != last_sec {
            last_sec = now_sec;
            dirty = true;
        }
        if app.task.is_some() || app.expire_bar_mod() {
            dirty = true;
        }
        if dirty {
            terminal.draw(|f| ui::draw(&mut app, f))?;
            if app.modal_has_cursor() {
                terminal.show_cursor()?;
            } else {
                terminal.hide_cursor()?;
            }
            dirty = false;
        }
        if event::poll(Duration::from_millis(60))? {
            match event::read()? {
                Event::Key(key) => {
                    keylog(&format!(
                        "key code={:?} mods={:?} kind={:?} bar={:?}",
                        key.code, key.modifiers, key.kind, app.bar_mod
                    ));
                    if app.handle_quit_key(key) {
                        quit = true;
                    } else {
                        app.handle_key(key);
                    }
                }
                Event::Mouse(m) => app.handle_mouse(m),
                        Event::Resize(_, _) => {}
                _ => {}
            }
            dirty = true;
        }
        if app.should_quit {
            quit = true;
        }
    }
    app.save_config();
    restore_terminal(&mut terminal);
    Ok(())
}

fn run_pending(app: &mut App, terminal: &mut Tui) {
    let Some(req) = app.run_request.take() else { return };
    let cwd = app.cwd.clone();
    let cmd = req.cmd.clone();
    if req.capture {
        let mut result = None;
        suspend(terminal, || {
            result = Some(fsutil::capture_shell(&cmd, &cwd));
        });
        if let Some(r) = result {
            let title = format!("Command: {} (exit {})", r.cmd, r.code.unwrap_or(-1));
            app.open_message(&title, &r.output);
        }
        app.refresh();
        return;
    }
    // GUI 런처는 터미널을 넘기지 않는다. 출력이 있으면 팝업으로만 알린다.
    if fsutil::is_gui_launcher(&cmd) {
        let r = fsutil::run_shell_interactive(&cmd, &cwd, true);
        app.refresh();
        if !r.output.is_empty() {
            let title = format!("{} (exit {})", r.cmd, r.code.unwrap_or(-1));
            app.open_message(&title, &r.output);
        }
        return;
    }
    let mut result = None;
    suspend(terminal, || {
        result = Some(fsutil::run_shell_interactive(&cmd, &cwd, false));
    });
    app.refresh();
    if let Some(r) = result {
        if !r.output.is_empty() {
            let title = format!("{} (exit {})", r.cmd, r.code.unwrap_or(-1));
            app.open_message(&title, &r.output);
        }
    }
}

impl App {
    /// 종료 키(Ctrl-X)만 먼저 가로챈다.
    fn handle_quit_key(&mut self, key: event::KeyEvent) -> bool {
        if key.kind != event::KeyEventKind::Press {
            return false;
        }
        if key.code == KeyCode::Char('x') && key.modifiers.contains(event::KeyModifiers::CONTROL) {
            self.save_config();
            return true;
        }
        false
    }

    fn modal_has_cursor(&self) -> bool {
        matches!(
            self.modal,
            app::Modal::Input(_) | app::Modal::ChooseDir(_)
        )
    }
}
