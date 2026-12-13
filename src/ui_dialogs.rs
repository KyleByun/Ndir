use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use std::path::Path;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Modal};
use crate::config::ColorName;
use crate::settings::{ColorTarget, DisplayItem, SettingsTab};
use crate::task::TaskHandle;
use crate::fsutil::size_with_unit;
use crate::ui::color;

fn popup_style(app: &App) -> Style {
    Style::default()
        .bg(color(app.cfg.theme.fkey_bg))
        .fg(Color::White)
}

fn sel_style(app: &App) -> Style {
    Style::default()
        .bg(color(app.cfg.theme.sel_bg))
        .fg(Color::White)
        .add_modifier(Modifier::BOLD)
}

fn popup_rect(area: Rect, w: u16, h: u16) -> Rect {
    // 테두리가 잘리지 않도록 최소 2x2 를 보장하고 화면 안에 가둔다.
    let w = w.max(2).min(area.width);
    let h = h.max(2).min(area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

/// 포커스가 없는 영역의 선택 항목 표시.
fn unfocused_style() -> Style {
    Style::default()
        .fg(Color::LightCyan)
        .add_modifier(Modifier::BOLD)
}

/// 팝업 주변 1칸까지 같은 배경으로 덮는다.
///
/// 아래 레이어에 2칸 글리프(한글 등)가 있으면 ratatui 의 diff 가 넓은 글리프의
/// 두 번째 칸을 "터미널이 알아서 덮을 것"으로 보고 건너뛴다. 그래서 팝업 테두리가
/// 바로 그 칸에 걸리면 `┌`/`│` 를 보내지 않아 프레임이 사라져 보인다.
/// 주변 1칸을 먼저 덮어 넓은 글리프를 없애면 테두리가 정상 출력된다.
fn clear_padded(frame: &mut Frame, app: &App, rect: Rect) {
    let area = frame.area();
    let x = rect.x.saturating_sub(1).max(area.x);
    let y = rect.y.saturating_sub(1).max(area.y);
    let right = (rect.x + rect.width).saturating_add(1).min(area.right());
    let bottom = (rect.y + rect.height).saturating_add(1).min(area.bottom());
    let outer = Rect::new(x, y, right.saturating_sub(x), bottom.saturating_sub(y));
    if outer.is_empty() {
        return;
    }
    frame.render_widget(Clear, outer);
    frame.render_widget(Paragraph::new("").style(popup_style(app)), outer);
}

/// 테두리 안쪽 그리기 영역. 테두리와 겹치지 않게 항상 1칸 안쪽에서 시작한다.
fn inner_of(rect: Rect) -> Rect {
    Rect::new(
        rect.x.saturating_add(1),
        rect.y.saturating_add(1),
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(2),
    )
}

/// 팝업 제목 규칙 — `[ 이름 ]  Key: action  Key: action`.
/// 모든 팝업이 같은 모양을 쓰도록 이 함수만 거친다(2026-12-13 사용자 요청).
fn popup_title(name: &str, keys: &[(&str, &str)]) -> String {
    let mut s = format!("[ {name} ]");
    for (key, action) in keys {
        s.push_str(&format!("  {key}: {action}"));
    }
    s
}

fn frame_block<'a>(app: &App, title: &'a str) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::White))
        .title(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(color(app.cfg.theme.fkey_key))
                .add_modifier(Modifier::BOLD),
        ))
        .style(popup_style(app))
}

fn trunc(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

fn adjust_offset(sel: usize, offset: &mut usize, height: usize) {
    if height == 0 {
        return;
    }
    if sel < *offset {
        *offset = sel;
    }
    if sel >= *offset + height {
        *offset = sel + 1 - height;
    }
}

pub fn draw_modal(app: &mut App, frame: &mut Frame) {
    let area = frame.area();
    let modal = std::mem::replace(&mut app.modal, Modal::None);
    match modal {
        Modal::Input(st) => {
            draw_input(app, frame, area, &st);
            app.modal = Modal::Input(st);
        }
        Modal::Confirm(st) => {
            draw_confirm(app, frame, area, &st);
            app.modal = Modal::Confirm(st);
        }
        Modal::ChooseDir(st) => {
            draw_choose_dir(app, frame, area, &st);
            app.modal = Modal::ChooseDir(st);
        }
        Modal::Conflict(st) => {
            draw_conflict(app, frame, area, &st);
            app.modal = Modal::Conflict(st);
        }
        Modal::View(st) => {
            draw_view(app, frame, area, &st);
            app.modal = Modal::View(st);
        }
        Modal::Zip(st) => {
            draw_zip(app, frame, area, &st);
            app.modal = Modal::Zip(st);
        }
        Modal::Find(st) => {
            draw_find(app, frame, area, &st);
            app.modal = Modal::Find(st);
        }
        Modal::FindResults(mut st) => {
            let before = st.hits.len();
            st.pump();
            // 결과 개수를 찾기 기록에 반영한다(완료된 순간 한 번만).
            if st.done && before != st.hits.len() {
                app.sync_find_hits(&st);
            }
            draw_find_results(app, frame, area, &st);
            app.modal = Modal::FindResults(st);
        }
        Modal::FindHistory(st) => {
            draw_find_history(app, frame, area, &st);
            app.modal = Modal::FindHistory(st);
        }
        Modal::Mcd(mut st) => {
            draw_mcd(app, frame, area, &mut st);
            app.modal = Modal::Mcd(st);
        }
        Modal::Qcd(st) => {
            draw_qcd(app, frame, area, &st);
            app.modal = Modal::Qcd(st);
        }
        Modal::Drives(st) => {
            draw_drives(app, frame, area, &st);
            app.modal = Modal::Drives(st);
        }
        Modal::Menu(st) => {
            draw_menu(app, frame, area, &st);
            app.modal = Modal::Menu(st);
        }
        Modal::Settings(st) => {
            draw_settings(app, frame, area, &st);
            app.modal = Modal::Settings(st);
        }
        Modal::Help(st) => {
            draw_help(app, frame, area, &st);
            app.modal = Modal::Help(st);
        }
        Modal::Message(st) => {
            draw_message(app, frame, area, &st);
            app.modal = Modal::Message(st);
        }
        Modal::None => {}
    }
}

fn draw_input(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::InputState) {
    if area.height == 0 {
        return;
    }
    // 검색어·압축 이름 입력은 화면 가운데 작은 상자로 띄운다.
    let boxed_title = match &st.kind {
        crate::app::InputKind::ViewSearch => Some(popup_title(
            "Search",
            &[("Enter", "find"), ("Esc", "close")],
        )),
        crate::app::InputKind::ZipName { .. } => Some(popup_title(
            "Compress",
            &[("Enter", "compress"), ("Esc", "cancel")],
        )),
        _ => None,
    };
    if let Some(title) = boxed_title {
        draw_center_box(app, frame, area, st, &title);
        return;
    }
    let hint = match st.kind {
        crate::app::InputKind::Hotkey(_) => Some(
            "%F selected file (quoted)  %D current dir (quoted)  %f/%d same without quotes",
        ),
        crate::app::InputKind::Command => {
            Some("%F/%D insert the selected file / current dir   Up/Down = history")
        }
        _ => None,
    };
    let hint_h = if hint.is_some() && area.height >= 3 { 1 } else { 0 };
    let y = area.y + area.height - 1;
    if let Some(text) = hint {
        if hint_h > 0 {
            let hr = Rect::new(area.x, y - 1, area.width, 1);
            let hstyle = Style::default()
                .bg(color(app.cfg.theme.fkey_bg))
                .fg(Color::LightCyan);
            clear_padded(frame, app, hr);
            frame.render_widget(Paragraph::new("").style(hstyle), hr);
            frame.buffer_mut().set_string(
                hr.x,
                hr.y,
                &trunc(&format!(" {text} "), hr.width as usize),
                hstyle,
            );
        }
    }
    let rect = Rect::new(area.x, y, area.width, 1);
    let style = Style::default()
        .bg(color(app.cfg.theme.fkey_bg))
        .fg(Color::White);
    clear_padded(frame, app, rect);
    frame.render_widget(Paragraph::new("").style(style), rect);
    let title = format!(" {}: ", st.title);
    let tw = title.width() as u16;
    frame
        .buffer_mut()
        .set_string(rect.x, y, &title, style.add_modifier(Modifier::BOLD));
    let shown = trunc(&st.text, (rect.width.saturating_sub(tw + 1)) as usize);
    frame.buffer_mut().set_string(rect.x + tw, y, &shown, style);
    let before: String = st.text.chars().take(st.cursor).collect();
    let cx = rect.x + tw + before.width() as u16;
    if cx < rect.x + rect.width {
        frame.set_cursor_position((cx, y));
    }
}

/// 화면 가운데의 한 줄 입력 상자(뷰어 검색·압축 이름).
fn draw_center_box(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::InputState, title: &str) {
    let w = 58.min(area.width.saturating_sub(4)).max(20);
    let rect = popup_rect(area, w, 3);
    clear_padded(frame, app, rect);
    frame.render_widget(frame_block(app, title), rect);
    let inner = Rect::new(rect.x + 1, rect.y + 1, rect.width.saturating_sub(2), 1);
    let style = popup_style(app);
    frame.render_widget(Paragraph::new("").style(style), inner);
    let shown = trunc(&st.text, inner.width as usize);
    if !shown.is_empty() {
        frame.buffer_mut().set_string(inner.x, inner.y, &shown, style);
    }
    let before: String = st.text.chars().take(st.cursor).collect();
    let cx = inner.x + before.width() as u16;
    if cx < inner.x + inner.width {
        frame.set_cursor_position((cx, inner.y));
    }
}

fn draw_confirm(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::app::ConfirmState,
) {
    let w = 62.min(area.width);
    let lines = st.message.lines().count() as u16;
    let h = (lines + 5).min(area.height);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    let title = popup_title(&st.title, &[("Enter", "yes"), ("Esc", "no")]);
    frame.render_widget(frame_block(app, &title), rect);
    let inner = Rect::new(rect.x + 2, rect.y + 1, rect.width.saturating_sub(4), rect.height.saturating_sub(2));
    let body = Paragraph::new(st.message.clone())
        .style(popup_style(app))
        .wrap(Wrap { trim: false });
    frame.render_widget(body, inner);
    let hint = Line::from(vec![
        Span::styled(
            " Enter/Y ",
            Style::default()
                .bg(color(app.cfg.theme.fkey_key))
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" Yes   ", popup_style(app)),
        Span::styled(
            " Esc/N ",
            Style::default()
                .bg(color(app.cfg.theme.fkey_key))
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" No    ", popup_style(app)),
    ]);
    let y = rect.y + rect.height.saturating_sub(3);
    frame.render_widget(
        Paragraph::new(hint).style(popup_style(app)),
        Rect::new(rect.x + 2, y, rect.width.saturating_sub(4), 1),
    );
}

fn draw_choose_dir(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::app::ChooseDirState,
) {
    // 좁은 화면에서도 프레임이 남도록 여백을 먼저 확보한다.
    let w = area.width.saturating_sub(6).clamp(24, 78).min(area.width);
    let want = (st.choices.len() as u16).saturating_add(9).clamp(10, 26);
    let h = want.min(area.height.saturating_sub(2)).max(6).min(area.height);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    let title = match &st.mode {
        crate::app::ChooseDirMode::Copy => {
            popup_title("Copy To", &[("Enter", "start"), ("Esc", "cancel")])
        }
        crate::app::ChooseDirMode::Move => {
            popup_title("Move To", &[("Enter", "start"), ("Esc", "cancel")])
        }
        crate::app::ChooseDirMode::ExtractZip { archive, .. } => popup_title(
            &format!(
                "Extract {}",
                trunc(
                    &archive
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    (w as usize).saturating_sub(30)
                )
            ),
            &[("Enter", "extract"), ("Esc", "back")],
        ),
    };
    frame.render_widget(frame_block(app, &title), rect);
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let text_w = inner.width as usize;

    let mut lines: Vec<Line> = Vec::new();
    let mut sel_line = 0usize;
    let recent_n = st
        .choices
        .iter()
        .filter(|c| c.kind == crate::app::ChoiceKind::Recent)
        .count();
    lines.push(Line::from(Span::styled(
        pad_name(&format!(" Recent targets ({recent_n}/15)"), text_w),
        Style::default()
            .fg(color(app.cfg.theme.fkey_key))
            .add_modifier(Modifier::BOLD),
    )));
    for (i, c) in st.choices.iter().enumerate() {
        if c.kind == crate::app::ChoiceKind::Drive
            && (i == 0 || st.choices[i - 1].kind == crate::app::ChoiceKind::Recent)
        {
            lines.push(Line::from(" ".repeat(text_w)));
            lines.push(Line::from(Span::styled(
                pad_name(" Drives", text_w),
                Style::default()
                    .fg(color(app.cfg.theme.fkey_key))
                    .add_modifier(Modifier::BOLD),
            )));
        }
        if i == st.sel {
            sel_line = lines.len();
        }
        lines.push(Line::from(Span::styled(
            pad_name(&format!("  {}", crate::fsutil::short_path(&c.path)), text_w),
            popup_style(app),
        )));
    }
    if st.choices.is_empty() {
        lines.push(Line::from(Span::styled(
            pad_name("  (no targets)", text_w),
            popup_style(app),
        )));
    }
    let sel_line = sel_line.min(lines.len().saturating_sub(1));

    let view_h = inner.height.saturating_sub(3).max(1) as usize;
    let mut offset = 0usize;
    if sel_line >= view_h {
        offset = sel_line + 1 - view_h;
    }
    let visible: Vec<Line> = lines
        .into_iter()
        .skip(offset)
        .take(view_h)
        .enumerate()
        .map(|(k, line)| {
            if offset + k == sel_line {
                Line::from(
                    line.spans
                        .iter()
                        .map(|s| Span::styled(s.content.to_string(), sel_style(app)))
                        .collect::<Vec<_>>(),
                )
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(
        Paragraph::new(visible).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, view_h as u16),
    );

    let input_y = inner.y + inner.height.saturating_sub(2);
    let input_style = Style::default().bg(Color::Black).fg(Color::White);
    frame.render_widget(
        Paragraph::new("").style(input_style),
        Rect::new(inner.x, input_y, inner.width, 1),
    );
    let label = " Target: ";
    frame
        .buffer_mut()
        .set_string(inner.x, input_y, label, input_style);
    let label_w = label.width().min(text_w);
    let avail = text_w.saturating_sub(label_w + 1);
    let text = trunc(&st.input, avail);
    frame
        .buffer_mut()
        .set_string(inner.x + label_w as u16, input_y, &text, input_style);
    let cx = inner.x + label_w as u16 + st.cursor.min(avail) as u16;
    frame.set_cursor_position((
        cx.min(inner.x + inner.width.saturating_sub(1)),
        input_y,
    ));

    let hint = match &st.mode {
        crate::app::ChooseDirMode::ExtractZip { .. } => {
            "Up/Down select  Enter extract  Esc back to the archive"
        }
        _ => "Up/Down select  Enter start  Esc cancel",
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(hint, text_w),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}


fn draw_conflict(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::app::ConflictState,
) {
    let rect = popup_rect(area, 68.min(area.width), 14.min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(app, &popup_title("Conflict", &[("Up/Down", "choose"), ("Enter", "apply"), ("Esc", "cancel")])),
        rect,
    );
    let inner = Rect::new(rect.x + 2, rect.y + 1, rect.width.saturating_sub(4), rect.height.saturating_sub(2));
    let mut lines = Vec::new();
    lines.push(Line::from(Span::styled("Source", Style::default().fg(color(app.cfg.theme.fkey_key)))));
    lines.push(Line::from(format!("  {}", trunc(&st.src.display().to_string(), inner.width as usize - 2))));
    lines.push(Line::from(Span::styled("Target", Style::default().fg(color(app.cfg.theme.fkey_key)))));
    lines.push(Line::from(format!("  {}", trunc(&st.dst.display().to_string(), inner.width as usize - 2))));
    lines.push(Line::from(""));
    let opts = ["Overwrite", "Overwrite all", "Skip", "Skip all", "Cancel"];
    for (i, o) in opts.iter().enumerate() {
        let text = pad_name(&format!(" {i}. {o} "), inner.width as usize);
        let style = if i == st.sel {
            sel_style(app)
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
}

fn draw_view(app: &App, frame: &mut Frame, area: Rect, st: &crate::viewer::ViewState) {
    clear_padded(frame, app, area);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                &format!("Viewer {}", trunc(&st.title, area.width as usize - 26)),
                &[("Esc", "close")],
            ),
        ),
        area,
    );
    let inner = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(3));
    let gutter_w = line_number_width(st.lines.len()).min(inner.width);
    let gutter = Rect::new(inner.x, inner.y, gutter_w, inner.height);
    let text_area = Rect::new(
        inner.x + gutter_w,
        inner.y,
        inner.width.saturating_sub(gutter_w),
        inner.height,
    );
    draw_line_numbers(frame, gutter, st.top, st.lines.len());
    let lines: Vec<Line> = (0..text_area.height as usize)
        .filter_map(|i| {
            let line_no = st.top + i;
            st.lines
                .get(line_no)
                .map(|_| styled_view_line(app, st, line_no, text_area.width as usize))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), text_area);
    let position = if st.hex {
        format!(" hex line {} / {}", st.top + 1, st.lines.len())
    } else {
        format!(" line {} / {}", st.top + 1, st.lines.len())
    };
    let footer = if st.query.is_empty() {
        format!("{position}  Ctrl-F search  Up/Down PgUp/PgDn  Left/Right  Esc close")
    } else {
        let found = if st.hits.is_empty() {
            format!("  /{}/  no match", st.query)
        } else {
            format!("  /{}/  {} of {}", st.query, st.cur + 1, st.hits.len())
        };
        format!("{position}{found}  F3 next  F4 prev  Ctrl-F find")
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&footer, area.width as usize - 2),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(area.x + 1, area.y + area.height - 2, area.width.saturating_sub(2), 1),
    );
}

/// 라인번호 바의 폭: 자리수 + 양쪽 여백 한 칸.
fn line_number_width(total: usize) -> u16 {
    let digits = total.max(1).to_string().chars().count().max(3);
    (digits + 2) as u16
}

/// 왼쪽 라인번호 바. 진한 회색 배경에 흰 숫자를 오른쪽 정렬로 그린다.
fn draw_line_numbers(frame: &mut Frame, rect: Rect, top: usize, total: usize) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let style = Style::default().bg(Color::DarkGray).fg(Color::White);
    let width = rect.width as usize;
    let lines: Vec<Line> = (0..rect.height as usize)
        .map(|i| {
            let n = top + i + 1;
            let text = if n <= total {
                format!("{:>width$} ", n, width = width.saturating_sub(1))
            } else {
                " ".repeat(width)
            };
            Line::from(Span::styled(text, style))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).style(style), rect);
}

/// 뷰어 한 줄을 화면 폭에 맞춰 자르고, 검색 결과는 색으로 표시한다.
fn styled_view_line(app: &App, st: &crate::viewer::ViewState, line_no: usize, width: usize) -> Line<'static> {
    let base = Style::default().fg(Color::White);
    let hit_style = Style::default()
        .fg(color(app.cfg.theme.marked))
        .add_modifier(Modifier::BOLD);
    let current_style = Style::default()
        .bg(color(app.cfg.theme.sel_bg))
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let chars: Vec<char> = st.lines[line_no].chars().skip(st.hscroll).collect();
    let total = chars.len().min(width);
    let text_of = |a: usize, b: usize| -> String {
        chars[a.min(chars.len())..b.min(chars.len())].iter().collect()
    };
    let first = st.hits.partition_point(|h| h.line < line_no);
    let end = st.hits.partition_point(|h| h.line <= line_no);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut pos = 0usize;
    for (k, hit) in st.hits[first..end].iter().enumerate() {
        let start = hit.start.saturating_sub(st.hscroll);
        if start >= total {
            break;
        }
        let start = start.max(pos);
        let stop = (hit.start + hit.len).saturating_sub(st.hscroll).min(total);
        if start > pos {
            spans.push(Span::styled(text_of(pos, start), base));
        }
        if stop > start {
            let style = if first + k == st.cur { current_style } else { hit_style };
            spans.push(Span::styled(text_of(start, stop), style));
        }
        pos = stop.max(pos);
    }
    if pos < total {
        spans.push(Span::styled(text_of(pos, total), base));
    }
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    Line::from(spans)
}

fn draw_zip(app: &App, frame: &mut Frame, area: Rect, st: &crate::viewer::ZipState) {
    clear_padded(frame, app, area);
    let title = popup_title(
        &format!(
            "Archive {} ({} entries)",
            trunc(&st.path.display().to_string(), area.width as usize - 34),
            st.entries.len()
        ),
        &[("e", "extract"), ("Esc", "close")],
    );
    frame.render_widget(frame_block(app, &title), area);
    // 아래 두 줄은 선택 요약과 키 안내가 쓴다.
    let inner = Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(4),
    );
    let h = inner.height.max(1) as usize;
    let offset = {
        let mut off = st.offset;
        adjust_offset(st.sel, &mut off, h);
        off
    };
    let mut lines: Vec<Line> = Vec::new();
    for (i, e) in st.entries.iter().skip(offset).take(h).enumerate() {
        let selected = offset + i == st.sel;
        let marked = st.marked.contains(&e.name);
        let style = if selected {
            sel_style(app)
        } else if marked {
            Style::default()
                .fg(color(app.cfg.theme.marked))
                .add_modifier(Modifier::BOLD)
        } else if e.is_dir {
            Style::default().fg(color(app.cfg.theme.dir))
        } else {
            Style::default().fg(Color::White)
        };
        let size = if e.is_dir {
            "<DIR>".to_string()
        } else {
            size_with_unit(e.size)
        };
        let ratio = if e.size == 0 {
            0
        } else {
            (e.compressed * 100 / e.size).min(999)
        };
        let tag = if marked { "*" } else { " " };
        let name_w = inner.width.saturating_sub(25) as usize;
        let text = format!(
            "{}{} {:>10} {:>3}%",
            tag,
            pad_name(&e.name, name_w),
            size,
            ratio
        );
        lines.push(Line::from(Span::styled(
            pad_name(&text, inner.width as usize),
            style,
        )));
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "(no entries)",
            Style::default().fg(Color::Gray),
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);

    let (count, bytes) = st.marked_summary();
    let summary = if st.marked.is_empty() {
        format!(" Selected: 0  (Space marks, a = all, e extracts everything) ")
    } else {
        format!(
            " Selected: {} file(s)  Size: {}  (e extracts only these) ",
            count,
            size_with_unit(bytes)
        )
    };
    let summary_style = if st.marked.is_empty() {
        Style::default().fg(Color::Gray)
    } else {
        Style::default()
            .fg(Color::LightCyan)
            .add_modifier(Modifier::BOLD)
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&summary, area.width as usize - 2),
            summary_style,
        ))
        .style(popup_style(app)),
        Rect::new(area.x + 1, area.y + area.height - 3, area.width.saturating_sub(2), 1),
    );

    let hint = " Up/Down move   Space mark   a all   e extract (pick folder)   Esc close ";
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(hint, area.width as usize - 2),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(area.x + 1, area.y + area.height - 2, area.width.saturating_sub(2), 1),
    );
}

fn pad_name(s: &str, w: usize) -> String {
    let t = trunc(s, w);
    let used = t.width();
    if used < w {
        format!("{}{}", t, " ".repeat(w - used))
    } else {
        t
    }
}

fn draw_mcd(app: &App, frame: &mut Frame, area: Rect, st: &mut crate::mcd::McdState) {
    clear_padded(frame, app, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Gray))
        .title(Span::styled(
            if st.pick {
                format!(
                    " {} ",
                    popup_title(
                        &format!(
                            "Select Folder {}",
                            trunc(&st.root.display().to_string(), area.width as usize - 30)
                        ),
                        &[("Enter", "move here"), ("Esc", "cancel")],
                    )
                )
            } else {
                format!(
                    " {} ",
                    popup_title(
                        &format!(
                            "NCD {}",
                            trunc(&st.root.display().to_string(), area.width as usize - 20)
                        ),
                        &[("Enter", "go"), ("Esc", "close")],
                    )
                )
            },
            Style::default()
                .fg(color(app.cfg.theme.fkey_key))
                .add_modifier(Modifier::BOLD),
        ))
        .style(Style::default().bg(Color::Black).fg(Color::White));
    frame.render_widget(block, area);
    let inner = Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(3),
    );
    let rows = st.visible();
    let h = inner.height.max(1) as usize;
    adjust_offset(st.sel, &mut st.offset, h);
    let tree_style = Style::default().fg(Color::DarkGray);
    let mut lines: Vec<Line> = Vec::new();
    for (i, r) in rows.iter().skip(st.offset).take(h).enumerate() {
        let selected = st.offset + i == st.sel;
        let marker = if r.has_children {
            if r.expanded {
                "▾ "
            } else {
                "▸ "
            }
        } else {
            "  "
        };
        let name = r
            .label
            .clone()
            .unwrap_or_else(|| {
                r.path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| r.path.display().to_string())
            });
        let text_w = inner.width as usize;
        let prefix_w = r.prefix.width() + 2;
        let name = trunc(&name, text_w.saturating_sub(prefix_w));
        let name_style = if selected {
            sel_style(app)
        } else if r.path == app.cwd {
            Style::default()
                .fg(color(app.cfg.theme.fkey_key))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(color(app.cfg.theme.dir))
        };
        let line_style = if selected { sel_style(app) } else { tree_style };
        let marker_style = if selected {
            sel_style(app)
        } else {
            Style::default().fg(Color::Gray)
        };
        let used = r.prefix.width() + 2 + name.width();
        let rest = text_w.saturating_sub(used);
        lines.push(Line::from(vec![
            Span::styled(r.prefix.clone(), line_style),
            Span::styled(marker, marker_style),
            Span::styled(name, name_style),
            Span::styled(" ".repeat(rest), name_style),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(Color::Black)),
        inner,
    );
    let hint = if !st.status.is_empty() {
        st.status.clone()
    } else if st.pick {
        "Up/Down move  Left up  Right expand  Enter select folder  Esc cancel".to_string()
    } else {
        "Up/Down move  Left collapse  Right expand  Enter go  F2 rescan  F3 drive  F6 rename  F7 mkdir  F8 delete  F9 size  Esc close".to_string()
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&hint, area.width as usize - 2),
            Style::default().fg(Color::Gray),
        )),
        Rect::new(area.x + 1, area.y + area.height - 2, area.width.saturating_sub(2), 1),
    );
}

fn draw_drives(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::DrivesState) {
    let rows = st.items.len().clamp(3, 16) as u16;
    let rect = popup_rect(area, 60.min(area.width), (rows + 3).min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(app, &popup_title("Drives", &[("Enter", "go"), ("Esc", "close")])),
        rect,
    );
    let inner = Rect::new(
        rect.x + 2,
        rect.y + 1,
        rect.width.saturating_sub(4),
        rect.height.saturating_sub(2),
    );
    let mut lines = Vec::new();
    for (i, path) in st.items.iter().enumerate() {
        let selected = i == st.sel;
        let label = if path == Path::new("/") {
            "/ (root)".to_string()
        } else {
            crate::fsutil::short_path(path)
        };
        let free = match crate::fsutil::free_space(path) {
            Some(f) => format!("  {}", crate::fsutil::size_with_unit(f)),
            None => String::new(),
        };
        let text = pad_name(&format!(" {label}{free}"), inner.width as usize);
        let style = if selected { sel_style(app) } else { popup_style(app) };
        lines.push(Line::from(Span::styled(text, style)));
    }
    let body_h = (inner.height as usize).saturating_sub(1).max(1);
    let start = st.sel.saturating_sub(body_h - 1);
    let visible: Vec<Line> = lines.into_iter().skip(start).take(body_h).collect();
    frame.render_widget(Paragraph::new(visible).style(popup_style(app)), inner);
    let hint = "Up/Down Enter go  Esc close";
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(hint, inner.width as usize),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

fn draw_qcd(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::QcdState) {
    let rect = popup_rect(area, 64.min(area.width), 15.min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title("QCD", &[("Up/Down", "slot"), ("Enter", "go"), ("a", "assign"), ("d", "clear"), ("Esc", "close")]),
        ),
        rect,
    );
    let inner = Rect::new(rect.x + 2, rect.y + 1, rect.width.saturating_sub(4), rect.height.saturating_sub(2));
    let mut lines = Vec::new();
    for i in 0..10 {
        let selected = i == st.sel;
        let path = app
            .cfg
            .qcd
            .get(i)
            .and_then(|p| p.as_ref())
            .map(|p| crate::fsutil::short_path(p))
            .unwrap_or_else(|| "(empty)".to_string());
        let text = pad_name(&format!(" {:>2}. {}", i + 1, path), inner.width as usize);
        let style = if selected { sel_style(app) } else { popup_style(app) };
        lines.push(Line::from(Span::styled(text, style)));
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
    let hint = "Up/Down Enter  a assign  d clear  Esc";
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(hint, inner.width as usize),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

/// 메뉴 항목 앞에 붙일 현재 상태 표시. View 메뉴에서 켜짐/꺼짐을 보여준다.
fn menu_check(app: &App, action: crate::app::MenuAction) -> Option<bool> {
    use crate::app::MenuAction as M;
    match action {
        M::Sort(k) => Some(app.cfg.sort == k),
        M::ToggleDesc => Some(app.cfg.descending),
        M::ToggleHidden => Some(app.cfg.show_hidden),
        M::ToggleAttrs => Some(app.cfg.show_attrs),
        M::ToggleExes => Some(app.cfg.exes_only),
        M::ToggleLower => Some(app.cfg.lowercase),
        M::Columns(n) => Some(app.cfg.columns == n),
        _ => None,
    }
}

fn draw_menu(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::MenuState) {
    use crate::app::MENU;
    let items = MENU[st.cat].1;
    let w = 46u16.min(area.width.saturating_sub(2));
    let is_view = MENU[st.cat].0 == "View";
    let state_rows = u16::from(is_view);
    let h = (items.len() as u16 + 4 + state_rows).min(area.height.saturating_sub(1));
    let x = area.x + 1;
    let y = area.y + 1;
    let rect = Rect::new(x, y, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title("Menu", &[("Left/Right", "category"), ("Up/Down", "item"), ("Enter", "run"), ("Esc", "close")]),
        ),
        rect,
    );
    let inner = Rect::new(
        rect.x + 2,
        rect.y + 1,
        rect.width.saturating_sub(4),
        rect.height.saturating_sub(2),
    );
    let mut tabs: Vec<Span> = Vec::new();
    for (i, (name, _)) in MENU.iter().enumerate() {
        let style = if i == st.cat {
            sel_style(app)
        } else {
            Style::default()
                .fg(color(app.cfg.theme.fkey_fg))
                .add_modifier(Modifier::BOLD)
        };
        tabs.push(Span::styled(format!(" {name} "), style));
    }
    let mut lines = vec![
        Line::from(tabs),
        Line::from(Span::styled(
            "─".repeat(inner.width as usize),
            Style::default().fg(color(app.cfg.theme.fkey_fg)),
        )),
    ];
    if is_view {
        lines.push(Line::from(Span::styled(
            trunc(&format!(" {} ", app.view_state_line()), inner.width as usize),
            Style::default().fg(Color::LightCyan),
        )));
    }
    for (i, (action, label)) in items.iter().enumerate() {
        let style = if i == st.item { sel_style(app) } else { popup_style(app) };
        let mark = match menu_check(app, *action) {
            Some(true) => "[x] ",
            Some(false) => "[ ] ",
            None => "    ",
        };
        lines.push(Line::from(Span::styled(
            pad_name(&format!(" {mark}{label} "), inner.width as usize),
            style,
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
}

/// 설정 창을 그린다. 왼쪽 탭 메뉴와 오른쪽 항목 목록으로 구성된다.
fn draw_settings(app: &App, frame: &mut Frame, area: Rect, st: &crate::settings::SettingsState) {
    let w = area.width.saturating_sub(6).clamp(40, 86);
    let h = area.height.saturating_sub(2).max(12);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                "Settings",
                &[("Left/Right", "pane"), ("Up/Down", "move"), ("Enter", "change"), ("Esc", "close")],
            ),
        ),
        rect,
    );
    let inner = Rect::new(
        rect.x + 2,
        rect.y + 1,
        rect.width.saturating_sub(4),
        rect.height.saturating_sub(2),
    );
    // 하단 두 줄은 상태 힌트와 설정 파일 경로가 쓴다.
    let body_h = inner.height.saturating_sub(2);
    let menu_w = 14u16.min(inner.width / 3);
    let left = Rect::new(inner.x, inner.y, menu_w, body_h);
    let right = Rect::new(
        inner.x + menu_w + 1,
        inner.y,
        inner.width.saturating_sub(menu_w + 1),
        body_h,
    );
    let mut tabs = Vec::new();
    for (i, tab) in SettingsTab::ALL.iter().enumerate() {
        let style = if i != st.tab {
            popup_style(app)
        } else if st.pane == crate::settings::SettingsPane::Menu {
            sel_style(app)
        } else {
            unfocused_style()
        };
        tabs.push(Line::from(Span::styled(format!(" {} ", tab.label()), style)));
    }
    frame.render_widget(Paragraph::new(tabs).style(popup_style(app)), left);

    // 두 영역 사이 구분선
    if body_h > 0 {
        let div_x = inner.x + menu_w;
        for y in inner.y..inner.y + body_h {
            frame
                .buffer_mut()
                .set_string(div_x, y, "│", Style::default().fg(Color::DarkGray));
        }
    }

    let rows = settings_rows(
        app,
        st,
        right.width,
        right.height,
        st.pane == crate::settings::SettingsPane::Content,
    );
    frame.render_widget(
        Paragraph::new(rows).style(popup_style(app)),
        Rect::new(right.x, right.y, right.width, right.height),
    );

    let status = if !st.status.is_empty() {
        format!(" {} ", st.status)
    } else if st.current_tab() == SettingsTab::Hotkeys {
        " %F = selected file (quoted), %D = current dir (quoted), %f/%d = raw ".to_string()
    } else {
        " Shift-F1 opens this dialog and cannot be reassigned ".to_string()
    };
    let path_line = format!(
        " File: {}  (theme + hotkeys + recent + QCD) ",
        crate::config::Config::path().display()
    );
    if body_h >= 1 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                trunc(&status, inner.width as usize),
                Style::default().fg(Color::Gray),
            ))
            .style(popup_style(app)),
            Rect::new(inner.x, inner.y + body_h, inner.width, 1),
        );
        frame.render_widget(
            Paragraph::new(Span::styled(
                trunc(&path_line, inner.width as usize),
                Style::default().fg(Color::LightCyan),
            ))
            .style(popup_style(app)),
            Rect::new(
                inner.x,
                inner.y + body_h + 1,
                inner.width,
                1,
            ),
        );
    }
    if let Some((target, idx)) = st.color_pick {
        draw_color_pick(app, frame, area, target, idx);
    }
}

/// 설정 탭별 항목 줄을 만든다.
fn settings_rows(
    app: &App,
    st: &crate::settings::SettingsState,
    width: u16,
    height: u16,
    focused: bool,
) -> Vec<Line<'static>> {
    let rows_h = height.max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    // 포커스가 없는 영역의 선택 줄은 배경 없이 색만 바꿔 구분한다.
    let sel = if focused {
        sel_style(app)
    } else {
        Style::default()
            .fg(Color::LightCyan)
            .add_modifier(Modifier::BOLD)
    };
    match st.current_tab() {
        SettingsTab::Display => {
            for (i, item) in DisplayItem::ALL.iter().enumerate() {
                let style = if i == st.row { sel } else { popup_style(app) };
                let text = format!(
                    " {} {}",
                    pad_name(item.label(), 22),
                    pad_name(&item.value(&app.cfg), 8)
                );
                lines.push(Line::from(Span::styled(
                    pad_name(&text, width as usize),
                    style,
                )));
            }
        }
        SettingsTab::Colors => {
            let off = st.row.saturating_sub(rows_h.saturating_sub(1));
            for (i, target) in ColorTarget::ALL.iter().enumerate().skip(off).take(rows_h) {
                let style = if i == st.row { sel } else { popup_style(app) };
                let c = target.get(&app.cfg);
                let text = format!(" {}", pad_name(target.label(), 23));
                let swatch = format!(" {}", pad_name(c.label(), 12));
                let block = Span::styled("████", Style::default().bg(color(c)).fg(color(c)));
                lines.push(Line::from(vec![
                    Span::styled(text, style),
                    block,
                    Span::styled(swatch, style),
                ]));
            }
        }
        SettingsTab::Hotkeys => {
            let off = st.row.saturating_sub(rows_h.saturating_sub(1));
            let slots = crate::config::HOTKEY_SLOTS;
            for (i, _) in (0..slots).enumerate().skip(off).take(rows_h) {
                let style = if i == st.row { sel } else { popup_style(app) };
                let label = st.hotkey_label(i);
                let cmd = app.cfg.hotkeys.get(i).cloned().unwrap_or_default();
                let shown = if let Some(fixed) = crate::config::fixed_hotkey(i) {
                    format!("(fixed: {fixed})")
                } else if cmd.is_empty() {
                    "(empty)".to_string()
                } else {
                    cmd
                };
                let text = format!(
                    " {} {}",
                    pad_name(&label, 12),
                    trunc(&shown, width.saturating_sub(16) as usize)
                );
                lines.push(Line::from(Span::styled(
                    pad_name(&text, width as usize),
                    style,
                )));
            }
        }
        SettingsTab::Font => {
            for l in crate::settings::font_help() {
                lines.push(Line::from(Span::styled(
                    trunc(&l, width as usize),
                    Style::default().fg(Color::White),
                )));
            }
        }
        SettingsTab::About => {
            for l in crate::settings::about_help(app.keyboard_enhanced, app.cfg.bar_modifier_switch) {
                lines.push(Line::from(Span::styled(
                    trunc(&l, width as usize),
                    Style::default().fg(Color::White),
                )));
            }
        }
    }
    lines
}

/// 16색 선택 팝업.
fn draw_color_pick(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    target: ColorTarget,
    idx: usize,
) {
    let pick = popup_rect(area, 30, 20);
    clear_padded(frame, app, pick);
    frame.render_widget(
        frame_block(app, &popup_title("Color", &[("Up/Down", "color"), ("Enter", "pick"), ("Esc", "close")])),
        pick,
    );
    let pin = Rect::new(
        pick.x + 2,
        pick.y + 1,
        pick.width.saturating_sub(4),
        pick.height.saturating_sub(2),
    );
    let mut lines = vec![Line::from(Span::styled(
        trunc(&format!(" {}", target.label()), pin.width as usize),
        Style::default().fg(Color::White),
    ))];
    for (i, c) in ColorName::ALL.iter().enumerate() {
        let style = if i == idx { sel_style(app) } else { popup_style(app) };
        lines.push(Line::from(vec![
            Span::styled("████ ", Style::default().bg(c.color()).fg(c.color())),
            Span::styled(
                pad_name(&format!(" {} ", c.label()), pin.width as usize - 5),
                style,
            ),
        ]));
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), pin);
}

fn draw_help(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::HelpState) {
    clear_padded(frame, app, area);
    frame.render_widget(
        frame_block(app, &popup_title("Help", &[("Up/Down", "scroll"), ("PgUp/PgDn", "page"), ("Esc", "close")])),
        area,
    );
    let inner = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(2));
    let mut lines: Vec<Line> = Vec::new();
    for l in help_lines() {
        lines.push(Line::from(Span::styled(
            trunc(&l, inner.width as usize),
            Style::default().fg(Color::White),
        )));
    }
    let visible: Vec<Line> = lines.into_iter().skip(st.top).take(inner.height as usize).collect();
    frame.render_widget(Paragraph::new(visible).style(popup_style(app)), inner);
}

/// 도움말 전체 줄 수. 화면 밖으로 스크롤되지 않도록 입력 쪽에서 참고한다.
pub(crate) fn help_line_count() -> usize {
    help_lines().len()
}

fn help_lines() -> Vec<String> {
    let mut v = vec![
        "Ndir help".to_string(),
        String::new(),
        "[Navigation]".to_string(),
        "  Up/Down   One file up/down".to_string(),
        "  Left/Right  One column left/right".to_string(),
        "  Home/End  First/last on screen".to_string(),
        "  PgUp/PgDn One screen up/down".to_string(),
        "  Enter     Open dir/run/view archive".to_string(),
        "  Tab       Jump between the current folder and the picked one".to_string(),
        "            (first Tab opens NCD so you can pick that folder)".to_string(),
        "  Shift-F   Select folder: pick one in the NCD tree and move there".to_string(),
        "  Space     Mark file (tag)".to_string(),
        "  .         Parent dir   \\  Root".to_string(),
        "  [ ]       Previous/next drive".to_string(),
        "  Shift-D   Drives/volumes list (Enter: go, Esc: close)".to_string(),
        "  Letter key  Jump to files starting with that letter (lowercase)".to_string(),
        "  Esc       Open the menu (Exit > Quit asks before quitting)".to_string(),
        String::new(),
        "[Display]".to_string(),
        "  Ctrl-Right / Ctrl-Left  More/fewer columns (2-4)".to_string(),
        "  Ctrl-S            Cycle sort: Name > Ext > Size > Date".to_string(),
        "  Shift-N/E/S/T     Sort by name/ext/size/date (no sorting: F12 > View)".to_string(),
        "  Shift--           Ascending/descending".to_string(),
        "  Shift-R           Refresh this folder (also Ctrl-Shift-R)".to_string(),
        "  Shift-Z           Show hidden files".to_string(),
        "  Shift-A           Hidden + attributes".to_string(),
        "  Shift-G           Executables only".to_string(),
        "  Shift-L           Lowercase names".to_string(),
        "  Ctrl-A            Select/deselect all".to_string(),
        String::new(),
        "[File operations]".to_string(),
        "  Ctrl-C copy  Ctrl-M move (Ctrl-W fallback)  Ctrl-R rename".to_string(),
        "  Ctrl-D / Del  Move to Trash   Shift-Del  Delete immediately".to_string(),
        "  Ctrl-Z  Compress marked (or current) into a .zip (name is editable)".to_string(),
        "  Ctrl-E  Extract the selected .zip (pick the target folder)".to_string(),
        "  Ctrl-F  Find files below this folder (name and text)".to_string(),
        "  Alt-F  Find history: last 10 finds - Enter runs one again".to_string(),
        "  Ctrl-V view  Ctrl-X quit".to_string(),
        "  /  Run command  ?  Filter (live)".to_string(),
        "  Ctrl-Backspace  Previous dir".to_string(),
        String::new(),
        "[Keys]".to_string(),
        "  F1-F9 / Shift-F1-F9 / Ctrl-F1-F9  Run registered hotkey".to_string(),
        #[cfg(target_os = "macos")]
        "  Shift-F1  Settings    F10  NCD    Ctrl-Q  QCD    Ctrl-O  Menu".to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Shift-F1  Settings    F10  NCD    F11  QCD    F12  Menu".to_string(),
        #[cfg(target_os = "macos")]
        "  Ctrl-Q  QCD (no need for Fn keys)".to_string(),
        #[cfg(target_os = "macos")]
        "  Ctrl-O  Menu (F11/F12 are macOS volume keys)".to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Ctrl-O  Menu (same as F12)".to_string(),
        "  Settings and hotkeys are saved to the same config.json".to_string(),
        "  Ctrl-F12  Settings   Ctrl-X  Quit".to_string(),
        "  Empty hotkey: pressing it opens a box to type the command".to_string(),
        "  Hold Ctrl or Shift: the top bar switches to that hotkey set".to_string(),
        String::new(),
        "[Hotkey variables]".to_string(),
        "  %F  full path of the selected file, shell-quoted".to_string(),
        "  %D  full path of the current directory, shell-quoted".to_string(),
        "  %f  same as %F but raw (no quotes)".to_string(),
        "  %d  same as %D but raw (no quotes)".to_string(),
        "  Example: nano %F   -> opens the selected file in nano".to_string(),
        "  Example: xdg-open %D   -> opens the current dir in the file browser".to_string(),
        "  Example: tar czf out.tgz %f   -> raw path suits glob-less commands".to_string(),
        String::new(),
        "[Inside NCD]".to_string(),
        "  Up/Down move  Left collapse/parent  Right expand/child".to_string(),
        "  Enter go  F2 rescan  F3 next drive  F6 rename  F7 mkdir  F8 delete  F9 size".to_string(),
        "  With 2+ drives the top rows are drives: Home jumps up, Right expands one".to_string(),
        "  Opened by Shift-F or Tab it picks a folder: Enter moves there, Esc cancels".to_string(),
        String::new(),
        "[Mouse]".to_string(),
        "  Click select, double-click open, wheel scroll, right-click cancel".to_string(),
        "  Click the bottom action bar or the top hotkey bar to run them.".to_string(),
        String::new(),
        "[Viewer]".to_string(),
        "  F2 / Ctrl-V  Open the built-in viewer (F2 is fixed)".to_string(),
        "  Text files show line numbers; binary files open as a hex dump".to_string(),
        "  Ctrl-F search (centered box): F3 next match, F4 or Shift-F3 previous".to_string(),
        "  Ubuntu's default terminal cannot send Shift-F3, so use F4 there".to_string(),
        "  Up/Down PgUp/PgDn scroll, Left/Right columns, Esc close".to_string(),
        String::new(),
        "[Find files]".to_string(),
        "  Ctrl-F opens the find box: name pattern + optional text search".to_string(),
        "  Alt-F lists the last 10 finds (time, hits, condition); Enter reruns one".to_string(),
        "  Tab/Up/Down switch fields, Space toggles the box, Enter starts".to_string(),
        "  Enter in the results goes to the file's folder and selects it".to_string(),
        String::new(),
        "[Archive viewer]".to_string(),
        "  Space marks an entry, a marks all".to_string(),
        "  e extracts the marked entries (or everything) - pick the folder, Enter runs".to_string(),
        "  Esc in the folder picker returns to the archive, Esc closes the viewer".to_string(),
    ];
    v.push(String::new());
    v.push("A modern terminal file manager inspired by the Mdir III manual.".to_string());
    v
}

fn draw_message(app: &App, frame: &mut Frame, area: Rect, st: &crate::viewer::MessageState) {
    let rect = popup_rect(area, area.width.saturating_sub(8).min(90), area.height.saturating_sub(4));
    clear_padded(frame, app, rect);
    frame.render_widget(frame_block(app, &format!("[ {} ]", st.title)), rect);
    let inner = Rect::new(rect.x + 2, rect.y + 1, rect.width.saturating_sub(4), rect.height.saturating_sub(2));
    let lines: Vec<Line> = st
        .lines
        .iter()
        .skip(st.top)
        .take(inner.height.saturating_sub(1) as usize)
        .map(|l| Line::from(Span::styled(trunc(l, inner.width as usize), Style::default().fg(Color::White))))
        .collect();
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
    frame.render_widget(
        Paragraph::new(Span::styled(
            " Up/Down PgUp/PgDn  Esc close",
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

pub fn draw_progress(frame: &mut Frame, app: &App, task: &TaskHandle) {
    let area = frame.area();
    let rect = popup_rect(area, 66.min(area.width), 6.min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                &format!("{} in progress", task.title),
                &[("Esc", "cancel")],
            ),
        ),
        rect,
    );
    let inner = Rect::new(rect.x + 2, rect.y + 1, rect.width.saturating_sub(4), 4);
    let current = if task.current.is_empty() {
        "Preparing".to_string()
    } else {
        trunc(&task.current, inner.width as usize - 2)
    };
    let ratio = if task.total == 0 {
        0.0
    } else {
        task.done as f64 / task.total as f64
    };
    let bar_w = inner.width.saturating_sub(16) as usize;
    let filled = (bar_w as f64 * ratio) as usize;
    let bar = format!(
        "[{}{}] {:>3.0}%",
        "█".repeat(filled.min(bar_w)),
        "·".repeat(bar_w.saturating_sub(filled)),
        ratio * 100.0
    );
    let lines = vec![
        Line::from(Span::styled(format!(" {current}"), Style::default().fg(Color::White))),
        Line::from(Span::styled(format!(" {bar}"), Style::default().fg(color(app.cfg.theme.fkey_key)))),
        Line::from(Span::styled(
            format!(" {}/{}  Esc cancel", task.done, task.total),
            Style::default().fg(Color::Gray),
        )),
    ];
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
}

#[cfg(test)]
mod tests {
    use super::popup_title;
    use crate::app::{
        App, ChoiceKind, ChooseDirState, DirChoice, HelpState, MenuState, Modal, QcdState,
    };
    use crate::config::Config;
    use crate::settings::SettingsState;
    use crate::viewer::MessageState;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// 한글 이름이 있는 디렉터리에서 App 을 만들고 지정한 모달을 띄운다.
    fn render_modal(width: u16, height: u16, make: impl Fn(&mut App)) -> Vec<Vec<String>> {
        let dir = std::env::temp_dir().join(format!("ndir_pop_{width}_{height}"));
        let _ = std::fs::create_dir_all(dir.join("비디오"));
        let _ = std::fs::create_dir_all(dir.join("문서"));
        let _ = std::fs::write(dir.join("비디오").join("테스트.mp4"), "x");
        let _ = std::fs::write(dir.join("보고서_최종본.txt"), "y");
        let _ = std::fs::write(dir.join("한글파일이름이아주긴테스트문서.txt"), "z");
        let mut app = App::new(Config::default(), Some(dir));
        app.hits.list_height = height.saturating_sub(4);
        app.hits.col_w = width / app.cols() as u16;
        make(&mut app);
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol().to_string()).collect())
            .collect()
    }

    #[test]
    fn every_popup_title_uses_the_same_shape() {
        // `[ 이름 ]  Key: action` — 대괄호와 콜론 표기를 모든 팝업이 지킨다.
        let t = popup_title(
            "Find History",
            &[("Enter", "run"), ("Esc", "close")],
        );
        assert_eq!(t, "[ Find History ]  Enter: run  Esc: close");
        let t = popup_title("Viewer /tmp/a.txt", &[("Esc", "close")]);
        assert!(t.starts_with("[ Viewer /tmp/a.txt ]"), "{t}");
        // 실제로 그려진 제목들도 같은 모양인지 본다.
        let rows = render_modal(100, 24, |app| {
            app.modal = Modal::Help(HelpState { top: 0 });
        });
        let title = rows
            .iter()
            .map(|r| r.concat())
            .find(|r| r.contains("┌ [ "))
            .expect("도움말 제목");
        assert!(title.contains("┌ [ Help ]"), "{title}");
        assert!(title.contains("Esc: close"), "{title}");
        // 충돌 창도 같은 모양.
        let (tx, _rx) = std::sync::mpsc::channel();
        let rows = render_modal(100, 24, move |app| {
            app.modal = Modal::Conflict(crate::app::ConflictState {
                src: std::path::PathBuf::from("/tmp/a.txt"),
                dst: std::path::PathBuf::from("/tmp/b.txt"),
                reply: tx.clone(),
                sel: 0,
            });
        });
        let title = rows
            .iter()
            .map(|r| r.concat())
            .find(|r| r.contains("┌ [ "))
            .expect("충돌 창 제목");
        assert!(title.contains("[ Conflict ]"), "{title}");
        assert!(title.contains("Up/Down: choose"), "{title}");
    }

    fn box_of(rows: &[Vec<String>]) -> Option<(usize, usize, usize, usize)> {
        let mut found = None;
        for (y, row) in rows.iter().enumerate() {
            if let Some(x1) = row.iter().rposition(|s| s == "┘") {
                found = Some((y, x1));
            }
        }
        let (y1, x1) = found?;
        let x0 = rows[y1].iter().position(|s| s == "└")?;
        let y0 = rows.iter().position(|r| r[x0] == "┌")?;
        Some((x0, y0, x1, y1))
    }

    fn assert_frame(rows: &[Vec<String>], tag: &str) {
        let (x0, y0, x1, y1) = box_of(rows).unwrap_or_else(|| {
            panic!(
                "{tag}: no frame: {:?}",
                rows.iter()
                    .map(|r| r.iter().cloned().collect::<String>())
                    .collect::<Vec<_>>()
            )
        });
        let at = |x: usize, y: usize| rows[y][x].clone();
        assert_eq!(at(x0, y0), "┌", "{tag}: top-left");
        assert_eq!(at(x1, y0), "┐", "{tag}: top-right");
        assert_eq!(at(x0, y1), "└", "{tag}: bottom-left");
        assert_eq!(at(x1, y1), "┘", "{tag}: bottom-right");
        for y in (y0 + 1)..y1 {
            assert_eq!(at(x0, y), "│", "{tag}: left border y={y}");
            assert_eq!(at(x1, y), "│", "{tag}: right border y={y}");
        }
    }

    #[test]
    fn popup_frames_survive_wide_glyphs_underneath() {
        let sizes = [(60u16, 20u16), (80, 26), (100, 30), (120, 40)];
        for (w, h) in sizes {
            // 복사/이동 대상 선택
            let rows = render_modal(w, h, |app| {
                app.modal = Modal::ChooseDir(ChooseDirState {
                    mode: crate::app::ChooseDirMode::Copy,
                    sources: vec![],
                    choices: vec![
                        DirChoice {
                            path: "/home/kyle/비디오/maison/jpn".into(),
                            kind: ChoiceKind::Recent,
                        },
                        DirChoice {
                            path: "/home/kyle/문서/작업파일".into(),
                            kind: ChoiceKind::Recent,
                        },
                        DirChoice {
                            path: "/tmp".into(),
                            kind: ChoiceKind::Drive,
                        },
                    ],
                    sel: 0,
                    input: String::new(),
                    cursor: 0,
                });
            });
            assert_frame(&rows, &format!("choose-dir {w}x{h}"));

            // 설정
            let rows = render_modal(w, h, |app| {
                app.modal = Modal::Settings(SettingsState::new());
            });
            assert_frame(&rows, &format!("settings {w}x{h}"));

            // QCD / 메뉴 / 도움말 / 메시지
            for (tag, make) in [
                (
                    "qcd",
                    Box::new(|app: &mut App| app.modal = Modal::Qcd(QcdState { sel: 0 }))
                        as Box<dyn Fn(&mut App)>,
                ),
                (
                    "menu",
                    Box::new(|app: &mut App| {
                        app.modal = Modal::Menu(MenuState { cat: 1, item: 0 })
                    }),
                ),
                (
                    "help",
                    Box::new(|app: &mut App| app.modal = Modal::Help(HelpState { top: 0 })),
                ),
                (
                    "message",
                    Box::new(|app: &mut App| {
                        app.modal = Modal::Message(MessageState::new("t", "한글 내용\n둘째 줄"))
                    }),
                ),
            ] {
                let rows = render_modal(w, h, |app| make(app));
                assert_frame(&rows, &format!("{tag} {w}x{h}"));
            }
        }
    }
}

/// Ctrl-F 찾기 입력창. 화면 가운데에 무늬·체크박스·문자열 칸을 세로로 놓는다.
fn draw_find(app: &App, frame: &mut Frame, area: Rect, st: &crate::find::FindState) {
    use crate::find::FindField;
    let w = 62.min(area.width.saturating_sub(4)).max(28);
    let rect = popup_rect(area, w, 8);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                "Find Files",
                &[("Tab", "switch"), ("Enter", "find"), ("Esc", "close")],
            ),
        ),
        rect,
    );
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let dim = Style::default().fg(Color::Gray);
    let hot = Style::default()
        .bg(color(app.cfg.theme.fkey_key))
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);
    let label_style = |f: FindField| {
        if st.focus == f {
            hot
        } else {
            Style::default().fg(Color::White)
        }
    };
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        pad_name(&format!(" Name : {}", st.pattern), width),
        label_style(FindField::Pattern),
    )));
    let mark = if st.content { "[x]" } else { "[ ]" };
    lines.push(Line::from(Span::styled(
        pad_name(
            &format!(" {mark} Search inside files   (Space toggles)"),
            width,
        ),
        label_style(FindField::Toggle),
    )));
    // 문자열 칸은 체크박스를 켰을 때만 보여 준다.
    if st.content {
        lines.push(Line::from(Span::styled(
            pad_name(&format!(" Text : {}", st.text), width),
            label_style(FindField::Text),
        )));
    }
    lines.push(Line::from(Span::styled(
        pad_name(&format!(" Folder: {}", crate::fsutil::short_path(&app.cwd)), width),
        dim,
    )));
    if inner.height >= 6 {
        lines.push(Line::from(Span::styled(
            pad_name(" *.log, report*, *.txt;*.md   (case-insensitive)", width),
            dim,
        )));
    }
    let shown = lines.len().min(inner.height as usize) as u16;
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, shown),
    );
    // 커서는 지금 칸 끝에 둔다.
    let row = match st.focus {
        FindField::Pattern => 0,
        FindField::Toggle => 1,
        FindField::Text => 2,
    };
    if st.focus != FindField::Toggle && row < shown {
        let lead = match st.focus {
            FindField::Pattern => " Name : ".width(),
            _ => " Text : ".width(),
        };
        let cx = inner.x + (lead + st.cursor) as u16;
        if cx < inner.x + inner.width {
            frame.set_cursor_position((cx, inner.y + row));
        }
    }
}

/// 찾기 결과 목록. 고른 항목에서 Enter 를 누르면 그 파일이 있는 폴더로 간다.
fn draw_find_results(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::find::FindResultsState,
) {
    clear_padded(frame, app, area);
    let query = match (st.pattern.is_empty(), st.text.is_empty()) {
        (_, true) => format!("/{}/", st.pattern),
        (true, false) => format!("\"{}\"", st.text),
        (false, false) => format!("/{}/ in \"{}\"", st.pattern, st.text),
    };
    let title = format!(
        " Find: {}  ({} found{}) ",
        trunc(&query, 40),
        st.hits.len(),
        if st.done { "" } else { ", searching..." }
    );
    frame.render_widget(frame_block(app, &title), area);
    let inner = Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(4),
    );
    let h = inner.height.max(1) as usize;
    let mut offset = st.offset;
    adjust_offset(st.sel, &mut offset, h);
    let rows: Vec<Line> = (0..h)
        .filter_map(|i| {
            let idx = offset + i;
            let hit = st.hits.get(idx)?;
            let text = trunc(&st.line_text(idx), inner.width as usize);
            let style = if idx == st.sel {
                sel_style(app)
            } else if hit.line > 0 {
                Style::default().fg(color(app.cfg.theme.marked))
            } else {
                Style::default().fg(Color::White)
            };
            Some(Line::from(Span::styled(text, style)))
        })
        .collect();
    let _ = st.offset;
    frame.render_widget(
        Paragraph::new(rows).style(popup_style(app)),
        inner,
    );
    let summary = if st.hits.is_empty() {
        if st.done {
            " no match".to_string()
        } else {
            format!(" searching... {} entries scanned", st.scanned)
        }
    } else {
        format!(
            " {} / {}  ({} scanned{})",
            st.sel + 1,
            st.hits.len(),
            st.scanned,
            if st.truncated { ", list truncated" } else { "" }
        )
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&summary, area.width as usize - 2),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(area.x + 1, area.y + area.height - 3, area.width.saturating_sub(2), 1),
    );
    let hint = " Enter go to file   Up/Down move   Esc close ";
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(hint, area.width as usize - 2),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(area.x + 1, area.y + area.height - 2, area.width.saturating_sub(2), 1),
    );
}

/// Alt-F: 최근 찾기 기록 목록.
fn draw_find_history(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::app::FindHistoryState,
) {
    let w = area.width.saturating_sub(6).clamp(40, 96).min(area.width);
    let want = (st.entries.len() as u16).saturating_add(6).clamp(8, 18);
    let h = want.min(area.height.saturating_sub(2)).max(6);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(app, &popup_title("Find History", &[("Enter", "run"), ("Esc", "close")])),
        rect,
    );
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let view_h = inner.height.saturating_sub(2).max(1) as usize;
    let mut offset = 0usize;
    if st.sel >= view_h {
        offset = st.sel + 1 - view_h;
    }
    let mut lines: Vec<Line> = Vec::new();
    for (i, e) in st.entries.iter().enumerate().skip(offset).take(view_h) {
        let style = if i == st.sel {
            sel_style(app)
        } else {
            popup_style(app)
        };
        let when = format_epoch(e.at);
        let cond = match (e.pattern.is_empty(), e.text.is_empty()) {
            (false, false) => format!("{} + \"{}\"", e.pattern, e.text),
            (false, true) => e.pattern.clone(),
            (true, false) => format!("\"{}\"", e.text),
            (true, true) => "(empty)".to_string(),
        };
        let head = format!(" {when}  {:<3}", e.hits);
        let text = pad_name(
            &format!(
                "{head} {cond}",
                head = head,
                cond = trunc(&cond, width.saturating_sub(head.width() + 1))
            ),
            width,
        );
        lines.push(Line::from(Span::styled(text, style)));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, view_h as u16),
    );
    let foot = format!(
        " {}/{}  (time, hits, condition)  folder: {} ",
        st.sel + 1,
        st.entries.len(),
        trunc(
            &crate::fsutil::short_path(&st.entries[st.sel.min(st.entries.len() - 1)].root),
            width.saturating_sub(28)
        )
    );
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&foot, width),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

/// 유닉스 초를 `MM-DD HH:MM` 로 줄여 보여 준다(올해가 아니면 연도까지).
fn format_epoch(at: u64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(dt) = Local.timestamp_opt(at as i64, 0).single() else {
        return "-".to_string();
    };
    let now = Local::now();
    if dt.year() == now.year() {
        dt.format("%m-%d %H:%M").to_string()
    } else {
        dt.format("%Y-%m-%d %H:%M").to_string()
    }
}
