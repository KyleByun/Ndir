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
    let time = if e.is_parent {
        String::new()
    } else {
        e.short_time()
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
    if rest >= 33 {
        let name_w = rest.saturating_sub(22);
        spans.push(Span::styled(pad(&name, name_w), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&size, 9), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&time, 11), fg));
    } else if rest >= 22 {
        let name_w = rest.saturating_sub(10);
        spans.push(Span::styled(pad(&name, name_w), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&size, 9), fg));
    } else {
        spans.push(Span::styled(pad(&name, rest), fg));
    }
    let style = if selected {
        Style::default().bg(color(app.cfg.theme.sel_bg))
    } else {
        Style::default()
    };
    if selected {
        for s in spans.iter_mut() {
            *s = Span::styled(
                s.content.to_string(),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            );
        }
    }
    Line::from(spans).style(style)
}

pub fn draw(app: &mut App, frame: &mut Frame) {
    let area = frame.area();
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
    draw_list(app, frame, rows[2]);
    if status_h > 0 {
        draw_status(app, frame, rows[3]);
    }
    if action_h > 0 {
        draw_action_bar(app, frame, rows[4]);
    }

    if let Some(task) = &app.task {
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
}

fn draw_fkey_bar(app: &mut App, frame: &mut Frame, area: Rect) {
    let t = &app.cfg.theme;
    let bg = color(t.fkey_bg);
    frame.render_widget(Paragraph::new("").style(Style::default().bg(bg)), area);
    let key_style = Style::default()
        .bg(color(t.fkey_fg))
        .fg(color(ColorName::Black))
        .add_modifier(Modifier::BOLD);
    let name_style = Style::default().bg(bg).fg(color(t.fkey_fg));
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
            items.push(("F10".into(), "NCD".into(), KeyHit::Mcd));
            // 맥에서는 F11/F12 가 시스템 볼륨 키라서 Ctrl 조합으로 안내한다.
            #[cfg(target_os = "macos")]
            {
                items.push(("C-Q".into(), "QCD".into(), KeyHit::Qcd));
                items.push(("C-O".into(), "Menu".into(), KeyHit::Menu));
            }
            #[cfg(not(target_os = "macos"))]
            {
                items.push(("F11".into(), "QCD".into(), KeyHit::Qcd));
                items.push(("F12".into(), "Menu".into(), KeyHit::Menu));
            }
            items.push(("S-F1".into(), "Setup".into(), KeyHit::Settings));
        }
        BarMod::Shift => {
            for n in 1..=9 {
                let idx = crate::config::slot_index(crate::config::HotkeyKind::Shift, n);
                let cmd = app.cfg.hotkeys.get(idx).cloned().unwrap_or_default();
                let label = if n == 1 {
                    "Setup".to_string()
                } else {
                    hotkey_label(&cmd)
                };
                items.push((format!("S-F{n}"), label, KeyHit::Shift(n)));
            }
        }
        BarMod::Ctrl => {
            for n in 1..=9 {
                let idx = crate::config::slot_index(crate::config::HotkeyKind::Ctrl, n);
                let cmd = app.cfg.hotkeys.get(idx).cloned().unwrap_or_default();
                items.push((format!("C-F{n}"), hotkey_label(&cmd), KeyHit::Ctrl(n)));
            }
        }
        BarMod::Alt => {}
    }

    let tag = match app.bar_mod {
        BarMod::Plain => String::new(),
        BarMod::Shift => " [SHIFT]".to_string(),
        BarMod::Ctrl => " [CTRL]".to_string(),
        BarMod::Alt => " [ALT] Alt-F find history   Alt-R refresh   Ctrl-F1..F9 hotkeys".to_string(),
    };
    if !tag.is_empty() {
        let style = Style::default()
            .bg(bg)
            .fg(color(app.cfg.theme.fkey_key))
            .add_modifier(Modifier::BOLD);
        frame.buffer_mut().set_string(x, area.y, &tag, style);
        x += tag.width() as u16 + 1;
    }

    for (key, label, hit) in items {
        if x >= end {
            break;
        }
        let kw = key.width() as u16;
        let label_w = label.width() as u16;
        let total = kw + label_w + 2;
        if x + total > end {
            // 자리가 모자라면 마지막 항목은 키만 보여줘도 단축키는 알 수 있게 한다.
            if x + kw + 1 <= end {
                frame
                    .buffer_mut()
                    .set_string(x, area.y, &format!("{key} "), key_style);
                app.hits
                    .fkeys
                    .push((Rect::new(x, area.y, kw + 1, 1), hit));
            }
            break;
        }
        frame.buffer_mut().set_string(x, area.y, &key, key_style);
        frame
            .buffer_mut()
            .set_string(x + kw, area.y, &format!(" {label} "), name_style);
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

fn draw_path_bar(app: &mut App, frame: &mut Frame, area: Rect) {
    let t = &app.cfg.theme;
    let bg = color(t.path_bg);
    let style = Style::default().bg(bg).fg(color(t.path_fg));
    let mut path = fsutil::short_path(&app.cwd);
    if !path.ends_with('/') && !path.ends_with('\\') {
        path.push('/');
    }
    let left = match app.filter.as_deref() {
        Some(f) if !f.is_empty() => format!(" Path {path}*  [filter: {f}] "),
        _ => format!(" Path {path}* "),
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

fn draw_list(app: &mut App, frame: &mut Frame, area: Rect) {
    if area.width == 0 || area.height == 0 {
        app.hits.list = area;
        app.hits.col_w = 0;
        app.hits.list_height = area.height;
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
        let line = entry_line(app, e, w as usize, selected);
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

fn draw_action_bar(app: &mut App, frame: &mut Frame, area: Rect) {
    let t = &app.cfg.theme;
    let bg = color(t.action_bg);
    let style = Style::default().bg(bg).fg(color(t.action_fg));
    frame.render_widget(Paragraph::new("").style(Style::default().bg(bg)), area);
    let key_style = Style::default()
        .bg(bg)
        .fg(color(t.action_key))
        .add_modifier(Modifier::BOLD);
    let mut x = area.x;
    let end = area.x + area.width;
    app.hits.actions.clear();
    let lead = "Ctrl ";
    if area.width >= 20 {
        frame
            .buffer_mut()
            .set_string(x, area.y, lead, key_style);
        x += lead.width() as u16;
    }
    let hints: [(ActionHit, &str); 3] = [
        (ActionHit::Mcd, "F10 NCD"),
        #[cfg(target_os = "macos")]
        (ActionHit::Qcd, "C-Q QCD"),
        #[cfg(not(target_os = "macos"))]
        (ActionHit::Qcd, "F11 QCD"),
        #[cfg(target_os = "macos")]
        (ActionHit::Menu, "C-O Menu"),
        #[cfg(not(target_os = "macos"))]
        (ActionHit::Menu, "F12 Menu"),
    ];
    let hint_text = hints
        .iter()
        .map(|(_, s)| format!(" {s} "))
        .collect::<String>();
    let hint_w = hint_text.width() as u16;
    let show_hints = area.width >= 70;
    let limit = if show_hints {
        end.saturating_sub(hint_w)
    } else {
        end
    };
    for (hit, key, label) in ACTIONS {
        let seg = format!("{key} {label}  ");
        let w = seg.width() as u16;
        if x + w > limit {
            break;
        }
        let rect = Rect::new(x, area.y, w, 1);
        let key_text = format!("{key} ");
        frame
            .buffer_mut()
            .set_string(x, area.y, &key_text, key_style);
        let label_text = format!("{label}  ");
        frame.buffer_mut().set_string(
            x + key_text.width() as u16,
            area.y,
            &label_text,
            style,
        );
        app.hits.actions.push((rect, *hit));
        x += w;
    }
    if show_hints {
        let mut hx = end.saturating_sub(hint_w);
        for (hit, text) in hints {
            let seg = format!(" {text} ");
            let w = seg.width() as u16;
            frame.buffer_mut().set_string(hx, area.y, &seg, style);
            app.hits.actions.push((Rect::new(hx, area.y, w, 1), hit));
            hx += w;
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

