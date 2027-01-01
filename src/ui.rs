use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{ActionHit, App, BarMod, KeyHit, Modal};
use crate::config::ColorName;
use crate::fsutil::{self, Category, Entry};
use crate::ui_dialogs;

pub fn color(c: ColorName) -> ratatui::style::Color {
    c.color()
}

pub fn base_style(app: &App) -> Style {
    Style::default().fg(color(app.cfg.theme.other))
}

pub fn category_style(app: &App, e: &Entry) -> Style {
    let t = &app.cfg.theme;
    let c = match e.category() {
        Category::Dir => t.dir,
        Category::Exe => t.exe,
        Category::Bat => t.bat,
        Category::Archive => t.archive,
        Category::Image => t.image,
        Category::Media => t.media,
        Category::Doc => t.doc,
        Category::Source => t.source,
        Category::Link => t.link,
        Category::Other => t.other,
    };
    let mut st = Style::default().fg(color(c));
    if matches!(e.category(), Category::Dir | Category::Exe | Category::Bat) {
        st = st.add_modifier(Modifier::BOLD);
    }
    st
}

fn truncate(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if s.width() <= width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > width.saturating_sub(1) {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}

fn pad(s: &str, width: usize) -> String {
    let t = truncate(s, width);
    let w = t.width();
    if w < width {
        format!("{}{}", t, " ".repeat(width - w))
    } else {
        t
    }
}

fn pad_left(s: &str, width: usize) -> String {
    let t = truncate(s, width);
    let w = t.width();
    if w < width {
        format!("{}{}", " ".repeat(width - w), t)
    } else {
        t
    }
}

/// 파일 한 줄을 칸 폭에 맞춰 만든다.
/// 크기·시간 칸은 내용에 맞춰 고정하고, 남는 폭을 이름에 준다.
const SIZE_COL_W: usize = 9;

/// 표시 폭 기준으로 `offset` 칸을 건너뛴 뒤 `width` 칸만큼 잘라 낸다(마퀴 스크롤용).
fn slice_by_cells(text: &str, offset: usize, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut skipped = 0usize;
    let mut used = 0usize;
    for ch in text.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if skipped < offset {
            skipped += cw;
            continue;
        }
        if used + cw > width {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out
}

pub fn entry_line(app: &App, e: &Entry, width: usize, selected: bool) -> Line<'static> {
    let mut fg = category_style(app, e);
    if fsutil::is_hidden(&e.name) && !selected {
        fg = Style::default().fg(color(app.cfg.theme.hidden));
    }
    if e.is_parent && !selected {
        fg = Style::default()
            .fg(color(app.cfg.theme.dir))
            .add_modifier(Modifier::BOLD);
    }
    let mut name = if app.cfg.lowercase {
        e.name.to_lowercase()
    } else {
        e.name.clone()
    };
    let marked = app.marked.contains(&e.path);
    if marked {
        if !selected {
            fg = Style::default()
                .fg(color(app.cfg.theme.marked))
                .add_modifier(Modifier::BOLD);
        }
        name = format!("*{name}");
    }
    let size = e.size_label();
    // 시간은 **있는 그대로의 폭**을 확보한다 — 잘리면 시각을 읽을 수 없다.
    let time = if e.is_parent {
        String::new()
    } else {
        e.short_time(&app.date_fmt)
    };
    let attrs = if app.cfg.show_attrs {
        e.attrs()
    } else {
        String::new()
    };
    let attr_w = if app.cfg.show_attrs { 11 } else { 0 };
    let mut spans: Vec<Span> = Vec::new();
    if attr_w > 0 && width > attr_w + 12 {
        spans.push(Span::styled(
            format!("{} ", pad(&attrs, 10)),
            Style::default().fg(color(ColorName::DarkGray)),
        ));
    }
    let used = attr_w;
    let rest = width.saturating_sub(used);
    let time_w = time.width();
    // 이름이 최소 8칸은 남도록 시간 칸을 줄인다(아주 좁은 화면 대비).
    let fixed = SIZE_COL_W + 1 + time_w + 1;
    if rest >= fixed + 8 {
        let name_w = rest - fixed;
        spans.push(Span::styled(name_cell(app, &name, name_w, selected), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&size, SIZE_COL_W), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&time, time_w), fg));
    } else if rest >= SIZE_COL_W + 9 {
        let name_w = rest.saturating_sub(SIZE_COL_W + 1);
        spans.push(Span::styled(name_cell(app, &name, name_w, selected), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&size, SIZE_COL_W), fg));
    } else {
        // 아주 좁은 칸(크기 칸도 못 넣는 폭)에서도 선택 행은 마퀴로 흐른다.
        spans.push(Span::styled(name_cell(app, &name, rest, selected), fg));
    }
    // 짝 고르기(Pick counterpart) 중이면 이 목록이 선택 목적지 — 원본(빨강)과 구분되게 노란 커서.
    let pick_cursor = selected
        && app
            .compare_pick
            .as_ref()
            .is_some_and(|p| p.picker_is_local());
    // 키가 네트워크 창으로 가는 동안 이 목록의 커서는 어둡게 그린다(짝 고르기의 원본은 빨강 그대로).
    let blurred = app.net_focus && app.net.is_some() && app.compare_pick.is_none();
    let style = if selected {
        let bg = if pick_cursor {
            // 고정 노란색 — 테마 색과 무관하게 원본(빨간 선택)과 구분된다.
            crate::ui_dialogs::PICK_CURSOR_BG
        } else if blurred {
            crate::ui_dialogs::BLUR_CURSOR_BG
        } else {
            color(app.cfg.theme.sel_bg)
        };
        Style::default().bg(bg)
    } else {
        Style::default()
    };
    if selected {
        let span_style = if pick_cursor {
            crate::ui_dialogs::pick_cursor_style()
        } else if blurred {
            Style::default().fg(Color::Gray)
        } else {
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD)
        };
        for s in spans.iter_mut() {
            *s = Span::styled(s.content.to_string(), span_style);
        }
    }
    Line::from(spans).style(style)
}

/// 그 줄에서 이름이 차지하는 칸 수(entry_line 의 배치 규칙과 같아야 한다).
fn name_column_width(app: &App, e: &Entry, width: usize) -> usize {
    let attr_w = if app.cfg.show_attrs { 11 } else { 0 };
    let rest = width.saturating_sub(attr_w);
    let time_w = if e.is_parent {
        0
    } else {
        e.short_time(&app.date_fmt).width()
    };
    let fixed = SIZE_COL_W + 1 + time_w + 1;
    if rest >= fixed + 8 {
        rest - fixed
    } else if rest >= SIZE_COL_W + 9 {
        rest.saturating_sub(SIZE_COL_W + 1)
    } else {
        rest
    }
}

/// 이름 칸을 만든다. 선택 행에서 이름이 길면 마퀴로 흐르고, 아니면 `…` 로 자른다.
fn name_cell(app: &App, name: &str, width: usize, selected: bool) -> String {
    if width == 0 {
        return String::new();
    }
    let text_w = name.width();
    if text_w <= width {
        return pad(name, width);
    }
    if !selected {
        // 선택하지 않은 줄은 잘라서 보여 준다(스크롤은 커서가 있는 줄에서만).
        return pad(name, width);
    }
    let offset = app.marquee_offset(width, text_w);
    let mut cell = slice_by_cells(name, offset, width);
    let used = cell.width();
    if used < width {
        cell.push_str(&" ".repeat(width - used));
    }
    cell
}

pub fn draw(app: &mut App, frame: &mut Frame) {
    let area = frame.area();
    // 입력 처리 쪽도 화면 크기를 알아야 한다(호스트키 지문 전체 표시 여부 등).
    app.screen = (area.width, area.height);
    frame.render_widget(Paragraph::new("").style(base_style(app)), area);
    if area.width < 10 || area.height < 4 {
        frame.render_widget(
            Paragraph::new("Window too small").style(base_style(app)),
            area,
        );
        return;
    }
    let h = area.height;
    let fkey_h = u16::from(h >= 10);
    let path_h = u16::from(h >= 3);
    let status_h = u16::from(h >= 5);
    let action_h = u16::from(h >= 6);

    let rows = Layout::vertical([
        Constraint::Length(fkey_h),
        Constraint::Length(path_h),
        Constraint::Min(1),
        Constraint::Length(status_h),
        Constraint::Length(action_h),
    ])
    .split(area);

    if fkey_h > 0 {
        draw_fkey_bar(app, frame, rows[0]);
    }
    if path_h > 0 {
        draw_path_bar(app, frame, rows[1]);
    }
    // 네트워크 창이 열려 있으면 목록 영역을 로컬 목록과 네트워크 창으로 나눈다.
    // 각 창에 내장 뷰어(F2)가 열려 있으면 그 창 영역에만 그린다 — 다른 창은 그대로 보인다.
    if app.net.is_some() {
        let (local, net) = split_net_pane(rows[2]);
        if let Some(mut v) = app.local_view.take() {
            app.hits.view_h_local = local.height.saturating_sub(3).max(1);
            app.hits.view_local = local;
            ui_dialogs::draw_view(app, frame, local, &mut v);
            app.local_view = Some(v);
        } else {
            draw_list(app, frame, local);
        }
        if let Some(mut v) = app.net.as_mut().and_then(|st| st.view.take()) {
            app.hits.view_h_net = net.height.saturating_sub(3).max(1);
            app.hits.view_net = net;
            ui_dialogs::draw_view(app, frame, net, &mut v);
            if let Some(st) = app.net.as_mut() {
                st.view = Some(v);
            }
        } else {
            ui_dialogs::draw_net_pane(app, frame, net);
        }
    } else {
        draw_list(app, frame, rows[2]);
    }
    if status_h > 0 {
        draw_status(app, frame, rows[3]);
    }
    if action_h > 0 {
        draw_action_bar(app, frame, rows[4]);
    }

    if let (Some(task), false) = (&app.task, matches!(app.modal, Modal::Compare(_))) {
        ui_dialogs::draw_progress(frame, app, task);
    }
    if matches!(app.modal, Modal::Input(_)) {
        if let Some(bg) = app.return_modal.take() {
            let current = std::mem::replace(&mut app.modal, *bg);
            ui_dialogs::draw_modal(app, frame);
            let background = std::mem::replace(&mut app.modal, current);
            app.return_modal = Some(Box::new(background));
        }
    }
    if !matches!(app.modal, Modal::None) {
        ui_dialogs::draw_modal(app, frame);
    }
    // 비교 창은 화면을 거의 덮으므로 진행 창을 그 위에 그린다.
    if let (Some(task), Modal::Compare(_)) = (&app.task, &app.modal) {
        ui_dialogs::draw_progress(frame, app, task);
    }
}

fn draw_fkey_bar(app: &mut App, frame: &mut Frame, area: Rect) {
    let t = &app.cfg.theme;
    let bg = color(t.fkey_bg);
    frame.render_widget(Paragraph::new("").style(Style::default().bg(bg)), area);
    let mut x = area.x;
    let end = area.x + area.width;
    app.hits.fkeys.clear();

    // modifier 를 누르고 있으면 그 조합의 등록 명령 세트를 보여준다.
    let mut items: Vec<(String, String, KeyHit)> = Vec::new();
    match app.bar_mod {
        BarMod::Plain => {
            for n in 1..=9 {
                let cmd = app.cfg.hotkeys.get(n - 1).cloned().unwrap_or_default();
                let label = if n == 2 {
                    // F2 는 내부 뷰어로 고정.
                    "View".to_string()
                } else {
                    hotkey_label(&cmd)
                };
                items.push((format!("F{n}"), label, KeyHit::Plain(n)));
            }
            // F10 NCD·F11 QCD·F12 Menu 는 하단 액션 바에 있어 상단에서는 뺀다.
            items.push(("S-F1".into(), "Setup".into(), KeyHit::Settings));
        }
        BarMod::Shift => {
            // 왼쪽 [SHIFT] 배지가 조합을 알려 주므로 키 이름은 F1..F9 로만 쓴다.
            for n in 1..=9 {
                let idx = crate::config::slot_index(crate::config::HotkeyKind::Shift, n);
                let cmd = app.cfg.hotkeys.get(idx).cloned().unwrap_or_default();
                let label = if n == 1 {
                    "Setup".to_string()
                } else {
                    hotkey_label(&cmd)
                };
                items.push((format!("F{n}"), label, KeyHit::Shift(n)));
            }
        }
        BarMod::Ctrl => {
            for n in 1..=9 {
                let idx = crate::config::slot_index(crate::config::HotkeyKind::Ctrl, n);
                let cmd = app.cfg.hotkeys.get(idx).cloned().unwrap_or_default();
                items.push((format!("F{n}"), hotkey_label(&cmd), KeyHit::Ctrl(n)));
            }
        }
        BarMod::Alt => {}
    }

    let tag = match app.bar_mod {
        BarMod::Plain => String::new(),
        BarMod::Shift => " [SHIFT]".to_string(),
        BarMod::Ctrl => " [CTRL]".to_string(),
        BarMod::Alt => {
            // 맥은 Option 이 Alt 로 안 오는 터미널이 있어 찾기 기록을 Ctrl-H 로도 연다.
            #[cfg(target_os = "macos")]
            let text = " [ALT] Ctrl-H find history   Alt-M modified files   Alt-R refresh   Ctrl-F1..F9 hotkeys";
            #[cfg(not(target_os = "macos"))]
            let text = " [ALT] Alt-F find history   Alt-M modified files   Alt-R refresh   Ctrl-F1..F9 hotkeys";
            text.to_string()
        }
    };
    if !tag.is_empty() {
        let style = Style::default()
            .bg(bg)
            .fg(color(app.cfg.theme.fkey_key))
            .add_modifier(Modifier::BOLD);
        frame.buffer_mut().set_string(x, area.y, &tag, style);
        x += tag.width() as u16 + 1;
    }

    // F1·F2 와 F10 이후(지정된 키)는 예전 그대로 — 키는 흰 블록 + 검은 글씨,
    // 이름은 어두운 바탕 + 흰 글씨. F3~F9 만 흰 바탕 + 검은 글씨 칸으로 칠한다.
    // 칸 사이 경계는 얇은 │ 한 줄만 둔다.
    let key_style = Style::default()
        .bg(color(t.fkey_fg))
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);
    let name_style = Style::default().bg(bg).fg(color(t.fkey_fg));
    let cell_style = Style::default().bg(FKEY_CELL_BG).fg(Color::Black);
    let cell_key = cell_style.add_modifier(Modifier::BOLD);
    // 경계선은 오른쪽 칸 바탕 위에 그린다(흰 칸 앞이면 흰 바탕 + 검은 선).
    let sep_style = |white: bool| {
        if white {
            Style::default().bg(FKEY_CELL_BG).fg(Color::Black)
        } else {
            Style::default().bg(bg).fg(Color::DarkGray)
        }
    };
    for (i, (key, label, hit)) in items.into_iter().enumerate() {
        if x >= end {
            break;
        }
        // F3~F9 와 Setup 은 흰 칸, F1·F2(지정된 핫키)는 테마 색 그대로 둔다.
        // Setup 은 평소 맨 끝(S-F1), Shift 세트에서는 맨 앞(S-F1)에 온다.
        let key_no = if i < 9 { i + 1 } else { 0 };
        let white = label == "Setup" || (FKEY_CELL_FIRST..=FKEY_CELL_LAST).contains(&key_no);
        let kw = key.width() as u16;
        let label_w = label.width() as u16;
        // 흰 칸은 글자 양옆을 한 칸씩 띄워 경계선에 붙지 않게 한다.
        let total = if white {
            kw + label_w + 3
        } else {
            kw + label_w + 2
        };
        // 첫 항목 앞에는 경계선을 넣지 않는다(바 시작).
        let sep_w = u16::from(i > 0);
        let need = sep_w + total;
        if x + need > end {
            // 자리가 모자라면 마지막 항목은 키만 보여줘도 단축키는 알 수 있게 한다.
            let short = sep_w + kw + 1;
            if x + short <= end {
                if sep_w > 0 {
                    frame
                        .buffer_mut()
                        .set_string(x, area.y, FKEY_CELL_SEP, sep_style(white));
                    x += sep_w;
                }
                let style = if white {
                    Style::default().bg(FKEY_CELL_BG).fg(Color::Black)
                } else {
                    key_style
                };
                frame
                    .buffer_mut()
                    .set_string(x, area.y, &format!("{key} "), style);
                app.hits.fkeys.push((Rect::new(x, area.y, kw + 1, 1), hit));
            }
            break;
        }
        if sep_w > 0 {
            frame
                .buffer_mut()
                .set_string(x, area.y, FKEY_CELL_SEP, sep_style(white));
            x += sep_w;
        }
        if white {
            // 칸 전체를 흰색으로 채운 뒤 글자를 얹는다(라벨 뒤 빈칸까지 같은 칸).
            frame.render_widget(
                Paragraph::new("").style(cell_style),
                Rect::new(x, area.y, total, 1),
            );
            frame.buffer_mut().set_string(x + 1, area.y, &key, cell_key);
            frame
                .buffer_mut()
                .set_string(x + 1 + kw, area.y, &format!(" {label} "), cell_style);
        } else {
            frame.buffer_mut().set_string(x, area.y, &key, key_style);
            frame
                .buffer_mut()
                .set_string(x + kw, area.y, &format!(" {label} "), name_style);
        }
        let rect = Rect::new(x, area.y, total, 1);
        app.hits.fkeys.push((rect, hit));
        x += total;
    }
}

fn hotkey_label(cmd: &str) -> String {
    let c = cmd.trim();
    if c.is_empty() {
        return String::new();
    }
    if c == "help" {
        return "Help".to_string();
    }
    let base = c
        .split_whitespace()
        .next()
        .unwrap_or(c)
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(c);
    truncate(base, 8)
}

/// 화면에 보일 폴더 경로와 항목 이름을 구분자 하나로 잇는다. `/`·`C:\` 처럼
/// 이미 구분자로 끝나면 더 붙이지 않는다. (26-12-30)
fn join_shown(dir: &str, name: &str) -> String {
    if dir.ends_with(std::path::is_separator) {
        format!("{dir}{name}")
    } else {
        format!("{dir}{}{name}", std::path::MAIN_SEPARATOR)
    }
}

/// Path 바: 폴더 경로에 커서 항목 이름을 이어 전체 경로로 보여 준다.
/// `..` 줄에서는 폴더 경로만 보인다. (26-12-30)
fn draw_path_bar(app: &mut App, frame: &mut Frame, area: Rect) {
    let t = &app.cfg.theme;
    let bg = color(t.path_bg);
    let style = Style::default().bg(bg).fg(color(t.path_fg));
    let path = match app.current_entry() {
        Some(e) if !e.is_parent => join_shown(&fsutil::short_path(&app.cwd), &e.name),
        _ => fsutil::short_path(&app.cwd),
    };
    let left = match app.filter.as_deref() {
        Some(f) if !f.is_empty() => {
            format!(" Path {path}  [filter: {f}] ")
        }
        _ => format!(" Path {path} "),
    };
    let root = drive_label(&app.cwd);
    let right = format!(" Volume [{root}] ");
    let left = truncate(&left, area.width as usize);
    let right = truncate(&right, area.width as usize);
    let lw = left.width();
    let rw = right.width();
    let padn = (area.width as usize).saturating_sub(lw + rw);
    let line = Line::from(vec![
        Span::styled(left, style.add_modifier(Modifier::BOLD)),
        Span::styled(" ".repeat(padn), style),
        Span::styled(right, style),
    ]);
    frame.render_widget(Paragraph::new(line).style(Style::default().bg(bg)), area);
}

fn drive_label(cwd: &std::path::Path) -> String {
    #[cfg(windows)]
    {
        cwd.components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .unwrap_or_else(|| "?".to_string())
    }
    #[cfg(not(windows))]
    {
        if cwd.starts_with("/home") {
            "HOME".to_string()
        } else if cwd.starts_with("/media") || cwd.starts_with("/mnt") {
            "USB".to_string()
        } else {
            "/".to_string()
        }
    }
}

/// 네트워크 창을 오른쪽에 붙일 최소 목록 영역 폭 — 이보다 좁으면 하단에 붙인다.
const NET_RIGHT_MIN_WIDTH: u16 = 120;
/// 오른쪽 네트워크 창의 폭 범위(전체 폭의 절반을 기본으로 하되 이 범위 안).
const NET_PANE_W_MIN: u16 = 40;
const NET_PANE_W_MAX: u16 = 90;
/// 하단 네트워크 창의 높이 범위.
const NET_PANE_H_MIN: u16 = 8;
const NET_PANE_H_MAX: u16 = 18;

/// 목록 영역을 로컬 목록과 네트워크 창으로 나눈다 — 넓으면 오른쪽, 좁으면 하단.
///
/// 좌우 공간이 충분하면(폭 120칸 이상) 오른쪽에 세로로 붙이고, 아니면 하단에 가로로 붙인다.
pub fn split_net_pane(area: Rect) -> (Rect, Rect) {
    if area.width >= NET_RIGHT_MIN_WIDTH {
        let w = (area.width / 2)
            .clamp(NET_PANE_W_MIN, NET_PANE_W_MAX)
            .min(area.width.saturating_sub(30));
        let local_w = area.width.saturating_sub(w);
        (
            Rect::new(area.x, area.y, local_w, area.height),
            Rect::new(area.x + local_w, area.y, w, area.height),
        )
    } else {
        let h = (area.height / 2)
            .clamp(NET_PANE_H_MIN, NET_PANE_H_MAX)
            .min(area.height.saturating_sub(4));
        let local_h = area.height.saturating_sub(h);
        (
            Rect::new(area.x, area.y, area.width, local_h),
            Rect::new(area.x, area.y + local_h, area.width, h),
        )
    }
}

fn draw_list(app: &mut App, frame: &mut Frame, area: Rect) {
    if area.width == 0 || area.height == 0 {
        app.hits.list = area;
        app.hits.col_w = 0;
        app.hits.list_height = area.height;
        app.hits.sel_row = None;
        return;
    }
    let cols = app.cols().max(1);
    let col_w = (area.width / cols as u16).max(1);
    let rows = area.height as usize;
    app.hits.list = area;
    app.hits.col_w = col_w;
    app.hits.list_height = area.height;
    let cap = (rows * cols).max(1);
    let start = (app.sel / cap) * cap;
    // 선택이 옮겨 가면 마퀴 스크롤을 맨 앞부터 다시 시작한다.
    if app.marquee_sel != Some(app.sel) {
        app.marquee_sel = Some(app.sel);
        app.reset_marquee();
    }
    let sep_style = Style::default().fg(color(app.cfg.theme.sep));
    for k in 0..cap {
        let idx = start + k;
        if idx >= app.view.len() {
            break;
        }
        let col = k / rows;
        let row = k % rows;
        let x = area.x + col as u16 * col_w;
        let w = if col + 1 >= cols {
            (area.x + area.width).saturating_sub(x)
        } else {
            col_w.saturating_sub(1)
        };
        if w == 0 {
            continue;
        }
        let rect = Rect::new(x, area.y + row as u16, w, 1);
        let e = &app.all[app.view[idx]];
        let selected = idx == app.sel;
        if selected {
            // 팝업을 이 줄 위/아래에 붙일 수 있게 화면 위치를 남긴다.
            app.hits.sel_row = Some(rect.y);
        }
        let line = entry_line(app, e, w as usize, selected);
        if selected {
            // 이름이 칸보다 길면 다음 프레임에서도 스크롤을 이어 가야 한다.
            app.marquee_on =
                line.width() > 0 && e.name.width() > name_column_width(app, e, w as usize);
        }
        frame.render_widget(Paragraph::new(line), rect);
    }
    for c in 1..cols {
        let x = area.x + c as u16 * col_w;
        if x == 0 || x >= area.x + area.width {
            continue;
        }
        for row in 0..area.height {
            frame
                .buffer_mut()
                .set_string(x.saturating_sub(1), area.y + row, "│", sep_style);
        }
    }
}

fn draw_status(app: &mut App, frame: &mut Frame, area: Rect) {
    let t = &app.cfg.theme;
    let bg = color(t.status_bg);
    let style = Style::default().bg(bg).fg(color(t.status_fg));
    let free = app.free.unwrap_or(0);
    let total = app.total.unwrap_or(0);
    let pct = fsutil::percent(free, total);
    let sort_tag = format!("Sort:{}", app.cfg.sort.label());
    let left = format!(
        " {} files, {} dirs, {}  |  {} free ({}) of {}",
        app.files,
        app.dirs,
        fsutil::size_with_unit(app.bytes),
        fsutil::human_bytes(free),
        pct,
        fsutil::human_bytes(total)
    );
    let sel_info = match app.current_entry() {
        Some(e) => format!(
            " {}  {}/{} {} ",
            sort_tag,
            app.sel + 1,
            app.view.len(),
            truncate(&e.name, 18)
        ),
        None => format!(" {} ", sort_tag),
    };
    let width = area.width as usize;
    let right_w = sel_info.width();
    let left = truncate(&left, width.saturating_sub(right_w));
    let left_w = left.width();
    let msg = if app.status.is_empty() {
        String::new()
    } else {
        format!(" ▶ {} ", app.status)
    };
    let space = width.saturating_sub(left_w + right_w);
    let msg = truncate(&msg, space);
    let msg_w = msg.width();
    let padn = space.saturating_sub(msg_w);
    let line = Line::from(vec![
        Span::styled(left, style),
        Span::styled(msg, style.add_modifier(Modifier::BOLD)),
        Span::styled(" ".repeat(padn), style),
        Span::styled(sel_info, style.add_modifier(Modifier::BOLD)),
    ]);
    frame.render_widget(Paragraph::new(line).style(Style::default().bg(bg)), area);
}

/// 상단 기능키 바에서 F3~F9 에만 쓰는 칸 배경 — 흰 바탕에 검은 글씨.
/// F1·F2 와 F10 이후(지정된 키)는 테마 색 그대로 둔다.
const FKEY_CELL_BG: ratatui::style::Color = ratatui::style::Color::White;
/// 흰 칸을 쓰는 기능키 번호 범위(포함). F1·F2 는 지정된 핫키라 테마 색 그대로 둔다.
const FKEY_CELL_FIRST: usize = 3;
const FKEY_CELL_LAST: usize = 9;
/// 칸 사이 경계 — 한 칸 폭의 얇은 세로줄 글자(배경을 칠하면 굵어 보인다).
const FKEY_CELL_SEP: &str = "│";

/// 하단 액션 바 한 항목 — (동작, 핫키 글자, 표시 이름).
/// 핫키 글자가 이름 안에 있으면 그 글자만 강조해 `Ctrl Copy` 처럼 보여 주고,
/// 없으면 `Z Compress` 처럼 앞에 붙인다.
const ACTIONS: &[(ActionHit, &str, &str)] = &[
    (ActionHit::Copy, "C", "Copy"),
    (ActionHit::Move, "M", "Move"),
    (ActionHit::Rename, "R", "Rename"),
    (ActionHit::Delete, "D", "Del"),
    (ActionHit::View, "V", "View"),
    (ActionHit::Compress, "Z", "Compress"),
    (ActionHit::Filter, "?", "Filter"),
    (ActionHit::Columns, "\u{2192}/\u{2190}", "Cols"),
];

/// 이름 안에서 핫키 글자가 있는 자리(바이트 위치, 그 글자). 없으면 None.
/// 예: ("Copy", "C") → Some((0,'C')), ("Compress", "Z") → None.
fn mnemonic_pos(label: &str, key: &str) -> Option<(usize, char)> {
    let mut chars = key.chars();
    let k = chars.next()?;
    if chars.next().is_some() || !k.is_ascii_alphabetic() {
        return None;
    }
    label
        .char_indices()
        .find(|(_, c)| c.eq_ignore_ascii_case(&k))
}

/// 왼쪽 액션 목록을 위해 오른쪽 힌트가 남겨 둘 최소 폭(글자 수).
const MIN_ACTION_W: u16 = 16;

/// 화면 폭에 맞는 오른쪽 힌트 목록 — **첫 힌트(`Alt-P Compare`)를 우선**하고,
/// 왼쪽 액션 목록 몫(`MIN_ACTION_W`)을 남긴 채 들어가는 만큼만 고른다.
///
/// 아주 좁은 화면에서도 `Alt-P Compare` 는 (그것 하나라도 들어가면) 보인다.
fn action_hints_fitting(
    width: u16,
    hints: &[(ActionHit, &'static str, &'static str)],
) -> Vec<(ActionHit, &'static str, &'static str)> {
    let mut out: Vec<(ActionHit, &'static str, &'static str)> = Vec::new();
    let mut used = 0u16;
    for &(hit, key, label) in hints {
        let w = format!(" {key} {label} ").width() as u16;
        if out.is_empty() {
            if w <= width {
                out.push((hit, key, label));
                used = w;
            }
            continue;
        }
        if used + w + MIN_ACTION_W > width {
            break;
        }
        out.push((hit, key, label));
        used += w;
    }
    out
}

fn draw_action_bar(app: &mut App, frame: &mut Frame, area: Rect) {
    let t = &app.cfg.theme;
    let bg = color(t.action_bg);
    let style = Style::default().bg(bg).fg(color(t.action_fg));
    frame.render_widget(Paragraph::new("").style(Style::default().bg(bg)), area);
    // 핫키 글자는 노란색, Ctrl 을 누르고 있으면 붉은색으로 바뀐다(지금 누르면 된다는 표시).
    let hot_style = Style::default()
        .bg(bg)
        .fg(if app.bar_mod == BarMod::Ctrl {
            Color::LightRed
        } else {
            color(t.action_key)
        })
        .add_modifier(Modifier::BOLD);
    let mut x = area.x;
    let end = area.x + area.width;
    app.hits.actions.clear();
    // `Ctrl` 은 한 번만 쓰고, 각 항목의 핫키 글자로 조합을 나타낸다(`Ctrl Copy`).
    let lead = "Ctrl";
    if area.width >= 20 {
        frame
            .buffer_mut()
            .set_string(x, area.y, lead, style.add_modifier(Modifier::BOLD));
        x += lead.width() as u16 + 1;
    }
    // 오른쪽: 숨김 표시 토글 + NCD/QCD/Menu. QCD 는 F11 로만 안내한다(Ctrl-Q 는 메뉴에 있다).
    #[cfg(target_os = "macos")]
    let qcd = ("C-Q", "QCD");
    #[cfg(not(target_os = "macos"))]
    let qcd = ("F11", "QCD");
    #[cfg(target_os = "macos")]
    let menu = ("C-O", "Menu");
    #[cfg(not(target_os = "macos"))]
    let menu = ("F12", "Menu");
    let hidden_label = if app.cfg.show_hidden {
        "[Hidden]"
    } else {
        "Hidden"
    };
    // 하단 바 오른쪽 안내 — `Alt-P Compare`(맥은 Ctrl-P) 는 네트워크 창이 열려 있든 닫혀 있든
    // 항상 보인다(열려 있으면 두 창을 오가며, 닫혀 있으면 NCD 로 폴더를 골라 비교한다).
    #[cfg(target_os = "macos")]
    let compare_key = "C-P";
    #[cfg(not(target_os = "macos"))]
    let compare_key = "Alt-P";
    let hints: Vec<(ActionHit, &str, &str)> = vec![
        (ActionHit::Compare, compare_key, "Compare"),
        (ActionHit::Hidden, ".", hidden_label),
        (ActionHit::Mcd, "F10", "NCD"),
        (ActionHit::Qcd, qcd.0, qcd.1),
        (ActionHit::Menu, menu.0, menu.1),
    ];
    // 화면이 좁으면 모든 힌트를 넣을 수 없다 — `Alt-P Compare` 가 언제나 첫째로 들어가고,
    // 왼쪽 액션 목록 몫(최소 `MIN_ACTION_W`)을 남긴 채 들어가는 힌트만 그린다.
    let hints = action_hints_fitting(area.width, &hints);
    let hint_w: u16 = hints
        .iter()
        .map(|(_, key, label)| format!(" {key} {label} ").width() as u16)
        .sum();
    let limit = if hint_w > 0 {
        end.saturating_sub(hint_w)
    } else {
        end
    };
    for (hit, key, label) in ACTIONS {
        // 글자 단위로 나눠 핫키 글자만 색을 준다.
        let (prefix, hot, suffix) = match mnemonic_pos(label, key) {
            Some((i, ch)) => (
                label[..i].to_string(),
                ch.to_string(),
                label[i + ch.len_utf8()..].to_string(),
            ),
            None => (String::new(), (*key).to_string(), format!(" {label}")),
        };
        let seg = format!("{prefix}{hot}{suffix}  ");
        let w = seg.width() as u16;
        if x + w > limit {
            break;
        }
        let mut cx = x;
        for (text, st) in [
            (prefix.as_str(), style),
            (hot.as_str(), hot_style),
            (suffix.as_str(), style),
            ("  ", style),
        ] {
            if !text.is_empty() {
                frame.buffer_mut().set_string(cx, area.y, text, st);
            }
            cx += text.width() as u16;
        }
        app.hits.actions.push((Rect::new(x, area.y, w, 1), *hit));
        x += w;
    }
    if hint_w > 0 {
        // 오른쪽 힌트도 키 부분만 강조한다(F10/F11/F12 등 — Ctrl 과 무관하므로 항상 노란색).
        let hint_key_style = Style::default()
            .bg(bg)
            .fg(color(t.action_key))
            .add_modifier(Modifier::BOLD);
        let mut hx = end.saturating_sub(hint_w);
        for (hit, key, label) in hints {
            let start = hx;
            let parts = [
                (" ".to_string(), style),
                (key.to_string(), hint_key_style),
                (format!(" {label} "), style),
            ];
            for (text, st) in parts {
                frame.buffer_mut().set_string(hx, area.y, &text, st);
                hx += text.width() as u16;
            }
            app.hits
                .actions
                .push((Rect::new(start, area.y, hx - start, 1), hit));
        }
        let _ = &mut x;
    } else if area.width >= 12 {
        let clock = format!(" {} ", chrono::Local::now().format("%H:%M:%S"));
        let rx = end.saturating_sub(clock.width() as u16);
        if rx > x {
            frame
                .buffer_mut()
                .set_string(rx, area.y, &clock, style.add_modifier(Modifier::BOLD));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::config::Config;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// 기능키 바 한 줄을 (글자, 배경색) 목록으로 돌려준다.
    fn bar_row(width: u16, height: u16) -> Vec<(String, ratatui::style::Color)> {
        let dir = std::env::temp_dir().join(format!("ndir_bar_{width}"));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir));
        app.hits.list_height = height.saturating_sub(4);
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        (0..width)
            .map(|x| (buf[(x, 0)].symbol().to_string(), buf[(x, 0)].bg))
            .collect()
    }

    /// 행에서 `needle` 이 시작하는 칸 번호(칸 위치 기준 — 글자 수와 칸 수가 다를 수 있다).
    fn cell_at(row: &[(String, ratatui::style::Color)], needle: &str) -> usize {
        let n = needle.chars().count();
        (0..row.len().saturating_sub(n))
            .find(|&i| {
                row[i..i + n]
                    .iter()
                    .map(|(s, _)| s.as_str())
                    .collect::<String>()
                    == needle
            })
            .unwrap_or_else(|| {
                let text: String = row.iter().map(|(s, _)| s.as_str()).collect();
                panic!("{needle} 없음: {text:?}")
            })
    }

    /// 액션 바(마지막 줄)를 (글자, 전경색) 목록으로 돌려준다.
    fn action_bar(
        width: u16,
        height: u16,
        ctrl_held: bool,
    ) -> Vec<(String, ratatui::style::Color)> {
        let dir = std::env::temp_dir().join(format!("ndir_actions_{width}"));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir));
        app.bar_mod = if ctrl_held {
            BarMod::Ctrl
        } else {
            BarMod::Plain
        };
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let y = height - 1;
        (0..width)
            .map(|x| (buf[(x, y)].symbol().to_string(), buf[(x, y)].fg))
            .collect()
    }

    /// 좁은 화면(70열 미만)에서도 `Alt-P Compare`(맥은 `C-P Compare`) 가 하단 바에 보이고 클릭할 수 있다.
    #[test]
    fn alt_p_compare_hint_survives_narrow_terminals() {
        // 맥은 F11/F12 처럼 Option 도 Alt 로 오지 않는 터미널이 있어 Ctrl-P 를 안내한다.
        #[cfg(target_os = "macos")]
        let hint = "C-P Compare";
        #[cfg(not(target_os = "macos"))]
        let hint = "Alt-P Compare";
        for width in [69u16, 60, 50, 40, 30, 20, 16] {
            let row = action_bar(width, 12, false);
            let text: String = row.iter().map(|(s, _)| s.as_str()).collect();
            assert!(
                text.contains(hint),
                "{width}열에서도 {hint} 가 보인다: {text:?}"
            );
        }
        // 클릭 영역도 남아 있다.
        let dir = std::env::temp_dir().join("ndir_action_hits_narrow");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir));
        let backend = TestBackend::new(69, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        assert!(
            app.hits
                .actions
                .iter()
                .any(|(_, h)| *h == ActionHit::Compare),
            "69열에서도 Compare 클릭 영역: {:?}",
            app.hits.actions
        );
    }

    /// 마퀴: 0.3초마다 한 칸, 끝에서 잠깐 멈췄다가 되돌아온다.
    /// Path 바: 폴더 경로와 커서 항목 이름을 구분자 하나로 잇는다. (26-12-30)
    #[test]
    fn path_bar_joins_the_folder_and_the_cursor_entry() {
        let dir = std::env::temp_dir().join("ndir_pathbar");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("adir")).unwrap();
        std::fs::write(dir.join("a-file.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let line = |app: &mut App| -> String {
            let backend = TestBackend::new(100, 12);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
            let buf = terminal.backend().buffer();
            (0..100u16)
                .map(|x| buf[(x, 1)].symbol().to_string())
                .collect()
        };
        // 첫 줄은 `..`, 그 다음이 폴더, 그 다음이 파일.
        let text = line(&mut app);
        let shown = fsutil::short_path(&dir);
        let sep = std::path::MAIN_SEPARATOR;
        assert!(
            text.contains(&format!(" Path {shown}  ")),
            "`..` 줄에서는 폴더 경로만: {text:?}"
        );
        app.move_sel(1);
        let text = line(&mut app);
        assert!(
            text.contains(&format!(" Path {shown}{sep}adir ")),
            "폴더 이름: {text:?}"
        );
        app.move_sel(1);
        let text = line(&mut app);
        assert!(
            text.contains(&format!(" Path {shown}{sep}a-file.txt ")),
            "파일 이름: {text:?}"
        );
        app.filter = Some("a-".to_string());
        let text = line(&mut app);
        assert!(
            text.contains(&format!("{sep}a-file.txt  [filter: a-] ")),
            "필터는 경로 뒤에: {text:?}"
        );
        // 구분자로 끝나는 최상위 폴더에는 구분자를 더 붙이지 않는다.
        assert_eq!(join_shown("/", "etc"), "/etc");
        assert_eq!(join_shown("~", "a b.txt"), format!("~{sep}a b.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 아주 좁은 칸에서도 선택 행은 마퀴로 흐른다(잘린 채 고정되지 않는다).
    #[test]
    fn narrow_selected_row_still_scrolls() {
        let dir = std::env::temp_dir().join("ndir_narrow_marquee");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("very-long-file-name.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let idx = app
            .view
            .iter()
            .position(|i| app.all[*i].name == "very-long-file-name.txt")
            .unwrap();
        app.sel = idx;
        let e = app.all[app.view[idx]].clone();
        // 폭 14 → 크기 칸도 못 넣는 구간(이름만 표시).
        let first = entry_line(&app, &e, 14, true);
        let first_text: String = first.spans.iter().map(|s| s.content.to_string()).collect();
        app.marquee_start = std::time::Instant::now()
            - std::time::Duration::from_millis(
                (crate::app::MARQUEE_STEP_MS * (crate::app::MARQUEE_HOLD as u128 + 3)) as u64,
            );
        let later = entry_line(&app, &e, 14, true);
        let later_text: String = later.spans.iter().map(|s| s.content.to_string()).collect();
        assert_ne!(
            first_text, later_text,
            "좁은 칸에서도 흐른다: {first_text:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn marquee_scrolls_right_then_back() {
        let dir = std::env::temp_dir().join("ndir_marquee");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let name_w = 10;
        let text_w = 20;
        let step = crate::app::MARQUEE_STEP_MS;
        let hold = crate::app::MARQUEE_HOLD as u128;
        // 시작 시각을 과거로 옮겨 각 단계의 오프셋을 확인한다.
        let offset_at = |app: &mut App, ms: u128| {
            app.marquee_start =
                std::time::Instant::now() - std::time::Duration::from_millis(ms as u64);
            app.marquee_offset(name_w, text_w)
        };
        assert_eq!(offset_at(&mut app, 0), 0, "처음엔 멈춰 있다");
        assert_eq!(
            offset_at(&mut app, step * (hold - 1)),
            0,
            "hold 동안 그대로"
        );
        assert_eq!(offset_at(&mut app, step * hold), 0, "hold 끝까지 그대로");
        assert_eq!(offset_at(&mut app, step * (hold + 1)), 1, "그 다음 한 칸씩");
        assert_eq!(offset_at(&mut app, step * (hold + 9)), 9);
        assert_eq!(
            offset_at(&mut app, step * (hold + 10)),
            10,
            "오른쪽 끝(확장자까지)"
        );
        assert_eq!(
            offset_at(&mut app, step * (hold + 10 + hold)),
            10,
            "끝에서 잠깐 멈춘다"
        );
        assert_eq!(
            offset_at(&mut app, step * (hold + 10 + hold + 1)),
            9,
            "되돌아오기 시작"
        );
        // 넘치지 않으면 스크롤하지 않는다.
        assert_eq!(app.marquee_offset(30, 20), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 시간 칸은 잘리지 않고, 이름이 남는 폭을 쓴다.
    #[test]
    fn time_column_is_never_truncated() {
        let dir = std::env::temp_dir().join("ndir_timecol");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        let app = App::new(Config::default(), Some(dir.clone()));
        let e = &app.all[app
            .view
            .iter()
            .position(|i| app.all[*i].name == "a.txt")
            .unwrap()];
        let time = e.short_time(&app.date_fmt);
        let line = entry_line(&app, e, 60, false);
        let text: String = line.spans.iter().map(|s| s.content.to_string()).collect();
        assert!(
            text.contains(&time),
            "시간이 온전히 보인다: {text:?} / 기대 {time:?}"
        );
        // 이름 칸 폭 = 전체 - (크기 9 + 구분 2 + 시간 폭)
        let name_w = name_column_width(&app, e, 60);
        assert_eq!(
            name_w + SIZE_COL_W + 2 + time.width(),
            60,
            "폭이 정확히 맞는다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn modifier_bar_does_not_repeat_the_chord_per_key() {
        // `[CTRL]`/`[SHIFT]` 배지가 왼쪽에 있으므로 키 이름은 F1..F9 로만 쓴다.
        let dir = std::env::temp_dir().join("ndir_modbar");
        let _ = std::fs::create_dir_all(&dir);
        for (mode, tag) in [(BarMod::Ctrl, "[CTRL]"), (BarMod::Shift, "[SHIFT]")] {
            let mut app = App::new(Config::default(), Some(dir.clone()));
            app.bar_mod = mode;
            let backend = TestBackend::new(110, 12);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
            let buf = terminal.backend().buffer();
            let text: String = (0..110u16)
                .map(|x| buf[(x, 0)].symbol().to_string())
                .collect();
            assert!(
                text.contains(tag),
                "{tag} 배지가 왼쪽에 있어야 한다: {text:?}"
            );
            assert!(text.contains("F1"), "{text:?}");
            assert!(!text.contains("C-F1"), "C-F1 로 쓰지 않는다: {text:?}");
            assert!(!text.contains("S-F"), "S-F 로 쓰지 않는다: {text:?}");
        }
    }

    #[test]
    fn action_bar_marks_the_hotkey_letter_inside_the_word() {
        let row = action_bar(120, 12, false);
        let text: String = row.iter().map(|(s, _)| s.as_str()).collect();
        // `Ctrl C Copy` 대신 `Ctrl Copy` — 키 글자가 이름 안에 들어간다.
        assert!(text.starts_with("Ctrl Copy"), "{text:?}");
        assert!(!text.contains("C Copy"), "키를 따로 쓰지 않는다: {text:?}");
        assert!(text.contains("Move") && text.contains("Rename"));
        // 이름 첫 글자(C/M/R/D/V)가 노란색으로 강조된다.
        let yellow = color(Config::default().theme.action_key);
        for word in ["Copy", "Move", "Rename", "Del", "View"] {
            assert_eq!(
                row[cell_at(&row, word)].1,
                yellow,
                "{word} 의 첫 글자가 핫키로 강조되어야 한다"
            );
        }
        // 이름에 없는 키(Compress=Z, Filter=?, Cols=→/←)는 앞에 붙는다.
        assert!(text.contains("Z Compress"), "{text:?}");
        assert!(text.contains("? Filter"), "{text:?}");
    }

    #[test]
    fn action_bar_turns_red_while_ctrl_is_held() {
        let plain = action_bar(120, 12, false);
        let held = action_bar(120, 12, true);
        let count = |row: &[(String, ratatui::style::Color)], c: ratatui::style::Color| {
            row.iter().filter(|(_, fg)| *fg == c).count()
        };
        let yellow = color(Config::default().theme.action_key);
        assert!(
            count(&plain, Color::LightRed) == 0,
            "Ctrl 을 안 누르면 붉은 글자가 없다"
        );
        assert!(count(&plain, yellow) >= 5, "노란 핫키 글자들");
        assert!(
            count(&held, Color::LightRed) >= 5,
            "Ctrl 을 누르면 핫키 글자가 붉게"
        );
        // F10/F11/F12 는 Ctrl 과 무관하므로 붉어지지 않고 노란색 그대로다.
        let f10 = cell_at(&held, "F10");
        assert_eq!(held[f10].1, yellow, "F10 은 노란색 유지");
    }

    #[test]
    fn action_bar_hints_show_qcd_once() {
        let dir = std::env::temp_dir().join("ndir_hint_qcd");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir));
        let backend = TestBackend::new(120, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let text: String = (0..120u16)
            .map(|x| buf[(x, 11)].symbol().to_string())
            .collect();
        assert!(text.contains("QCD"), "QCD 힌트는 있다: {text:?}");
        // 맥은 F11/F12 가 볼륨 키라 하단에도 Ctrl 조합을 안내한다(README 참고).
        #[cfg(target_os = "macos")]
        assert!(
            text.contains("C-Q"),
            "맥 하단에는 C-Q 를 표시한다: {text:?}"
        );
        #[cfg(not(target_os = "macos"))]
        assert!(
            !text.contains("C-Q"),
            "하단에 C-Q 는 표시하지 않는다: {text:?}"
        );
        let count = text.matches("QCD").count();
        assert_eq!(count, 1, "QCD 힌트는 한 번만: {text:?}");
    }

    #[test]
    fn action_bar_keeps_its_click_targets() {
        let dir = std::env::temp_dir().join("ndir_action_hits");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir));
        let backend = TestBackend::new(120, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        // 항목마다 클릭 영역이 있고, 첫 항목은 Copy 다.
        assert!(app.hits.actions.len() >= 8, "{:?}", app.hits.actions.len());
        let first = app.hits.actions[0];
        assert_eq!(first.1, ActionHit::Copy);
        let buf = terminal.backend().buffer();
        let y = 11u16;
        let line: String = (first.0.x..first.0.x + first.0.width)
            .map(|x| buf[(x, y)].symbol().to_string())
            .collect();
        assert!(line.trim() == "Copy", "첫 클릭 영역은 Copy: {line:?}");
    }

    #[test]
    fn function_bar_puts_each_key_in_its_own_cell() {
        let row = bar_row(110, 12);
        let text: String = row.iter().map(|(s, _)| s.as_str()).collect();
        assert!(text.starts_with("F1 "), "바는 F1 로 시작한다: {text:?}");
        // 칸 위치로 찾는다(칸 위치와 문자열 위치는 다를 수 있다).
        let cols = |needle: &str| -> Vec<usize> {
            let n = needle.chars().count();
            (0..row.len().saturating_sub(n))
                .filter(|&i| {
                    row[i..i + n]
                        .iter()
                        .map(|(s, _)| s.as_str())
                        .collect::<String>()
                        == needle
                })
                .collect()
        };
        // F1·F2(지정된 핫키)는 테마 색 그대로 — 키 블록 뒤 라벨 영역이 바탕색이다.
        // (키 블록 자체는 흰색이므로 라벨 영역으로 구분한다.)
        let label_bg =
            |key: &str, span: usize| -> ratatui::style::Color { row[cols(key)[0] + span + 1].1 };
        for (key, span) in [("F1", 2), ("F2", 2)] {
            assert_ne!(
                label_bg(key, span),
                FKEY_CELL_BG,
                "{key} 의 라벨 영역은 바탕색(지정 키는 예전 모양)"
            );
        }
        for (key, span) in [("F3", 2), ("F9", 2), ("Setup", 4)] {
            assert_eq!(label_bg(key, span), FKEY_CELL_BG, "{key} 는 라벨까지 흰 칸");
        }
        // F10/F11/F12 는 하단 액션 바에 있으므로 상단에서 뺐다.
        for key in ["F10", "F11", "F12"] {
            assert!(
                cols(key).is_empty(),
                "{key} 는 상단 바에 없어야 한다: {text:?}"
            );
        }
        // 칸 경계는 얇은 세로줄 글자 한 칸씩.
        let seps: Vec<usize> = cols(FKEY_CELL_SEP);
        assert!(seps.len() >= 5, "칸 경계가 있어야 한다: {text:?}");
        let f3 = cols("F3")[0];
        let f4 = cols("F4")[0];
        assert_eq!(
            seps.iter().filter(|c| **c > f3 && **c < f4).count(),
            1,
            "F3 과 F4 사이는 얇은 한 줄뿐"
        );
    }

    /// 네트워크 창은 넓으면 오른쪽, 좁으면 하단에 붙는다.
    #[test]
    fn split_net_pane_goes_right_when_wide_and_bottom_when_narrow() {
        // 넓은 화면: 로컬 | 네트워크(오른쪽), 높이는 그대로.
        let (local, net) = split_net_pane(Rect::new(0, 0, 140, 40));
        assert_eq!((local.x, local.y, local.height), (0, 0, 40));
        assert_eq!((net.x, net.height), (local.width, 40));
        assert_eq!(local.width + net.width, 140);
        assert_eq!(net.width, 70);

        // 좁은 화면: 로컬 위 / 네트워크 아래(하단), 폭은 그대로.
        let (local, net) = split_net_pane(Rect::new(0, 0, 90, 30));
        assert_eq!((local.x, local.width), (0, 90));
        assert_eq!((net.x, net.y, net.width), (0, local.height, 90));
        assert_eq!(local.height + net.height, 30);
        assert_eq!(net.height, 15);

        // 아주 넓어도 네트워크 창은 최대 폭(90)을 넘지 않는다.
        let (_, net) = split_net_pane(Rect::new(0, 0, 300, 40));
        assert_eq!(net.width, 90);

        // 아주 낮으면 하단 창 높이가 최소(8)로 줄고 로컬은 최소 4줄을 남긴다.
        let (local, net) = split_net_pane(Rect::new(0, 0, 80, 12));
        assert_eq!(net.height, 8);
        assert_eq!(local.height, 4);

        // 경계: 폭 119 는 하단, 120 은 오른쪽.
        assert_eq!(split_net_pane(Rect::new(0, 0, 119, 40)).1.width, 119);
        assert_eq!(split_net_pane(Rect::new(0, 0, 120, 40)).1.height, 40);
    }

    /// 짝 고르기 중 로컬 목록이 선택 목적지일 때는 커서가 노란 배경, 평소 선택은 빨간 배경.
    #[test]
    fn local_pick_counterpart_cursor_is_yellow_instead_of_red() {
        let dir = std::env::temp_dir().join(format!("ndir_lpickcursor_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let idx = app
            .view
            .iter()
            .position(|i| app.all[*i].name == "a.txt")
            .unwrap();
        app.sel = idx;
        let e = app.all[app.view[idx]].clone();
        let line = entry_line(&app, &e, 60, true);
        assert_eq!(line.style.bg, Some(Color::Red), "평소 선택은 빨간 배경");
        // 원격 원본 → 로컬에서 고르기(picker_is_local).
        app.compare_pick = Some(crate::remote_ui::ComparePick {
            want_dir: false,
            source_name: "a.txt".to_string(),
            source_path: "/remote/a.txt".to_string(),
            from_local: false,
        });
        let line = entry_line(&app, &e, 60, true);
        assert_eq!(
            line.style.bg,
            Some(Color::LightYellow),
            "선택 목적지 커서는 노란 배경"
        );
        // 테마의 hotkey 색을 바꿔도 짝 고르기 커서는 고정 노란색 그대로다.
        app.cfg.theme.fkey_key = crate::config::ColorName::Red;
        let line = entry_line(&app, &e, 60, true);
        assert_eq!(
            line.style.bg,
            Some(Color::LightYellow),
            "테마와 무관하게 고정 노란색"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
