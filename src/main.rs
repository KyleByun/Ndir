mod app;
mod config;
mod diff;
mod diff_color;
mod fileops;
mod find;
mod fsutil;
mod git;
mod input;
mod json_view;
mod markdown;
mod mcd;
mod modified;
mod remote_flow;
mod remote_ui;
mod secret;
mod servers;
mod settings;
mod size_index;
mod snap;
mod ssh;
mod syntax;
mod syntax_langs;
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
    PushKeyboardEnhancementFlags,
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
const FLAGS_BASE: u8 = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES.bits()
    | KeyboardEnhancementFlags::REPORT_EVENT_TYPES.bits();
const FLAG_ALL_KEYS: u8 = KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES.bits();

fn init_terminal() -> io::Result<Tui> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    Terminal::new(backend)
}

/// 키티 키보드 플래그 스택을 통째로 비우는 시퀀스(`CSI < n u`, n 이 스택보다 크면 초기화).
///
/// pop 한 번은 우리가 누른 한 겹만 뺀다. 강제 종료(SIGKILL)된 예전 실행이나 다른
/// 프로그램이 남긴 플래그가 스택에 있으면 그 밑의 플래그가 되살아나 자식 프로그램
/// (nano 등)이 `CSI 120;5u` 같은 조합키 문자열을 그대로 받는다(화면에 `0;5u` 찍힘).
/// 그래서 쌓기·풀기 모두 스택 전체를 비우고 우리 것만 새로 얹는다.
const KEYBOARD_RESET: &[u8] = b"\x1b[<1000u";

fn reset_keyboard_flags(out: &mut impl io::Write) {
    let _ = out.write_all(KEYBOARD_RESET);
    let _ = out.flush();
}

/// 원하는 플래그 조합으로 터미널 키보드 모드를 맞춘다.
/// 텍스트 입력(IME) 중에는 all-keys 를 끄는 등 상태에 따라 바뀔 수 있다.
fn apply_keyboard_flags(terminal: &mut Tui, flags: u8) {
    if KEY_FLAGS.load(Ordering::Relaxed) == flags {
        return;
    }
    reset_keyboard_flags(terminal.backend_mut());
    KEY_FLAGS.store(0, Ordering::Relaxed);
    if flags != 0 {
        let f = KeyboardEnhancementFlags::from_bits_truncate(flags);
        if execute!(terminal.backend_mut(), PushKeyboardEnhancementFlags(f)).is_ok() {
            KEY_FLAGS.store(flags, Ordering::Relaxed);
            keylog(&format!("push flags=0b{flags:04b}"));
        }
    }
}

/// 우리가 누른 키보드 플래그를 모두 풀고 스택을 비운다(자식 프로그램 실행·종료·패닉).
fn pop_keyboard_flags(out: &mut impl io::Write) {
    if KEY_FLAGS.swap(0, Ordering::Relaxed) != 0 {
        keylog("pop flags");
    }
    reset_keyboard_flags(out);
}

/// 콘솔 키보드 이벤트(crossterm)는 modifier 단독 누름을 보내지 않으므로
/// Windows 에서는 OS 에 지금 눌려 있는 modifier 상태를 직접 묻는다.
/// 다른 창이 활성화돼 있으면 이 콘솔이 포커스를 받고 있을 때만 반영한다.
#[cfg(windows)]
mod win_mod {
    use crate::app::BarMod;
    use std::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(v_key: i32) -> i16;
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleWindow() -> *mut c_void;
    }

    const VK_SHIFT: i32 = 0x10;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12;
    /// GetWindow 명령 — 소유자 창(`GW_OWNER`).
    const GW_OWNER: u32 = 4;

    /// 지금 이 콘솔 창이 포그라운드인지 — 다른 앱에 포커스가 있으면 전역 키 상태를 쓰지 않는다.
    fn console_focused() -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return false;
            }
            let console = GetConsoleWindow();
            if console.is_null() {
                return false;
            }
            if fg == console {
                return true;
            }
            // Windows Terminal 같은 conpty 호스트: 숨은 의사 콘솔 창의 소유자 창이
            // 이 콘솔을 담은 터미널 창이다. 그 창이 앞에 있으면 포커스 상태다.
            let owner = GetWindow(console, GW_OWNER);
            !owner.is_null() && fg == owner
        }
    }

    fn down(vk: i32) -> bool {
        unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
    }

    pub fn held_modifier() -> BarMod {
        // 포커스가 없으면 OS 전역 키 상태를 반영하지 않는다.
        if !console_focused() {
            return BarMod::Plain;
        }
        if down(VK_CONTROL) {
            BarMod::Ctrl
        } else if down(VK_SHIFT) {
            BarMod::Shift
        } else if down(VK_MENU) {
            BarMod::Alt
        } else {
            BarMod::Plain
        }
    }
}

/// 폴링한 modifier 상태가 바뀌었으면 바를 다시 그리게 true.
#[cfg(windows)]
fn poll_modifier_bar(app: &mut App) -> bool {
    if !app.cfg.bar_modifier_switch {
        return false;
    }
    let held = win_mod::held_modifier();
    if held == app.bar_mod {
        return false;
    }
    app.bar_mod = held;
    if held != crate::app::BarMod::Plain {
        app.saw_modifier_event = true;
    }
    true
}

/// CSI u 질의가 실패해도 널리 알려진 kitty 호환 터미널이면 지원으로 본다.
fn env_supports_kitty() -> bool {
    let term = std::env::var("TERM").unwrap_or_default().to_lowercase();
    let program = std::env::var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_lowercase();
    if [
        "kitty",
        "ghostty",
        "wezterm",
        "foot",
        "alacritty",
        "rio",
        "contour",
    ]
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
    [
        "KITTY_WINDOW_ID",
        "WEZTERM_EXECUTABLE",
        "GHOSTTY_RESOURCES_DIR",
        "ALACRITTY_LOG",
    ]
    .iter()
    .any(|k| std::env::var_os(k).is_some())
}

/// 지금 상태에서 필요한 플래그. 텍스트 입력창에서는 IME 입력을 방해하지 않도록
/// all-keys(플래그 8)를 잠시 뺀다.
fn desired_key_flags(app: &App) -> u8 {
    if !app.keyboard_enhanced {
        return 0;
    }
    if app.is_text_entry() || !app.cfg.bar_modifier_switch {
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
    let _ = execute!(
        terminal.backend_mut(),
        EnterAlternateScreen,
        EnableMouseCapture
    );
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

/// 설치 후보. `create` 는 없으면 만들어도 되는 디렉토리인지 여부.
struct Candidate {
    path: PathBuf,
    create: bool,
}

fn install_candidates() -> Vec<Candidate> {
    let mut v: Vec<Candidate> = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = dirs::data_local_dir() {
            // Windows 10/11 은 사용자 PATH 에 이 폴더가 기본 포함되어 있다.
            v.push(Candidate {
                path: local.join("Microsoft").join("WindowsApps"),
                create: false,
            });
            v.push(Candidate {
                path: local.join("ndir").join("bin"),
                create: true,
            });
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = dirs::home_dir() {
            v.push(Candidate {
                path: home.join(".local").join("bin"),
                create: true,
            });
        }
        // 이미 PATH 에 있는 시스템 위치도 후보로 둔다(쓰기 가능할 때만 사용).
        #[cfg(target_os = "macos")]
        v.push(Candidate {
            path: PathBuf::from("/opt/homebrew/bin"),
            create: false,
        });
        #[cfg(unix)]
        v.push(Candidate {
            path: PathBuf::from("/usr/local/bin"),
            create: false,
        });
    }
    v
}

/// 디렉토리에 파일을 만들 수 있는지 실제로 시험한다.
fn dir_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(".ndir-write-test");
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 설치 위치 선택 순서
/// 1) `NDIR_BIN_DIR`
/// 2) 이미 PATH 에 있고 쓰기 가능한 후보 → 설치 즉시 `ndir` 로 실행된다
/// 3) 존재하고 쓰기 가능한 후보
/// 4) 만들 수 있는 기본 위치(사용자가 PATH 를 추가해야 함)
fn install_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NDIR_BIN_DIR") {
        return PathBuf::from(dir);
    }
    let cands = install_candidates();
    for c in &cands {
        if !c.create && dir_on_path(&c.path) && dir_writable(&c.path) {
            return c.path.clone();
        }
    }
    for c in &cands {
        if c.create && dir_on_path(&c.path) {
            return c.path.clone();
        }
    }
    for c in &cands {
        if !c.create && c.path.is_dir() && dir_writable(&c.path) {
            return c.path.clone();
        }
    }
    cands
        .into_iter()
        .find(|c| c.create)
        .map(|c| c.path)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(unix)]
fn make_executable(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_path: &std::path::Path) -> io::Result<()> {
    Ok(())
}

/// 경로 비교용 정규화. Windows 는 대소문자·구분자·끝 슬래시를 무시한다.
fn path_key(p: &std::path::Path) -> String {
    let s = p.to_string_lossy().to_string();
    if cfg!(windows) {
        // Windows 는 `/` 와 `\` 를 모두 받고 대소문자를 구분하지 않는다.
        // 비교용 키는 시스템 구분자(`\`)로 통일하고 소문자로 맞춘다.
        let mut s = s.replace('/', "\\");
        while s.len() > 3 && s.ends_with('\\') {
            s.pop();
        }
        s.to_lowercase()
    } else {
        let s = s.trim_end_matches('/');
        if s.is_empty() {
            "/".to_string()
        } else {
            s.to_string()
        }
    }
}

fn dir_on_path(dir: &std::path::Path) -> bool {
    let key = path_key(dir);
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|e| path_key(&e) == key))
        .unwrap_or(false)
}

fn copy_binary(from: &std::path::Path, to: &std::path::Path) -> io::Result<()> {
    match std::fs::copy(from, to) {
        Ok(_) => {
            make_executable(to)?;
            println!("installed {} -> {}", from.display(), to.display());
            Ok(())
        }
        // 실행 중인 파일은 덮어쓸 수 없다(ETXTBSY). 유닉스에서는 임시 파일에 쓴 뒤
        // rename 으로 교체하면 실행 중이어도 안전하게 갱신된다.
        Err(first) if cfg!(unix) => {
            let tmp = to.with_file_name(format!(
                ".{}.new",
                to.file_name().unwrap_or_default().to_string_lossy()
            ));
            let fallback = std::fs::copy(from, &tmp)
                .and_then(|_| make_executable(&tmp))
                .and_then(|_| std::fs::rename(&tmp, to));
            match fallback {
                Ok(()) => {
                    println!("updated {} -> {}", from.display(), to.display());
                    println!("(the running instance keeps the old binary until you restart it)");
                    Ok(())
                }
                Err(_) => {
                    let _ = std::fs::remove_file(&tmp);
                    eprintln!("could not install {}: {first}", to.display());
                    Err(first)
                }
            }
        }
        Err(e) => {
            eprintln!("could not install {}: {e}", to.display());
            if cfg!(windows) {
                eprintln!(
                    "(if ndir is running from that folder, close it and run --install again)"
                );
            }
            Err(e)
        }
    }
}

/// 지금 실행 중인 바이너리를 PATH 디렉토리에 복사해 아무 데서나 실행되게 한다.
fn install_binaries() -> io::Result<()> {
    let dir = install_dir();
    std::fs::create_dir_all(&dir)?;
    let exe = std::env::current_exe()?;
    let exe_name = if cfg!(windows) { "ndir.exe" } else { "ndir" };
    let target = dir.join(exe_name);

    if same_file(&exe, &target) {
        println!("already installed at {}", target.display());
    } else {
        copy_binary(&exe, &target)?;
    }

    println!();
    if dir_on_path(&dir) {
        println!(
            "{} is on PATH - type `ndir` from any shell (new terminals pick it up).",
            dir.display()
        );
    } else {
        println!(
            "{} is not on PATH yet. Add it, then reopen the terminal:",
            dir.display()
        );
        #[cfg(windows)]
        {
            println!("  PowerShell (user PATH, no admin needed):");
            println!(
                "    [Environment]::SetEnvironmentVariable('Path', '{};' + [Environment]::GetEnvironmentVariable('Path','User'), 'User')",
                dir.display()
            );
            println!("  or use Settings > System > About > Advanced system settings > Environment Variables.");
        }
        #[cfg(not(windows))]
        {
            println!("  export PATH=\"{}:$PATH\"", dir.display());
            println!("(put that line in ~/.bashrc or ~/.zshrc)");
        }
    }
    Ok(())
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn print_help() {
    #[cfg(target_os = "macos")]
    const NAV_KEYS: &str = "  F10 NCD   C-Q QCD   C-O menu   Shift-D drives\n  Ctrl-L network servers (Alt-N)   Ctrl-P compare (Alt-P)\n  Ctrl-H find history (Alt-F)   Alt-M find modified files\n  Shift-F1 settings / command\n  Ctrl-X quit  ? filter";
    #[cfg(not(target_os = "macos"))]
    const NAV_KEYS: &str = "  F10 NCD   F11 QCD   F12 menu   Shift-D drives\n  Alt-N network servers   Alt-P compare\n  Alt-F find history   Alt-M find modified files\n  Ctrl-O menu         Shift-F1 settings / command\n  Ctrl-X quit         ? filter";
    let msg = format!(
        "ndir {} - Mdir-style terminal file manager

Usage: ndir [directory]

Options:
  -h, --help      this help
  -V, --version   version
      --install   copy ndir into ~/.local/bin so it runs anywhere
                  (override the target with NDIR_BIN_DIR=/some/dir)

Main keys:
  Enter open/run    Space mark    Ctrl-Right/Left columns
  Tab   toggle folder   Shift-F select folder (NCD pick)
  F2 view (fixed)   Ctrl-V view   Ctrl-F find files below (Esc menu)
  Shift-N/E/S/T sort   Shift-Z/A/G/L shows   Shift-- reverse   Alt-R refresh
  Ctrl-A select all  Ctrl-Z compress to zip  Ctrl-E extract archive
  Ctrl-C copy       Ctrl-M move (Ctrl-W fallback)
  Ctrl-R rename     Ctrl-D delete   Exit menu quits
{NAV_KEYS}",
        version_string()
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
    if args.iter().any(|a| a == "--install") {
        return install_binaries();
    }
    if let Some(pos) = args.iter().position(|a| a == "--snapshot") {
        return snap::run(&args[pos + 1..]);
    }
    let cfg = Config::load();
    let start = parse_start_dir();
    let mut app = App::new(cfg, start);
    // NCD 크기 인덱스를 미리 읽어 둔다 — 첫 NCD 열기가 파일 파싱을 기다리지 않는다.
    std::thread::spawn(crate::size_index::prewarm);
    // 취소된 작업이 기존 파일을 되돌리는 중이면 끝난 뒤에 나간다.
    let _finish = task::FinishOverwrites;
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
        app.status = if cfg!(windows) {
            "Legacy keyboard: Ctrl-M unavailable (use Ctrl-W)".to_string()
        } else {
            "Legacy keyboard: Ctrl-M unavailable (use Ctrl-W), bar switch off".to_string()
        };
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
    // 입력 커서 깜빡임 — 그리는 쪽(paint_cursor)이 반전 블록을 켜고 끈다.
    let mut last_blink = std::time::Instant::now();
    while !quit {
        app.poll_task();
        app.poll_info();
        if app.poll_probe() {
            dirty = true;
        }
        if app.poll_remote() {
            dirty = true;
        }
        if app.poll_compare() {
            dirty = true;
        }
        if app.poll_measure() {
            dirty = true;
        }
        apply_keyboard_flags(&mut terminal, desired_key_flags(&app));
        #[cfg(windows)]
        if poll_modifier_bar(&mut app) {
            dirty = true;
        }
        if app.run_request.is_some() {
            run_pending(&mut app, &mut terminal);
            // 서버 창 hotkey 로 원격 파일을 편집했으면, 바뀐 내용을 서버로 되올린다.
            app.finish_remote_edit();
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
        if app.task.is_some()
            || app.find_running()
            || app.measure.is_some()
            || app.compare_job.is_some()
        {
            dirty = true;
        }
        // 긴 파일명은 커서가 머무는 동안 0.3초마다 한 칸씩 흐르므로 계속 다시 그린다.
        if app.marquee_on {
            dirty = true;
        }
        if app.modal_has_cursor() {
            if last_blink.elapsed() >= std::time::Duration::from_millis(530) {
                last_blink = std::time::Instant::now();
                app.cursor_blink = !app.cursor_blink;
                dirty = true;
            }
        } else if !app.cursor_blink {
            app.cursor_blink = true;
            dirty = true;
        }
        if dirty {
            terminal.draw(|f| ui::draw(&mut app, f))?;
            dirty = false;
        }
        if event::poll(Duration::from_millis(60))? {
            match event::read()? {
                Event::Key(key) => {
                    keylog(&format!(
                        "key code={:?} mods={:?} kind={:?} bar={:?}",
                        key.code, key.modifiers, key.kind, app.bar_mod
                    ));
                    app.cursor_blink = true;
                    last_blink = std::time::Instant::now();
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
    restore_terminal(&mut terminal);
    Ok(())
}

fn run_pending(app: &mut App, terminal: &mut Tui) {
    let Some(req) = app.run_request.take() else {
        return;
    };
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
    // GUI 프로그램(notepad 등)은 터미널을 넘기지 않고 기다리지도 않는다 — 바로 화면으로 돌아온다.
    // 다만 원격 편집(edit_after)은 편집기가 끝나야 변경을 확인할 수 있으므로 항상 기다린다.
    if app.edit_after.is_none() && fsutil::is_gui_command(&cmd, &cwd) {
        let r = fsutil::spawn_gui_command(&cmd, &cwd);
        app.refresh();
        if !r.output.is_empty() {
            app.open_message(&r.cmd, &r.output);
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
    ///
    /// 진행 중인 작업이 있으면 바로 끝내지 않고 작업 내용을 보여 주며 종료 확인을 받는다
    /// (`request_quit`). 확인창을 띄운 경우 false 를 돌려주어 키가 확인창으로 전달된다.
    fn handle_quit_key(&mut self, key: event::KeyEvent) -> bool {
        if key.kind != event::KeyEventKind::Press {
            return false;
        }
        if key.code == KeyCode::Char('x') && key.modifiers.contains(event::KeyModifiers::CONTROL) {
            return self.request_quit();
        }
        false
    }
}

#[cfg(test)]
mod install_tests {
    use super::*;

    #[test]
    fn path_key_ignores_trailing_separators() {
        if cfg!(windows) {
            // Windows 는 시스템 구분자(`\`)로 통일하고 소문자로 비교한다.
            assert_eq!(
                path_key(std::path::Path::new("C:\\Users\\a\\bin\\")),
                "c:\\users\\a\\bin"
            );
            assert_eq!(
                path_key(std::path::Path::new("C:/Users/a/bin")),
                "c:\\users\\a\\bin",
                "슬래시로 적힌 경로도 같은 키가 된다"
            );
        } else {
            assert_eq!(
                path_key(std::path::Path::new("/home/a/bin/")),
                "/home/a/bin"
            );
            assert_eq!(path_key(std::path::Path::new("/home/a/bin")), "/home/a/bin");
            assert_eq!(path_key(std::path::Path::new("/")), "/", "루트는 그대로");
        }
    }

    #[test]
    fn path_key_is_case_insensitive_only_on_windows() {
        let a = path_key(std::path::Path::new("/Home/A/Bin"));
        let b = path_key(std::path::Path::new("/home/a/bin"));
        if cfg!(windows) {
            assert_eq!(a, b);
        } else {
            assert_ne!(a, b);
        }
    }

    #[test]
    fn install_target_name_matches_platform() {
        let dir = PathBuf::from("/tmp/x");
        let name = if cfg!(windows) { "ndir.exe" } else { "ndir" };
        assert_eq!(dir.join(name).file_name().unwrap(), name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::config::Config;

    /// 키보드 플래그를 풀 때는 pop 한 겹이 아니라 스택 전체를 비우는 시퀀스를 쓴다 —
    /// 강제 종료된 예전 실행이 남긴 플래그가 밑에 깔려 있으면 pop 한 번으로는 지워지지 않아
    /// 자식 프로그램(nano)이 조합키를 CSI-u 문자열로 받는다.
    #[test]
    fn keyboard_flags_are_reset_not_just_popped() {
        let mut out: Vec<u8> = Vec::new();
        pop_keyboard_flags(&mut out);
        assert_eq!(out, KEYBOARD_RESET, "리셋 시퀀스 하나만 나간다");
        assert!(
            out.starts_with(b"\x1b[<") && out.ends_with(b"u"),
            "키티 팝 형식(CSI < n u)이어야 한다: {out:?}"
        );
        let n: u32 = std::str::from_utf8(&out[3..out.len() - 1])
            .unwrap()
            .parse()
            .unwrap();
        assert!(n >= 8, "스택 길이(8)보다 커야 전체가 비워진다: {n}");
    }

    /// 글자 입력 창(찾기 등)에서는 플래그 8 을 빼야 Shift+8 이 `*` 로 온다.
    #[test]
    fn text_entry_modals_drop_the_all_keys_flag() {
        let dir = std::env::temp_dir().join(format!("ndir_flags_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.keyboard_enhanced = true;
        assert_ne!(
            desired_key_flags(&app) & FLAG_ALL_KEYS,
            0,
            "목록에서는 모든 키 이벤트를 받는다"
        );
        app.open_find();
        assert_eq!(
            desired_key_flags(&app) & FLAG_ALL_KEYS,
            0,
            "찾기 창에서는 flag 8 을 끈다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
