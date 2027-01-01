use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use std::path::Path;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, Modal};
use crate::config::ColorName;
use crate::fsutil::size_with_unit;
use crate::settings::{ColorTarget, DisplayItem, SettingsTab};
use crate::task::TaskHandle;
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

/// 짝 고르기(Pick counterpart) 선택 목적지 커서 배경 — 테마 설정과 무관하게 항상 노란색 고정.
pub(crate) const PICK_CURSOR_BG: Color = Color::LightYellow;

/// 포커스가 없는 창의 커서 바 — 검정에 가까운 어두운 색. (27-01-01)
pub(crate) const BLUR_CURSOR_BG: Color = Color::Indexed(236);

/// 짝 고르기 커서 스타일 — 고정 노란 배경 + 검은 글씨.
/// 테마의 색을 바꿔도 원본 빨간 선택과 구분되고 글자가 사라지지 않는다.
pub(crate) fn pick_cursor_style() -> Style {
    Style::default()
        .bg(PICK_CURSOR_BG)
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD)
}

/// NCD·폴더 고르기 창이 차지하는 화면 비율(%).
const POPUP_WIDTH_PCT: u16 = 85;
const POPUP_HEIGHT_PCT: u16 = 85;
/// 커서 쪽에 붙일 때 아래/위로 최소 이만큼은 보여야 한다(아니면 반대쪽).
const PICK_MIN_HEIGHT: u16 = 8;

/// 화면 길이의 `pct` 퍼센트.
fn pct_size(len: u16, pct: u16) -> u16 {
    ((len as u32 * pct as u32) / 100) as u16
}

/// NCD·폴더 고르기 창의 크기와 위치.
///
/// 보통(폴더 이동)은 화면 가운데 85%x85%. 목적지 고르기(copy/move/QCD 등록)는
/// 커서가 위쪽에 있으면 그 아래로, 아래쪽에 있으면 그 위로 붙여 띄운다 —
/// 고르는 동안 원래 목록이 가려지지 않게 하기 위해서다.
fn popup_rect_active(app: &App, area: Rect, anchored: bool) -> Rect {
    let w = pct_size(area.width, POPUP_WIDTH_PCT)
        .max(32)
        .min(area.width);
    let h = pct_size(area.height, POPUP_HEIGHT_PCT)
        .max(8)
        .min(area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let centered = Rect::new(x, area.y + (area.height.saturating_sub(h)) / 2, w, h);
    if !anchored {
        return centered;
    }
    let Some(row) = app.hits.sel_row else {
        return centered;
    };
    // 목록이 화면 가운데를 기준으로 위/아래를 고른다.
    let list_mid = app.hits.list.y + app.hits.list.height / 2;
    let bottom = area.y + area.height;
    let below = bottom.saturating_sub(row + 1);
    let above = row.saturating_sub(area.y + 1);
    let go_below = if row < list_mid {
        below >= PICK_MIN_HEIGHT
    } else {
        above < PICK_MIN_HEIGHT
    };
    // 높이를 먼저 정하고, 그 높이만큼 커서 줄에 붙인다(위로 열 때 틈이 생기지 않게).
    let (height, y) = if go_below {
        let height = h.min(below);
        (height, row + 1)
    } else {
        let height = h.min(above);
        (height, row.saturating_sub(height))
    };
    if height < PICK_MIN_HEIGHT {
        return centered;
    }
    let y = y.clamp(area.y, area.y + area.height.saturating_sub(height));
    Rect::new(x, y, w, height)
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

/// 입력 칸 공통 스타일 — 노란 배경 + 검은 글씨. 포커스된 입력 칸은 모두 이 모양을 쓴다.
fn input_field_style(app: &App) -> Style {
    Style::default()
        .bg(color(app.cfg.theme.fkey_key))
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD)
}

/// 입력 칸 커서를 깜빡이는 반전 블록으로 그린다(하드웨어 커서는 쓰지 않는다).
fn paint_cursor(app: &App, frame: &mut Frame, x: u16, y: u16) {
    if !app.cursor_blink {
        return;
    }
    let buf = frame.buffer_mut();
    if x >= buf.area.right() || y >= buf.area.bottom() {
        return;
    }
    let cell = &mut buf[(x, y)];
    let fg = cell.fg;
    let bg = cell.bg;
    if cell.symbol().is_empty() {
        cell.set_symbol(" ");
    }
    cell.set_style(Style::default().fg(bg).bg(fg));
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
            // 폴더 비교에서 띄운 확인창은 그 비교 화면 위에 뜬다 — 비교창이 닫히지 않고
            // 그대로 보이는 채로 확인창만 위에 올라온다. 파일 비교의 저장 확인도 마찬가지.
            if let Some(mut back) = app.return_modal.take() {
                if let Modal::Compare(cmp) = back.as_mut() {
                    draw_compare(app, frame, area, cmp);
                }
                app.return_modal = Some(back);
            }
            if let Some(mut flow) = app.pending_diff_save.take() {
                draw_filediff(app, frame, area, &mut flow.st);
                app.pending_diff_save = Some(flow);
            }
            draw_confirm(app, frame, area, &st);
            app.modal = Modal::Confirm(st);
        }
        Modal::ChooseDir(mut st) => {
            draw_choose_dir(app, frame, area, &mut st);
            app.modal = Modal::ChooseDir(st);
        }
        Modal::Conflict(st) => {
            if let Some(mut back) = app.conflict_back.take() {
                draw_compare(app, frame, area, &mut back);
                app.conflict_back = Some(back);
            }
            draw_conflict(app, frame, area, &st);
            app.modal = Modal::Conflict(st);
        }
        Modal::View(mut st) => {
            draw_view(app, frame, area, &mut st);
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
        Modal::ModifiedAsk(st) => {
            draw_modified_ask(app, frame, area, &st);
            app.modal = Modal::ModifiedAsk(st);
        }
        Modal::ModifiedResults(mut st) => {
            st.pump();
            draw_modified_results(app, frame, area, &mut st);
            app.modal = Modal::ModifiedResults(st);
        }
        Modal::ServerEdit(st) => {
            draw_server_edit(app, frame, area, &st);
            app.modal = Modal::ServerEdit(st);
        }
        Modal::ServerPick(st) => {
            draw_server_pick(app, frame, area, &st);
            app.modal = Modal::ServerPick(st);
        }
        Modal::ServerAuth(st) => {
            draw_server_auth(app, frame, area, &st);
            app.modal = Modal::ServerAuth(st);
        }
        Modal::CompareAsk(st) => {
            draw_compare_ask(app, frame, area, &st);
            app.modal = Modal::CompareAsk(st);
        }
        Modal::Comparing => {
            draw_comparing(app, frame, area);
            app.modal = Modal::Comparing;
        }
        Modal::Compare(mut st) => {
            draw_compare(app, frame, area, &mut st);
            app.modal = Modal::Compare(st);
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
        Modal::RemoteDrives(st) => {
            draw_remote_drives(app, frame, area, &st);
            app.modal = Modal::RemoteDrives(st);
        }
        Modal::RemoteTreePick(st) => {
            draw_remote_tree_pick(app, frame, area, &st);
            app.modal = Modal::RemoteTreePick(st);
        }
        Modal::FileDiff(mut st) => {
            draw_filediff(app, frame, area, &mut st);
            app.modal = Modal::FileDiff(st);
        }
        Modal::LocalFilePick(mut st) => {
            draw_local_file_pick(app, frame, area, &mut st);
            app.modal = Modal::LocalFilePick(st);
        }
        Modal::Menu(st) => {
            draw_menu(app, frame, area, &st);
            app.modal = Modal::Menu(st);
        }
        Modal::Settings(mut st) => {
            draw_settings(app, frame, area, &mut st);
            app.modal = Modal::Settings(st);
        }
        Modal::Help(st) => {
            draw_help(app, frame, area, &st);
            app.modal = Modal::Help(st);
        }
        Modal::Message(st) => {
            // 비교 창에서 연 결과·경고 창은 그 비교 창 위에 뜬다.
            if let Some(mut back) = app.return_modal.take() {
                if let Modal::Compare(cmp) = back.as_mut() {
                    draw_compare(app, frame, area, cmp);
                }
                app.return_modal = Some(back);
            }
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
    // 검색어·압축 이름·펑션키 명령 입력은 화면 가운데 상자(팝업)로 띄운다.
    let boxed_title = match &st.kind {
        crate::app::InputKind::ViewSearch { .. } => Some(popup_title(
            "Search",
            &[("Enter", "find"), ("Esc", "close")],
        )),
        crate::app::InputKind::ZipName { .. } => Some(popup_title(
            "Compress",
            &[("Enter", "compress"), ("Esc", "cancel")],
        )),
        crate::app::InputKind::Hotkey(_) => Some(popup_title(
            &st.title,
            &[("Enter", "save"), ("Esc", "cancel")],
        )),
        _ => None,
    };
    if let Some(title) = boxed_title {
        if matches!(st.kind, crate::app::InputKind::Hotkey(_)) {
            draw_hotkey_box(app, frame, area, st, &title);
        } else {
            draw_center_box(app, frame, area, st, &title);
        }
        return;
    }
    let hint = match st.kind {
        crate::app::InputKind::Command => {
            Some("%F/%D insert the selected file / current dir   Up/Down = history")
        }
        _ => None,
    };
    let hint_h = if hint.is_some() && area.height >= 3 {
        1
    } else {
        0
    };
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
    let style = input_field_style(app);
    clear_padded(frame, app, rect);
    frame.render_widget(Paragraph::new("").style(style), rect);
    let title = format!(" {}: ", st.title);
    let tw = title.width() as u16;
    frame.buffer_mut().set_string(rect.x, y, &title, style);
    let shown = trunc(&st.text, (rect.width.saturating_sub(tw + 1)) as usize);
    frame.buffer_mut().set_string(rect.x + tw, y, &shown, style);
    let before: String = st.text.chars().take(st.cursor).collect();
    let cx = rect.x + tw + before.width() as u16;
    if cx < rect.x + rect.width {
        paint_cursor(app, frame, cx, y);
    }
}

/// 화면 가운데의 한 줄 입력 상자(뷰어 검색·압축 이름).
fn draw_center_box(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::app::InputState,
    title: &str,
) {
    let w = 58.min(area.width.saturating_sub(4)).max(20);
    let rect = popup_rect(area, w, 3);
    clear_padded(frame, app, rect);
    frame.render_widget(frame_block(app, title), rect);
    let inner = Rect::new(rect.x + 1, rect.y + 1, rect.width.saturating_sub(2), 1);
    let style = input_field_style(app);
    frame.render_widget(Paragraph::new("").style(style), inner);
    let shown = trunc(&st.text, inner.width as usize);
    if !shown.is_empty() {
        frame
            .buffer_mut()
            .set_string(inner.x, inner.y, &shown, style);
    }
    let before: String = st.text.chars().take(st.cursor).collect();
    let cx = inner.x + before.width() as u16;
    if cx < inner.x + inner.width {
        paint_cursor(app, frame, cx, inner.y);
    }
}

/// 펑션키 명령 입력 상자 — 입력 칸 아래에 %f/%F/%d/%D 차이를 설명한다.
fn draw_hotkey_box(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::app::InputState,
    title: &str,
) {
    let w = 66.min(area.width.saturating_sub(4)).max(24);
    let rect = popup_rect(area, w, 11);
    clear_padded(frame, app, rect);
    frame.render_widget(frame_block(app, title), rect);
    let inner = Rect::new(
        rect.x + 2,
        rect.y + 1,
        rect.width.saturating_sub(4),
        rect.height.saturating_sub(2),
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let bg = color(app.cfg.theme.fkey_bg);
    let style = popup_style(app);
    let dim = Style::default().bg(bg).fg(Color::Gray);
    let key = Style::default()
        .bg(bg)
        .fg(color(app.cfg.theme.fkey_key))
        .add_modifier(Modifier::BOLD);
    frame.render_widget(Paragraph::new("").style(style), inner);
    let field = input_field_style(app);
    frame.render_widget(
        Paragraph::new("").style(field),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let label = " command : ";
    let label_w = (label.width() as u16).min(inner.width);
    frame
        .buffer_mut()
        .set_string(inner.x, inner.y, label, field);
    let avail = inner.width.saturating_sub(label_w) as usize;
    let shown = trunc(&st.text, avail);
    if !shown.is_empty() {
        frame
            .buffer_mut()
            .set_string(inner.x + label_w, inner.y, &shown, field);
    }
    let before: String = st.text.chars().take(st.cursor).collect();
    let cx =
        inner.x + label_w + (before.width() as u16).min(inner.width.saturating_sub(label_w + 1));
    if cx < inner.x + inner.width {
        paint_cursor(app, frame, cx, inner.y);
    }
    let vars = [
        ("%f", "selected file, without quotes"),
        ("%F", "selected file, quoted \"...\" (spaces safe)"),
        ("%d", "current folder, without quotes"),
        ("%D", "current folder, quoted \"...\" (spaces safe)"),
    ];
    for (i, (var, desc)) in vars.iter().enumerate() {
        let y = inner.y + 2 + i as u16;
        if y >= inner.y + inner.height {
            break;
        }
        frame.buffer_mut().set_string(inner.x, y, var, key);
        let text = trunc(
            &format!("  {desc}"),
            (inner.width as usize).saturating_sub(4),
        );
        frame.buffer_mut().set_string(inner.x + 3, y, &text, dim);
    }
    let ex = trunc("e.g.  notepad %F     code %D", inner.width as usize);
    let ex_y = inner.y + inner.height.saturating_sub(2);
    frame.buffer_mut().set_string(inner.x, ex_y, &ex, dim);
    let later = trunc(
        "Change later: Shift-F1 > Settings > Shortcut",
        inner.width as usize,
    );
    frame
        .buffer_mut()
        .set_string(inner.x, inner.y + inner.height - 1, &later, dim);
}

fn draw_confirm(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::ConfirmState) {
    // 호스트키 신뢰 확인은 지문 전체가 보여야 승인할 수 있다 — 안 들어가면 resize 안내만.
    let trust = matches!(st.action, crate::app::ConfirmAction::TrustHostKey { .. });
    let trust_layout = if trust {
        Some(crate::remote_ui::confirm_trust_layout(
            area.width,
            area.height,
            &st.message,
        ))
    } else {
        None
    };
    let fits = trust_layout.map(|l| l.fits).unwrap_or(true);
    let w = 62.min(area.width);
    let inner_w = w.saturating_sub(4).max(1) as usize;
    let lines = crate::remote_ui::wrapped_line_count(&st.message, inner_w) as u16;
    let h = (lines + 5).min(area.height);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    let title = if trust && !fits {
        popup_title("Host key", &[("Esc", "no")])
    } else {
        popup_title(&st.title, &[("Enter", "yes"), ("Esc", "no")])
    };
    frame.render_widget(frame_block(app, &title), rect);
    let inner = Rect::new(
        rect.x + 2,
        rect.y + 1,
        rect.width.saturating_sub(4),
        rect.height.saturating_sub(2),
    );
    let body_text = if let Some(layout) = trust_layout {
        if layout.fits {
            st.message.clone()
        } else {
            format!(
                "Window too small to show the full host key.\nNeed at least {} rows and {} columns.\nResize the window, then answer again.",
                layout.needed_h,
                crate::remote_ui::TRUST_MIN_INNER_WIDTH + 4
            )
        }
    } else {
        st.message.clone()
    };
    let body = Paragraph::new(body_text)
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
    if fits {
        frame.render_widget(
            Paragraph::new(hint).style(popup_style(app)),
            Rect::new(rect.x + 2, y, rect.width.saturating_sub(4), 1),
        );
    } else {
        let no = Line::from(Span::styled(
            " Esc/N  No ",
            Style::default()
                .bg(color(app.cfg.theme.fkey_key))
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ));
        frame.render_widget(
            Paragraph::new(no).style(popup_style(app)),
            Rect::new(rect.x + 2, y, rect.width.saturating_sub(4), 1),
        );
    }
}

fn draw_choose_dir(app: &App, frame: &mut Frame, area: Rect, st: &mut crate::app::ChooseDirState) {
    use crate::app::DirFocus;
    // 목적지 고르기 — 커서 쪽에 붙은 85% 창(목록이 가려지지 않게).
    let rect = popup_rect_active(app, area, st.anchored);
    let w = rect.width;
    clear_padded(frame, app, rect);
    let verb = match &st.mode {
        crate::app::ChooseDirMode::ExtractZip { .. } => "extract",
        crate::app::ChooseDirMode::CompareFolder { .. }
        | crate::app::ChooseDirMode::ComparePickFile { .. } => "open",
        _ => "start",
    };
    let title = match &st.mode {
        crate::app::ChooseDirMode::Copy => popup_title(
            "Copy To",
            &[("Enter", verb), ("Tab", "target"), ("Esc", "cancel")],
        ),
        crate::app::ChooseDirMode::Move => popup_title(
            "Move To",
            &[("Enter", verb), ("Tab", "target"), ("Esc", "cancel")],
        ),
        crate::app::ChooseDirMode::ExtractZip { archive, .. } => popup_title(
            &format!(
                "Extract {}",
                trunc(
                    &archive
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    (w as usize).saturating_sub(36)
                )
            ),
            &[("Enter", verb), ("Tab", "target"), ("Esc", "back")],
        ),
        crate::app::ChooseDirMode::CompareFolder { .. } => popup_title(
            "Compare Folder",
            &[("Enter", "compare"), ("Tab", "target"), ("Esc", "cancel")],
        ),
        crate::app::ChooseDirMode::ComparePickFile { source } => popup_title(
            &format!(
                "Compare {} — pick folder",
                trunc(
                    &source
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    (w as usize).saturating_sub(32)
                )
            ),
            &[
                ("Enter", "open folder"),
                ("Tab", "target"),
                ("Esc", "cancel"),
            ],
        ),
    };
    frame.render_widget(frame_block(app, &title), rect);
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let text_w = inner.width as usize;

    // 위쪽: NCD 처럼 접고 펼치는 폴더 트리.
    let tree_h = inner.height.saturating_sub(3).max(1) as usize;
    let rows = st.tree.visible();
    // 선택 항목을 위에서 1/3 지점에 두어 위아래 경로 맥락이 함께 보이게 한다.
    let keep = (tree_h / 3).max(1);
    let mut offset = st.tree.offset;
    if st.tree.sel < offset + keep || st.tree.sel + keep >= offset + tree_h {
        offset = st.tree.sel.saturating_sub(keep);
    }
    let mut lines: Vec<Line> = Vec::new();
    for (i, r) in rows.iter().enumerate().skip(offset).take(tree_h) {
        let name = r.label.clone().unwrap_or_else(|| {
            r.path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| r.path.display().to_string())
        });
        let marker = if r.has_children {
            if r.expanded {
                "▾ "
            } else {
                "▸ "
            }
        } else {
            "  "
        };
        let text = pad_name(&format!("{}{marker}{name}", r.prefix), text_w);
        let style = if i == st.tree.sel {
            if st.focus == DirFocus::Tree {
                sel_style(app)
            } else {
                unfocused_style()
            }
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    if rows.is_empty() {
        lines.push(Line::from(Span::styled(
            pad_name(" (no folders)", text_w),
            popup_style(app),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, tree_h as u16),
    );

    // 아래쪽: Target 입력줄. 비어 있으면 Enter 가 쓸 폴더(트리 선택)를 회색으로 보여 준다.
    let input_y = inner.y + inner.height.saturating_sub(2);
    let focused = st.focus == DirFocus::Input;
    let row_style = if focused {
        input_field_style(app)
    } else {
        Style::default().bg(Color::Black).fg(Color::White)
    };
    frame.render_widget(
        Paragraph::new("").style(row_style),
        Rect::new(inner.x, input_y, inner.width, 1),
    );
    let label = " Target: ";
    frame
        .buffer_mut()
        .set_string(inner.x, input_y, label, row_style);
    let label_w = label.width().min(text_w);
    let avail = text_w.saturating_sub(label_w + 1);
    let (text, text_style) = if st.input.is_empty() {
        let placeholder = st
            .tree
            .selected_path()
            .map(|p| crate::fsutil::short_path(&p))
            .unwrap_or_default();
        (
            trunc(&placeholder, avail),
            if focused {
                row_style.add_modifier(Modifier::DIM)
            } else {
                Style::default()
                    .bg(row_style.bg.unwrap_or(Color::Black))
                    .fg(Color::Gray)
            },
        )
    } else {
        (trunc(&st.input, avail), row_style)
    };
    frame
        .buffer_mut()
        .set_string(inner.x + label_w as u16, input_y, &text, text_style);
    if focused {
        let cx = inner.x + label_w as u16 + st.cursor.min(avail) as u16;
        paint_cursor(
            app,
            frame,
            cx.min(inner.x + inner.width.saturating_sub(1)),
            input_y,
        );
    }

    // 측정 중이면 NCD 처럼 하단에 진행 바를 보여 준다(F9).
    if let Some(job) = &app.measure {
        draw_measure_bar(app, frame, rect, job);
        return;
    }
    // 트리 상태 메시지(폴더 생성·삭제 결과 등)가 있으면 힌트 대신 잠깐 보여 준다.
    let status = st.tree.active_status().map(|s| s.to_string());
    let hint = if let Some(msg) = status {
        msg
    } else {
        match (st.focus, &st.mode) {
            // Enter/Tab/Esc 는 제목에 있으므로 하단에는 트리 조작만 적는다(NCD 와 같은 규칙).
            (DirFocus::Tree, _) => {
                "Up/Down: move  Left/Right: fold  .: hidden  F2: rescan  F3: drive  F6: rename  F7: mkdir  F8: delete  F9: size".to_string()
            }
            (DirFocus::Input, crate::app::ChooseDirMode::ExtractZip { .. }) => {
                "Type a folder  Enter extract  Tab: tree  Esc back".to_string()
            }
            (DirFocus::Input, crate::app::ChooseDirMode::CompareFolder { .. }) => {
                "Type a folder  Enter compare  Tab: tree  Esc cancel".to_string()
            }
            (DirFocus::Input, crate::app::ChooseDirMode::ComparePickFile { .. }) => {
                "Type a folder  Enter open folder  Tab: tree  Esc cancel".to_string()
            }
            (DirFocus::Input, _) => "Type a folder  Enter start  Tab: tree  Esc cancel".to_string(),
        }
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&hint, text_w),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

fn draw_conflict(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::ConflictState) {
    let rect = popup_rect(area, 68.min(area.width), 14.min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                "Conflict",
                &[("Up/Down", "choose"), ("Enter", "apply"), ("Esc", "cancel")],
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
    let mut lines = Vec::new();
    lines.push(Line::from(Span::styled(
        "Source",
        Style::default().fg(color(app.cfg.theme.fkey_key)),
    )));
    lines.push(Line::from(format!(
        "  {}",
        trunc(&st.src.display().to_string(), inner.width as usize - 2)
    )));
    lines.push(Line::from(Span::styled(
        "Target",
        Style::default().fg(color(app.cfg.theme.fkey_key)),
    )));
    lines.push(Line::from(format!(
        "  {}",
        trunc(&st.dst.display().to_string(), inner.width as usize - 2)
    )));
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

pub fn draw_view(app: &App, frame: &mut Frame, area: Rect, st: &mut crate::viewer::ViewState) {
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
    let inner = Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(3),
    );
    st.fit_markdown(
        inner.width.saturating_sub(2) as usize,
        inner.height as usize,
    );
    // 정리한 마크다운은 원문 줄과 맞지 않으므로 라인번호 대신 한 칸 여백만 둔다.
    let formatted = st.is_formatted();
    let gutter_w = if formatted {
        1
    } else {
        line_number_width(st.lines.len())
    }
    .min(inner.width);
    let gutter = Rect::new(inner.x, inner.y, gutter_w, inner.height);
    let text_area = Rect::new(
        inner.x + gutter_w,
        inner.y,
        inner.width.saturating_sub(gutter_w),
        inner.height,
    );
    st.width = text_area.width as usize;
    st.height = text_area.height as usize;
    st.origin = (text_area.x, text_area.y);
    st.show_cursor(st.height);
    st.fit_code(st.height);
    if !formatted {
        draw_line_numbers(frame, gutter, st.top, st.lines.len());
    }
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
        let line = st.tree_cursor().unwrap_or(st.top) + 1;
        format!(" line {line} / {}", st.lines.len())
    };
    let hint = if app.net.is_some() {
        "  Tab switch pane"
    } else {
        ""
    };
    let md_hint = match (&st.md, &st.json, formatted) {
        (None, None, _) => "",
        (_, _, true) => "  F2 source",
        (_, Some(_), false) => "  F2 tree",
        (_, None, false) => "  F2 formatted",
    };
    let footer = if let (Some(note), true) = (&st.note, st.query.is_empty()) {
        format!("{position}  {note}  Ctrl-F search  Esc close{hint}")
    } else if st.query.is_empty() && st.tree_cursor().is_some() {
        format!("{position}{md_hint}  Right/Left open/close  Enter toggle  +/- all  Ctrl-F search  Esc close{hint}")
    } else if st.query.is_empty() {
        format!(
            "{position}{md_hint}  Ctrl-F search  Up/Down PgUp/PgDn  Left/Right  Esc close{hint}"
        )
    } else {
        // 긴 검색어가 결과 번호를 밀어내지 않게 줄여 보인다.
        let query = trunc(&st.query, (area.width as usize / 3).max(8));
        let found = if st.hits.is_empty() {
            format!("  /{query}/  no match")
        } else {
            format!("  /{query}/  {} of {}", st.cur + 1, st.hits.len())
        };
        format!("{position}{found}  F3 next  F4 prev  Ctrl-F find{md_hint}{hint}")
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&footer, area.width as usize - 2),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(
            area.x + 1,
            area.y + area.height - 2,
            area.width.saturating_sub(2),
            1,
        ),
    );
}

/// 라인번호 바의 폭: 자리수 + 양쪽 여백 한 칸.
pub fn line_number_width(total: usize) -> u16 {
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
fn styled_view_line(
    app: &App,
    st: &crate::viewer::ViewState,
    line_no: usize,
    width: usize,
) -> Line<'static> {
    let base = Style::default().fg(Color::White);
    let hit_style = Style::default()
        .fg(color(app.cfg.theme.marked))
        .add_modifier(Modifier::BOLD);
    let current_style = Style::default()
        .bg(color(app.cfg.theme.sel_bg))
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let offset = st.offset_of(line_no);
    let selected = st.tree_cursor() == Some(line_no);
    // 글자마다 색이 다른 화면에서는 검색 결과를 뒤집은 색으로 보여야 눈에 띈다.
    let (hit_style, current_style) = if st.code.is_some() {
        (
            hit_style.add_modifier(Modifier::REVERSED),
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightYellow)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (hit_style, current_style)
    };
    // 정리한 마크다운이면 글자마다 자기 스타일이 있고, 검색 결과 색은 그 위에 덮는다.
    let runs = st.line_runs(line_no);
    let mut cells: Vec<(char, Style)> = st.lines[line_no]
        .chars()
        .zip(
            runs.iter()
                .flat_map(|(n, style)| std::iter::repeat_n(*style, *n))
                .chain(std::iter::repeat(base)),
        )
        .skip(offset)
        .take(width)
        .collect();
    if selected {
        // 커서 줄은 바탕색을 끝까지 채우고, 바탕에 묻히지 않게 글자는 흰색으로 쓴다.
        let used: usize = cells.iter().map(|c| c.0.width().unwrap_or(0)).sum();
        cells.extend(std::iter::repeat_n((' ', base), width.saturating_sub(used)));
        for cell in &mut cells {
            cell.1 = base.bg(color(app.cfg.theme.sel_bg));
        }
    }
    let first = st.hits.partition_point(|h| h.line < line_no);
    let end = st.hits.partition_point(|h| h.line <= line_no);
    for (k, hit) in st.hits[first..end].iter().enumerate() {
        let start = hit.start.saturating_sub(offset).min(cells.len());
        let stop = (hit.start + hit.len)
            .saturating_sub(offset)
            .min(cells.len());
        let style = if first + k == st.cur {
            current_style
        } else {
            hit_style
        };
        for cell in &mut cells[start..stop] {
            cell.1 = style;
        }
    }
    let spans: Vec<Span<'static>> = cells
        .chunk_by(|a, b| a.1 == b.1)
        .map(|part| Span::styled(part.iter().map(|c| c.0).collect::<String>(), part[0].1))
        .collect();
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
        Rect::new(
            area.x + 1,
            area.y + area.height - 3,
            area.width.saturating_sub(2),
            1,
        ),
    );

    let hint = " Up/Down move   Space mark   a all   e extract (pick folder)   Esc close ";
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(hint, area.width as usize - 2),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(
            area.x + 1,
            area.y + area.height - 2,
            area.width.saturating_sub(2),
            1,
        ),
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
    // 폴더 이동은 화면 가운데 85%, 목적지 고르기는 커서 쪽에 붙여 띄운다.
    let rect = popup_rect_active(app, area, st.anchored);
    clear_padded(frame, app, rect);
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
                            trunc(&st.root.display().to_string(), rect.width as usize - 30)
                        ),
                        &[("Enter", "save"), ("Esc", "cancel")],
                    )
                )
            } else {
                format!(
                    " {} ",
                    popup_title(
                        &format!(
                            "NCD {}",
                            trunc(&st.root.display().to_string(), rect.width as usize - 20)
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
    frame.render_widget(block, rect);
    let inner = Rect::new(
        rect.x + 1,
        rect.y + 1,
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(3),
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
        let name = r.label.clone().unwrap_or_else(|| {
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
        // 크기를 잰 폴더는 오른쪽 끝에 크기를 붙인다(K/M/G, 1000 단위).
        let size_text = r
            .size
            .map(|b| format!(" {} ", crate::fsutil::size_with_unit(b)))
            .unwrap_or_default();
        let size_w = size_text.width();
        let rest = text_w.saturating_sub(used + size_w);
        let size_style = if selected {
            sel_style(app)
        } else {
            Style::default().fg(Color::Gray)
        };
        lines.push(Line::from(vec![
            Span::styled(r.prefix.clone(), line_style),
            Span::styled(marker, marker_style),
            Span::styled(name, name_style),
            Span::styled(" ".repeat(rest), name_style),
            Span::styled(size_text, size_style),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(Color::Black)),
        inner,
    );
    // 하단 한 줄: 측정 중이면 진행 바, 아니면 (잠깐 뜨는) 상태 메시지나 키 안내.
    if let Some(job) = &app.measure {
        draw_measure_bar(app, frame, rect, job);
        return;
    }
    let hint = if let Some(msg) = st.active_status() {
        msg.to_string()
    } else if st.pick {
        // Enter/Esc 는 위 제목에 있으므로 하단에는 나머지만 적는다.
        "Up/Down: move  Left: up  Right: expand  .: hidden".to_string()
    } else {
        // 창이 85% 라 좁은 화면에서는 뒤가 잘린다 — 중요한 F9·h 를 앞에 둔다.
        "Up/Down: move  Left/Right: fold  .: hidden  F9: size  F2: rescan  F3: drive  F6: rename  F7: mkdir  F8: delete".to_string()
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&hint, rect.width as usize - 2),
            Style::default().fg(Color::Gray),
        )),
        Rect::new(
            rect.x + 1,
            rect.y + rect.height - 2,
            rect.width.saturating_sub(2),
            1,
        ),
    );
}

/// 폭을 넘지 않게 문자열을 쓰고 다음 x 를 돌려준다.
fn put_at(frame: &mut Frame, x: u16, y: u16, limit: u16, text: &str, style: Style) -> u16 {
    let room = limit.saturating_sub(x) as usize;
    if room == 0 {
        return x;
    }
    let text = trunc(text, room);
    frame.buffer_mut().set_string(x, y, &text, style);
    x + text.width() as u16
}

/// 측정 중 하단 진행 바 — 얼마나 남았는지 보여 주고 `Esc: cancel` 을 항상 남긴다.
fn draw_measure_bar(app: &App, frame: &mut Frame, area: Rect, job: &crate::app::MeasureJob) {
    let y = area.y + area.height.saturating_sub(2);
    let x0 = area.x + 1;
    let w = area.width.saturating_sub(2);
    let base = Style::default().fg(Color::Gray);
    let accent = Style::default()
        .fg(color(app.cfg.theme.fkey_key))
        .add_modifier(Modifier::BOLD);
    frame
        .buffer_mut()
        .set_string(x0, y, &" ".repeat(w as usize), base);
    // 취소 안내는 오른쪽 끝에 고정한다(폭이 좁아도 사라지지 않는다).
    let esc = "Esc: cancel";
    let esc_x = x0 + w.saturating_sub(esc.width() as u16);
    frame.buffer_mut().set_string(esc_x, y, esc, accent);
    let limit = esc_x.saturating_sub(1);

    let pct = job.percent();
    let mut x = put_at(frame, x0, y, limit, "Measuring ", base);
    let path_room = (limit.saturating_sub(x) as usize).saturating_sub(18).max(8);
    let path = trunc(&crate::fsutil::short_path(&job.root), path_room);
    x = put_at(frame, x, y, limit, &path, accent);

    // 남는 폭에 맞춰 바 길이를 정한다(좁으면 바를 줄이고, 아주 좁으면 생략).
    let bar_w = (limit.saturating_sub(x) as usize)
        .saturating_sub(12)
        .min(20);
    if bar_w >= 6 {
        // 전체 개수를 알면 채워지는 바, 모르면(하위 폴더가 거의 없음) 움직이는 바.
        let cells: Vec<(char, Style)> = match pct {
            Some(pct) => {
                let filled = (bar_w * pct as usize) / 100;
                (0..bar_w)
                    .map(|i| {
                        if i < filled {
                            ('█', Style::default().fg(Color::Green))
                        } else {
                            ('░', Style::default().fg(Color::DarkGray))
                        }
                    })
                    .collect()
            }
            None => {
                // 총 개수를 모를 때: 3칸짜리 막대가 오른쪽으로 흐른다.
                let span = 3usize.min(bar_w);
                let head = (job.started.elapsed().as_millis() / 110) as usize % bar_w;
                (0..bar_w)
                    .map(|i| {
                        if (head..head + span).contains(&i) {
                            ('▒', Style::default().fg(Color::Green))
                        } else {
                            ('░', Style::default().fg(Color::DarkGray))
                        }
                    })
                    .collect()
            }
        };
        x = put_at(frame, x, y, limit, " [", base);
        let mut run = String::new();
        let mut run_style = cells.first().map(|(_, st)| *st).unwrap_or(base);
        for (ch, st) in cells.iter().chain(std::iter::once(&('\0', base))) {
            if *ch != '\0' && *st == run_style {
                run.push(*ch);
                continue;
            }
            x = put_at(frame, x, y, limit, &run, run_style);
            run.clear();
            run_style = *st;
            if *ch != '\0' {
                run.push(*ch);
            }
        }
        x = put_at(frame, x, y, limit, "]", base);
    }
    let pct_text = match pct {
        Some(p) => format!(" {p:>3}%"),
        None => "     ".to_string(),
    };
    x = put_at(
        frame,
        x,
        y,
        limit,
        &pct_text,
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    );
    // 경과 시간이 "기다릴지" 판단에 가장 중요하고, 폴더 수는 자리가 남을 때만 붙인다.
    let elapsed = format!("  {:.1}s", job.started.elapsed().as_secs_f64());
    if x + elapsed.width() as u16 <= limit {
        x = put_at(frame, x, y, limit, &elapsed, base);
    }
    let counts = format!("  {}/{} folders", job.done, job.found);
    if x + counts.width() as u16 <= limit {
        put_at(frame, x, y, limit, &counts, base);
    }
}

/// 폴더 비교 중 하단 진행 바 — `Comparing [███░░░] 120/350 files  Esc: cancel`.
/// 원격이 느릴 때 몇 개 파일 중 몇 개를 확인했는지 보여 주고 취소 안내를 남긴다.
fn draw_compare_progress(
    app: &App,
    frame: &mut Frame,
    x0: u16,
    y: u16,
    width: u16,
    progress: &crate::ssh::compare::CompareProgress,
) {
    let base = Style::default().fg(Color::Gray);
    let accent = Style::default()
        .fg(color(app.cfg.theme.fkey_key))
        .add_modifier(Modifier::BOLD);
    frame
        .buffer_mut()
        .set_string(x0, y, " ".repeat(width as usize), base);
    // 취소 안내는 오른쪽 끝에 고정한다(폭이 좁으면 생략 — 테두리 밖으로 넘치지 않게).
    let esc = "Esc: cancel";
    let limit = if width as usize >= esc.width() + 8 {
        let esc_x = x0 + width - esc.width() as u16;
        frame.buffer_mut().set_string(esc_x, y, esc, accent);
        esc_x.saturating_sub(1)
    } else {
        x0 + width
    };
    let mut x = put_at(frame, x0, y, limit, " Comparing ", accent);
    let count = progress.count_label();
    // 파일 수 문구 자리를 남겨 두고 바 길이를 정한다.
    let bar_w = (limit.saturating_sub(x) as usize)
        .saturating_sub(count.width() + 3)
        .min(16);
    if bar_w >= 6 {
        let cells: Vec<(char, Style)> = match progress.ratio() {
            Some(r) => {
                // 진행률이 1 미만이면 막대를 꽉 채우지 않는다(반올림으로 완료처럼 보이지 않게).
                let filled = (((bar_w as f64) * r).round() as usize).min(bar_w.saturating_sub(1));
                (0..bar_w)
                    .map(|i| {
                        if i < filled {
                            ('█', Style::default().fg(Color::Green))
                        } else {
                            ('░', Style::default().fg(Color::DarkGray))
                        }
                    })
                    .collect()
            }
            None => {
                // 전체 개수를 아직 모를 때: 3칸 막대가 오른쪽으로 흐른다.
                let span = 3usize.min(bar_w);
                let head = progress
                    .started
                    .map(|s| (s.elapsed().as_millis() / 110) as usize % bar_w)
                    .unwrap_or(0);
                (0..bar_w)
                    .map(|i| {
                        if (head..head + span).contains(&i) {
                            ('▒', Style::default().fg(Color::Green))
                        } else {
                            ('░', Style::default().fg(Color::DarkGray))
                        }
                    })
                    .collect()
            }
        };
        x = put_at(frame, x, y, limit, "[", base);
        let mut run = String::new();
        let mut run_style = cells.first().map(|(_, st)| *st).unwrap_or(base);
        for (ch, st) in cells.iter().chain(std::iter::once(&('\0', base))) {
            if *ch != '\0' && *st == run_style {
                run.push(*ch);
                continue;
            }
            x = put_at(frame, x, y, limit, &run, run_style);
            run.clear();
            run_style = *st;
            if *ch != '\0' {
                run.push(*ch);
            }
        }
        x = put_at(frame, x, y, limit, "] ", base);
    }
    put_at(
        frame,
        x,
        y,
        limit,
        &count,
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    );
}

/// 서버와 폴더를 비교하기 전에 묻는 옵션 창. (26-12-31)
fn draw_compare_ask(app: &App, frame: &mut Frame, area: Rect, st: &crate::remote_ui::CompareAsk) {
    let items = st.items();
    let rows = items.len() as u16 + 7;
    let rect = popup_rect(area, 72.min(area.width), rows.min(area.height));
    clear_padded(frame, app, rect);
    let keys = [("Enter", "compare"), ("Space", "on/off"), ("Esc", "cancel")];
    frame.render_widget(
        frame_block(app, &popup_title("Compare options", &keys)),
        rect,
    );
    let inner = Rect::new(
        rect.x + 2,
        rect.y + 1,
        rect.width.saturating_sub(4),
        rect.height.saturating_sub(2),
    );
    let width = inner.width as usize;
    let dim = Style::default().fg(Color::Gray);
    // 낮은 화면에서는 커서 줄이 보이게 목록을 민다. 아래 네 줄은 안내 자리다.
    let shown = (inner.height as usize).saturating_sub(4).max(1);
    let first = (st.sel + 1).saturating_sub(shown);
    let more =
        |on: bool, text: &'static str| Line::from(Span::styled(if on { text } else { "" }, dim));
    let below = first + shown < items.len();
    let mut lines = vec![more(first > 0, " ↑ more")];
    for (i, (label, on)) in items.into_iter().enumerate().skip(first).take(shown) {
        let text = format!(" [{}] {label}", if on { "x" } else { " " });
        let style = if i == st.sel {
            sel_style(app)
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(
            format!("{:<width$}", trunc(&text, width)),
            style,
        )));
    }
    lines.push(more(below, " ↓ more"));
    // 내용 비교는 서버 파일을 내려받으므로 처음에는 오래 걸린다고 알린다.
    let notes = if let Some(dirs) = st.build_dirs() {
        // 줄에서 잘린 폴더 이름까지 모두 보이게 두 줄에 나눠 쓴다.
        let mut notes = [String::new(), String::new()];
        let mut at = 0;
        for (i, dir) in dirs.iter().enumerate() {
            let part = format!("{dir}{} ", if i + 1 < dirs.len() { "," } else { "" });
            if at == 0 && notes[0].width() + part.width() > width {
                at = 1;
            }
            notes[at].push_str(&part);
        }
        notes.map(|n| n.trim_end().to_string())
    } else if st.opts.contents {
        [
            "Contents: server files are downloaded and read (slow at first).".to_string(),
            "Files unchanged since the last compare are not read again.".to_string(),
        ]
    } else {
        let note = "Files are compared by size and modified time.";
        [note.to_string(), String::new()]
    };
    for note in notes {
        lines.push(Line::from(Span::styled(trunc(&note, width), dim)));
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
}

/// 로컬 폴더끼리 비교하는 동안의 진행 창. (26-12-31)
fn draw_comparing(app: &App, frame: &mut Frame, area: Rect) {
    let rect = popup_rect(area, 76.min(area.width), 6.min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(app, &popup_title("Compare", &[("Esc", "cancel")])),
        rect,
    );
    let (Some(ctx), Some(job)) = (app.compare_ctx.as_ref(), app.compare_job.as_ref()) else {
        return;
    };
    let width = rect.width.saturating_sub(4);
    let names = vec![
        Line::from(trunc(
            &crate::fsutil::short_path(&ctx.local_root),
            width as usize,
        )),
        Line::from(trunc(&format!("↔ {}", ctx.remote_root), width as usize)),
    ];
    if rect.height < 6 || width == 0 {
        return;
    }
    frame.render_widget(
        Paragraph::new(names).style(popup_style(app)),
        Rect::new(rect.x + 2, rect.y + 1, width, 2),
    );
    let progress = job.progress.lock().map(|p| p.clone()).unwrap_or_default();
    draw_compare_progress(app, frame, rect.x + 2, rect.y + 4, width, &progress);
}

fn draw_drives(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::DrivesState) {
    let rows = st.items.len().clamp(3, 16) as u16;
    let rect = popup_rect(area, 60.min(area.width), (rows + 3).min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title("Drives", &[("Enter", "go"), ("Esc", "close")]),
        ),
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
        let style = if selected {
            sel_style(app)
        } else {
            popup_style(app)
        };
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

/// 서버 드라이브/볼륨 목록(Shift-D) — 고르면 그 드라이브로 원격 창이 이동한다.
fn draw_remote_drives(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::remote_ui::RemoteDrivesState,
) {
    let rows = st.items.len().clamp(3, 16) as u16;
    let rect = popup_rect(area, 60.min(area.width), (rows + 3).min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title("Server drives", &[("Enter", "go"), ("Esc", "close")]),
        ),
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
        let label = crate::remote_ui::drive_label(path);
        let text = pad_name(&format!(" {label}"), inner.width as usize);
        let style = if selected {
            sel_style(app)
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    let body_h = (inner.height as usize).saturating_sub(1).max(1);
    let start = st.sel.saturating_sub(body_h - 1);
    let visible: Vec<Line> = lines.into_iter().skip(start).take(body_h).collect();
    frame.render_widget(Paragraph::new(visible).style(popup_style(app)), inner);
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc("Up/Down Enter go  Esc close", inner.width as usize),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

/// 서버 폴더 트리 고르기(Shift-F) — 폴더만 트리로 보여 주고 Enter 로 그곳으로 이동한다.
fn draw_remote_tree_pick(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::remote_ui::RemoteTreePickState,
) {
    let w = (area.width * 85 / 100).max(44).min(area.width);
    let h = area.height.saturating_sub(2).max(10);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                &format!("Server {}", trunc(&st.server_name, 24)),
                &[("Enter", "go"), ("Esc", "cancel")],
            ),
        ),
        rect,
    );
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let tree_h = inner.height.saturating_sub(2).max(1) as usize;
    let rows = st.tree.visible_rows();
    let off = st.tree.sel.saturating_sub(tree_h.saturating_sub(1));
    let mut lines: Vec<Line> = Vec::new();
    for (i, row) in rows.iter().enumerate().skip(off).take(tree_h) {
        let selected = i == st.tree.sel;
        let node = &st.tree.nodes[row.id];
        let marker = if row.has_children {
            if row.expanded {
                "▾ "
            } else {
                "▸ "
            }
        } else {
            "  "
        };
        let prefix_w = row.prefix.width() + 2;
        let name = trunc(&node.name, width.saturating_sub(prefix_w));
        let name_style = if selected {
            sel_style(app)
        } else {
            Style::default().fg(color(app.cfg.theme.dir))
        };
        let line_style = if selected {
            sel_style(app)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let marker_style = if selected {
            sel_style(app)
        } else {
            Style::default().fg(Color::Gray)
        };
        let used = row.prefix.width() + 2 + name.width();
        let rest = width.saturating_sub(used);
        lines.push(Line::from(vec![
            Span::styled(row.prefix.clone(), line_style),
            Span::styled(marker, marker_style),
            Span::styled(name, name_style),
            Span::styled(" ".repeat(rest), name_style),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, tree_h as u16),
    );
    let footer_y = inner.y + tree_h as u16;
    let footer = if st.busy() {
        if st.status.is_empty() {
            " Reading…".to_string()
        } else {
            format!(" {}", st.status)
        }
    } else if st.status.is_empty() {
        " Right expand  Left collapse  Enter go  . hidden  Esc cancel".to_string()
    } else {
        format!(" {}", st.status)
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            pad_name(&trunc(&footer, width), width),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(
            inner.x,
            footer_y.min(inner.y + inner.height - 1),
            inner.width,
            1,
        ),
    );
}

/// 차이 화면의 배경색(256색 팔레트 — 어두운 빨강/주황/회색).
const DIFF_CHANGED_BG: Color = Color::Indexed(52);
const DIFF_CURRENT_BG: Color = Color::Indexed(94);
const DIFF_MISSING_BG: Color = Color::Indexed(236);
/// 계산 예산을 넘겨 같음/다름을 단정하지 못한 구간의 배경(중립 회색).
const DIFF_UNCERTAIN_BG: Color = Color::Indexed(238);
/// 그 구간 중 지금 보고 있는 묶음 — 일반 변경의 주황과 구분되는 밝은 회색.
const DIFF_UNCERTAIN_CURRENT_BG: Color = Color::Indexed(246);
/// 파일 비교 커서 막대 — 왼쪽(로컬)은 파랑, 오른쪽(원격)은 자주. 하단 두 줄도 같은 색을 쓴다.
const DIFF_CURSOR_LEFT_BG: Color = Color::Indexed(25);
const DIFF_CURSOR_RIGHT_BG: Color = Color::Indexed(91);

/// 차이 화면 한 칸 — (줄 번호, 표시할 글). 반대쪽에만 있는 줄이면 None.
type DiffCell = Option<(usize, String)>;

/// 글자마다 뷰어와 같은 색을 입힌 스팬. `runs` 가 모자라면 나머지는 `back` 그대로다. (26-12-31)
fn colored_spans(text: &str, runs: &[(usize, Style)], back: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut rest = text;
    for (n, style) in runs {
        if rest.is_empty() {
            break;
        }
        let cut = rest.char_indices().nth(*n).map_or(rest.len(), |(at, _)| at);
        let style = if back.bg == Some(DIFF_UNCERTAIN_CURRENT_BG) {
            // 밝은 회색 바탕에서는 옅은 색이 묻히므로 흰 글자로 둔다.
            back
        } else if back.bg.is_some() {
            crate::diff_color::on_background(*style, back)
        } else {
            *style
        };
        out.push(Span::styled(rest[..cut].to_string(), style));
        rest = &rest[cut..];
    }
    if !rest.is_empty() {
        out.push(Span::styled(rest.to_string(), back));
    }
    out
}

/// 차이 화면 한쪽(왼쪽 또는 오른쪽)의 한 줄 스팬 — 줄 번호와 내용, 폭을 꼭 채운다.
fn diff_side_spans(
    (cell, runs): (&DiffCell, &[(usize, Style)]),
    width: usize,
    gutter: usize,
    kind: crate::diff::RowKind,
    current: bool,
    selected: bool,
    cursor_bg: Color,
) -> Vec<Span<'static>> {
    use crate::diff::RowKind;
    if width == 0 {
        return Vec::new();
    }
    let uncertain = kind == RowKind::Uncertain;
    let changed = kind.is_diff();
    let (bg, fg) = if selected {
        // 커서가 놓인 줄 — 왼쪽/오른쪽 칸마다 다른 색의 막대로 칠한다.
        (Some(cursor_bg), Color::White)
    } else if uncertain && current {
        (Some(DIFF_UNCERTAIN_CURRENT_BG), Color::White)
    } else if current {
        (Some(DIFF_CURRENT_BG), Color::White)
    } else if uncertain {
        (Some(DIFF_UNCERTAIN_BG), Color::White)
    } else if changed && cell.is_some() {
        (Some(DIFF_CHANGED_BG), Color::White)
    } else if changed {
        (Some(DIFF_MISSING_BG), Color::Indexed(240))
    } else {
        (None, Color::White)
    };
    let mut style = Style::default().fg(fg);
    if let Some(b) = bg {
        style = style.bg(b);
    }
    if selected {
        style = style.add_modifier(Modifier::BOLD);
    }
    let gutter_w = gutter.min(width);
    let text_w = width.saturating_sub(gutter_w);
    let num_w = gutter_w.saturating_sub(1);
    let (num, text) = match cell {
        Some((n, t)) => (format!("{:>num_w$} ", n + 1), trunc(t, text_w)),
        None => (
            format!("{:>num_w$} ", ""),
            if text_w > 0 {
                "░".repeat(text_w)
            } else {
                String::new()
            },
        ),
    };
    let mut out = Vec::new();
    out.push(Span::styled(num, style));
    let tw = text.width();
    if tw > 0 {
        out.extend(colored_spans(&text, runs, style));
    }
    let pad = text_w.saturating_sub(tw);
    if pad > 0 {
        out.push(Span::styled(" ".repeat(pad), style));
    }
    out
}

/// 비교 화면 가운데 띠의 폭 — 세로선 4개 + 칸 3개(`→` / `=`·`≠` / `←`).
const CMP_SEP_W: usize = 7;

/// 비교 화면 가운데 띠(7칸) — `│ → │ =/≠ │ ← │`.
///
/// 왼쪽 칸은 오른쪽으로 복사(`→`), 가운데는 같은지 다른지(`=`/`≠`, 불확정은 `?`),
/// 오른쪽 칸은 왼쪽으로 복사(`←`). `to_right`/`to_left` 가 Some 이면 그 칸에 화살표를
/// 보여 주고(그 스타일로 칠한다), None 이면 빈칸이다. 세로선은 `bar` 스타일.
fn compare_separator_spans(
    left_bar: Style,
    to_right: Option<Style>,
    eq: &'static str,
    eq_style: Style,
    to_left: Option<Style>,
    right_bar: Style,
) -> Vec<Span<'static>> {
    let cell = |on: Option<Style>, ch: &'static str, bar: Style| -> Span<'static> {
        match on {
            Some(st) => Span::styled(ch, st),
            None => Span::styled(" ", bar),
        }
    };
    vec![
        Span::styled("│", left_bar),
        cell(to_right, "→", left_bar),
        Span::styled("│", left_bar),
        Span::styled(eq, eq_style),
        Span::styled("│", right_bar),
        cell(to_left, "←", right_bar),
        Span::styled("│", right_bar),
    ]
}

/// 가운데 띠의 복사 화살표 칸 화면 영역 — 띠 시작 x(`sep_x`), 줄 y.
fn sep_arrow_rect(sep_x: u16, y: u16, to_right: bool) -> Rect {
    let dx: u16 = if to_right { 1 } else { 5 };
    Rect::new(sep_x + dx, y, 1, 1)
}

/// 파일 비교 화면 — 좌우로 나눠 로컬/원격 파일을 나란히 보여 주고 다른 줄을 색으로 칠한다.
///
/// 커서 막대가 있어 위/아래로 줄을 옮기며 보고(스크롤 방식은 폴더 비교와 같다 — 화면 안이면
/// 커서만, 화면 밖으로 나갈 때만 스크롤), 맨 아래 두 줄에는 커서가 놓인 줄의 왼쪽/오른쪽
/// 문자열을 화면 너비로 길게 보여 준다(좌우 칸이 좁아 다 안 보이는 긴 줄을 읽기 위한 것).
fn draw_filediff(app: &mut App, frame: &mut Frame, area: Rect, st: &mut crate::diff::DiffState) {
    let rect = popup_rect(
        area,
        area.width.saturating_sub(2).max(40).min(area.width),
        area.height.saturating_sub(1).max(10).min(area.height),
    );
    clear_padded(frame, app, rect);
    let copy_keys = match st.locked {
        (true, true) => "",
        (true, false) => "→",
        (false, true) => "←",
        (false, false) => "→/←",
    };
    let keys = [
        (copy_keys, "copy line"),
        ("F3", "next"),
        ("F4", "prev"),
        ("Esc", "close"),
    ];
    let title = format!(
        "Compare {} ↔ {}",
        trunc(&st.left_title, 30),
        trunc(&st.right_title, 30)
    );
    frame.render_widget(
        frame_block(
            app,
            &popup_title(&title, &keys[usize::from(copy_keys.is_empty())..]),
        ),
        rect,
    );
    let mut inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    // 맨 위 한 줄 — 양쪽이 언제 것인지(git 비교).
    if let Some((left, right)) = st.heads.as_ref().filter(|_| inner.height >= 7) {
        let body_w = (inner.width as usize).saturating_sub(CMP_SEP_W);
        let left_w = body_w / 2;
        let left = pad_name(&trunc(&format!(" {left}"), left_w), left_w + CMP_SEP_W);
        let right = trunc(right, body_w - left_w);
        let style = Style::default().fg(color(app.cfg.theme.fkey_key));
        let style = style.add_modifier(Modifier::BOLD);
        frame.render_widget(
            Paragraph::new(Span::styled(format!("{left}{right}"), style)).style(popup_style(app)),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        inner.y += 1;
        inner.height -= 1;
    }
    // 맨 아래 두 줄(커서 줄의 왼쪽·오른쪽 문자열) + 그 위 요약 줄 + (한도 경고) 를 떼고 본문 높이.
    let detail_h: u16 = if inner.height >= 5 { 2 } else { 0 };
    let warn_line = st.diff.limited && inner.height >= detail_h + 3;
    let sub: u16 = 1 + detail_h + u16::from(warn_line);
    let body_h = inner.height.saturating_sub(sub).max(1) as usize;
    app.hits.diff_h = body_h as u16;
    let width = inner.width as usize;
    let total = st.diff.rows.len();
    // 커서 — 폴더 비교와 같은 스크롤 규칙: 화면 안이면 top 그대로, 밖으로 나갈 때만 민다.
    let sel = st.sel.min(total.saturating_sub(1));
    st.sel = sel;
    let mut off = st.top.min(total.saturating_sub(body_h));
    if sel < off {
        off = sel;
    } else if sel >= off + body_h {
        off = sel + 1 - body_h;
    }
    st.top = off;
    st.prepare_colors(off, body_h);
    let runs_of = |cell: &DiffCell, left: bool| {
        cell.as_ref()
            .map_or_else(Vec::new, |(n, _)| st.line_runs(left, *n))
    };
    let (lmax, rmax) = st.diff.max_lines();
    let ldig = lmax.max(1).to_string().len().max(3);
    let rdig = rmax.max(1).to_string().len().max(3);
    let lgut = ldig + 1;
    let rgut = rdig + 1;
    // 가운데 띠 7칸(`│ → │ =/≠ │ ← │`) — 세로선으로 구분된 3칸.
    let body_w = width.saturating_sub(CMP_SEP_W);
    let left_w = body_w / 2;
    let right_w = body_w - left_w;
    let sep_x = inner.x + left_w as u16;
    app.hits.copy_arrows.clear();
    let (cur_start, cur_end) = if st.diff.hunks.is_empty() {
        (0, 0)
    } else {
        st.diff.hunk_range(st.cur_hunk)
    };
    let left_cursor = Style::default()
        .fg(Color::White)
        .bg(DIFF_CURSOR_LEFT_BG)
        .add_modifier(Modifier::BOLD);
    let right_cursor = Style::default()
        .fg(Color::White)
        .bg(DIFF_CURSOR_RIGHT_BG)
        .add_modifier(Modifier::BOLD);
    let mut lines: Vec<Line> = Vec::new();
    for (i, row) in st
        .diff
        .rows
        .iter()
        .enumerate()
        .skip(st.top)
        .take(body_h.min(total.saturating_sub(st.top)))
    {
        let changed = row.kind.is_diff();
        let current = changed && i >= cur_start && i < cur_end;
        let selected = i == sel;
        let mut spans = diff_side_spans(
            (&row.left, &runs_of(&row.left, true)),
            left_w,
            lgut,
            row.kind,
            current,
            selected,
            DIFF_CURSOR_LEFT_BG,
        );
        // 가운데 띠 — `→`(왼쪽→오른쪽 복사) `=`/`≠`(같은지 다른지; 불확정은 `?`) `←`(오른쪽→
        // 왼쪽 복사). 화살표는 이 줄이 다를 때만 뜬다(같은 줄에는 없다). 커서 줄이면 그 쪽
        // 막대 색으로 칠한다.
        use crate::diff::RowKind;
        let changed_row = row.kind.is_diff();
        let to_right = changed_row && row.left.is_some() && !st.locked.1;
        let to_left = changed_row && row.right.is_some() && !st.locked.0;
        let eq = match row.kind {
            RowKind::Same => "=",
            RowKind::Uncertain => "?",
            _ => "≠",
        };
        let bar_style = if selected {
            left_cursor
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let arrow_style = |sel: Style| -> Style {
            if selected {
                sel
            } else {
                Style::default().fg(Color::LightGreen)
            }
        };
        let eq_style = if selected {
            left_cursor
        } else if row.kind == RowKind::Same {
            Style::default().fg(Color::DarkGray)
        } else {
            Style::default().fg(Color::Yellow)
        };
        spans.extend(compare_separator_spans(
            bar_style,
            to_right.then(|| arrow_style(left_cursor)),
            eq,
            eq_style,
            to_left.then(|| arrow_style(right_cursor)),
            bar_style,
        ));
        let line_y = inner.y + (i - st.top) as u16;
        if to_right {
            app.hits.copy_arrows.push((
                sep_arrow_rect(sep_x, line_y, true),
                crate::app::CopyArrowHit {
                    row: i,
                    to_right: true,
                },
            ));
        }
        if to_left {
            app.hits.copy_arrows.push((
                sep_arrow_rect(sep_x, line_y, false),
                crate::app::CopyArrowHit {
                    row: i,
                    to_right: false,
                },
            ));
        }
        spans.extend(diff_side_spans(
            (&row.right, &runs_of(&row.right, false)),
            right_w,
            rgut,
            row.kind,
            current,
            selected,
            DIFF_CURSOR_RIGHT_BG,
        ));
        lines.push(Line::from(spans));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, body_h as u16),
    );
    let footer_y = inner.y + inner.height - 1 - detail_h;
    if warn_line {
        let warn = " ⚠ comparison limited — uncertain (?) rows may contain equal lines ";
        frame.render_widget(
            Paragraph::new(Span::styled(
                trunc(warn, width),
                Style::default().fg(Color::LightYellow),
            ))
            .style(popup_style(app)),
            Rect::new(inner.x, footer_y - 1, inner.width, 1),
        );
    }
    let diffs = st.diff.diff_count();
    let dirty = if st.changed() {
        "  [modified — Esc asks to save]"
    } else {
        ""
    };
    let copy = match st.locked {
        (true, true) => "",
        (true, false) => "→ copy right  ",
        (false, true) => "← copy left  ",
        (false, false) => "→ copy right  ← copy left  ",
    };
    let foot = if diffs == 0 {
        let same = if st.diff.cr_only {
            "same text — only CR line ends differ"
        } else {
            "identical — no differences"
        };
        format!(" {same}   Up/Down PgUp/PgDn  Esc close{dirty}")
    } else {
        format!(
            " {diffs} difference(s)   hunk {}/{}   row {}/{total}   {copy}F3 next  F4 prev  Esc close{dirty}",
            st.cur_hunk + 1,
            diffs,
            if total == 0 { 0 } else { sel + 1 },
        )
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&foot, width),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, footer_y, inner.width, 1),
    );
    if detail_h == 2 {
        // 커서가 놓인 줄의 왼쪽/오른쪽 문자열을 화면 너비로 길게 — 긴 줄도 다 읽을 수 있게.
        let row = st.diff.rows.get(sel);
        // 하단 두 줄도 커서 막대와 같은 색(왼쪽 파랑·오른쪽 자주)으로 칠해 어느 쪽 줄인지
        // 한눈에 알게 한다.
        let mut detail = |mark: &str, cell: Option<&(usize, String)>, y: u16, style: Style| {
            let text = cell.map(|(_, t)| t.as_str()).unwrap_or("");
            let line = trunc(&format!(" {mark} {text}"), width);
            let pad = width.saturating_sub(line.width());
            // 앞의 표시 세 칸은 막대 색 그대로 둔다.
            let mut runs = vec![(3, Style::default().fg(Color::White))];
            runs.extend(cell.map_or_else(Vec::new, |(n, _)| st.line_runs(mark == "◀", *n)));
            let mut spans = colored_spans(&line, &runs, style);
            spans.push(Span::styled(" ".repeat(pad), style));
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(popup_style(app)),
                Rect::new(inner.x, y, inner.width, 1),
            );
        };
        detail(
            "◀",
            row.and_then(|r| r.left.as_ref()),
            inner.y + inner.height - 2,
            left_cursor,
        );
        detail(
            "▶",
            row.and_then(|r| r.right.as_ref()),
            inner.y + inner.height - 1,
            right_cursor,
        );
    }
}

/// Alt-P(네트워크 창 닫힘) 파일 비교 — 비교할 다른 파일을 고르는 창.
/// 화면 한쪽에 붙는 고르기 창 — 세로는 가운데, 가로는 왼쪽 또는 오른쪽 가장자리에 붙인다.
fn side_popup_rect(area: Rect, w: u16, h: u16, on_right: bool) -> Rect {
    let w = w.max(2).min(area.width);
    let h = h.max(2).min(area.height);
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let x = if on_right {
        area.x + area.width.saturating_sub(w)
    } else {
        area.x
    };
    Rect::new(x, y, w, h)
}

/// 파일 고르기 창이 들어갈 만한 최소 폭(이보다 좁으면 더 넓은 쪽을 고른다).
const MIN_PICK_W: u16 = 20;

/// 지금 커서가 있는 목록 칸의 화면 영역(고르기 창이 그 칸을 가리지 않게 배치하려고 쓴다).
///
/// `draw_list` 와 같은 열 계산을 쓴다 — `app.hits.list`·`col_w`·`cols`·`rows` 는 목록을
/// 그릴 때 남은 값이다. 목록을 아직 그리지 않았으면 None.
fn source_cell_rect(app: &App) -> Option<Rect> {
    let list = app.hits.list;
    let cols = app.cols().max(1);
    let col_w = app.hits.col_w;
    if list.width == 0 || list.height == 0 || col_w == 0 {
        return None;
    }
    let rows = app.rows().max(1);
    let cap = rows * cols;
    let start = (app.sel / cap) * cap;
    let k = app.sel.saturating_sub(start);
    let col = k / rows;
    if col >= cols {
        return None;
    }
    let x = list.x + col as u16 * col_w;
    let w = if col + 1 >= cols {
        (list.x + list.width).saturating_sub(x)
    } else {
        col_w.saturating_sub(1)
    };
    if w == 0 {
        return None;
    }
    Some(Rect::new(x, list.y + (k % rows) as u16, w, 1))
}

/// 파일 고르기 창의 자리 — **원본 칸을 가리지 않는 쪽**에, 남는 폭에 맞춰 크기를 줄여 놓는다.
///
/// 원본 칸이 화면 왼쪽 절반에 있으면 오른쪽에(화면 가운데부터 원본 칸 오른쪽 끝 중 더 먼
/// 곳에서 시작), 오른쪽 절반에 있으면 왼쪽에 둔다. 그쪽 폭이 `MIN_PICK_W` 보다 좁으면 원본
/// 칸을 벗어난 다른 쪽 여유 공간을 쓰고, 둘 다 없으면 화면 가운데 팝업으로 물러난다.
fn pick_popup_rect(app: &App, area: Rect, st: &crate::app::LocalFilePickState) -> Rect {
    let want_w = ((area.width as usize * 45) / 100)
        .max(24)
        .min(area.width as usize) as u16;
    let h = area.height.saturating_sub(2).max(8).min(area.height);
    let Some(cell) = source_cell_rect(app) else {
        return side_popup_rect(area, want_w, h, st.on_right);
    };
    let mid = area.x + area.width / 2;
    let right_edge = area.x + area.width;
    // 원본 칸의 오른쪽 여유(화면 가운데와 원본 칸 끝 중 더 먼 곳부터).
    let right_x = mid.max(cell.x + cell.width);
    let right_w = right_edge.saturating_sub(right_x);
    // 원본 칸의 왼쪽 여유(화면 가운데와 원본 칸 앞 중 더 가까운 곳까지).
    let left_w = cell.x.min(mid).saturating_sub(area.x);
    let cell_on_left = cell.x + cell.width / 2 < mid;
    let (use_right, avail) = if cell_on_left {
        if right_w >= MIN_PICK_W {
            (true, right_w)
        } else if left_w > right_w {
            (false, left_w)
        } else {
            (true, right_w)
        }
    } else if left_w >= MIN_PICK_W {
        (false, left_w)
    } else if right_w > left_w {
        (true, right_w)
    } else {
        (false, left_w)
    };
    if avail < 2 {
        return side_popup_rect(area, want_w, h, st.on_right);
    }
    let w = want_w.min(avail).max(2);
    let x = if use_right {
        right_edge.saturating_sub(w)
    } else {
        area.x
    };
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

/// Alt-P(네트워크 창 닫힘) 파일 비교 — 고른 폴더의 파일에서 비교 대상을 고른다.
///
/// 창은 **원본 파일의 반대쪽 절반**에 세로로 크게 띄운다(원본이 왼쪽 열에 있으면 오른쪽,
/// 오른쪽 열에 있으면 왼쪽) — 비교할 파일을 고르는 동안 목록이 가리지 않는다.
fn draw_local_file_pick(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &mut crate::app::LocalFilePickState,
) {
    let rect = pick_popup_rect(app, area, st);
    clear_padded(frame, app, rect);
    let title = format!(
        "Compare {} with — {}",
        trunc(&st.source_name, 18),
        trunc(&crate::fsutil::short_path(&st.folder), 24)
    );
    frame.render_widget(
        frame_block(
            app,
            &popup_title(&title, &[("Enter", "compare"), ("Esc", "cancel")]),
        ),
        rect,
    );
    let inner = Rect::new(
        rect.x + 1,
        rect.y + 1,
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(2),
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let body_h = (inner.height as usize).saturating_sub(1).max(1);
    st.page = body_h;
    // 그리면서 선택을 범위 안으로만 맞춘다 — clamp_sel 은 글자 점프 상태까지 지우므로
    // 여기서는 직접 자른다(같은 글자 반복 점프가 프레임마다 끊기지 않게).
    let visible_count = st.visible().len();
    st.sel = st.sel.min(visible_count.saturating_sub(1));
    let visible = st.visible();
    // 선택이 화면 밖으로 나가지 않게 스크롤을 맞춘다.
    let off = st.sel.saturating_sub(body_h.saturating_sub(1));
    let mut lines = Vec::new();
    if visible.is_empty() {
        // 보이는 파일이 없다 — 숨김 파일만 있는 폴더면 `.` 로 보이게 할 수 있다.
        let text = if st.show_hidden {
            " (no files)".to_string()
        } else {
            " (no visible files — press . to show hidden files)".to_string()
        };
        lines.push(Line::from(Span::styled(
            trunc(&text, inner.width as usize),
            Style::default().fg(Color::Gray),
        )));
    }
    let width = inner.width as usize;
    for (i, (name, _, size)) in visible.iter().enumerate().skip(off).take(body_h) {
        let selected = i == st.sel;
        let size_text = crate::fsutil::size_with_unit(*size);
        let tail = format!(" {} ", size_text);
        let tail_w = tail.width();
        let name_w = width.saturating_sub(tail_w + 1).max(1);
        let line_text = pad_name(
            &format!(" {}{}", pad_name(&trunc(name, name_w), name_w), tail),
            width,
        );
        let style = if selected {
            sel_style(app)
        } else if name.starts_with('.') {
            Style::default().fg(color(app.cfg.theme.hidden))
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(line_text, style)));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, body_h as u16),
    );
    let hint = format!(
        " {}/{}   Up/Down Enter compare  . hidden  Esc cancel",
        if visible.is_empty() { 0 } else { st.sel + 1 },
        visible.len()
    );
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&hint, width),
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
            &popup_title(
                "QCD",
                &[
                    ("Up/Down", "slot"),
                    ("1-0", "jump"),
                    ("Enter", "go/assign"),
                    ("a", "assign"),
                    ("d", "delete"),
                    ("Esc", "close"),
                ],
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
        let style = if selected {
            sel_style(app)
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
    let hint = "Up/Down  1-0: jump  a: assign  d: delete  Esc";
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
            &popup_title(
                "Menu",
                &[
                    ("Left/Right", "category"),
                    ("Up/Down", "item"),
                    ("Enter", "run"),
                    ("Esc", "close"),
                ],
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
            trunc(
                &format!(" {} ", app.view_state_line()),
                inner.width as usize,
            ),
            Style::default().fg(Color::LightCyan),
        )));
    }
    for (i, (action, label)) in items.iter().enumerate() {
        let style = if i == st.item {
            sel_style(app)
        } else {
            popup_style(app)
        };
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
fn draw_settings(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &mut crate::settings::SettingsState,
) {
    let w = area.width.saturating_sub(6).clamp(40, 86);
    let h = area.height.saturating_sub(2).max(12);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                "Settings",
                &[
                    ("Left/Right", "pane"),
                    ("Up/Down", "move"),
                    ("Enter", "change"),
                    ("Esc", "close"),
                ],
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
        tabs.push(Line::from(Span::styled(
            format!(" {} ", tab.label()),
            style,
        )));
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

    let status = if let Some(msg) = st.active_status() {
        format!(" {} ", msg)
    } else if st.current_tab() == SettingsTab::Hotkeys {
        " %F = selected file (quoted), %D = current dir (quoted), %f/%d = raw ".to_string()
    } else if st.current_tab() == SettingsTab::Network {
        " Enter: edit  n: add  d: delete  t: test  i: import ~/.ssh/config ".to_string()
    } else {
        " Shift-F1 opens this dialog and cannot be reassigned ".to_string()
    };
    let path_line = format!(
        " File: {}  (theme + shortcuts + recent + QCD) ",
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
            Rect::new(inner.x, inner.y + body_h + 1, inner.width, 1),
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
        SettingsTab::Network => {
            let off = st.row.saturating_sub(rows_h.saturating_sub(1));
            let total = st.rows_len();
            for i in off..total.min(off + rows_h) {
                let style = if i == st.row { sel } else { popup_style(app) };
                let text = if i == 0 {
                    "  [ + Add server ]".to_string()
                } else {
                    match st.servers.get(i - 1) {
                        Some(sv) => format!(
                            "  {}  {}  [{}]",
                            pad_name(&sv.display_name(), 16),
                            pad_name(&sv.address(), 28),
                            sv.auth.label()
                        ),
                        None => String::new(),
                    }
                };
                lines.push(Line::from(Span::styled(
                    pad_name(&trunc(&text, width as usize), width as usize),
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
            for l in crate::settings::about_help(
                app.keyboard_enhanced,
                app.cfg.bar_modifier_switch,
                app.saw_modifier_event,
            ) {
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
fn draw_color_pick(app: &App, frame: &mut Frame, area: Rect, target: ColorTarget, idx: usize) {
    let pick = popup_rect(area, 30, 20);
    clear_padded(frame, app, pick);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                "Color",
                &[("Up/Down", "color"), ("Enter", "pick"), ("Esc", "close")],
            ),
        ),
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
        let style = if i == idx {
            sel_style(app)
        } else {
            popup_style(app)
        };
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
        frame_block(
            app,
            &popup_title(
                "Help",
                &[
                    ("Up/Down", "scroll"),
                    ("PgUp/PgDn", "page"),
                    ("Esc", "close"),
                ],
            ),
        ),
        area,
    );
    let inner = Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    );
    let mut lines: Vec<Line> = Vec::new();
    for l in help_lines() {
        lines.push(Line::from(Span::styled(
            trunc(&l, inner.width as usize),
            Style::default().fg(Color::White),
        )));
    }
    let visible: Vec<Line> = lines
        .into_iter()
        .skip(st.top)
        .take(inner.height as usize)
        .collect();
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
        "  .         Hidden files   \\  Root".to_string(),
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
        "  Alt-R / Ctrl-Shift-R  Refresh this folder".to_string(),
        "  . / Shift-Z       Show hidden files (hidden by default)".to_string(),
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
        "  Alt-M  Find modified files: changed today / 1-2 weeks / 1-2 months, by folder (Menu > File)".to_string(),
        "         G there: git check - files changed since the last commit, Enter compares side by side".to_string(),
        "    searches the marked folders, else the folder under the cursor, else this folder; Enter views".to_string(),
        #[cfg(target_os = "macos")]
        "  Ctrl-L (same as Alt-N)  Network window (SFTP): server -> right/bottom pane; Tab switches focus"
            .to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Alt-N  Network window (SFTP): server -> right/bottom pane; Tab switches focus"
            .to_string(),
        "  Ctrl-C copies the focused pane's selection to the other pane (upload / download)"
            .to_string(),
        "  Upload/move asks Yes/No first (lists items + target); same-name files ask overwrite"
            .to_string(),
        #[cfg(target_os = "macos")]
        "  Ctrl-P compare (bottom bar: C-P Compare), same as Alt-P: net window open -> pick the other side;".to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Alt-P compare (bottom bar: Alt-P Compare): net window open -> pick the other side;".to_string(),
        "  items marked with Space on either side -> only those are compared, by name, at once".to_string(),
        "  net window closed -> NCD opens: pick a folder (folder: compare it; file: open it)".to_string(),
        "  File pick: one-side tall window (opposite half), name order, first letter jumps, . hidden".to_string(),
        "  File compare: side-by-side diff (CRLF = LF, other bytes exact; tab=\\t, backslash=\\\\), F3/F4".to_string(),
        "  Folder compare: Space selects files or folders, Ctrl-C copies them from the focused side (Tab) to the other"
            .to_string(),
        "  Limited compare: grey ? rows are uncertain, yellow \"comparison limited\" line above the footer".to_string(),
        "  Ctrl-C / Ctrl-M / Ctrl-E open a picker: tree on top, Tab to Target".to_string(),
        #[cfg(target_os = "macos")]
        "  Ctrl-H (or Alt-F / Ctrl-Shift-F)  Find history: last 10 finds - Enter runs one again".to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Alt-F (or Ctrl-Shift-F)  Find history: last 10 finds - Enter runs one again".to_string(),
        "  Ctrl-N new folder   Ctrl-T new file   Ctrl-V view   Ctrl-X quit".to_string(),
        "  /  Run command  ?  Filter (live)".to_string(),
        "  Ctrl-Backspace  Previous dir".to_string(),
        String::new(),
        "[Keys]".to_string(),
        "  F1-F9 / Shift-F1-F9 / Ctrl-F1-F9  Run registered hotkey".to_string(),
        #[cfg(target_os = "macos")]
        "  Shift-F1  Settings    F10  NCD    Ctrl-Q  QCD    Ctrl-O  Menu".to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Shift-F1  Settings    F10  NCD    F11 QCD    F12  Menu".to_string(),
        "  Ctrl-Q  QCD (same as F11, works in every terminal)".to_string(),
        "  QCD: 1-0 jumps to a slot, a assigns, d clears, Enter on an empty slot picks one"
            .to_string(),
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
        "  Example: tar czf out.tgz %F   -> prefer %F: raw names can run commands".to_string(),
        String::new(),
        "[Inside NCD]".to_string(),
        "  Up/Down move  Left collapse/parent  Right expand/child".to_string(),
        "  Enter: go  F2: rescan  F3: next drive  F6: rename  F7: mkdir  F8: delete".to_string(),
        "  .: show hidden folders (off by default, separate from the list)".to_string(),
        "  F9: folder size (subtree, background) — bottom bar shows progress, Esc cancels"
            .to_string(),
        "  With 2+ drives the top rows are drives: Home jumps up, Right expands one".to_string(),
        "  Opened by Shift-F or Tab it picks a folder: Enter moves there, Esc cancels".to_string(),
        String::new(),
        "[Server (SFTP)]".to_string(),
        "  F12 > Tools > Network servers (or Ctrl-L) opens the network window".to_string(),
        "  Register servers: F12 > Tools > Settings > Network tab".to_string(),
        #[cfg(target_os = "macos")]
        "  Ctrl-L (same as Alt-N): network window (right/bottom pane) - server -> login (password auth)".to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Alt-N: network window (right/bottom pane) - server -> login (password auth)".to_string(),
        "  A server that is this machine (localhost/own name/own address) is refused: same place"
            .to_string(),
        "  Tab switches local list <-> remote file list (same look; Enter opens a folder)"
            .to_string(),
        "  Remote list: same keys as the local list, applied to the remote folder".to_string(),
        "  Enter open (file: view)  Backspace parent  Left/Right column  / path  . hidden"
            .to_string(),
        "  Letter: jump to the next name starting with it  Shift-N/E/S/T, Shift--: sort both lists"
            .to_string(),
        "  F2/Ctrl-V view (inside its pane)  F1-F9 hotkeys (remote %f: temp download, upload back)"
            .to_string(),
        "  Ctrl-R rename  Ctrl-N/Ctrl-K mkdir  Ctrl-T new file  Ctrl-D/Del delete".to_string(),
        "  Shift-D server drives list  Shift-F server folder tree  Tab switches panes (each view keeps its own viewer)"
            .to_string(),
        "  Delete: marked items first (one after another), else the item under the cursor"
            .to_string(),
        "  While deleting, all keys and mouse clicks are locked; failures open a"
            .to_string(),
        "  Delete failed window (Esc or right-click restores the window underneath)".to_string(),
        "  Quitting (Ctrl-X) while a task is running shows the task and asks to confirm"
            .to_string(),
        "  Ctrl-T new file  Ctrl-S sort  Ctrl-A mark all  Ctrl-O menu  Ctrl-Q QCD  Ctrl-X quit"
            .to_string(),
        "  Same 2-4 column layout as the local list (Ctrl-Left/Right)".to_string(),
        "  Ctrl-C: local pane -> upload to the remote folder, remote pane -> download to local"
            .to_string(),
        "  Ctrl-M / Ctrl-W: move between the panes (delete the source only after it succeeds)"
            .to_string(),
        "  Compress (Ctrl-Z) / Extract (Ctrl-E) / Find (Ctrl-F): local list only".to_string(),
        #[cfg(target_os = "macos")]
        "  Ctrl-P (same as Alt-P): pick the counterpart on the other side, then compare (files or folders)".to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Alt-P: pick the counterpart on the other side, then compare (files or folders)".to_string(),
        "  Ctrl-Shift-R (or Shift-R): reload the remote folder (same as Alt-R)".to_string(),
        "  File compare: side-by-side diff, cursor bar (blue left / magenta right; Up/Down; scroll only past the page)"
            .to_string(),
        "  Bottom two rows show the cursor line in full (left above, right below) in the same blue/magenta"
            .to_string(),
        "  Middle strip (3 cells between lines): → copy right, =/≠ same or different, ← copy left; click an arrow or use keys"
            .to_string(),
        "  Arrows/≠ appear only for truly different items (one side, size, type); mtime-only newer files get colour only".to_string(),
        "  File compare colors code, JSON and Markdown (source lines) like the F2 viewer".to_string(),
        "  File compare arrows show only on different lines; Esc asks to save the changed side(s), left then right"
            .to_string(),
        "  Folder compare (LOCAL | REMOTE): folder tree (Enter/Right expand, Left collapse), . hidden toggle"
            .to_string(),
        "  Colours: red folder = unchanged, bright red = changed contents, blue = added, red file = newer"
            .to_string(),
        "  Enter on a file opens the file compare; Esc returns and the row shows the result, = or ≠ (F3/F4 next/prev diff)"
            .to_string(),
        "  Folder compare: Space selects a file or folder (even an identical one) so its copy arrows appear; ←/→ confirms over the compare"
            .to_string(),
        "  Folder compare focus: Tab moves the keyboard focus between sides — focused cursor bar is bright, the other dark red"
            .to_string(),
        "  Folder compare: c compares contents (= / ≠) - of the selected files and folders, or of every file that is not the same".to_string(),
        "  Server folder compare: a uploads every file, Esc closes (or stops the contents compare)".to_string(),
        "  Two local folders are compared by contents (CR line ends ignored); Esc cancels".to_string(),
        "  Server folder compare asks first: skip log/logs and tmp/temp folders, *.log, *.txt, build folders per language (node_modules, target, ...); compare contents (Space on/off, Enter start)"
            .to_string(),
        "  Uploads write .name.ndir-part and swap in only when complete (resumable)".to_string(),
        String::new(),
        "[Folder picker (copy / move / extract)]".to_string(),
        "  Same keys as the NCD tree: F2 rescan F3 drive F6 rename F7 mkdir F8 delete F9 size"
            .to_string(),
        "  Tab: Target line  Enter: start there  Esc: cancel".to_string(),
        String::new(),
        "[Mouse]".to_string(),
        "  Click select, double-click open, wheel scroll, right-click cancel".to_string(),
        "  Click the bottom action bar or the top hotkey bar to run them.".to_string(),
        String::new(),
        "[Viewer]".to_string(),
        "  F2 / Ctrl-V  Open the built-in viewer (F2 is fixed)".to_string(),
        "  Text files show line numbers; binary files open as a hex dump".to_string(),
        "  Markdown (.md) opens formatted: F2 switches between formatted and source".to_string(),
        "  JSON opens as a tree: Right opens, Left closes, Enter or click toggles,".to_string(),
        "  + opens all, - closes all, Shift-Left/Right columns, F2 plain text".to_string(),
        "  Source code files are colored (keywords, functions, strings, comments ...)".to_string(),
        "  Ctrl-F search (centered box): F3 next match, F4 or Shift-F3 previous".to_string(),
        "  Ubuntu's default terminal cannot send Shift-F3, so use F4 there".to_string(),
        "  Up/Down PgUp/PgDn or mouse wheel scroll, Left/Right columns, Esc close"
            .to_string(),
        "  Home goes to the start and undoes any sideways scroll".to_string(),
        String::new(),
        "[Find files]".to_string(),
        "  Ctrl-F opens the find box: name pattern + optional text search".to_string(),
        #[cfg(target_os = "macos")]
        "  Ctrl-H (or Alt-F / Ctrl-Shift-F) lists the last 10 finds (File > Find history); Enter reruns one".to_string(),
        #[cfg(not(target_os = "macos"))]
        "  Alt-F (or Ctrl-Shift-F) lists the last 10 finds (File > Find history); Enter reruns one".to_string(),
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

fn draw_message(app: &mut App, frame: &mut Frame, area: Rect, st: &crate::viewer::MessageState) {
    // 폭 계산은 `message_inner_width` 와 같은 식(창·안쪽 폭을 그대로 맞춘다).
    let popup_w = crate::remote_ui::message_inner_width(area.width)
        .saturating_add(4)
        .min(area.width as usize) as u16;
    let rect = popup_rect(area, popup_w, area.height.saturating_sub(4));
    clear_padded(frame, app, rect);
    frame.render_widget(frame_block(app, &format!("[ {} ]", st.title)), rect);
    let inner = Rect::new(
        rect.x + 2,
        rect.y + 1,
        rect.width.saturating_sub(4),
        rect.height.saturating_sub(2),
    );
    let visible = inner.height.saturating_sub(1) as usize;
    // `wrap` 메시지는 지금 실제 안쪽 폭으로 다시 접는다 — 좁은 화면·창 크기 변경에도
    // 글자가 잘리지 않는다(경고 상세 등).
    let display: Vec<String> = if st.wrap {
        crate::ssh::compare::wrap_warning_lines(&st.lines, inner.width as usize)
    } else {
        st.lines.clone()
    };
    let top = st.top.min(display.len().saturating_sub(visible));
    let mut lines: Vec<Line> = Vec::new();
    app.hits.message_links.clear();
    for (row, idx) in (top..top.saturating_add(visible)).enumerate() {
        let Some(text) = display.get(idx) else { break };
        let shown = if st.wrap {
            text.clone()
        } else {
            trunc(text, inner.width as usize)
        };
        // 클릭할 수 있는 줄은 색만 다르게(밑줄 없음).
        let style = if !st.wrap && st.link_at(idx).is_some() {
            Style::default().fg(Color::LightCyan)
        } else {
            Style::default().fg(Color::White)
        };
        lines.push(Line::from(Span::styled(shown, style)));
        if !st.wrap {
            if let Some(url) = st.link_at(idx) {
                app.hits.message_links.push((
                    Rect::new(inner.x, inner.y + row as u16, inner.width, 1),
                    url.to_string(),
                ));
            }
        }
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
    let hint = if st.links.is_empty() {
        " Up/Down PgUp/PgDn  Esc close "
    } else {
        " Click a link to open it   Up/Down PgUp/PgDn   Esc close "
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(hint, inner.width as usize),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

/// 작업 진행 창. 용량을 아는 작업은 지금 파일의 진행률과 전체 진행률을 따로 보여 준다.
pub fn draw_progress(frame: &mut Frame, app: &App, task: &TaskHandle) {
    let area = frame.area();
    let by_bytes = task.total_bytes > 0;
    let h = if by_bytes { 7 } else { 6 };
    let rect = popup_rect(area, 66.min(area.width), h.min(area.height));
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(&format!("{} in progress", task.title), &[("Esc", "cancel")]),
        ),
        rect,
    );
    let inner = inner_of(rect);
    let inner = Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    );
    let width = inner.width as usize;
    let bar = |label: &str, ratio: f64| {
        let bar_w = width.saturating_sub(16 + label.len());
        let filled = ((bar_w as f64 * ratio) as usize).min(bar_w);
        // 내림한다 — 끝나기 전에 100% 로 보이지 않게.
        format!(
            " {label}[{}{}] {:>3}%",
            "█".repeat(filled),
            "·".repeat(bar_w - filled),
            (ratio * 100.0) as u32
        )
    };
    let white = Style::default().fg(Color::White);
    let accent = Style::default().fg(color(app.cfg.theme.fkey_key));
    let gray = Style::default().fg(Color::Gray);
    let current = if task.current.is_empty() {
        "Preparing"
    } else {
        task.current.as_str()
    };
    let (file_done, file_total) = task.file_bytes;
    let mut lines = Vec::new();
    if by_bytes {
        // 끝난 파일을 100% 로 보여 주는 동안에는 그 파일의 번호를 그대로 둔다.
        let finished = file_total > 0 && file_done >= file_total;
        let number = (task.done + u64::from(!finished)).clamp(1, task.total.max(1));
        let head = format!(" File {number} of {}: ", task.total);
        let name = trunc(current, width.saturating_sub(head.len()));
        let file_ratio = if file_total > 0 {
            file_done as f64 / file_total as f64
        } else {
            0.0
        };
        lines.push(Line::from(Span::styled(format!("{head}{name}"), white)));
        lines.push(Line::from(Span::styled(bar("File  ", file_ratio), accent)));
        lines.push(Line::from(Span::styled(
            bar("Total ", task.ratio()),
            accent,
        )));
        lines.push(Line::from(Span::styled(
            format!(
                " {} / {}  ({}/{} files done)  Esc cancel",
                crate::fsutil::size_with_unit(task.done_bytes),
                crate::fsutil::size_with_unit(task.total_bytes),
                task.done,
                task.total
            ),
            gray,
        )));
    } else {
        let name = trunc(current, width.saturating_sub(2));
        lines.push(Line::from(Span::styled(format!(" {name}"), white)));
        lines.push(Line::from(Span::styled(bar("", task.ratio()), accent)));
        lines.push(Line::from(Span::styled(
            format!(" {}/{}  Esc cancel", task.done, task.total),
            gray,
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
}

#[cfg(test)]
mod tests {
    use super::{popup_rect_active, popup_title, PICK_MIN_HEIGHT};
    use crate::app::{App, ChooseDirState, HelpState, MenuState, Modal, QcdState};
    use crate::config::Config;
    use crate::settings::SettingsState;
    use crate::viewer::MessageState;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;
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
            .map(|y| {
                (0..width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
    }

    /// 화면을 그려 NCD 팝업의 하단 안내 줄을 돌려준다(테스트용).
    fn render_bottom(app: &mut App, w: u16, h: u16) -> String {
        let area = Rect::new(0, 0, w, h);
        let anchored = match &app.modal {
            Modal::Mcd(st) => st.anchored,
            _ => false,
        };
        let rect = popup_rect_active(app, area, anchored);
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let y = rect.y + rect.height.saturating_sub(2);
        (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect()
    }

    /// 측정 중에는 진행 바와 취소 안내가 하단에 나온다.
    fn measure_job(root: std::path::PathBuf, done: usize, found: usize) -> crate::app::MeasureJob {
        let (_tx, rx) = std::sync::mpsc::channel();
        crate::app::MeasureJob {
            root,
            rx,
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            done,
            found,
            units_done: 0,
            units_total: 0,
            started: std::time::Instant::now(),
        }
    }

    /// 창 크기·위치 계산용 앱(목록 위치와 커서 줄만 세팅).
    fn app_with_cursor(
        dir: &std::path::Path,
        list_y: u16,
        list_h: u16,
        sel_row: Option<u16>,
    ) -> App {
        let mut app = App::new(Config::default(), Some(dir.to_path_buf()));
        app.hits.list = Rect::new(0, list_y, 120, list_h);
        app.hits.sel_row = sel_row;
        app
    }

    #[test]
    fn folder_move_popup_is_85_percent_and_centered() {
        let dir = std::env::temp_dir().join("ndir_rect_center");
        let _ = std::fs::create_dir_all(&dir);
        let app = app_with_cursor(&dir, 2, 34, Some(3));
        let area = Rect::new(0, 0, 120, 40);
        // 폴더 이동(F10)은 목적지 고르기가 아니므로 커서와 무관하게 가운데 85%.
        let r = popup_rect_active(&app, area, false);
        assert_eq!((r.width, r.height), (102, 34), "좌우·상하 85%");
        assert_eq!((r.x, r.y), (9, 3), "화면 가운데");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn destination_picker_opens_below_the_cursor_in_the_upper_half() {
        let dir = std::env::temp_dir().join("ndir_rect_below");
        let _ = std::fs::create_dir_all(&dir);
        let app = app_with_cursor(&dir, 2, 34, Some(5));
        let r = popup_rect_active(&app, Rect::new(0, 0, 120, 40), true);
        assert_eq!(r.y, 6, "커서 바로 아래에서 시작한다");
        assert_eq!(r.height, 34, "아래 공간이 충분하면 85%");
        assert_eq!(r.width, 102, "좌우는 85%");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn destination_picker_opens_above_the_cursor_in_the_lower_half() {
        let dir = std::env::temp_dir().join("ndir_rect_above");
        let _ = std::fs::create_dir_all(&dir);
        let app = app_with_cursor(&dir, 2, 34, Some(30));
        let r = popup_rect_active(&app, Rect::new(0, 0, 120, 40), true);
        assert_eq!(r.y + r.height, 30, "커서 바로 위에서 끝난다");
        assert!(
            r.height >= PICK_MIN_HEIGHT,
            "너무 납작하지 않다: {}",
            r.height
        );
        assert_eq!(r.width, 102, "좌우는 85%");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn destination_picker_centers_when_the_cursor_row_is_unknown() {
        let dir = std::env::temp_dir().join("ndir_rect_unknown");
        let _ = std::fs::create_dir_all(&dir);
        let app = app_with_cursor(&dir, 2, 34, None);
        let r = popup_rect_active(&app, Rect::new(0, 0, 120, 40), true);
        assert_eq!((r.x, r.y), (9, 3), "커서를 모르면 가운데");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn destination_picker_uses_the_roomier_side() {
        let dir = std::env::temp_dir().join("ndir_rect_roomy");
        let _ = std::fs::create_dir_all(&dir);
        // 커서가 목록 위쪽(중앙보다 위)이지만 아래 공간이 거의 없으면 위쪽에 붙인다.
        // 목록 중앙보다 위에 있지만 아래 공간이 최소치보다 좁다 → 반대쪽(위)에 붙인다.
        let app = app_with_cursor(&dir, 2, 24, Some(12));
        let r = popup_rect_active(&app, Rect::new(0, 0, 120, 20), true);
        assert_eq!(r.y + r.height, 12, "커서 바로 위에서 끝난다: {r:?}");
        assert!(r.height >= PICK_MIN_HEIGHT, "너무 납작하지 않다: {r:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn measure_bar_shows_progress_and_cancel_hint() {
        let dir = std::env::temp_dir().join("ndir_bar_progress");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.modal = Modal::Mcd(crate::mcd::McdState::new(&dir, true));
        // 하위 폴더가 4개 이상이면 채워지는 바 + 퍼센트.
        let mut job = measure_job(dir.clone(), 30, 40);
        job.units_done = 5;
        job.units_total = 10;
        app.measure = Some(job);
        let line = render_bottom(&mut app, 100, 20);
        assert!(line.contains("Measuring"), "진행 줄이 보인다: {line}");
        assert!(line.contains("50%"), "진행률이 보인다: {line}");
        assert!(
            line.contains('█') && line.contains('░'),
            "막대가 그려진다: {line}"
        );
        assert!(line.contains("Esc: cancel"), "취소 안내가 보인다: {line}");
        // 하위 폴더가 거의 없으면 퍼센트 대신 움직이는 막대만.
        let mut job = measure_job(dir.clone(), 3, 3);
        job.units_total = 2;
        app.measure = Some(job);
        let line = render_bottom(&mut app, 100, 20);
        assert!(line.contains("Measuring"), "진행 줄이 보인다: {line}");
        assert!(
            !line.contains('%'),
            "총 개수를 모르면 퍼센트를 쓰지 않는다: {line}"
        );
        assert!(
            line.contains("Esc: cancel"),
            "취소 안내는 늘 보인다: {line}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn measure_bar_keeps_the_cancel_hint_in_a_narrow_window() {
        let dir = std::env::temp_dir().join("ndir_bar_narrow");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.modal = Modal::Mcd(crate::mcd::McdState::new(&dir, true));
        let mut job = measure_job(dir.clone(), 1, 4);
        job.units_done = 1;
        job.units_total = 4;
        app.measure = Some(job);
        let line = render_bottom(&mut app, 60, 18);
        assert!(
            line.contains("Esc: cancel"),
            "좁아도 취소 안내는 남는다: {line}"
        );
        assert!(line.contains('%'), "퍼센트도 남는다: {line}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expired_ncd_status_falls_back_to_the_key_hint() {
        let dir = std::env::temp_dir().join("ndir_ncd_status");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let mut tree = crate::mcd::McdState::new(&dir, true);
        tree.set_status("Rescan done: /tmp");
        tree.status_until = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        app.modal = Modal::Mcd(tree);
        let backend = TestBackend::new(120, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let text: String = (0..20u16)
            .map(|y| {
                (0..120u16)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !text.contains("Rescan done"),
            "지난 상태 메시지는 사라진다: {text}"
        );
        assert!(
            text.contains("Up/Down: move") && text.contains("F9: size"),
            "하단 키 안내가 돌아온다: {text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn about_links_use_colour_without_underline() {
        use ratatui::style::Modifier;
        let dir = std::env::temp_dir().join("ndir_about_underline");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir));
        let backend = TestBackend::new(104, 44);
        let mut terminal = Terminal::new(backend).unwrap();
        app.open_about();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        // 링크 줄들은 밑줄이 그려진다.
        let mut underlined_rows = Vec::new();
        for y in 0..44u16 {
            let any = (0..104u16).any(|x| buf[(x, y)].modifier.contains(Modifier::UNDERLINED));
            if any {
                underlined_rows.push(y);
            }
        }
        assert!(
            underlined_rows.is_empty(),
            "밑줄은 쓰지 않는다(색만): {underlined_rows:?}"
        );
        let _ = std::fs::remove_dir_all(&app.cwd);
    }

    #[test]
    fn every_popup_title_uses_the_same_shape() {
        // `[ 이름 ]  Key: action` — 대괄호와 콜론 표기를 모든 팝업이 지킨다.
        let t = popup_title("Find History", &[("Enter", "run"), ("Esc", "close")]);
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
                    anchored: true,
                    mode: crate::app::ChooseDirMode::Copy,
                    sources: vec![],
                    tree: app.mcd_state(&app.cwd),
                    focus: crate::app::DirFocus::Tree,
                    input: String::new(),
                    cursor: 0,
                    back: None,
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
                    Box::new(|app: &mut App| {
                        app.modal = Modal::Qcd(QcdState {
                            sel: 0,
                            picking: false,
                        })
                    }) as Box<dyn Fn(&mut App)>,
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

    /// 좁은 터미널에서도 처음 보는 호스트키 지문이 잘리지 않고 전체가 보여야 한다.
    #[test]
    fn unknown_host_key_shows_the_full_fingerprint_in_a_narrow_terminal() {
        let fingerprint = "SHA256:ldyiXa1JQakitNU5tErauu8DvWQ1dZ7aXu+rm7KQuog";
        for (w, h) in [(60u16, 20u16), (44, 16), (100, 30)] {
            let rows = render_modal(w, h, |app| {
                let mut def = crate::servers::ServerDef::blank();
                def.name = "nas".to_string();
                def.host = "192.168.0.10".to_string();
                def.user = "kyle".to_string();
                let mut st = crate::remote_ui::ServerEditState::new(def, String::new(), false);
                st.pending_trust = Some(fingerprint.to_string());
                app.modal = Modal::ServerEdit(st);
            });
            // 지문이 줄바꿈되어 여러 줄에 걸쳐 있어도, 공백을 뺀 이어붙인 글자에 전체가 있어야 한다.
            let lines: Vec<String> = rows.iter().map(|r| r.concat()).collect();
            let start = lines
                .iter()
                .position(|r| r.contains("Unknown"))
                .unwrap_or_else(|| panic!("trust 안내가 없다 {w}x{h}: {lines:?}"));
            let joined: String = lines[start..].join("");
            let compact: String = joined
                .chars()
                .filter(|c| !c.is_whitespace() && !"│┌┐└┘─".contains(*c))
                .collect();
            assert!(
                compact.contains(fingerprint),
                "지문 전체가 보여야 한다 {w}x{h}: {compact}"
            );
        }
    }

    /// 높이가 낮으면 지문 대신 "resize" 안내만 보이고 지문 일부도 보이지 않는다.
    #[test]
    fn unknown_host_key_refuses_a_screen_too_short_for_the_fingerprint() {
        let fingerprint = "SHA256:ldyiXa1JQakitNU5tErauu8DvWQ1dZ7aXu+rm7KQuog";
        for (w, h) in [(80u16, 7u16), (80, 6), (20, 12)] {
            let rows = render_modal(w, h, |app| {
                let mut def = crate::servers::ServerDef::blank();
                def.name = "nas".to_string();
                def.host = "192.168.0.10".to_string();
                def.user = "kyle".to_string();
                let mut st = crate::remote_ui::ServerEditState::new(def, String::new(), false);
                st.pending_trust = Some(fingerprint.to_string());
                app.modal = Modal::ServerEdit(st);
            });
            let text: String = rows.iter().map(|r| r.concat()).collect();
            assert!(
                text.contains("too small"),
                "낮은 화면에서는 resize 안내가 보여야 한다 {w}x{h}: {text}"
            );
            assert!(
                !text.contains("ldyiXa1J"),
                "지문 일부도 보여 주면 안 된다 {w}x{h}: {text}"
            );
        }
    }

    /// 인증 방식에 따라 편집 창의 필드가 달라진다 — password 면 Key file 이 사라진다.
    #[test]
    fn server_edit_shows_fields_for_the_auth_method() {
        use crate::servers::AuthKind;
        let render = |auth: AuthKind| -> String {
            let rows = render_modal(80, 24, |app| {
                let mut def = crate::servers::ServerDef::blank();
                def.name = "nas".to_string();
                def.host = "192.168.0.10".to_string();
                def.user = "kyle".to_string();
                def.auth = auth;
                app.modal = Modal::ServerEdit(crate::remote_ui::ServerEditState::new(
                    def,
                    String::new(),
                    false,
                ));
            });
            rows.iter().map(|r| r.concat()).collect()
        };
        let agent = render(AuthKind::Agent);
        assert!(agent.contains("Key file"), "agent: 키 파일 칸: {agent}");
        assert!(
            !agent.contains("Password"),
            "agent: 비밀번호 칸 없음: {agent}"
        );
        assert!(!agent.contains("Save password"));
        assert!(
            agent.contains("ssh-add"),
            "agent: 하단에 인증 설명: {agent}"
        );

        let key = render(AuthKind::Key);
        assert!(key.contains("Key file"), "key: 키 파일 칸: {key}");
        assert!(!key.contains("Password"), "key: 비밀번호 칸 없음");
        assert!(
            key.contains("private key file"),
            "key: 하단에 인증 설명: {key}"
        );

        let pw = render(AuthKind::Password);
        assert!(!pw.contains("Key file"), "password: 키 파일 칸 숨김: {pw}");
        assert!(pw.contains("Password"), "password: 비밀번호 칸");
        assert!(pw.contains("Save password"));
        assert!(
            pw.contains("encrypted in the vault"),
            "password: 하단에 인증 설명: {pw}"
        );
    }

    /// 높이가 13줄이어도 필드 대신 지문 화면이라 지문 전체가 보인다(예전에는 필드가 자리를 먹었다).
    #[test]
    fn unknown_host_key_fits_at_thirteen_rows() {
        let fingerprint = "SHA256:ldyiXa1JQakitNU5tErauu8DvWQ1dZ7aXu+rm7KQuog";
        let rows = render_modal(80, 13, |app| {
            let mut def = crate::servers::ServerDef::blank();
            def.name = "nas".to_string();
            def.host = "192.168.0.10".to_string();
            def.user = "kyle".to_string();
            let mut st = crate::remote_ui::ServerEditState::new(def, String::new(), false);
            st.pending_trust = Some(fingerprint.to_string());
            app.modal = Modal::ServerEdit(st);
        });
        let text: String = rows.iter().map(|r| r.concat()).collect();
        let compact: String = text
            .chars()
            .filter(|c| !c.is_whitespace() && !"│┌┐└┘─".contains(*c))
            .collect();
        assert!(
            compact.contains(fingerprint),
            "80x13 에서 지문 전체가 보인다: {compact}"
        );
        assert!(
            !text.contains("Host          :"),
            "신뢰 확인 중에는 서버 필드를 그리지 않는다"
        );
    }

    /// 좁은 화면에서도 경고 상세의 모든 글자가 보인다(그리기 시점에 실제 폭으로 접는다).
    #[test]
    fn warning_details_fit_on_a_narrow_screen_and_after_resize() {
        use crate::ssh::compare::{warnings_lines, WalkSide, WalkWarning};
        let lines = warnings_lines(&[
            WalkWarning {
                side: WalkSide::Local,
                rel: "backup  2026/very/long/path/that/needs/wrapping".to_string(),
                message: "Permission denied (os error 13)".to_string(),
            },
            WalkWarning {
                side: WalkSide::Remote,
                rel: "nested/denied".to_string(),
                message: "connection closed".to_string(),
            },
        ]);
        for (w, h) in [(30u16, 40u16), (44, 30), (100, 24)] {
            let lines = lines.clone();
            let rows = render_modal(w, h, |app| {
                app.modal = Modal::Message(crate::viewer::MessageState::wrapped(
                    "Compare warnings (2)",
                    lines.clone(),
                ));
            });
            let text: String = rows.iter().map(|r| r.concat()).collect();
            let compact: String = text
                .chars()
                .filter(|c| !c.is_whitespace() && !"│┌┐└┘─".contains(*c))
                .collect();
            for needle in [
                "backup2026/very/long/path/that/needs/wrapping",
                "Permissiondenied(oserror13)",
                "nested/denied",
                "connectionclosed",
            ] {
                assert!(
                    compact.contains(needle),
                    "폭 {w} 에서 전체 내용이 보인다({needle}): {compact}"
                );
            }
        }
        // 줄바꿈을 하더라도 글자·공백을 하나도 잃지 않는다(접은 줄을 이으면 원래 논리 줄).
        let original = lines.join("\n");
        let wrapped = crate::ssh::compare::wrap_warning_lines(&lines, 18).join("\n");
        assert_eq!(
            wrapped.replace('\n', ""),
            original.replace('\n', ""),
            "연속 공백을 포함해 모든 글자가 남는다"
        );
        // 실제 안쪽 폭 계산이 메시지 창의 폭과 같아야 한다.
        assert_eq!(crate::remote_ui::message_inner_width(30), 18);
        assert_eq!(crate::remote_ui::message_inner_width(100), 86);
    }

    /// compare 창이 경고 상세 키(`w`)와 안내를 보여 준다(전송 목록이 비어도).
    #[test]
    fn compare_window_shows_the_warnings_key_when_incomplete() {
        use crate::remote_ui::CompareState;
        use crate::ssh::compare::{CompareResult, WalkSide, WalkWarning};
        let mut result = CompareResult::default();
        result.warnings = vec![WalkWarning {
            side: WalkSide::Local,
            rel: "secret".to_string(),
            message: "Permission denied (os error 13)".to_string(),
        }];
        let rows = render_modal(80, 20, |app| {
            app.modal = Modal::Compare(CompareState::new(
                result.clone(),
                "Compare — nothing to upload",
            ));
        });
        let text: String = rows.iter().map(|r| r.concat()).collect();
        assert!(text.contains("w: warnings"), "제목에 w 키 안내: {text}");
        assert!(
            text.contains("press w for details"),
            "노란 줄에 안내: {text}"
        );
        assert!(text.contains("secret"), "첫 경고 경로: {text}");
    }

    #[test]
    fn confirm_popup_counts_wrapped_lines() {
        let fp = "SHA256:ldyiXa1JQakitNU5tErauu8DvWQ1dZ7aXu+rm7KQuog";
        let message = format!("Unknown host key\n{fp}\nTrust it and connect?");
        // 넓은 폭에서는 3줄, 아주 좁으면 지문이 여러 줄로 접힌다.
        assert_eq!(crate::remote_ui::wrapped_line_count(&message, 58), 3);
        assert!(crate::remote_ui::wrapped_line_count(&message, 20) >= 5);
    }

    /// 네트워크 창이 열려 있으면 로컬 목록 옆(넓을 때) 또는 아래(좁을 때)에 그려지고
    /// 서버 폴더의 파일 목록(이름·크기·시각)이 보인다.
    #[test]
    fn net_pane_is_drawn_alongside_the_local_list() {
        use crate::ssh::sftp::RemoteEntry;
        let make_net = |app: &mut App| {
            let mut st = crate::remote_ui::RemotePaneState::new(
                "nas",
                "/home/kyle",
                "/home/kyle",
                &["/".to_string()],
            );
            st.pending = Some((0, "/home/kyle".to_string()));
            st.apply_list(
                0,
                "/home/kyle",
                Ok(vec![
                    RemoteEntry {
                        name: "docs".into(),
                        is_dir: true,
                        is_symlink: false,
                        size: 0,
                        mtime: Some(1_700_000_000),
                    },
                    RemoteEntry {
                        name: "report.txt".into(),
                        is_dir: false,
                        is_symlink: false,
                        size: 2048,
                        mtime: Some(1_700_000_000),
                    },
                ]),
            );
            st.status.clear();
            app.net = Some(st);
            app.net_focus = true;
        };
        // 넓은 화면 → 오른쪽에 붙는다(같은 줄에 로컬 목록과 네트워크 창이 함께).
        let rows = render_modal(140, 30, make_net);
        let text: String = rows.iter().map(|r| r.concat()).collect();
        assert!(text.contains("Network nas — /home/kyle"), "제목: {text}");
        assert!(text.contains("Tab: local"), "키 안내: {text}");
        assert!(text.contains("docs"), "폴더 행: {text}");
        assert!(text.contains("report.txt"), "파일 행: {text}");
        assert!(text.contains("<DIR>"), "폴더 크기 표시: {text}");
        assert!(text.contains("2.0K"), "파일 크기 표시: {text}");

        // 좁은 화면 → 하단에 붙는다(네트워크 창이 아래쪽 줄에만 있다).
        let rows = render_modal(90, 24, make_net);
        let top_has_net = rows[..8].iter().any(|r| r.concat().contains("Network nas"));
        let bottom_has_net = rows[10..]
            .iter()
            .any(|r| r.concat().contains("Network nas"));
        assert!(!top_has_net, "좁은 화면에서는 아래에 붙는다");
        assert!(bottom_has_net, "하단에 네트워크 창이 보인다");

        // Alt-P 로 반대쪽에서 고르는 중이면 제목이 바뀌고 Enter 안내가 나온다.
        let rows = render_modal(140, 30, |app| {
            make_net(app);
            app.compare_pick = Some(crate::remote_ui::ComparePick {
                want_dir: false,
                source_name: "a.txt".to_string(),
                source_path: "/local/a.txt".to_string(),
                from_local: true,
            });
            if let Some(st) = app.net.as_mut() {
                st.status = "Select the file to compare with a.txt".to_string();
            }
        });
        let text: String = rows.iter().map(|r| r.concat()).collect();
        assert!(text.contains("Pick counterpart"), "제목: {text}");
        assert!(text.contains("Enter: compare"), "안내: {text}");
        assert!(text.contains("Esc: cancel"), "안내: {text}");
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
    let hot = input_field_style(app);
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
        pad_name(
            &format!(" Folder: {}", crate::fsutil::short_path(&app.cwd)),
            width,
        ),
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
            paint_cursor(app, frame, cx, inner.y + row);
        }
    }
}

/// 찾기 결과 목록. 고른 항목에서 Enter 를 누르면 그 파일이 있는 폴더로 간다.
fn draw_find_results(app: &App, frame: &mut Frame, area: Rect, st: &crate::find::FindResultsState) {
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
    frame.render_widget(Paragraph::new(rows).style(popup_style(app)), inner);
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
        Rect::new(
            area.x + 1,
            area.y + area.height - 3,
            area.width.saturating_sub(2),
            1,
        ),
    );
    let hint = " Enter go to file   Up/Down move   Esc close ";
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(hint, area.width as usize - 2),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(
            area.x + 1,
            area.y + area.height - 2,
            area.width.saturating_sub(2),
            1,
        ),
    );
}

/// 최근 수정된 파일 찾기 — 기간을 고르는 창. (27-01-01)
fn draw_modified_ask(app: &App, frame: &mut Frame, area: Rect, st: &crate::modified::ModifiedAsk) {
    use crate::modified::PERIODS;
    let rows = PERIODS.len() as u16 + 8;
    let rect = popup_rect(area, 66.min(area.width), rows.min(area.height));
    clear_padded(frame, app, rect);
    let keys = [("Enter", "find"), ("Esc", "cancel")];
    let title = popup_title("Find modified files", &keys);
    frame.render_widget(frame_block(app, &title), rect);
    let inner = inner_of(rect);
    let width = inner.width as usize;
    let dim = Style::default().fg(Color::Gray);
    let folder = match st.roots.as_slice() {
        [one] => crate::fsutil::short_path(one),
        many => format!("{} marked folders", many.len()),
    };
    let now = chrono::Local::now();
    let mut lines = vec![
        Line::from(trunc(&format!(" Folder: {folder}"), width)),
        Line::from(""),
    ];
    for (i, (label, period)) in PERIODS.iter().enumerate() {
        let since = period.since(now).format("%Y-%m-%d");
        let text = pad_name(&format!(" {label:<16}since {since}"), width);
        // 마지막 커밋과 비교하면 기간은 쓰지 않는다.
        let style = if st.git {
            dim
        } else if i == st.sel {
            sel_style(app)
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    lines.push(Line::from(""));
    let skip = format!(
        " [{}] Space: skip .git, node_modules, target, Python caches",
        if st.skip_build { "x" } else { " " }
    );
    let skip_style = if st.git { dim } else { popup_style(app) };
    lines.push(Line::from(Span::styled(trunc(&skip, width), skip_style)));
    let (git, git_style) = match st.git_ready {
        Ok(()) => {
            let mark = if st.git { "x" } else { " " };
            let text = format!(" [{mark}] G: git check - changed since the last commit");
            (text, popup_style(app))
        }
        Err(why) => (format!(" [-] git check: {why}"), dim),
    };
    lines.push(Line::from(Span::styled(trunc(&git, width), git_style)));
    let note = if st.git {
        " Lists the files that differ from the last commit."
    } else if st.skip_build {
        " Searches the folders below, except the skipped ones."
    } else {
        " Searches every folder below."
    };
    lines.push(Line::from(Span::styled(trunc(note, width), dim)));
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), inner);
}

/// 최근 수정된 파일 목록 — 폴더 줄 아래에 파일의 크기·수정일·생성일. (27-01-01)
fn draw_modified_results(
    app: &mut App,
    frame: &mut Frame,
    area: Rect,
    st: &mut crate::modified::ModifiedState,
) {
    use crate::modified::Row;
    clear_padded(frame, app, area);
    let what = if st.ask.git {
        "Changed since the last commit".to_string()
    } else {
        let since = st.since.format("%Y-%m-%d");
        format!("Modified files: {} (since {since})", st.label)
    };
    let wait = if st.done { "" } else { ", searching..." };
    let title = format!(" {what}  {} found{wait} ", st.found);
    let title = trunc(&title, area.width as usize);
    let block = frame_block(app, &title);
    frame.render_widget(block, area);
    let inner = inner_of(area);
    if inner.width < 10 || inner.height < 4 {
        return;
    }
    let width = inner.width as usize;
    let dim = Style::default().fg(Color::Gray);
    let time = |t: Option<std::time::SystemTime>| match t {
        Some(t) => {
            let t: chrono::DateTime<chrono::Local> = t.into();
            t.format("%Y-%m-%d %H:%M").to_string()
        }
        None => "-".to_string(),
    };
    // 이름 | 크기 | 수정일 | 생성일 — 아주 좁으면 생성일을 뺀다.
    let wide = width >= 56;
    let name_w = width.saturating_sub(if wide { 45 } else { 28 });
    let line = |name: &str, size: &str, modified: &str, created: &str| {
        let name = pad_name(&trunc(name, name_w), name_w);
        let mut text = format!("{name} {} {modified:<16}", pad_left(size, NET_SIZE_W));
        if wide {
            text.push_str(&format!("  {created:<16}"));
        }
        pad_name(&trunc(&text, width), width)
    };
    let head = Style::default()
        .fg(color(app.cfg.theme.fkey_key))
        .add_modifier(Modifier::BOLD);
    let mut lines = vec![Line::from(Span::styled(
        line(" Name", "Size", "Modified", "Created"),
        head,
    ))];
    let h = (inner.height as usize).saturating_sub(3).max(1);
    app.hits.list_height = h as u16;
    // 첫 파일을 고르면 그 위의 폴더 줄까지 보이게 한다.
    let at = st.rows.iter().position(|r| *r == Row::File(st.sel));
    let at = at.unwrap_or(0);
    adjust_offset(at, &mut st.offset, h);
    if h > 1 && at == st.offset && at > 0 && matches!(st.rows[at - 1], Row::Dir(..)) {
        st.offset -= 1;
    }
    for row in st.rows.iter().skip(st.offset).take(h) {
        lines.push(match *row {
            Row::Dir(first, count) => {
                let dir = st.dir_label(&st.files[first].dir);
                let text = trunc(
                    &format!("{dir}{}  ({count})", std::path::MAIN_SEPARATOR),
                    width,
                );
                let style = Style::default().fg(color(app.cfg.theme.dir));
                Line::from(Span::styled(text, style.add_modifier(Modifier::BOLD)))
            }
            Row::File(i) => {
                let f = &st.files[i];
                let mark = f.git.as_ref().map(|g| format!("{} ", g.change.kind));
                let size = match f.modified {
                    Some(_) => crate::fsutil::size_with_unit(f.size),
                    None => "-".to_string(),
                };
                let text = line(
                    &format!("  {}{}", mark.unwrap_or_default(), f.name.to_string_lossy()),
                    &size,
                    &time(f.modified),
                    &time(f.created),
                );
                let style = if i == st.sel {
                    sel_style(app)
                } else {
                    popup_style(app)
                };
                Line::from(Span::styled(text, style))
            }
        });
    }
    let list = Rect::new(inner.x, inner.y, inner.width, inner.height - 2);
    frame.render_widget(Paragraph::new(lines).style(popup_style(app)), list);
    let mut summary = if let Some(error) = &st.error {
        format!(" git failed: {error}")
    } else if st.ask.git && !st.done {
        " asking git...".to_string()
    } else if st.ask.git && st.files.is_empty() {
        " nothing changed since the last commit".to_string()
    } else if st.ask.git {
        let at = format!(" {} / {}", st.sel + 1, st.files.len());
        format!("{at}   M changed  A added  D deleted  R renamed  ? new")
    } else if !st.done {
        format!(" searching... {} entries scanned", st.scanned)
    } else if st.files.is_empty() {
        format!(" no modified file  ({} scanned)", st.scanned)
    } else {
        format!(
            " {} / {}  ({} scanned)",
            st.sel + 1,
            st.files.len(),
            st.scanned
        )
    };
    if st.ask.skip_build && !st.ask.git {
        summary.push_str("  without .git and build folders");
    }
    if st.truncated {
        summary.push_str("  list truncated - some files are missing");
    }
    if st.unreadable > 0 {
        summary.push_str(&format!("  {} folder(s) could not be read", st.unreadable));
    }
    let hint = if st.ask.git {
        " Enter compare with the last commit   Up/Down PgUp/PgDn move   Esc close"
    } else {
        " Enter view   Up/Down PgUp/PgDn move   Esc close"
    };
    let foot = vec![
        Line::from(Span::styled(trunc(&summary, width), dim)),
        Line::from(Span::styled(trunc(hint, width), dim)),
    ];
    let rect = Rect::new(inner.x, inner.y + inner.height - 2, inner.width, 2);
    frame.render_widget(Paragraph::new(foot).style(popup_style(app)), rect);
}

/// Alt-F: 최근 찾기 기록 목록.
fn draw_find_history(app: &App, frame: &mut Frame, area: Rect, st: &crate::app::FindHistoryState) {
    let w = area.width.saturating_sub(6).clamp(40, 96).min(area.width);
    let want = (st.entries.len() as u16).saturating_add(6).clamp(8, 18);
    let h = want.min(area.height.saturating_sub(2)).max(6);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title("Find History", &[("Enter", "run"), ("Esc", "close")]),
        ),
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

/// 서버 편집 팝업 — 인증 방식에 따라 보이는 필드와 상태 줄.
///
/// 처음 보는 호스트키를 확인하는 중(`pending_trust`)이면 필드 대신 **지문 확인 화면**을
/// 그린다 — 서버 필드가 자리를 차지해 지문이 잘리는 일을 없앤다.
/// Key file 칸에서 Enter 를 누르면 **키 선택기**(`key_picker`)를 그린다.
fn draw_server_edit(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::remote_ui::ServerEditState,
) {
    if let Some(fp) = st.pending_trust.as_deref() {
        draw_trust_confirm(app, frame, area, st, fp);
        return;
    }
    if let Some(picker) = st.key_picker.as_ref() {
        draw_key_picker(app, frame, area, picker);
        return;
    }
    let fields = st.fields();
    let w = area.width.saturating_sub(6).clamp(44, 74).min(area.width);
    // 인증 방식 설명을 아래에 줄바꿈해 보여 줄 만큼 높이를 잡는다(필드 + 설명 + 상태).
    let inner_w_est = w.saturating_sub(2).max(1) as usize;
    let hint = crate::remote_ui::auth_hint(st.def.auth);
    let hint_rows = crate::remote_ui::wrapped_line_count(&format!(" {hint}"), inner_w_est) as u16;
    let want = fields.len() as u16 + hint_rows + 4;
    let h = want.min(area.height.saturating_sub(2)).max(8);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    let title_name = if st.is_new { "Add Server" } else { "Server" };
    let keys: &[(&str, &str)] = &[
        ("Up/Down", "field"),
        ("Enter", "edit"),
        ("s", "save"),
        ("t", "test"),
        ("Esc", "close"),
    ];
    frame.render_widget(frame_block(app, &popup_title(title_name, keys)), rect);
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        let focused = i == st.field;
        let editing = focused && st.editing;
        let value = if editing {
            st.edit_text.clone()
        } else {
            st.display_value(*field)
        };
        let raw = format!(" {} : {}", pad_name(field.label(), 13), value);
        let style = if editing {
            input_field_style(app)
        } else if focused {
            sel_style(app)
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(
            pad_name(&trunc(&raw, width), width),
            style,
        )));
    }
    let body_rows = fields.len() as u16;
    let body_h = inner.height.saturating_sub(1);
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, body_h.min(body_rows)),
    );
    // 인증 방식 설명(팝업 하단) — 상태 줄 바로 위 영역에 줄바꿈해 넣는다.
    let hint_y = inner.y + body_rows.min(inner.height);
    let hint_space = inner.height.saturating_sub(body_rows).saturating_sub(1);
    if hint_space > 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!(" {hint}"),
                Style::default().fg(Color::LightCyan),
            ))
            .style(popup_style(app))
            .wrap(Wrap { trim: false }),
            Rect::new(inner.x, hint_y, inner.width, hint_space),
        );
    }
    // 상태 한 줄 — 테스트 중이거나 결과 메시지.
    let status = if st.testing {
        " Testing connection...".to_string()
    } else if st.status.is_empty() {
        if st.is_new {
            " Fill Host and User, then press s to save".to_string()
        } else {
            String::new()
        }
    } else {
        format!(" {}", st.status)
    };
    if inner.height > body_h {
        frame.render_widget(
            Paragraph::new(Span::styled(
                trunc(&status, width),
                Style::default().fg(Color::Gray),
            ))
            .style(popup_style(app)),
            Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
        );
    }
    // 입력 중이면 커서를 글자 끝에 둔다.
    if st.editing {
        let field = st.field();
        let used = format!(" {} : {}", pad_name(field.label(), 13), st.edit_text).width();
        let cx = inner.x + used.min(width.saturating_sub(1)) as u16;
        if st.field < body_h as usize {
            paint_cursor(app, frame, cx, inner.y + st.field as u16);
        }
    }
}

/// 키 파일 선택기 — `~/.ssh` 의 개인키 목록에서 고르거나 직접 입력한다.
fn draw_key_picker(app: &App, frame: &mut Frame, area: Rect, picker: &crate::remote_ui::KeyPicker) {
    let w = area.width.saturating_sub(6).clamp(44, 74).min(area.width);
    let want = picker.choices.len() as u16 + 4;
    let h = want.min(area.height.saturating_sub(2)).max(8);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                "Key file",
                &[("Up/Down", "choose"), ("Enter", "pick"), ("Esc", "back")],
            ),
        ),
        rect,
    );
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let rows_h = inner.height.saturating_sub(2).max(1) as usize;
    let off = picker.sel.saturating_sub(rows_h.saturating_sub(1));
    let mut lines: Vec<Line> = Vec::new();
    for (i, choice) in picker.choices.iter().enumerate().skip(off).take(rows_h) {
        let style = if i == picker.sel {
            sel_style(app)
        } else {
            popup_style(app)
        };
        let raw = format!(" {}  {}", choice_mark(choice), picker.label(choice));
        lines.push(Line::from(Span::styled(
            pad_name(&trunc(&raw, width), width),
            style,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, rows_h as u16),
    );
    let foot = format!(
        " {}/{}  ~/.ssh keys, (auto) tries the default names ",
        picker.sel + 1,
        picker.choices.len()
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

/// 키 선택 항목 앞의 표시 — 파일은 `*`, 자동/직접 입력은 공백.
fn choice_mark(choice: &crate::remote_ui::KeyChoice) -> &'static str {
    match choice {
        crate::remote_ui::KeyChoice::File(_) => "*",
        _ => " ",
    }
}

/// 처음 보는 호스트키 확인 화면 — 지문 전체를 줄바꿈해 보여 준다.
///
/// 문장 전체가 화면에 들어가지 않으면 지문 대신 "resize" 안내를 쓰고 `y` 승인도 막는다
/// (`trust_layout` 의 `fits` 를 입력 처리와 함께 본다).
fn draw_trust_confirm(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::remote_ui::ServerEditState,
    fp: &str,
) {
    let text = crate::remote_ui::trust_prompt_text(&st.def, fp);
    let layout = crate::remote_ui::trust_layout(area.width, area.height, &text);
    let rect = popup_rect(area, layout.rect_w, layout.rect_h);
    clear_padded(frame, app, rect);
    let keys: &[(&str, &str)] = if layout.fits {
        &[("y", "trust"), ("n", "cancel")]
    } else {
        &[("n", "cancel"), ("resize", "to see the key")]
    };
    frame.render_widget(frame_block(app, &popup_title("Host key", keys)), rect);
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    // Span 은 줄바꿈을 나누지 못한다 — 줄 단위 Line 으로 만들어야 `\n` 이 제 줄로 간다.
    let to_lines = |body: &str, style: Style| -> Vec<Line<'static>> {
        body.lines()
            .map(|l| Line::from(Span::styled(l.to_string(), style)))
            .collect()
    };
    if layout.fits {
        let lines = to_lines(&text, Style::default().fg(Color::LightYellow));
        frame.render_widget(
            Paragraph::new(lines)
                .style(popup_style(app))
                .wrap(Wrap { trim: false }),
            inner,
        );
    } else {
        let msg = format!(
            "Window too small to show the full host key.\nNeed at least {} rows and {} columns.\nResize the window, then press y to trust.",
            layout.needed_h, crate::remote_ui::TRUST_MIN_INNER_WIDTH + 2
        );
        let lines = to_lines(&msg, Style::default().fg(Color::LightRed));
        frame.render_widget(
            Paragraph::new(lines)
                .style(popup_style(app))
                .wrap(Wrap { trim: false }),
            inner,
        );
    }
}

/// Alt-N 서버 선택 창.
fn draw_server_pick(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::remote_ui::ServerPickState,
) {
    let w = area.width.saturating_sub(6).clamp(46, 88).min(area.width);
    let want = (st.servers.len() as u16).saturating_add(6).clamp(8, 20);
    let h = want.min(area.height.saturating_sub(2)).max(6);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                "Servers",
                &[("Enter", "connect"), ("n", "add"), ("Esc", "cancel")],
            ),
        ),
        rect,
    );
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let rows_h = inner.height.saturating_sub(2).max(1) as usize;
    let off = st.sel.saturating_sub(rows_h.saturating_sub(1));
    let mut lines: Vec<Line> = Vec::new();
    for (i, sv) in st.servers.iter().enumerate().skip(off).take(rows_h) {
        let style = if i == st.sel {
            sel_style(app)
        } else {
            popup_style(app)
        };
        let text = format!(
            " {}  {}  [{}]",
            pad_name(&sv.display_name(), 16),
            pad_name(&sv.address(), 30),
            sv.auth.label()
        );
        lines.push(Line::from(Span::styled(
            pad_name(&trunc(&text, width), width),
            style,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, rows_h as u16),
    );
    let foot = if !st.status.is_empty() {
        format!(" {}", st.status)
    } else if st.servers.is_empty() {
        " No servers — press n to add one ".to_string()
    } else {
        format!(" {}/{}  Up/Down: server ", st.sel + 1, st.servers.len())
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&foot, width),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

/// 비밀번호 인증 입력 창.
fn draw_server_auth(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    st: &crate::remote_ui::ServerAuthState,
) {
    let w = area.width.saturating_sub(6).clamp(44, 66).min(area.width);
    let h = 9.min(area.height.saturating_sub(2)).max(6);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    frame.render_widget(
        frame_block(
            app,
            &popup_title(
                &format!("Login {}", trunc(&st.def.display_name(), 24)),
                &[("Up/Down", "field"), ("Enter", "connect"), ("Esc", "back")],
            ),
        ),
        rect,
    );
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let masked = "•".repeat(st.password.chars().count().min(32));
    let mut lines: Vec<Line> = Vec::new();
    for (i, (label, value)) in [("User", st.user.clone()), ("Password", masked)]
        .iter()
        .enumerate()
    {
        let focused = i == st.field;
        let raw = format!(" {} : {}", pad_name(label, 10), value);
        let style = if focused {
            input_field_style(app)
        } else {
            popup_style(app)
        };
        lines.push(Line::from(Span::styled(
            pad_name(&trunc(&raw, width), width),
            style,
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, 2),
    );
    let foot = if st.status.is_empty() {
        format!(" {}@{}:{} ", st.def.user, st.def.host, st.def.port)
    } else {
        format!(" {}", st.status)
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            trunc(&foot, width),
            Style::default().fg(Color::Gray),
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
    // 커서는 포커스된 칸 끝에.
    let value_len = if st.field == 0 {
        st.user.chars().count()
    } else {
        st.password.chars().count()
    };
    let label = if st.field == 0 { "User" } else { "Password" };
    let used =
        format!(" {} : ", pad_name(label, 10)).width() + if st.field == 0 { value_len } else { 0 };
    let cx = inner.x + used.min(width.saturating_sub(1)) as u16;
    paint_cursor(app, frame, cx, inner.y + st.field as u16);
}

/// Alt-N 네트워크 창 — 화면 오른쪽 또는 하단에 붙는 패널(로컬 목록과 함께 보인다).
///
/// 서버의 현재 폴더를 로컬 목록과 같은 모양(이름·크기·시각)의 파일 목록으로 보여 준다.
/// 포커스가 이 창에 있으면 테두리를 밝게, 아니면 어둡게 그린다. Alt-P 로 반대쪽 항목을
/// 고르는 중이면 제목과 상태 줄에 그 안내를 보여 준다.
pub fn draw_net_pane(app: &mut App, frame: &mut Frame, area: Rect) {
    let Some(st) = app.net.as_ref() else { return };
    if area.width < 8 || area.height < 3 {
        return;
    }
    let focused = app.net_focus;
    let picking = app
        .compare_pick
        .as_ref()
        .is_some_and(|p| !p.picker_is_local());
    let border = if picking || focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    // 커서가 있는 항목의 이름을 제목(창의 윗줄)에 함께 보여 준다 — 로컬 목록의 경로 줄과
    // 같은 규칙. 경로가 길어도 이름은 잘리지 않게 경로 쪽을 줄인다.
    let title_name = if picking {
        "Pick counterpart".to_string()
    } else {
        let cursor_name = st.selected().map(|e| e.name.clone()).unwrap_or_default();
        if cursor_name.is_empty() {
            format!("Network {} — {}", st.server_name, st.path)
        } else {
            let head = format!("Network {} — ", st.server_name);
            let room = (area.width as usize).saturating_sub(head.width() + cursor_name.width() + 8);
            if room < 4 {
                format!("{head}{cursor_name}")
            } else {
                format!("{head}{}  {cursor_name}", trunc(&st.path, room))
            }
        }
    };
    // 제목에는 짧게, 자세한 키 안내는 아래 상태 줄에 쓴다(좁은 창에서 제목이 잘리지 않게).
    let keys: &[(&str, &str)] = if picking {
        &[("Enter", "compare"), ("Esc", "cancel")]
    } else {
        &[]
    };
    let title = trunc(&popup_title(&title_name, keys), area.width as usize);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border)
        .title(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(color(app.cfg.theme.fkey_key))
                .add_modifier(Modifier::BOLD),
        ));
    frame.render_widget(block, area);
    let inner = inner_of(area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let list_h = inner.height.saturating_sub(1).max(1) as usize;
    let status_y = inner.y + inner.height - 1;
    // Left/Right·PageUp/Down 이동이 화면 배치를 알아야 해서 그린 값을 남긴다.
    app.hits.net_rows = list_h as u16;

    // 로컬 목록과 같은 열 배치(2~4열, 위에서 아래로 채우고 다음 열).
    let cols = app.cols().max(1);
    let col_w = (inner.width / cols as u16).max(1);
    let visible = st.visible();
    let off = usize::from(st.has_parent());
    let row_total = visible.len() + off;
    let cap = (list_h * cols).max(1);
    let start = st.sel / cap * cap;
    let sep_style = Style::default().fg(color(app.cfg.theme.sep));
    for k in 0..cap {
        let idx = start + k;
        if idx >= row_total {
            break;
        }
        let col = k / list_h;
        let row = k % list_h;
        let x = inner.x + col as u16 * col_w;
        let w = if col + 1 >= cols {
            (inner.x + inner.width).saturating_sub(x)
        } else {
            col_w.saturating_sub(1)
        };
        if w == 0 {
            continue;
        }
        let selected = idx == st.sel;
        // 짝 고르기 중이면 이 창이 선택 목적지 — 원본(빨강)과 구분되게 노란 커서로 그린다.
        let pick_cursor = picking && selected;
        let line = if idx < off {
            let row_data = NetRow {
                name: "..".to_string(),
                marked: false,
                is_dir: true,
                is_parent: true,
                size: "<DIR>".to_string(),
                time: String::new(),
            };
            net_row_line(app, &row_data, w as usize, selected, pick_cursor)
        } else {
            let e = visible[idx - off];
            let row_data = NetRow {
                name: e.name.clone(),
                marked: st.marked.contains(&e.name),
                is_dir: e.is_dir,
                is_parent: false,
                size: if e.is_dir {
                    "<DIR>".to_string()
                } else {
                    crate::fsutil::size_with_unit(e.size)
                },
                time: net_time(app, e.mtime),
            };
            net_row_line(app, &row_data, w as usize, selected, pick_cursor)
        };
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(x, inner.y + row as u16, w, 1),
        );
    }
    // 열 사이 구분선(로컬 목록과 같은 모양).
    for c in 1..cols {
        let x = inner.x + c as u16 * col_w;
        if x == 0 || x >= inner.x + inner.width {
            continue;
        }
        for row in 0..list_h as u16 {
            frame
                .buffer_mut()
                .set_string(x.saturating_sub(1), inner.y + row, "│", sep_style);
        }
    }

    // 입력 프롬프트 / 삭제 확인 / 상태·도움말 한 줄
    let (status_text, status_style) = match &st.prompt {
        Some(prompt) => {
            let text = match prompt {
                crate::remote_ui::RemotePrompt::Mkdir { text }
                | crate::remote_ui::RemotePrompt::Rename { text, .. }
                | crate::remote_ui::RemotePrompt::Go { text }
                | crate::remote_ui::RemotePrompt::NewFile { text } => text.clone(),
            };
            let label = crate::remote_flow::prompt_title(prompt);
            (format!(" {} : {}", label, text), input_field_style(app))
        }
        None => {
            // 폴더 비교가 도는 동안에는 상태 줄에 진행 바(확인한 파일 수 / 전체)를 보여 준다.
            if let Some(job) = app.compare_job.as_ref() {
                let progress = job.progress.lock().map(|p| p.clone()).unwrap_or_default();
                draw_compare_progress(app, frame, inner.x, status_y, inner.width, &progress);
                return;
            }
            let text = if st.busy {
                if st.status.is_empty() {
                    " Loading…".to_string()
                } else {
                    format!(" {}", st.status)
                }
            } else if st.status.is_empty() {
                #[cfg(target_os = "macos")]
                let compare = "Ctrl-P: compare";
                #[cfg(not(target_os = "macos"))]
                let compare = "Alt-P: compare";
                if focused {
                    format!(" Tab: local  Ctrl-C: copy  Ctrl-M: move  {compare}  Esc: close")
                } else {
                    format!(" Tab: network  Ctrl-C: copy  Ctrl-M: move  {compare}")
                }
            } else {
                format!(" {}", st.status)
            };
            (text, Style::default().fg(Color::Gray))
        }
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            pad_name(&trunc(&status_text, width), width),
            status_style,
        ))
        .style(popup_style(app)),
        Rect::new(inner.x, status_y, inner.width, 1),
    );
    // 입력 중이면 커서를 글자 끝에 둔다.
    if let Some(prompt) = &st.prompt {
        if focused {
            let text = match prompt {
                crate::remote_ui::RemotePrompt::Mkdir { text }
                | crate::remote_ui::RemotePrompt::Rename { text, .. }
                | crate::remote_ui::RemotePrompt::Go { text }
                | crate::remote_ui::RemotePrompt::NewFile { text } => text.clone(),
            };
            let raw = format!(" {} : {}", crate::remote_flow::prompt_title(prompt), text);
            let cx = inner.x + raw.width().min(width.saturating_sub(1)) as u16;
            paint_cursor(app, frame, cx, status_y);
        }
    }
}

/// 네트워크 창 목록의 한 줄을 그릴 데이터.
struct NetRow {
    name: String,
    marked: bool,
    is_dir: bool,
    is_parent: bool,
    size: String,
    time: String,
}

/// 크기 칸 폭(로컬 목록과 같은 9칸).
const NET_SIZE_W: usize = 9;

/// 네트워크 창 항목 한 줄 — 로컬 목록(entry_line)과 같은 배치(이름·크기·시각).
/// `pick_cursor` 면 선택 목적지 커서(노란 배경)로 그린다.
fn net_row_line(
    app: &App,
    row: &NetRow,
    width: usize,
    selected: bool,
    pick_cursor: bool,
) -> Line<'static> {
    let mut fg = if row.is_parent || row.is_dir {
        Style::default()
            .fg(color(app.cfg.theme.dir))
            .add_modifier(Modifier::BOLD)
    } else if row.name.starts_with('.') {
        Style::default().fg(color(app.cfg.theme.hidden))
    } else {
        popup_style(app)
    };
    let mut name = row.name.clone();
    if row.marked {
        if !selected {
            fg = Style::default()
                .fg(color(app.cfg.theme.marked))
                .add_modifier(Modifier::BOLD);
        }
        name = format!("*{name}");
    }
    let mut spans: Vec<Span> = Vec::new();
    let time_w = row.time.width();
    let fixed = NET_SIZE_W + 1 + time_w + 1;
    if width >= fixed + 8 {
        let name_w = width - fixed;
        spans.push(Span::styled(pad_name(&trunc(&name, name_w), name_w), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&row.size, NET_SIZE_W), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&row.time, time_w), fg));
    } else if width >= NET_SIZE_W + 9 {
        let name_w = width.saturating_sub(NET_SIZE_W + 1);
        spans.push(Span::styled(pad_name(&trunc(&name, name_w), name_w), fg));
        spans.push(Span::styled(" ", fg));
        spans.push(Span::styled(pad_left(&row.size, NET_SIZE_W), fg));
    } else {
        spans.push(Span::styled(pad_name(&trunc(&name, width), width), fg));
    }
    // 포커스가 있는 쪽이 빨강 — 짝 고르기 중이면 원본도 빨강 그대로 둔다.
    let red = app.net_focus || app.compare_pick.is_some();
    let style = if selected {
        let cursor = if pick_cursor {
            pick_cursor_style()
        } else if red {
            sel_style(app)
        } else {
            Style::default().bg(BLUR_CURSOR_BG).fg(Color::Gray)
        };
        for s in spans.iter_mut() {
            *s = Span::styled(s.content.to_string(), cursor);
        }
        let bg = if pick_cursor {
            PICK_CURSOR_BG
        } else if red {
            color(app.cfg.theme.sel_bg)
        } else {
            BLUR_CURSOR_BG
        };
        Style::default().bg(bg)
    } else {
        Style::default()
    };
    Line::from(spans).style(style)
}

/// 오른쪽 정렬 패딩(폭을 넘으면 잘라 낸다).
fn pad_left(s: &str, w: usize) -> String {
    let t = trunc(s, w);
    let used = t.width();
    if used < w {
        format!("{}{}", " ".repeat(w - used), t)
    } else {
        t
    }
}

/// 원격 항목의 수정 시각(로컬 목록과 같은 날짜 형식).
fn net_time(app: &App, mtime: Option<u64>) -> String {
    use chrono::{Local, TimeZone};
    let Some(t) = mtime else {
        return "-".to_string();
    };
    match Local.timestamp_opt(t as i64, 0).single() {
        Some(dt) => dt.format(&app.date_fmt).to_string(),
        None => "-".to_string(),
    }
}

/// compare 결과 창.
/// 폴더 비교 한쪽(로컬/원격).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompareSide {
    Local,
    Remote,
}

/// 폴더 비교에서 포커스가 없는 쪽의 커서 막대 배경 — 어두운 빨강(포커스 쪽은 현재 선택 색).
const CMP_CURSOR_DIM_BG: Color = Color::Indexed(52);

/// 폴더 비교 커서 막대 스타일 — 포커스가 있는 쪽은 현재 선택 색(밝게), 없는 쪽은 어두운 빨강.
fn compare_cursor_style(app: &App, focused: bool) -> Style {
    if focused {
        sel_style(app)
    } else {
        Style::default()
            .bg(CMP_CURSOR_DIM_BG)
            .fg(Color::Indexed(250))
    }
}

/// 폴더 비교 한쪽 칸의 색 — 날짜가 더 나중인(변경된) 쪽은 붉게, 한쪽에만 새로 생긴 쪽은 푸르게.
///
/// 파일: 같은 항목은 흐린 회색, 종류(파일↔폴더)가 다른 항목은 자홍(`!`), 크기만 다른 항목은
/// 날짜를 견줘 더 나중인 쪽을 붉게(날짜도 같으면 양쪽 모두 붉게), 한쪽에만 있으면 푸르게.
/// 폴더: 기본(변경 없음)은 **어두운 빨강**, 그 안에 바뀐 항목이 있으면 **밝은 빨강**,
/// 한쪽에만 새로 생긴 폴더는 파일과 같이 푸르게.
fn folder_compare_color(
    row: &crate::ssh::compare::CompareRow,
    side: CompareSide,
    folder_changes: bool,
) -> Color {
    use crate::ssh::compare::CompareState as CS;
    use crate::ssh::compare::MTIME_TOLERANCE_SECS;
    let entry = match side {
        CompareSide::Local => row.local.as_ref(),
        CompareSide::Remote => row.remote.as_ref(),
    };
    let is_dir = entry.is_some_and(|e| e.is_dir);
    if is_dir {
        return match row.state {
            CS::LocalOnly => {
                if side == CompareSide::Local {
                    Color::LightBlue
                } else {
                    Color::DarkGray
                }
            }
            CS::RemoteOnly => {
                if side == CompareSide::Remote {
                    Color::LightBlue
                } else {
                    Color::DarkGray
                }
            }
            CS::TypeDiffers => Color::LightMagenta,
            _ => {
                if folder_changes {
                    Color::LightRed
                } else {
                    Color::Red
                }
            }
        };
    }
    let newer = |is_local: bool| {
        if is_local == (side == CompareSide::Local) {
            Color::LightRed
        } else {
            Color::DarkGray
        }
    };
    match row.state {
        CS::Same => Color::DarkGray,
        CS::LocalOnly => match side {
            CompareSide::Local => Color::LightBlue,
            CompareSide::Remote => Color::DarkGray,
        },
        CS::RemoteOnly => match side {
            CompareSide::Remote => Color::LightBlue,
            CompareSide::Local => Color::DarkGray,
        },
        CS::LocalNewer => newer(true),
        CS::RemoteNewer => newer(false),
        CS::TypeDiffers => Color::LightMagenta,
        CS::Differs => {
            let lt = row.local.as_ref().and_then(|e| e.mtime);
            let rt = row.remote.as_ref().and_then(|e| e.mtime);
            match (lt, rt) {
                (Some(l), Some(r)) if l > r.saturating_add(MTIME_TOLERANCE_SECS) => newer(true),
                (Some(l), Some(r)) if r > l.saturating_add(MTIME_TOLERANCE_SECS) => newer(false),
                _ => Color::LightRed,
            }
        }
    }
}

/// 한쪽 칸에 찍는 상태 기호 — 그 상태의 주인인 쪽에만 찍는다(같으면 빈칸).
fn compare_side_mark(state: crate::ssh::compare::CompareState, side: CompareSide) -> &'static str {
    use crate::ssh::compare::CompareState as CS;
    let local = side == CompareSide::Local;
    match state {
        CS::Same => " ",
        CS::LocalOnly => {
            if local {
                "+"
            } else {
                " "
            }
        }
        CS::RemoteOnly => {
            if local {
                " "
            } else {
                "-"
            }
        }
        CS::LocalNewer => {
            if local {
                "L"
            } else {
                " "
            }
        }
        CS::RemoteNewer => {
            if local {
                " "
            } else {
                "R"
            }
        }
        CS::Differs => "≠",
        CS::TypeDiffers => "!",
    }
}

/// 폴더 비교 한쪽 칸의 고정 칼럼 폭 — 기호 2칸 + 이름 + 크기 + 수정 시각.
const CMP_MARK_W: usize = 3;
const CMP_SIZE_W: usize = 7;
const CMP_TIME_W: usize = 16;

/// 한쪽 칸의 폭 분배 — 좁으면 시각, 그다음 크기 칸을 차례로 뺀다.
struct CompareCols {
    name_w: usize,
    size_w: usize,
    time_w: usize,
}

fn compare_cols(width: usize) -> CompareCols {
    if width >= CMP_MARK_W + 6 + CMP_SIZE_W + 1 + CMP_TIME_W {
        CompareCols {
            name_w: width - CMP_MARK_W - CMP_SIZE_W - 1 - CMP_TIME_W,
            size_w: CMP_SIZE_W,
            time_w: CMP_TIME_W,
        }
    } else if width >= CMP_MARK_W + 4 + CMP_SIZE_W {
        CompareCols {
            name_w: width - CMP_MARK_W - CMP_SIZE_W,
            size_w: CMP_SIZE_W,
            time_w: 0,
        }
    } else {
        CompareCols {
            name_w: width.saturating_sub(CMP_MARK_W),
            size_w: 0,
            time_w: 0,
        }
    }
}

/// 경로를 칸 폭에 맞춘다 — 넘치면 **끝(폴더 이름)을 남기고** 앞을 `…` 로 줄인다.
fn fit_path_tail(path: &str, w: usize) -> String {
    if path.width() <= w {
        return path.to_string();
    }
    if w == 0 {
        return String::new();
    }
    if w == 1 {
        return "…".to_string();
    }
    let mut tail: Vec<char> = Vec::new();
    let mut used = 1usize;
    for ch in path.chars().rev() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > w {
            break;
        }
        tail.push(ch);
        used += cw;
    }
    let mut out = String::from("…");
    out.extend(tail.into_iter().rev());
    out
}

/// 폴더 비교 목록의 머리줄 — 한쪽 칸의 이름(`label`)·크기·시각 열 이름.
///
/// `label` 이 폴더 경로면 끝(폴더 이름)을 남기고 앞을 줄여 칸 폭에 맞춘다.
fn compare_side_header(width: usize, label: &str, focused: bool) -> Vec<Span<'static>> {
    // 포커스가 있는 쪽의 머리줄은 밝게(흰색), 없는 쪽은 회색.
    let style = Style::default()
        .fg(if focused { Color::White } else { Color::Gray })
        .add_modifier(Modifier::BOLD);
    let cols = compare_cols(width);
    let name_area = CMP_MARK_W + cols.name_w;
    let fitted = fit_path_tail(label, name_area.saturating_sub(2));
    let mut spans = vec![Span::styled(
        pad_name(&format!("  {fitted}"), name_area),
        style,
    )];
    if cols.size_w > 0 {
        spans.push(Span::styled(pad_left("SIZE", cols.size_w), style));
    }
    if cols.time_w > 0 {
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(pad_left("MODIFIED", cols.time_w), style));
    }
    spans
}

/// 폴더 비교 한 줄을 그리는 데 필요한 트리 정보 — 들여쓰기 깊이·화살표·폴더 내용 변경 여부.
#[derive(Clone, Copy)]
struct CompareTreeInfo {
    depth: usize,
    has_children: bool,
    expanded: bool,
    folder_changes: bool,
    /// 스페이스로 표시(선택)한 항목 — 이름 앞에 `*`, 색은 표시 색.
    marked: bool,
}

/// 폴더 비교 한 줄의 한쪽 칸 — 기호·(트리 들여쓰기와 화살표)·이름·크기·수정 시각.
///
/// `info.depth` 만큼 들여 쓰고, 자식이 있는 폴더면 `▸`(접힘)/`▾`(펼침) 화살표를 붙인다.
fn compare_side_line(
    app: &App,
    row: &crate::ssh::compare::CompareRow,
    side: CompareSide,
    width: usize,
    selected: bool,
    focused: bool,
    info: CompareTreeInfo,
) -> Vec<Span<'static>> {
    let CompareTreeInfo {
        depth,
        has_children,
        expanded,
        folder_changes,
        marked,
    } = info;
    if width == 0 {
        return Vec::new();
    }
    let entry = match side {
        CompareSide::Local => row.local.as_ref(),
        CompareSide::Remote => row.remote.as_ref(),
    };
    let color = folder_compare_color(row, side, folder_changes);
    let style = if selected {
        // 커서 막대 — 포커스가 있는 쪽은 밝게(현재 선택 색), 없는 쪽은 어두운 빨강.
        compare_cursor_style(app, focused)
    } else if marked {
        // 표시(선택)한 항목 — 메인 목록과 같이 표시 색과 `*`.
        Style::default()
            .fg(crate::ui::color(app.cfg.theme.marked))
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(color)
    };
    let cols = compare_cols(width);
    let mark = match entry {
        Some(_) => compare_side_mark(row.state, side),
        None => " ",
    };
    let mut spans: Vec<Span<'static>> = vec![Span::styled(format!(" {mark} "), style)];
    match entry {
        Some(e) => {
            let mut prefix = "  ".repeat(depth);
            if has_children {
                prefix.push_str(if expanded { "▾ " } else { "▸ " });
            }
            let prefix_w = prefix.width() + usize::from(marked);
            let name = e.rel.rsplit('/').next().unwrap_or(&e.rel);
            let room = cols.name_w.saturating_sub(prefix_w);
            let star = if marked { "*" } else { "" };
            let name = format!("{prefix}{star}{}", trunc(name, room));
            let name = pad_name(&name, cols.name_w);
            spans.push(Span::styled(name, style));
            if cols.size_w > 0 {
                let size = if e.is_dir {
                    "<DIR>".to_string()
                } else {
                    crate::fsutil::size_with_unit(e.size)
                };
                spans.push(Span::styled(
                    pad_left(&trunc(&size, cols.size_w), cols.size_w),
                    style,
                ));
            }
            if cols.time_w > 0 {
                let time = e.mtime.map(format_epoch).unwrap_or_else(|| "-".to_string());
                spans.push(Span::styled(" ", style));
                spans.push(Span::styled(
                    pad_left(&trunc(&time, cols.time_w), cols.time_w),
                    style,
                ));
            }
        }
        None => {
            let rest =
                cols.name_w + cols.size_w + if cols.time_w > 0 { cols.time_w + 1 } else { 0 };
            if rest > 0 {
                spans.push(Span::styled(" ".repeat(rest), style));
            }
        }
    }
    spans
}

/// 폴더 비교 화면 — 좌우로 나눠 로컬(왼쪽)·원격(오른쪽) 항목을 같은 줄에 놓고 색으로 구분한다.
///
/// 폴더는 화살표(`▸`/`▾`)로 접고 펼친다(기본은 모두 접힘). 숨김 항목은 기본으로 감추고
/// `.` 로 토글한다. 날짜가 더 나중인(변경된) 쪽은 붉게, 한쪽에만 새로 생긴 항목은 푸르게,
/// 폴더는 기본이 어두운 빨강이고 안에 바뀐 것이 있으면 밝은 빨강이다.
fn draw_compare(
    app: &mut App,
    frame: &mut Frame,
    area: Rect,
    st: &mut crate::remote_ui::CompareState,
) {
    let w = (area.width * 90 / 100).max(50).min(area.width);
    let h = area.height.saturating_sub(2).max(10);
    let rect = popup_rect(area, w, h);
    clear_padded(frame, app, rect);
    let mut keys: Vec<(&str, &str)> = Vec::new();
    if st.right_local.is_some() || st.upload.is_some() {
        keys.push(("c", "compare contents"));
    }
    if st.choose_scope {
        keys.push(("a", "upload all"));
    }
    if !st.result.warnings.is_empty() {
        keys.push(("w", "warnings"));
    }
    if st.result.rows.iter().any(|r| r.state.is_different()) {
        keys.push(("F3/F4", "next/prev diff"));
    }
    if st.left_root.is_some() && (st.right_local.is_some() || st.upload.is_some()) {
        keys.push(("Space", "select"));
        keys.push(("→/←", "copy"));
    }
    keys.push(("Tab", "side"));
    keys.push(("Esc", if st.choose_scope { "back" } else { "close" }));
    frame.render_widget(frame_block(app, &popup_title(&st.title, &keys)), rect);
    let inner = inner_of(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    // 머리줄(열 이름) + 본문 + (경고 줄) + 하단 요약 줄.
    let warn_line = !st.result.warnings.is_empty();
    let rows_sub: u16 = if warn_line { 4 } else { 3 };
    let body_h = inner.height.saturating_sub(rows_sub).max(1) as usize;
    // 가운데 띠 7칸(`│ → │ =/≠ │ ← │`) — 세로선으로 구분된 3칸.
    let body_w = width.saturating_sub(CMP_SEP_W);
    let left_w = body_w / 2;
    let right_w = body_w - left_w;
    let sep_x = inner.x + left_w as u16;
    app.hits.copy_arrows.clear();
    // 머리줄 — 원격 서버와의 비교면 왼쪽 `LOCAL`·오른쪽 `REMOTE`, 로컬 폴더끼리 비교면
    // 양쪽 폴더의 전체 경로를 보여 준다(어느 폴더끼리 비교 중인지 바로 알게).
    let (left_label, right_label) = match (&st.left_root, &st.right_local) {
        (Some(l), Some(r)) => (l.display().to_string(), r.display().to_string()),
        _ => ("LOCAL".to_string(), "REMOTE".to_string()),
    };
    let sep_style = Style::default().fg(Color::DarkGray);
    let focus_right = st.focus_right;
    let mut header = compare_side_header(left_w, &left_label, !focus_right);
    header.extend(compare_separator_spans(
        sep_style,
        Some(sep_style),
        " ",
        sep_style,
        Some(sep_style),
        sep_style,
    ));
    header.extend(compare_side_header(right_w, &right_label, focus_right));
    frame.render_widget(
        Paragraph::new(Line::from(header)).style(popup_style(app)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    st.page = body_h;
    let visible = st.visible_rows();
    let total = visible.len();
    let sel = st.sel.min(total.saturating_sub(1));
    st.sel = sel;
    // 스크롤은 커서가 화면 밖으로 나갈 때만 움직인다(안쪽 이동은 커서만 — `top` 유지).
    let mut off = st.top.min(total.saturating_sub(body_h));
    adjust_offset(sel, &mut off, body_h);
    st.top = off;
    let mut lines: Vec<Line> = Vec::new();
    for (i, vrow) in visible.iter().enumerate().skip(off).take(body_h) {
        let row = &st.result.rows[vrow.row];
        let selected = i == sel;
        let marked = st.marked.contains(&row.rel);
        let folder_changes = st.folder_has_changes(&row.rel);
        let info = CompareTreeInfo {
            depth: vrow.depth,
            has_children: vrow.has_children,
            expanded: vrow.expanded,
            folder_changes,
            marked,
        };
        let mut spans = compare_side_line(
            app,
            row,
            CompareSide::Local,
            left_w,
            selected,
            !focus_right,
            info,
        );
        // 가운데 띠 — `→`(오른쪽으로 복사) `=`/`≠`(같은지 다른지) `←`(왼쪽으로 복사).
        // 화살표는 바뀐 줄이거나(다름) 스페이스로 표시한 줄(같아도 복사 가능)에만 뜬다.
        // 가운데 `≠`·화살표는 실제로 다른 항목(한쪽만·크기·종류)에만 — 시각만 다른 Newer 는
        // 붉은색으로만 알리고 화살표를 띄우지 않는다(같으면 Space 로 표시해야 복사 가능).
        let differs = row.state.is_different() || folder_changes;
        let show_arrows = differs || marked;
        // 가운데 띠도 각 쪽의 커서 막대 색을 이어 받는다 — 왼쪽 절반은 왼쪽 칸 포커스,
        // 오른쪽 절반은 오른쪽 칸 포커스(포커스 쪽 밝게, 아닌 쪽 어두운 빨강).
        let left_bar = if selected {
            compare_cursor_style(app, !focus_right)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let right_bar = if selected {
            compare_cursor_style(app, focus_right)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let arrow_style = |focused: bool| -> Style {
            if selected {
                compare_cursor_style(app, focused)
            } else {
                Style::default().fg(Color::LightGreen)
            }
        };
        let to_right = show_arrows && row.local.is_some();
        let to_left = show_arrows && row.remote.is_some();
        let eq = if differs { "≠" } else { "=" };
        let eq_style = if selected {
            sel_style(app)
        } else if differs {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        spans.extend(compare_separator_spans(
            left_bar,
            to_right.then(|| arrow_style(!focus_right)),
            eq,
            eq_style,
            to_left.then(|| arrow_style(focus_right)),
            right_bar,
        ));
        let line_y = inner.y + 1 + (i - off) as u16;
        if to_right {
            app.hits.copy_arrows.push((
                sep_arrow_rect(sep_x, line_y, true),
                crate::app::CopyArrowHit {
                    row: i,
                    to_right: true,
                },
            ));
        }
        if to_left {
            app.hits.copy_arrows.push((
                sep_arrow_rect(sep_x, line_y, false),
                crate::app::CopyArrowHit {
                    row: i,
                    to_right: false,
                },
            ));
        }
        spans.extend(compare_side_line(
            app,
            row,
            CompareSide::Remote,
            right_w,
            selected,
            focus_right,
            info,
        ));
        lines.push(Line::from(spans));
    }
    frame.render_widget(
        Paragraph::new(lines).style(popup_style(app)),
        Rect::new(inner.x, inner.y + 1, inner.width, body_h as u16),
    );
    if warn_line {
        let warn_text = format!(
            " ! {} not read or followed — press w for details: {} ",
            st.result.warnings.len(),
            st.result.warnings[0].display_line()
        );
        frame.render_widget(
            Paragraph::new(Span::styled(
                trunc(&warn_text, width),
                Style::default().fg(Color::LightYellow),
            ))
            .style(popup_style(app)),
            Rect::new(inner.x, inner.y + inner.height - 2, inner.width, 1),
        );
    }
    // 상태줄은 이 창에 가려지므로 작업 결과·안내가 있으면 키 설명 대신, 잘리지 않게 맨 앞에 쓴다.
    let (result, keys) = if app.status.is_empty() {
        (String::new(), "Space select  Ctrl-C copy  Tab side  →/← copy  Alt+→/← folder  . hidden  Enter compare  Esc close")
    } else {
        (format!(" {}  ", app.status), "")
    };
    let marks = if st.marked.is_empty() {
        String::new()
    } else {
        format!("   {} selected", st.marked.len())
    };
    // 무엇을 빼고 비교했는지 늘 보여 준다 — 빠진 파일까지 같다고 오해하지 않게.
    let skipped = st.upload.as_ref().map(|u| u.opts.skipped_label());
    let scope = match skipped {
        Some(s) if !s.is_empty() => format!("   without {s}"),
        _ => String::new(),
    };
    let how = match st.upload.as_ref().map(|u| u.opts) {
        Some(o) if o.changed_contents => "size/time, then contents",
        Some(o) if !o.contents => "size/time",
        _ => "contents",
    };
    let foot_y = inner.y + inner.height - 1;
    if app.checking_contents() {
        // `c` 로 내용을 비교하는 중 — 요약 대신 진행 바를 보여 준다.
        if let Some(job) = &app.compare_job {
            let progress = job.progress.lock().map(|p| p.clone()).unwrap_or_default();
            draw_compare_progress(app, frame, inner.x, foot_y, inner.width, &progress);
        }
        return;
    }
    let foot = format!(
        "{result} {} changed, {} same, {} remote only   by {how}   row {}/{}{marks}{scope}   {keys} ",
        st.result.changed,
        st.result.same,
        st.result.remote_only,
        if total == 0 { 0 } else { sel + 1 },
        total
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

#[cfg(test)]
mod net_columns_tests {
    use crate::app::App;
    use crate::config::Config;
    use crate::ssh::sftp::RemoteEntry;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// 로컬 목록과 같은 열 수로 그린다 — 2열이면 2열, 3열이면 3열.
    #[test]
    fn net_pane_uses_the_same_column_count_as_the_local_list() {
        let dir = std::env::temp_dir().join(format!("ndir_netcols_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entries: Vec<RemoteEntry> = (0..200)
            .map(|i| RemoteEntry {
                name: format!("r{i:03}.txt"),
                is_dir: false,
                is_symlink: false,
                size: 1024,
                mtime: Some(1_700_000_000),
            })
            .collect();
        let render = |cols: usize| -> Vec<String> {
            let mut app = App::new(Config::default(), Some(dir.clone()));
            app.cfg.columns = cols;
            app.refresh();
            let mut st =
                crate::remote_ui::RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
            st.pending = Some((1, "/data".to_string()));
            st.apply_list(1, "/data", Ok(entries.clone()));
            st.show_hidden = false;
            st.status.clear();
            app.net = Some(st);
            app.net_focus = true;
            let (w, h) = (200u16, 40u16);
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
            let buf = terminal.backend().buffer();
            (0..h)
                .map(|y| {
                    (0..w)
                        .map(|x| buf[(x, y)].symbol().to_string())
                        .collect::<String>()
                })
                .collect()
        };
        // 각 줄에 그려진 원격 이름(.txt) 개수의 최대값이 열 수와 같아야 한다 —
        // 항목이 한 열을 넘치므로 2열이면 두 개, 3열이면 세 개가 같은 줄에 놓인다.
        for cols in 2..=4 {
            let rows = render(cols);
            let max_per_row = rows
                .iter()
                .map(|r| r.matches(".txt").count())
                .max()
                .unwrap_or(0);
            // 로컬 목록은 비어 있으므로 .txt 는 원격 창에서만 나온다.
            assert_eq!(
                max_per_row, cols,
                "{cols}열이면 한 줄에 원격 이름이 {cols}개까지: {rows:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod pane_viewer_tests {
    use crate::app::App;
    use crate::config::Config;
    use crate::ssh::sftp::RemoteEntry;
    use crate::viewer::ViewState;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// F2 뷰어는 그 창 영역에만 그린다 — 서버 창 뷰어가 열려도 로컬 목록은 그대로 보인다.
    #[test]
    fn pane_viewer_draws_only_inside_its_own_pane() {
        let dir = std::env::temp_dir().join(format!("ndir_paneview_draw_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("local_only_name.txt"), b"x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let mut st =
            crate::remote_ui::RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
        st.pending = Some((1, "/data".to_string()));
        st.apply_list(
            1,
            "/data",
            Ok(vec![RemoteEntry {
                name: "remote_only_name.txt".into(),
                is_dir: false,
                is_symlink: false,
                size: 4,
                mtime: Some(1_700_000_000),
            }]),
        );
        st.view = Some(ViewState::from_bytes(
            "remote_file.txt",
            b"viewer body line\n",
        ));
        app.net = Some(st);
        app.net_focus = true;
        let (w, h) = (160u16, 30u16);
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect();
        let text = rows.join("\n");
        assert!(
            text.contains("Viewer remote_file.txt"),
            "서버 창 뷰어 제목: {text}"
        );
        assert!(text.contains("viewer body line"), "뷰어 내용이 보인다");
        assert!(
            text.contains("local_only_nam"),
            "로컬 목록은 그대로 보인다(뷰어가 덮지 않는다): {text}"
        );
        assert!(
            !text.contains("Network nas"),
            "서버 창은 뷰어가 목록을 대신한다: {text}"
        );
        // 뷰어 내용은 오른쪽(서버) 창 영역에만 있다 — 왼쪽 반쪽 줄에는 없어야 한다.
        let half = (w / 2) as usize;
        for row in &rows {
            let left: String = row.chars().take(half).collect();
            assert!(
                !left.contains("viewer body line"),
                "뷰어 내용이 로컬 창 영역에 나오면 안 된다: {left}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod markdown_viewer_tests {
    use crate::app::{App, Modal};
    use crate::config::Config;
    use crate::viewer::ViewState;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;
    use ratatui::Terminal;

    /// `.md` 는 정리해서 그리고, 검색 색은 스타일 위에 덮으며, F2 로 원문을 본다. 2026-12-22
    #[test]
    fn markdown_is_drawn_formatted_and_f2_shows_the_source() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        let mut view = ViewState::from_bytes("a.md", "**bold** word\n".as_bytes());
        view.set_query("word");
        app.modal = Modal::View(view);
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        let mut row = |app: &mut App| {
            terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
            let buf = terminal.backend().buffer().clone();
            let y = (0..20)
                .find(|y| {
                    (0..100)
                        .any(|x| buf[(x, *y)].symbol() == "b" && buf[(x + 1, *y)].symbol() == "o")
                })
                .unwrap();
            (0..100).map(|x| buf[(x, y)].clone()).collect::<Vec<_>>()
        };
        let text = |cells: &[ratatui::buffer::Cell]| -> String {
            cells.iter().map(|c| c.symbol()).collect()
        };
        let cells = row(&mut app);
        assert!(text(&cells).contains(" bold word "), "{}", text(&cells));
        let b = cells.iter().position(|c| c.symbol() == "b").unwrap();
        assert!(cells[b].modifier.contains(Modifier::BOLD));
        assert_ne!(
            cells[b].bg,
            cells[b + 5].bg,
            "현재 검색 결과는 바탕색이 다르다"
        );
        app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
        let cells = row(&mut app);
        assert!(text(&cells).contains("1 **bold** word"), "{}", text(&cells));
    }
}

#[cfg(test)]
mod markdown_pane_tests {
    use crate::app::App;
    use crate::config::Config;
    use crate::viewer::ViewState;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// 서버 창 뷰어는 그 창의 폭에 맞춰 줄을 바꾸고, F2 로 원문을 본다. 2026-12-22
    #[test]
    fn markdown_wraps_to_the_remote_pane_and_f2_toggles_it() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        let mut st =
            crate::remote_ui::RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
        let text = format!("{}**last**", "word ".repeat(40));
        st.view = Some(ViewState::from_bytes("x.md", text.as_bytes()));
        app.net = Some(st);
        app.net_focus = true;
        let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let view = |app: &App| {
            app.net
                .as_ref()
                .unwrap()
                .view
                .as_ref()
                .unwrap()
                .lines
                .clone()
        };
        let lines = view(&app);
        assert!(
            lines.len() >= 3 && lines.iter().all(|l| l.len() < 80),
            "{lines:?}"
        );
        assert!(lines.last().unwrap().ends_with("last"));
        app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
        assert_eq!(view(&app), [text]);
    }
}

#[cfg(test)]
mod markdown_place_tests {
    use crate::app::{App, Modal};
    use crate::config::Config;
    use crate::viewer::ViewState;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// 84x15 화면에 그려 글자를 모은다(두 칸 글자 뒤의 빈칸은 뺀다). 2026-12-22
    fn screen(app: &mut App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(84, 15)).unwrap();
        terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..15 {
            let mut x = 0;
            while x < 84 {
                let s = buf[(x, y)].symbol();
                out.push_str(s);
                x += unicode_width::UnicodeWidthStr::width(s).max(1) as u16;
            }
            out.push('\n');
        }
        out
    }

    /// 어디를 보다가 원문으로 바꿔도 맨 윗줄의 낱말이 화면에 남는다. 2026-12-22
    #[test]
    fn switching_to_source_keeps_the_text_on_screen() {
        let plain: String = (0..400).map(|n| format!("word{n:04} ")).collect();
        let marked: String = (0..300)
            .map(|n| format!("**word{n:04}** 한글 표시 폭 `c` [l](u) "))
            .collect();
        let lines: String = (0..60)
            .map(|k| {
                let words: String = (0..14).map(|n| format!("word{:04} ", k * 14 + n)).collect();
                format!("{words}\n")
            })
            .collect();
        let docs = [
            plain.clone(),
            marked.clone(),
            lines,
            format!("- {marked}"),
            format!("> - [ ] {marked}"),
            format!("# {plain}"),
            format!("|a|b|\n|-|-|\n|x|{marked}|"),
        ];
        for doc in docs {
            for scroll in [0, 1, 7, 20, i32::MAX / 2] {
                let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
                app.modal = Modal::View(ViewState::from_bytes("a.md", doc.as_bytes()));
                screen(&mut app);
                let height = app.hits.list_height as usize;
                let Modal::View(v) = &mut app.modal else {
                    panic!("뷰어가 열려 있어야 한다");
                };
                v.scroll(scroll, height);
                let row = v.lines[v.top..]
                    .iter()
                    .find(|l| l.contains("word"))
                    .unwrap();
                let at = row.find("word").unwrap();
                let word = row[at..at + 8].to_string();
                v.toggle_markdown(height);
                let shown = screen(&mut app);
                assert!(shown.contains(&word), "{scroll} {word}\n{shown}");
            }
        }
    }

    /// 긴 줄에서 원문으로 바꾼 뒤에도 아래 짧은 줄과 검색 결과가 보인다. 2026-12-22
    #[test]
    fn short_lines_stay_visible_after_switching_on_a_long_line() {
        let words: String = (0..400).map(|n| format!("word{n:04} ")).collect();
        let heads: String = (0..25).map(|n| format!("## SECTION_{n:02}\n")).collect();
        let doc = format!("{words}\n\n{heads}");
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        app.modal = Modal::View(ViewState::from_bytes("a.md", doc.as_bytes()));
        let press = |app: &mut App, code: KeyCode| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
            screen(app)
        };
        screen(&mut app);
        press(&mut app, KeyCode::PageDown);
        let text = press(&mut app, KeyCode::PageDown);
        let at = text.find("word").unwrap();
        let word = text[at..at + 8].to_string();
        assert_ne!(word, "word0000");
        let text = press(&mut app, KeyCode::F(2));
        assert!(
            text.contains(&word) && text.contains("## SECTION_05"),
            "{text}"
        );
        let text = press(&mut app, KeyCode::PageDown);
        assert!(text.contains("## SECTION_12"), "{text}");
        for (query, shown) in [("SECTION_10", "## SECTION_10"), ("word0333", "word0333")] {
            let height = app.hits.list_height as usize;
            let Modal::View(v) = &mut app.modal else {
                panic!("뷰어가 열려 있어야 한다");
            };
            v.set_query(query);
            assert!(v.find_from_view(height));
            // 검색어가 하단에도 나오므로 본문 줄만 본다.
            let text = screen(&mut app);
            let body = text
                .lines()
                .filter(|l| !l.contains(" of "))
                .collect::<String>();
            assert!(body.contains(shown), "{query}\n{text}");
        }
    }

    /// 보던 줄이 맨 윗줄이 아닌 짧은 문서에서 옆으로 움직인 뒤에도 그 자리로 돌아온다. 2026-12-22
    #[test]
    fn sideways_moves_in_the_source_keep_the_line_being_read() {
        let words: String = (0..400).map(|n| format!("word{n:04} ")).collect();
        let heads = "## A\n\n## B\n\n## C\n\n## D\n\n";
        // 본문에 보이는 낱말 번호들.
        let numbers = |text: &str| -> Vec<usize> {
            text.lines()
                .skip(1)
                .take(12)
                .flat_map(|l| l.split("word").skip(1))
                .filter_map(|w| w.get(..4)?.parse().ok())
                .collect()
        };
        let cases: [(KeyCode, usize); 5] = [
            (KeyCode::Right, 1),
            (KeyCode::Right, 60),
            (KeyCode::Left, 1),
            (KeyCode::Left, 60),
            (KeyCode::Left, 1000),
        ];
        for (code, times) in cases {
            let doc = format!("{heads}{words}\n\n## END\n");
            let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
            app.modal = Modal::View(ViewState::from_bytes("a.md", doc.as_bytes()));
            let press = |app: &mut App, code: KeyCode| {
                app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
                screen(app)
            };
            screen(&mut app);
            press(&mut app, KeyCode::End);
            press(&mut app, KeyCode::F(2));
            let mut source = String::new();
            for _ in 0..times {
                source = press(&mut app, code);
            }
            let line = source.lines().find(|l| l.contains("word")).unwrap();
            let seen: Vec<usize> = line
                .split("word")
                .skip(1)
                .filter_map(|w| w.get(..4)?.parse().ok())
                .collect();
            let back = numbers(&press(&mut app, KeyCode::F(2)));
            assert!(
                back.iter().any(|n| seen.contains(n)),
                "{code:?} x{times}: {seen:?} -> {back:?}"
            );
        }
        // 줄을 넘기지 않아도 되는 짧은 줄에서 옆으로 움직인 경우.
        let lines: String = (0..40).map(|n| format!("word{n:04} text  \n\n")).collect();
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        app.modal = Modal::View(ViewState::from_bytes("a.md", lines.as_bytes()));
        screen(&mut app);
        for code in [KeyCode::End, KeyCode::F(2), KeyCode::Right, KeyCode::F(2)] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
            screen(&mut app);
        }
        let back = numbers(&screen(&mut app));
        assert!(back.iter().all(|n| *n > 30) && !back.is_empty(), "{back:?}");
    }

    /// 보던 검색 결과는 F2 로 오가도 같은 결과가 화면에 남는다. 2026-12-22
    #[test]
    fn switching_keeps_the_current_match_on_screen() {
        let marked: String = (0..120)
            .map(|n| format!("**{n:03}hit** 한글 표시 폭 `c` [l](u) "))
            .collect();
        let joined: String = (0..120)
            .map(|n| {
                format!(
                    "some *{n:03}hit* text{}",
                    if n % 3 == 0 { "\n" } else { " " }
                )
            })
            .collect();
        let rows: String = (0..60)
            .map(|n| {
                format!(
                    "|{:03}hit|{} {:03}hit end|\n",
                    n * 2,
                    "글 ".repeat(50),
                    n * 2 + 1
                )
            })
            .collect();
        let code: String = (0..60)
            .map(|n| format!("{:03}hit{}{:03}hit\n", n * 2, " ".repeat(120), n * 2 + 1))
            .collect();
        let docs = [
            marked.clone(),
            joined,
            format!("# {marked}"),
            format!("## A\n\n- x\n  - {marked}\n\n## END"),
            format!("|a|b|\n|-|-|\n{rows}"),
            format!("```\n{code}```\n"),
        ];
        // 현재 결과가 어느 낱말인지 보고, 그 낱말이 본문에 그려졌는지 확인한다.
        let current = |app: &mut App| -> String {
            let text = screen(app);
            let Modal::View(v) = &app.modal else {
                panic!("뷰어가 열려 있어야 한다");
            };
            let hit = v.hits[v.cur];
            let word: String = v.lines[hit.line]
                .chars()
                .skip(hit.start - 3)
                .take(6)
                .collect();
            assert!(text.contains(&word), "{word}\n{text}");
            word
        };
        let press = |app: &mut App, code: KeyCode| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        };
        for (d, doc) in docs.iter().enumerate() {
            let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
            app.modal = Modal::View(ViewState::from_bytes("a.md", doc.as_bytes()));
            screen(&mut app);
            if let Modal::View(v) = &mut app.modal {
                v.set_query("hit");
            }
            for step in 0..60 {
                press(&mut app, KeyCode::F(3));
                let word = current(&mut app);
                press(&mut app, KeyCode::F(2));
                assert_eq!(current(&mut app), word, "문서 {d}, {step}번째");
                if step % 2 == 0 {
                    press(&mut app, KeyCode::F(2));
                    assert_eq!(current(&mut app), word, "문서 {d}, {step}번째 되돌리기");
                }
            }
        }
    }

    /// 정리 화면에서 사라지는 결과가 앞에 있어도 다른 결과로 바뀌지 않는다. 2026-12-22
    #[test]
    fn hidden_matches_do_not_shift_the_current_match() {
        // `<>` 로 감싼 foo 는 정리 화면에 보이지 않는다.
        let docs = [
            "FIRST foo [x](#foo) SECOND foo THIRD foo",
            "A foo [x](http://a \"foo\") B foo [y](<foo>) C foo",
            "# foo [x](#foo) A foo\n\n> - foo [x](#foo) `foo` \\*foo [x](#foo) foo",
            "|a|b|\n|-|-|\n|foo \\| foo [x](#foo) foo|[x](#foo) foo \\| `foo`|",
            "one [x](#foo) foo\ntwo foo [x](#foo)\nthree **foo** ![foo](foo)",
            "```foo\nfoo foo\n```\n\n[foo](foo) foo",
        ];
        for doc in docs {
            let mut v = ViewState::from_bytes("a.md", doc.as_bytes());
            v.fit_markdown(80, 40);
            v.set_query("foo");
            let formatted = v.hits.len();
            let mut kept = 0;
            // 정리 화면의 모든 결과는 원문의 같은 자리로 갔다가 그대로 돌아온다.
            for k in 0..formatted {
                v.cur = k;
                let before: String = v.lines[v.hits[k].line].clone();
                v.toggle_markdown(40);
                let hit = v.hits[v.cur];
                let decorated = before.starts_with("┌─ foo");
                v.toggle_markdown(40);
                if !decorated {
                    assert_eq!(v.cur, k, "{doc}: {before} / {hit:?}");
                    kept += 1;
                }
            }
            assert!(kept >= 2, "{doc}");
            // 원문의 결과는 정리 화면에 있으면 돌아왔을 때 같은 결과다.
            v.toggle_markdown(40);
            let total = v.hits.len();
            let mut same = 0;
            for k in 0..total {
                v.cur = k;
                v.toggle_markdown(40);
                v.toggle_markdown(40);
                same += usize::from(v.cur == k);
            }
            assert!(same >= kept && kept <= total, "{doc}: {same} / {kept}");
        }
        // Checker 의 재현 순서: SECOND foo 는 SECOND foo 로 남는다.
        let mut v = ViewState::from_bytes("a.md", docs[0].as_bytes());
        v.toggle_markdown(40);
        v.set_query("foo");
        v.cur = 2;
        v.toggle_markdown(40);
        let hit = v.hits[v.cur];
        assert!(v.lines[hit.line][..hit.start].ends_with("SECOND "));
    }

    /// 화면에 들어가는 결과는 길어도 전체가 보이고, F2 로 오가도 같은 결과다. 2026-12-22
    #[test]
    fn long_matches_are_fully_shown_and_kept() {
        // 원문 본문 폭은 77칸이다. 마지막 둘은 화면보다 길다.
        for (unit, count) in [
            ("Q", 1),
            ("Q", 40),
            ("Q", 62),
            ("Q", 77),
            ("한", 38),
            ("Q", 78),
            ("한", 90),
        ] {
            let word = unit.repeat(count);
            for (pad, name) in [("x", "a.md"), ("가", "a.md"), ("x", "a.txt")] {
                let pad = pad.repeat(100);
                let doc = format!("{pad} {word} {pad} {word} {pad} {word} end");
                let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
                let mut view = ViewState::from_bytes(name, doc.as_bytes());
                view.toggle_markdown(11);
                app.modal = Modal::View(view);
                screen(&mut app);
                if let Modal::View(v) = &mut app.modal {
                    v.set_query(&word);
                    assert_eq!(v.hits.len(), 3);
                }
                let state = |app: &App| match &app.modal {
                    Modal::View(v) => (v.cur, v.hits.len()),
                    _ => panic!("뷰어가 열려 있어야 한다"),
                };
                let head: String = word.chars().take(38).collect();
                for want in [1, 2, 0, 1] {
                    app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
                    let text = screen(&mut app);
                    let fits = unicode_width::UnicodeWidthStr::width(word.as_str()) <= 77;
                    let need = if fits { &word } else { &head };
                    assert!(
                        text.contains(need.as_str()),
                        "{name} {unit}x{count}\n{text}"
                    );
                    assert_eq!(state(&app).0, want);
                    assert!(text.contains(&format!("{} of 3", want + 1)), "{text}");
                    app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
                    screen(&mut app);
                    // 화면 줄보다 긴 낱말은 정리 화면에서 나뉘어 결과가 없을 수 있다.
                    let kept = state(&app).1 == 3;
                    if kept {
                        assert_eq!(state(&app).0, want, "{name} {unit}x{count}");
                    }
                    assert!(kept || count >= 78);
                    app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
                    screen(&mut app);
                    if !kept {
                        // 이어서 다음 결과를 보도록 번호만 되돌린다.
                        if let Modal::View(v) = &mut app.modal {
                            v.cur = want;
                        }
                    }
                    assert_eq!(state(&app).0, want, "{name} {unit}x{count}");
                }
            }
        }
    }

    /// 맨 아랫줄에 그려진 결과도 보이는 결과로 본다. 2026-12-22
    #[test]
    fn a_match_on_the_last_drawn_row_is_kept() {
        let doc: String = (0..40).map(|n| format!("- foo{n:02}\n")).collect();
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        app.modal = Modal::View(ViewState::from_bytes("a.md", doc.as_bytes()));
        screen(&mut app);
        for row in 0..12 {
            if let Modal::View(v) = &mut app.modal {
                v.set_query("foo");
                v.cur = row;
            }
            assert!(screen(&mut app).contains(&format!("foo{row:02}")));
            for _ in 0..2 {
                app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
                assert!(screen(&mut app).contains(&format!("foo{row:02}")));
                let Modal::View(v) = &app.modal else {
                    panic!("뷰어가 열려 있어야 한다");
                };
                assert_eq!(v.cur, row);
            }
            if let Modal::View(v) = &mut app.modal {
                v.goto(false, 11);
            }
        }
    }
}

#[cfg(test)]
mod viewer_wheel_tests {
    use crate::app::{App, Modal};
    use crate::config::Config;
    use crate::viewer::ViewState;
    use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// 100줄짜리 뷰어 상태를 만든다. 2026-12-22
    fn long_view() -> ViewState {
        ViewState::from_bytes("a.txt", "line\n".repeat(100).as_bytes())
    }

    /// 화면을 한 번 그려 뷰어 자리와 높이를 기록한다. 2026-12-22
    fn draw(app: &mut App) {
        let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
        terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
    }

    /// 그 칸에서 휠을 한 칸 움직인다. 2026-12-22
    fn wheel(app: &mut App, kind: MouseEventKind, column: u16) {
        app.handle_mouse(MouseEvent {
            kind,
            column,
            row: 10,
            modifiers: KeyModifiers::NONE,
        });
    }

    /// 전체 화면 뷰어는 휠로 오르내리고 처음과 끝에서 멈춘다. 2026-12-22
    #[test]
    fn wheel_scrolls_the_full_screen_viewer() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        app.modal = Modal::View(long_view());
        draw(&mut app);
        let top = |app: &App| match &app.modal {
            Modal::View(v) => v.top,
            _ => panic!("뷰어가 열려 있어야 한다"),
        };
        wheel(&mut app, MouseEventKind::ScrollUp, 5);
        assert_eq!(top(&app), 0);
        wheel(&mut app, MouseEventKind::ScrollDown, 5);
        wheel(&mut app, MouseEventKind::ScrollDown, 5);
        assert_eq!(top(&app), 6);
        wheel(&mut app, MouseEventKind::ScrollUp, 5);
        assert_eq!(top(&app), 3);
        for _ in 0..100 {
            wheel(&mut app, MouseEventKind::ScrollDown, 5);
        }
        assert_eq!(top(&app), 100 - app.hits.list_height as usize);
    }

    /// 좌우 창 뷰어는 포커스가 아니라 마우스가 있는 쪽만 움직인다. 2026-12-22
    #[test]
    fn wheel_scrolls_the_viewer_under_the_pointer() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        let mut st =
            crate::remote_ui::RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
        st.view = Some(long_view());
        app.net = Some(st);
        app.net_focus = false;
        app.local_view = Some(long_view());
        draw(&mut app);
        let tops = |app: &App| {
            (
                app.local_view.as_ref().unwrap().top,
                app.net.as_ref().unwrap().view.as_ref().unwrap().top,
            )
        };
        wheel(&mut app, MouseEventKind::ScrollDown, 150);
        assert_eq!(tops(&app), (0, 3));
        assert!(!app.net_focus, "휠은 포커스를 옮기지 않는다");
        wheel(&mut app, MouseEventKind::ScrollDown, 5);
        assert_eq!(tops(&app), (3, 3));
        // 서버 뷰어를 닫으면 그 자리의 휠은 가려진 로컬 목록도, 로컬 뷰어도 움직이지 않는다.
        app.net.as_mut().unwrap().view = None;
        draw(&mut app);
        let sel = app.sel;
        wheel(&mut app, MouseEventKind::ScrollDown, 150);
        assert_eq!(app.local_view.as_ref().unwrap().top, 3);
        assert_eq!(app.sel, sel);
    }
}

#[cfg(test)]
mod c26_ui_tests {
    use crate::app::{App, Modal};
    use crate::config::Config;
    use crate::diff::DiffState;
    use crate::ssh::compare::{CompareResult, CompareRow, CompareState as CS, TreeEntry};
    use crate::ssh::sftp::RemoteEntry;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn draw_to_rows(app: &mut App, w: u16, h: u16) -> Vec<String> {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
        let buf = terminal.backend().buffer();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect()
    }

    /// 메뉴 → 기간 고르기 → 결과 → Enter 로 보기 → Esc 로 결과 → Esc 로 바깥. 찾는 폴더는
    /// 커서가 파일이면 현재 폴더, 폴더면 그 폴더, 표시한 폴더가 있으면 그 폴더들이다. (27-01-01)
    #[test]
    fn find_modified_lists_views_and_returns() {
        use crate::app::MenuAction;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("ndir_modui_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (rel, text) in [
            ("top.txt", "top!"),
            ("aa/in.txt", "inside"),
            ("bb/x.txt", "x"),
        ] {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let old = std::fs::File::options();
        let old = old.clone().write(true).open(dir.join("bb/x.txt")).unwrap();
        let days = std::time::Duration::from_secs(10 * 86400);
        old.set_modified(std::time::SystemTime::now() - days)
            .unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let key = |app: &mut App, code| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        let select = |app: &mut App, name: &str| {
            let found = app.view.iter().position(|i| app.all[*i].name == name);
            app.sel = found.unwrap();
        };
        // 창을 열고 아래로 `down` 번 내려 찾은 뒤, 끝날 때까지 그린다.
        let find = |app: &mut App, down: usize| -> String {
            // 메뉴와 Alt-M 은 같은 창을 연다.
            if down == 0 {
                app.execute_menu_action(MenuAction::FindModified);
            } else {
                app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT));
            }
            let ask = draw_to_rows(app, 100, 20).join("\n");
            for want in [
                "Today",
                "Last 1 week",
                "Last 2 weeks",
                "Last 1 month",
                "Last 2 months",
            ] {
                assert!(ask.contains(want), "{ask}");
            }
            for _ in 0..down {
                key(app, KeyCode::Down);
            }
            key(app, KeyCode::Enter);
            let start = std::time::Instant::now();
            loop {
                let text = draw_to_rows(app, 100, 20).join("\n");
                if !app.find_running() {
                    return text;
                }
                assert!(start.elapsed().as_secs() < 10, "{text}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let files = |app: &App| -> Vec<String> {
            let Modal::ModifiedResults(st) = &app.modal else {
                panic!("결과 창이어야 한다");
            };
            st.files
                .iter()
                .map(|f| f.name.to_string_lossy().to_string())
                .collect()
        };

        // 커서가 파일 위 → 현재 폴더 아래 전부. 오늘은 둘, 2주일은 셋.
        select(&mut app, "top.txt");
        let text = find(&mut app, 2);
        assert_eq!(files(&app), ["top.txt", "in.txt", "x.txt"]);
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.modal, Modal::None), "{text}");
        let text = find(&mut app, 0);
        assert_eq!(files(&app), ["top.txt", "in.txt"]);
        for want in [
            "Size", "Modified", "Created", "aa/  (1)", "  in.txt", " 6 20",
        ] {
            let want = want.replace('/', std::path::MAIN_SEPARATOR_STR);
            assert!(text.contains(&want), "{want}:\n{text}");
        }

        // 두 번째 파일을 보고 Esc — 같은 자리로 돌아온다. 뷰어의 검색창을 거쳐도 같다.
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        assert!(matches!(&app.modal, Modal::View(v) if v.lines[0] == "inside"));
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Esc);
        assert!(matches!(&app.modal, Modal::ModifiedResults(st) if st.sel == 1));
        // 지워진 파일은 안내를 닫으면 목록으로 돌아온다.
        std::fs::remove_file(dir.join("aa/in.txt")).unwrap();
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.modal, Modal::Message(_)));
        key(&mut app, KeyCode::Esc);
        assert_eq!(files(&app).len(), 2);
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.modal, Modal::None));

        // 커서가 폴더 위 → 그 폴더만. 표시한 폴더가 있으면 그것이 먼저다.
        select(&mut app, "bb");
        find(&mut app, 2);
        assert_eq!(files(&app), ["x.txt"]);
        key(&mut app, KeyCode::Esc);
        std::fs::write(dir.join("aa/two.txt"), "2").unwrap();
        app.marked.insert(dir.join("aa"));
        find(&mut app, 2);
        assert_eq!(files(&app), ["two.txt"]);
        key(&mut app, KeyCode::Esc);

        // 숨김 폴더를 표시한 뒤 숨겨도 찾는다 — 그것만이든, 다른 폴더와 함께든.
        std::fs::create_dir_all(dir.join(".conf")).unwrap();
        std::fs::write(dir.join(".conf/h.txt"), "h").unwrap();
        app.cfg.show_hidden = true;
        app.refresh();
        app.marked.insert(dir.join(".conf"));
        app.toggle_hidden();
        assert!(!app.all.iter().any(|e| e.name == ".conf"));
        find(&mut app, 2);
        assert_eq!(files(&app), ["h.txt", "two.txt"]);
        key(&mut app, KeyCode::Esc);
        app.marked.remove(&dir.join("aa"));
        find(&mut app, 2);
        assert_eq!(files(&app), ["h.txt"]);
        key(&mut app, KeyCode::Esc);

        // UTF-8 이 아닌 이름 — 비슷하게 보이는 다른 파일이 아니라 그 파일을 연다.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            let raw = std::ffi::OsStr::from_bytes(b"r-\xff.txt");
            std::fs::write(dir.join(".conf").join(raw), "raw name").unwrap();
            std::fs::write(dir.join(".conf/r-\u{fffd}.txt"), "other").unwrap();
            find(&mut app, 2);
            let Modal::ModifiedResults(st) = &mut app.modal else {
                panic!("결과 창이어야 한다");
            };
            st.sel = st.files.iter().position(|f| f.name == raw).unwrap();
            key(&mut app, KeyCode::Enter);
            assert!(matches!(&app.modal, Modal::View(v) if v.lines[0] == "raw name"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Alt-M 의 git check — 바뀐 파일 목록, 커밋과 나란히 비교, 목록으로 돌아오기. (27-01-01)
    #[test]
    fn git_check_lists_changes_and_compares_with_the_last_commit() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("ndir_gitcheck_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |rel: &str, text: &[u8]| std::fs::write(dir.join(rel), text).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let key = |app: &mut App, code| app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        let alt_m = |app: &mut App| {
            app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT));
            draw_to_rows(app, 120, 20).join("\n")
        };
        let wait = |app: &mut App| -> String {
            let start = std::time::Instant::now();
            loop {
                let text = draw_to_rows(app, 120, 20).join("\n");
                if !app.find_running() {
                    return text;
                }
                assert!(start.elapsed().as_secs() < 10, "{text}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };

        // 저장소가 아니면 켤 수 없고 까닭이 보인다.
        let text = alt_m(&mut app);
        assert!(text.contains("[-] git check: "), "{text}");
        key(&mut app, KeyCode::Char('g'));
        assert!(matches!(&app.modal, Modal::ModifiedAsk(st) if !st.git));
        key(&mut app, KeyCode::Esc);
        if !crate::git::test_git(&dir, &["init", "-q"]) {
            return;
        }
        write("a.txt", b"one\ntwo\n");
        write("gone.txt", b"bye\n");
        write("bin.dat", b"a\0b");
        write("same.txt", b"same\n");
        crate::git::test_git(&dir, &["add", "-A"]);
        crate::git::test_git(&dir, &["commit", "-q", "-m", "first"]);
        write("a.txt", b"one\nTWO\n");
        write("bin.dat", b"a\0c");
        write("new.txt", b"new\n");
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        app.refresh();

        // 껐다 켤 수 있다. 켜고 찾으면 바뀐 것만 나온다.
        let text = alt_m(&mut app);
        assert!(text.contains("[ ] G: git check"), "{text}");
        for _ in 0..3 {
            key(&mut app, KeyCode::Char('g'));
        }
        let text = draw_to_rows(&mut app, 120, 20).join("\n");
        assert!(text.contains("[x] G: git check"), "{text}");
        key(&mut app, KeyCode::Enter);
        let text = wait(&mut app);
        for want in ["  M a.txt", "  M bin.dat", "  ? new.txt", "  D gone.txt"] {
            assert!(text.contains(want), "{want}:\n{text}");
        }
        assert!(
            !text.contains("same.txt") && text.contains("4 found"),
            "{text}"
        );

        let open = |app: &mut App, name: &str| {
            let Modal::ModifiedResults(st) = &mut app.modal else {
                panic!("결과 창이어야 한다");
            };
            st.sel = st.files.iter().position(|f| f.name == name).unwrap();
            key(app, KeyCode::Enter);
            draw_to_rows(app, 120, 20).join("\n")
        };
        // 왼쪽은 지금 파일, 오른쪽은 커밋. 맨 위에 언제 것인지 보인다. 커밋 쪽은 고칠 수 없다.
        let text = open(&mut app, "a.txt");
        let today = chrono::Local::now().format("%Y-%m-");
        for want in [
            "a.txt ↔ last commit: a.txt",
            &format!("Local  modified {today}"),
            &format!("Last commit  {today}"),
            "  first",
            "1 difference",
        ] {
            assert!(text.contains(want), "{want}:\n{text}");
        }
        let row = text.lines().find(|l| l.contains("TWO")).unwrap();
        assert!(row.find("TWO") < row.find("two"), "{row}");
        key(&mut app, KeyCode::F(3));
        key(&mut app, KeyCode::Right);
        assert!(matches!(&app.modal, Modal::FileDiff(st) if !st.changed()));
        // 화살표 누르는 자리는 그 줄의 `←` 글자와 같다.
        let [(rect, hit)] = app.hits.copy_arrows[..] else {
            panic!("화살표는 하나여야 한다");
        };
        assert!(!hit.to_right);
        let line = text.lines().nth(rect.y as usize).unwrap();
        assert!(line.contains("TWO") && line.contains('←'), "{line}");
        key(&mut app, KeyCode::Esc);
        assert!(matches!(&app.modal, Modal::ModifiedResults(st) if st.files.len() == 4));
        assert!(app.modified_back.is_none());

        // 새 파일과 지운 파일은 한쪽이 비어 있다. 마우스 오른쪽으로 닫아도 목록이다.
        let text = open(&mut app, "new.txt");
        assert!(text.contains("↔ last commit: (missing)"), "{text}");
        app.handle_mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Right),
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, Modal::ModifiedResults(_)));
        let text = open(&mut app, "gone.txt");
        assert!(
            text.contains("(missing) ↔") && text.contains("bye"),
            "{text}"
        );
        assert!(text.contains("Local  deleted"), "{text}");
        key(&mut app, KeyCode::Left);
        assert!(matches!(&app.modal, Modal::FileDiff(st) if !st.changed()));
        key(&mut app, KeyCode::Esc);
        // 바이너리는 안내만 하고 목록으로 돌아온다.
        let text = open(&mut app, "bin.dat");
        assert!(text.contains("Binary file differs"), "{text}");
        key(&mut app, KeyCode::Esc);

        // 커밋의 줄로 되돌려 저장하면 목록에서 빠진다.
        open(&mut app, "a.txt");
        key(&mut app, KeyCode::F(3));
        let Modal::FileDiff(st) = &mut app.modal else {
            panic!("비교 화면이어야 한다");
        };
        st.sel = st.diff.hunks[0];
        key(&mut app, KeyCode::Left);
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.modal, Modal::Confirm(_)));
        key(&mut app, KeyCode::Char('y'));
        let text = wait(&mut app);
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"one\ntwo\n");
        assert!(
            text.contains("3 found") && !text.contains("a.txt"),
            "{text}"
        );
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.modal, Modal::None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 네트워크 창이 열리면 포커스가 있는 쪽의 커서만 빨갛고, 다른 쪽은 어둡다. (27-01-01)
    #[test]
    fn only_the_focused_pane_has_a_red_cursor() {
        use ratatui::style::Color;
        let dir = std::env::temp_dir().join(format!("ndir_focus_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let bars = |app: &mut App| -> Vec<Color> {
            let mut terminal = Terminal::new(TestBackend::new(160, 20)).unwrap();
            terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
            let buf = terminal.backend().buffer().clone();
            let list = app.hits.list;
            let bar = |xs: std::ops::Range<u16>| {
                let cells =
                    (list.y..list.y + list.height).flat_map(|y| xs.clone().map(move |x| (x, y)));
                let mut bg = cells.map(|at| buf[at].bg);
                bg.find(|c| [Color::Red, super::BLUR_CURSOR_BG, super::PICK_CURSOR_BG].contains(c))
            };
            let split = list.x + list.width;
            [bar(list.x..split), bar(split..160)]
                .into_iter()
                .flatten()
                .collect()
        };
        app.net_focus = true;
        assert_eq!(bars(&mut app), [Color::Red], "네트워크 창이 없으면 늘 빨강");
        app.net = Some(net_pane());
        assert_eq!(bars(&mut app), [super::BLUR_CURSOR_BG, Color::Red]);
        // 서버 창에서는 찾을 수 없다고 알린다.
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT));
        assert!(matches!(app.modal, Modal::None));
        let status = &app.net.as_ref().unwrap().status;
        assert!(status.contains("Find modified files"), "{status}");
        app.net_focus = false;
        assert_eq!(bars(&mut app), [Color::Red, super::BLUR_CURSOR_BG]);
        // 짝 고르기 — 원본은 포커스가 없어도 빨강, 고르는 쪽은 노랑.
        for from_local in [true, false] {
            app.net_focus = from_local;
            app.compare_pick = Some(crate::remote_ui::ComparePick {
                want_dir: false,
                source_name: "a.txt".to_string(),
                source_path: "/a.txt".to_string(),
                from_local,
            });
            let mut want = [Color::Red, super::PICK_CURSOR_BG];
            if !from_local {
                want.reverse();
            }
            assert_eq!(bars(&mut app), want, "from_local {from_local}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn net_pane() -> crate::remote_ui::RemotePaneState {
        let mut st = crate::remote_ui::RemotePaneState::new(
            "nas",
            "/home/kyle",
            "/home/kyle",
            &["/".to_string()],
        );
        st.pending = Some((0, "/home/kyle".to_string()));
        st.apply_list(
            0,
            "/home/kyle",
            Ok(vec![
                RemoteEntry {
                    name: "docs".into(),
                    is_dir: true,
                    is_symlink: false,
                    size: 0,
                    mtime: Some(1_700_000_000),
                },
                RemoteEntry {
                    name: "report.txt".into(),
                    is_dir: false,
                    is_symlink: false,
                    size: 2048,
                    mtime: Some(1_700_000_000),
                },
            ]),
        );
        st.status.clear();
        st
    }

    /// 하단 바에 `Alt-P Compare`(맥은 `C-P Compare`) 가 항상 보인다 — 네트워크 창이 닫혀
    /// 있을 때도(로컬 비교), 열려 있을 때도(창 사이 비교) 같은 자리에 있다.
    #[test]
    fn action_bar_always_shows_alt_p_compare() {
        #[cfg(target_os = "macos")]
        let hint = "C-P Compare";
        #[cfg(not(target_os = "macos"))]
        let hint = "Alt-P Compare";
        let dir = std::env::temp_dir().join(format!("ndir_bar_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        // 네트워크 창이 없어도 하단 바에 보인다.
        let rows = draw_to_rows(&mut app, 190, 30);
        let bottom = rows.last().cloned().unwrap_or_default();
        assert!(bottom.contains(hint), "하단 바(창 닫힘): {bottom}");
        // 창이 열려 있어도 같은 자리에 보인다.
        app.net = Some(net_pane());
        app.net_focus = true;
        let rows = draw_to_rows(&mut app, 190, 30);
        let bottom = rows.last().cloned().unwrap_or_default();
        assert!(bottom.contains(hint), "하단 바(창 열림): {bottom}");
        // 80열처럼 좁은 화면에서도 보인다.
        let rows = draw_to_rows(&mut app, 80, 24);
        let bottom = rows.last().cloned().unwrap_or_default();
        assert!(bottom.contains(hint), "80열 하단 바: {bottom}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 원격 창에서 커서를 옮기면 제목줄(창의 윗줄)에 선택한 파일 이름이 보인다.
    #[test]
    fn net_pane_title_shows_the_cursor_file_name() {
        let dir = std::env::temp_dir().join(format!("ndir_nettitle_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let mut st = net_pane();
        st.sel = 2; // ..(0), docs(1), report.txt(2)
        app.net = Some(st);
        app.net_focus = true;
        let rows = draw_to_rows(&mut app, 160, 30);
        let text = rows.join("\n");
        assert!(
            text.contains("report.txt") && text.contains("Network nas — /home/kyle"),
            "제목줄에 커서 파일 이름: {text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 파일 비교 화면 — 좌우로 나눠 두 파일 내용을 보여 주고 다른 줄을 강조한다.
    #[test]
    fn file_diff_draws_both_sides_side_by_side() {
        let dir = std::env::temp_dir().join(format!("ndir_drawdiff_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        app.modal = Modal::FileDiff(DiffState::new(
            "a.txt",
            "b.txt",
            b"alpha\nbeta\ngamma\n",
            b"alpha\nBETA\ngamma\n",
        ));
        let rows = draw_to_rows(&mut app, 120, 30);
        let text = rows.join("\n");
        assert!(text.contains("Compare a.txt ↔ b.txt"), "제목: {text}");
        assert!(text.contains("alpha"), "같은 줄: {text}");
        assert!(
            text.contains("beta") && text.contains("BETA"),
            "양쪽 내용: {text}"
        );
        // 같은 행에 왼쪽(beta)과 오른쪽(BETA)이 함께 있다.
        assert!(
            rows.iter()
                .any(|r| r.contains("beta") && r.contains("BETA")),
            "좌우 분할: {rows:?}"
        );
        assert!(
            text.contains("F3 next") && text.contains("F4 prev"),
            "키 안내: {text}"
        );
        assert!(text.contains("1 difference"), "차이 수: {text}");
        // 다른 줄(beta/BETA)은 배경이 강조되어 있다.
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let y = rows
            .iter()
            .position(|r| r.contains("BETA"))
            .expect("BETA 줄") as u16;
        let x = rows[y as usize].find("BETA").unwrap() as u16;
        let cell = &buf[(x, y)];
        assert_ne!(
            cell.bg,
            ratatui::style::Color::Reset,
            "다른 줄은 배경으로 강조된다: {:?}",
            cell.bg
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 파일 고르기 창 — 원본 파일이 왼쪽 절반에 있으면 **오른쪽**에, 오른쪽 절반에 있으면
    /// **왼쪽**에 열리고, 세로로는 화면 끝까지 크게 쓴다(작은 팝업이 아니다).
    #[test]
    fn file_pick_window_opens_on_the_opposite_side_and_is_tall() {
        let dir = std::env::temp_dir().join(format!("ndir_pickpos_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 한 열(26행)을 넘기도록 파일을 넉넉히 만든다 — 2열일 때 오른쪽 열에 고를 항목이 있다.
        for i in 0..40 {
            std::fs::write(dir.join(format!("f{i:02}.txt")), b"x").unwrap();
        }
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.cfg.columns = 2;
        app.refresh();
        let make = |on_right: bool| crate::app::LocalFilePickState {
            source_name: "f05.txt".to_string(),
            source_path: dir.join("f05.txt"),
            items: vec![
                ("b.txt".to_string(), dir.join("b.txt"), 1),
                ("c.txt".to_string(), dir.join("c.txt"), 2048),
            ],
            folder: dir.clone(),
            sel: 0,
            show_hidden: false,
            on_right,
            page: 10,
            last_jump: None,
        };

        // 원본 칸이 왼쪽 열(0열) → 창은 오른쪽 절반에. 목록 칸(원본)과 가로로 겹치지 않는다.
        app.sel = 0; // 첫 열
        app.modal = Modal::LocalFilePick(make(true));
        let rows = draw_to_rows(&mut app, 120, 30);
        let cell = super::source_cell_rect(&app).expect("원본 칸");
        assert!(cell.x + cell.width <= 60, "원본은 왼쪽 절반: {cell:?}");
        let title_row = rows
            .iter()
            .position(|r| r.contains("Compare f05.txt with"))
            .expect("제목 줄");
        let col = rows[title_row].find("Compare f05.txt with").unwrap();
        assert!(col >= 60, "오른쪽 절반에서 시작해야 한다: col={col}");
        assert!(
            col as u16 >= cell.x + cell.width,
            "원본 칸(x={}..{})을 덮지 않는다: 창 x={col}",
            cell.x,
            cell.x + cell.width
        );
        assert!(title_row <= 3, "위쪽에서 시작(세로로 큼): y={title_row}");
        let footer_row = rows
            .iter()
            .position(|r| r.contains("Esc cancel"))
            .expect("안내 줄");
        assert!(
            footer_row >= rows.len() - 4,
            "아래쪽까지 크게 쓴다: y={footer_row} / {}",
            rows.len()
        );
        let text = rows.join("\n");
        assert!(
            text.contains("b.txt") && text.contains("2.0K"),
            "파일과 크기: {text}"
        );

        // 원본 칸이 오른쪽 열(1열) → 창은 왼쪽 절반에, 원본 칸을 덮지 않는다.
        app.sel = app.rows().max(1); // 두 번째 열의 첫 행
        app.modal = Modal::LocalFilePick(make(false));
        let rows = draw_to_rows(&mut app, 120, 30);
        let cell = super::source_cell_rect(&app).expect("원본 칸");
        assert!(cell.x >= 60, "원본은 오른쪽 절반: {cell:?}");
        let title_row = rows
            .iter()
            .position(|r| r.contains("Compare f05.txt with"))
            .expect("제목 줄");
        let col = rows[title_row].find("Compare f05.txt with").unwrap();
        assert!(col < 60, "왼쪽 절반에서 시작해야 한다: col={col}");
        let picker = super::pick_popup_rect(
            &app,
            ratatui::layout::Rect::new(0, 0, 120, 30),
            &make(false),
        );
        assert!(
            picker.x + picker.width <= cell.x,
            "원본 칸(x={})을 덮지 않는다: 창 {:?}",
            cell.x,
            picker
        );

        // 좁은 화면(60열, 2열)에서도: 원본 칸과 창이 겹치지 않고, 파일 이름·크기가 다 보인다.
        for width in [60u16, 80] {
            for sel_col in [0usize, 1] {
                app.sel = sel_col * app.rows().max(1);
                app.modal = Modal::LocalFilePick(make(sel_col == 0));
                let rows = draw_to_rows(&mut app, width, 20);
                let cell = super::source_cell_rect(&app).expect("원본 칸");
                let picker = super::pick_popup_rect(
                    &app,
                    ratatui::layout::Rect::new(0, 0, width, 20),
                    &make(sel_col == 0),
                );
                let overlap = picker.x < cell.x + cell.width && cell.x < picker.x + picker.width;
                assert!(
                    !overlap,
                    "{width}열 열{sel_col}: 창 {picker:?} 이 원본 칸 {cell:?} 을 가린다"
                );
                assert!(
                    picker.x + picker.width <= width,
                    "{width}열: 창이 화면을 넘는다 {picker:?}"
                );
                let text = rows.join("\n");
                assert!(
                    text.contains("b.txt") && text.contains("2.0K"),
                    "{width}열 열{sel_col}: 파일 이름·크기: {text}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 계산 한도 경고는 80열에서도 잘리지 않고 제 줄에 보이며, 불확정 행은 일반 변경의
    /// 주황·빨강이 아니라 회색(현재 묶음은 밝은 회색)으로 칠해진다.
    #[test]
    fn limited_diff_shows_its_warning_and_uncertain_colors_at_80_columns() {
        use crate::diff::{DiffRow, FileDiff, RowKind};
        let dir = std::env::temp_dir().join(format!("ndir_limdraw_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let row = |kind: RowKind, l: (&str, &str), r: (&str, &str)| DiffRow {
            left: Some((0, l.1.to_string())),
            right: Some((0, r.1.to_string())),
            kind,
        };
        let diff = FileDiff {
            cr_only: false,
            rows: vec![
                row(RowKind::Same, ("a", "same"), ("a", "same")),
                row(RowKind::Uncertain, ("a", "alpha-one"), ("a", "alpha-two")),
                row(RowKind::Same, ("a", "again"), ("a", "again")),
                row(RowKind::Uncertain, ("a", "beta-one"), ("a", "beta-two")),
                row(RowKind::Same, ("a", "tail"), ("a", "tail")),
            ],
            hunks: vec![1, 3],
            limited: true,
        };
        let mut st = DiffState::new("a", "b", b"", b"");
        st.diff = diff;
        app.modal = Modal::FileDiff(st);
        let rows = draw_to_rows(&mut app, 80, 24);
        let text = rows.join("\n");
        assert!(
            text.contains("comparison limited"),
            "80열에서도 경고가 보인다: {text}"
        );
        assert!(text.contains('?'), "불확정 행 표시 ?: {text}");
        // 불확정 행의 색 — 현재 묶음(첫 번째)은 밝은 회색, 나머지는 회색, 일반 변경 주황이 아니다.
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let bg_of = |needle: &str| -> ratatui::style::Color {
            let y = rows
                .iter()
                .position(|r| r.contains(needle))
                .unwrap_or_else(|| panic!("{needle} 줄이 없다: {rows:?}"))
                as u16;
            let x = rows[y as usize].find(needle).unwrap() as u16;
            buf[(x, y)].bg
        };
        let cur = bg_of("alpha-one");
        let other = bg_of("beta-one");
        assert_eq!(cur, ratatui::style::Color::Indexed(246), "현재 묶음 불확정");
        assert_eq!(other, ratatui::style::Color::Indexed(238), "불확정 회색");
        assert_ne!(
            cur,
            ratatui::style::Color::Indexed(94),
            "일반 변경 주황이 아니다"
        );
        assert_ne!(
            other,
            ratatui::style::Color::Indexed(52),
            "일반 변경 빨강이 아니다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 폴더 비교에서 F3 은 다음 차이 줄로, F4 는 이전 차이 줄로 옮긴다(같은 항목은 건너뜀).
    #[test]
    fn folder_compare_f3_f4_jump_between_changed_rows() {
        let dir = std::env::temp_dir().join(format!("ndir_cmpjump_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let entry = |rel: &str| TreeEntry {
            rel: rel.to_string(),
            size: 1,
            mtime: Some(100),
            is_dir: false,
        };
        let row = |rel: &str, state: CS, l: bool, r: bool| CompareRow {
            rel: rel.to_string(),
            state,
            local: l.then(|| entry(rel)),
            remote: r.then(|| entry(rel)),
        };
        // 이름 순으로 늘어놓아 보이는 줄 순서(폴더 먼저·이름 순)와 같게 한다.
        let result = CompareResult {
            rows: vec![
                row("a_same", CS::Same, true, true),
                row("b_newer", CS::LocalNewer, true, true),
                row("c_same", CS::Same, true, true),
                row("d_added", CS::LocalOnly, true, false),
                row("e_same", CS::Same, true, true),
                row("f_remote_only", CS::RemoteOnly, false, true),
                row("g_same", CS::Same, true, true),
            ],
            ..Default::default()
        };
        app.modal = Modal::Compare(crate::remote_ui::CompareState::new(result, "Compare a ↔ b"));
        let key =
            |code| crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        let sel = |app: &App| match &app.modal {
            Modal::Compare(st) => st.sel,
            _ => panic!("비교 창"),
        };
        app.handle_key(key(crossterm::event::KeyCode::F(3)));
        assert_eq!(
            sel(&app),
            3,
            "F3 → 첫 실제 차이(같은 줄·시각만 다른 b_newer 는 건너뛴다)"
        );
        app.handle_key(key(crossterm::event::KeyCode::F(3)));
        assert_eq!(sel(&app), 5, "원격만 있는 줄도 차이다");
        app.handle_key(key(crossterm::event::KeyCode::F(3)));
        assert_eq!(sel(&app), 5, "끝에서는 그대로");
        app.handle_key(key(crossterm::event::KeyCode::F(4)));
        assert_eq!(sel(&app), 3, "F4 → 이전 차이");
        app.handle_key(key(crossterm::event::KeyCode::F(4)));
        assert_eq!(sel(&app), 3, "처음 차이에서는 그대로");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 폴더 비교 — 로컬(왼쪽)·원격(오른쪽)을 좌우로 나눠 한 줄에 놓고, 날짜가 더 나중인 쪽은
    /// 붉게, 한쪽에만 새로 생긴 항목은 푸르게, 같은 항목은 회색으로 보여 준다.
    #[test]
    fn folder_compare_draws_two_panes_with_red_newer_and_blue_added() {
        use ratatui::style::Color as C;
        let dir = std::env::temp_dir().join(format!("ndir_drawcmp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let entry = |rel: &str, size: u64, mtime: u64| TreeEntry {
            rel: rel.to_string(),
            size,
            mtime: Some(mtime),
            is_dir: false,
        };
        let mut result = CompareResult::default();
        result.rows.push(CompareRow {
            rel: "local_newer.txt".to_string(),
            state: CS::LocalNewer,
            local: Some(entry("local_newer.txt", 10, 200)),
            remote: Some(entry("local_newer.txt", 10, 100)),
        });
        result.changed += 1;
        result.rows.push(CompareRow {
            rel: "remote_newer.txt".to_string(),
            state: CS::RemoteNewer,
            local: Some(entry("remote_newer.txt", 10, 100)),
            remote: Some(entry("remote_newer.txt", 10, 200)),
        });
        result.changed += 1;
        result.rows.push(CompareRow {
            rel: "size_diff.txt".to_string(),
            state: CS::Differs,
            local: Some(entry("size_diff.txt", 10, 100)),
            remote: Some(entry("size_diff.txt", 20, 300)),
        });
        result.changed += 1;
        result.rows.push(CompareRow {
            rel: "added_local.txt".to_string(),
            state: CS::LocalOnly,
            local: Some(entry("added_local.txt", 5, 100)),
            remote: None,
        });
        result.changed += 1;
        result.rows.push(CompareRow {
            rel: "added_remote.txt".to_string(),
            state: CS::RemoteOnly,
            local: None,
            remote: Some(entry("added_remote.txt", 5, 100)),
        });
        result.remote_only += 1;
        result.rows.push(CompareRow {
            rel: "same.txt".to_string(),
            state: CS::Same,
            local: Some(entry("same.txt", 5, 100)),
            remote: Some(entry("same.txt", 5, 100)),
        });
        result.same += 1;
        result.rows.push(CompareRow {
            rel: "same2.txt".to_string(),
            state: CS::Same,
            local: Some(entry("same2.txt", 7, 100)),
            remote: Some(entry("same2.txt", 7, 100)),
        });
        result.same += 1;
        // 선택은 맨 아래 'same2.txt' 줄에 둔다 — 나머지 줄의 색을 그대로 볼 수 있게.
        let mut st = crate::remote_ui::CompareState::new(result, "Compare a ↔ b");
        // 선택은 'same2.txt' 줄에 둔다 — 나머지 줄의 색을 그대로 볼 수 있게(보이는 순서 기준).
        let visible = st.visible_rows();
        st.sel = visible
            .iter()
            .position(|v| st.result.rows[v.row].rel == "same2.txt")
            .expect("same2.txt 보임");
        app.modal = Modal::Compare(st);
        let rows = draw_to_rows(&mut app, 140, 30);
        let backend = TestBackend::new(140, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let text = rows.join("\n");
        // 머리줄에 LOCAL / REMOTE 와 열 이름이 보인다.
        assert!(
            text.contains("LOCAL") && text.contains("REMOTE"),
            "머리줄: {text}"
        );
        assert!(
            text.contains("SIZE") && text.contains("MODIFIED"),
            "열 이름: {text}"
        );
        // 한 줄에 로컬(왼쪽)과 원격(오른쪽) 이름이 함께 있다 — 좌우 분할.
        let find_row = |needle: &str| -> usize {
            rows.iter()
                .position(|r| r.contains(needle))
                .unwrap_or_else(|| panic!("{needle} 줄이 없다: {rows:?}"))
        };
        // 가운데 칸 화살표 — 로컬만 있는 줄은 `→`, 원격만 있는 줄은 `←`, 양쪽이면 둘 다,
        // 같은 줄에는 없다(→ 오른쪽으로 복사, ← 왼쪽으로 복사).
        let ay = find_row("added_local.txt");
        assert_eq!(
            rows[ay].matches('→').count(),
            1,
            "로컬만 있는 줄 →: {}",
            rows[ay]
        );
        assert_eq!(
            rows[ay].matches('←').count(),
            0,
            "로컬만 있는 줄에 ← 없음: {}",
            rows[ay]
        );
        let by = find_row("added_remote.txt");
        assert_eq!(
            rows[by].matches('←').count(),
            1,
            "원격만 있는 줄 ←: {}",
            rows[by]
        );
        assert_eq!(
            rows[by].matches('→').count(),
            0,
            "원격만 있는 줄에 → 없음: {}",
            rows[by]
        );
        // 수정 시각만 다른 줄(Newer)은 붉은색으로만 알리고 다른 파일로 치지 않는다 — 같은
        // 크기·같은 내용일 수 있으므로 가운데는 `=` 이고 화살표가 없다(실제로 다른 줄에만 화살표).
        let ly = find_row("local_newer.txt");
        assert_eq!(
            rows[ly].matches('→').count(),
            0,
            "시각만 다른 줄엔 → 없음: {}",
            rows[ly]
        );
        assert_eq!(
            rows[ly].matches('←').count(),
            0,
            "시각만 다른 줄엔 ← 없음: {}",
            rows[ly]
        );
        assert!(
            rows[ly].contains("│ │=│ │"),
            "시각만 다른 줄은 = 와 빈 화살표 칸: {}",
            rows[ly]
        );
        let ry = find_row("remote_newer.txt");
        assert!(
            rows[ry].contains("│ │=│ │"),
            "원격만 시각이 달라도 다른 파일이 아니다: {}",
            rows[ry]
        );
        let sy = find_row("same.txt");
        assert_eq!(
            rows[sy].matches('→').count(),
            0,
            "같은 줄에 → 없음: {}",
            rows[sy]
        );
        assert_eq!(
            rows[sy].matches('←').count(),
            0,
            "같은 줄에 ← 없음: {}",
            rows[sy]
        );
        // 그 줄에서 nth 번째 needle 이 있는 칸의 글자색(행은 모두 ASCII — 한 칸에 글자 하나).
        let color_of = |needle: &str, nth: usize| -> C {
            let y = find_row(needle);
            let chars: Vec<(u16, char)> = (0..140u16)
                .filter_map(|x| buf[(x, y as u16)].symbol().chars().next().map(|c| (x, c)))
                .collect();
            let hay: String = chars.iter().map(|(_, c)| *c).collect();
            let byte = hay
                .match_indices(needle)
                .nth(nth)
                .unwrap_or_else(|| panic!("{needle}#{nth} 없음: {hay}"))
                .0;
            let cidx = hay[..byte].chars().count();
            buf[(chars[cidx].0, y as u16)].fg
        };

        // 로컬만 새로움 — 왼쪽(로컬)이 붉고, 오른쪽(원격)은 흐린 회색. 표시는 왼쪽에 L.
        let ly = find_row("local_newer.txt");
        assert_eq!(
            color_of("local_newer.txt", 0),
            C::LightRed,
            "로컬이 새로우면 로컬 붉게"
        );
        assert_eq!(
            color_of("local_newer.txt", 1),
            C::DarkGray,
            "원격은 흐린 회색"
        );
        assert!(rows[ly].contains(" L "), "로컬 쪽 L 표시: {}", rows[ly]);
        assert!(!rows[ly].contains(" R "), "원격 쪽 R 는 없다: {}", rows[ly]);

        // 원격이 새로움 — 오른쪽(원격)이 붉고, 왼쪽은 회색. 표시는 오른쪽에 R.
        let ry = find_row("remote_newer.txt");
        assert_eq!(
            color_of("remote_newer.txt", 0),
            C::DarkGray,
            "로컬은 흐린 회색"
        );
        assert_eq!(
            color_of("remote_newer.txt", 1),
            C::LightRed,
            "원격이 새로우면 원격 붉게"
        );
        assert!(rows[ry].contains(" R "), "원격 쪽 R 표시: {}", rows[ry]);

        // 크기 다름 — 날짜가 더 나중인 원격이 붉고, 왼쪽은 회색. 양쪽에 ≠ 표시.
        let sy = find_row("size_diff.txt");
        assert_eq!(
            color_of("size_diff.txt", 0),
            C::DarkGray,
            "날짜가 이른 로컬은 회색"
        );
        assert_eq!(
            color_of("size_diff.txt", 1),
            C::LightRed,
            "날짜가 나중인 원격은 붉게"
        );
        // 양쪽 칸의 ≠ 표시 + 가운데 띠의 ≠(다름 표시) = 모두 3개.
        assert_eq!(
            rows[sy].matches('≠').count(),
            3,
            "양쪽 ≠ + 가운데 ≠: {}",
            rows[sy]
        );
        assert!(
            rows[sy].contains("│→│≠│←│"),
            "가운데 3칸(세로선 구분) 띠: {}",
            rows[sy]
        );
        // 같은 줄의 가운데 띠는 `=`, 화살표는 없다.
        let same_row = find_row("same.txt");
        assert!(
            rows[same_row].contains("│ │=│ │"),
            "같은 줄은 = 와 빈 화살표 칸: {}",
            rows[same_row]
        );

        // 새로 추가 — 로컬만(왼쪽) 푸르게, 원격만(오른쪽) 푸르게.
        let ay = find_row("added_local.txt");
        assert_eq!(
            color_of("added_local.txt", 0),
            C::LightBlue,
            "로컬에 새로 생긴 것은 푸르게"
        );
        assert!(rows[ay].contains(" + "), "왼쪽 + 표시: {}", rows[ay]);
        let by = find_row("added_remote.txt");
        assert_eq!(
            color_of("added_remote.txt", 0),
            C::LightBlue,
            "원격에 새로 생긴 것은 푸르게"
        );
        assert!(rows[by].contains(" - "), "오른쪽 - 표시: {}", rows[by]);

        // 같은 항목은 흐린 회색.
        assert_eq!(color_of("same.txt", 0), C::DarkGray, "같은 항목은 회색");
        assert_eq!(
            color_of("same.txt", 1),
            C::DarkGray,
            "같은 항목은 회색(양쪽)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// 폴더 비교 — 폴더는 기본(변경 없음) 어두운 빨강, 안에 바뀐 항목이 있으면 밝은 빨강,
    /// 한쪽에만 새로 생긴 폴더는 푸르게. 폴더는 화살표(▸)로 접힌 채 시작한다.
    #[test]
    fn folder_compare_colours_folders_dark_red_updated_red_added_blue() {
        use ratatui::style::Color as C;
        let dir = std::env::temp_dir().join(format!("ndir_dircol_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let dent = |rel: &str, is_dir: bool, size: u64, mtime: u64| TreeEntry {
            rel: rel.to_string(),
            size,
            mtime: Some(mtime),
            is_dir,
        };
        let result = CompareResult {
            rows: vec![
                // 변경 없는 폴더 + 같은 파일.
                CompareRow {
                    rel: "plain".to_string(),
                    state: CS::Same,
                    local: Some(dent("plain", true, 0, 100)),
                    remote: Some(dent("plain", true, 0, 100)),
                },
                CompareRow {
                    rel: "plain/same.txt".to_string(),
                    state: CS::Same,
                    local: Some(dent("plain/same.txt", false, 4, 100)),
                    remote: Some(dent("plain/same.txt", false, 4, 100)),
                },
                // 안에 바뀐 파일이 있는 폴더.
                CompareRow {
                    rel: "updated".to_string(),
                    state: CS::Same,
                    local: Some(dent("updated", true, 0, 100)),
                    remote: Some(dent("updated", true, 0, 100)),
                },
                CompareRow {
                    rel: "updated/b.txt".to_string(),
                    state: CS::Differs,
                    local: Some(dent("updated/b.txt", false, 8, 200)),
                    remote: Some(dent("updated/b.txt", false, 4, 100)),
                },
                // 안에 시각만 다른 파일이 있는 폴더 — 다른 파일로 치지 않으므로 어두운 빨강.
                CompareRow {
                    rel: "touched".to_string(),
                    state: CS::Same,
                    local: Some(dent("touched", true, 0, 100)),
                    remote: Some(dent("touched", true, 0, 100)),
                },
                CompareRow {
                    rel: "touched/t.txt".to_string(),
                    state: CS::LocalNewer,
                    local: Some(dent("touched/t.txt", false, 4, 200)),
                    remote: Some(dent("touched/t.txt", false, 4, 100)),
                },
                // 한쪽에만 새로 생긴 폴더 + 그 안 파일.
                CompareRow {
                    rel: "added_dir".to_string(),
                    state: CS::LocalOnly,
                    local: Some(dent("added_dir", true, 0, 100)),
                    remote: None,
                },
                CompareRow {
                    rel: "added_dir/c.txt".to_string(),
                    state: CS::LocalOnly,
                    local: Some(dent("added_dir/c.txt", false, 4, 100)),
                    remote: None,
                },
                // 선택을 둘 파일(맨 아래) — 폴더 색을 선택 강조 없이 볼 수 있게.
                CompareRow {
                    rel: "z.txt".to_string(),
                    state: CS::Same,
                    local: Some(dent("z.txt", false, 4, 100)),
                    remote: Some(dent("z.txt", false, 4, 100)),
                },
            ],
            changed: 2,
            same: 4,
            ..Default::default()
        };
        let mut st = crate::remote_ui::CompareState::new(result, "Compare dirs");
        let visible = st.visible_rows();
        st.sel = visible
            .iter()
            .position(|v| st.result.rows[v.row].rel == "z.txt")
            .expect("z.txt 보임");
        app.modal = Modal::Compare(st);
        let rows = draw_to_rows(&mut app, 140, 30);
        let backend = TestBackend::new(140, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let text = rows.join("\n");
        let color_of = |needle: &str, nth: usize| -> C {
            let y = rows
                .iter()
                .position(|r| r.contains(needle))
                .unwrap_or_else(|| panic!("{needle} 줄이 없다: {rows:?}"))
                as u16;
            let chars: Vec<(u16, char)> = (0..140u16)
                .filter_map(|x| buf[(x, y)].symbol().chars().next().map(|c| (x, c)))
                .collect();
            let hay: String = chars.iter().map(|(_, c)| *c).collect();
            let byte = hay
                .match_indices(needle)
                .nth(nth)
                .unwrap_or_else(|| panic!("{needle}#{nth} 없음: {hay}"))
                .0;
            let cidx = hay[..byte].chars().count();
            buf[(chars[cidx].0, y)].fg
        };
        // 기본은 접힘 — 자식(plain/same.txt 등)은 화면에 없다, 화살표 ▸ 가 붙는다.
        assert!(
            !text.contains("same.txt"),
            "접힌 기본 상태에서 자식이 보이면 안 된다: {text}"
        );
        assert!(text.contains("▸ plain"), "폴더 화살표 ▸: {text}");
        assert_eq!(color_of("plain", 0), C::Red, "변경 없는 폴더는 어두운 빨강");
        assert_eq!(
            color_of("updated", 0),
            C::LightRed,
            "바뀐 내용이 있는 폴더는 밝은 빨강"
        );
        assert_eq!(
            color_of("added_dir", 0),
            C::LightBlue,
            "새로 생긴 폴더는 푸르게"
        );
        assert_eq!(
            color_of("touched", 0),
            C::Red,
            "시각만 다른 파일이 있는 폴더는 바뀐 것이 아니다(어두운 빨강)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// 서버 비교 옵션 창과 로컬 비교 진행 창 — 좁은 화면에서도 옵션이 모두 보인다.
    #[test]
    fn compare_options_and_progress_windows_are_drawn() {
        use crate::ssh::compare::CompareOptions;
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        app.modal = Modal::CompareAsk(crate::remote_ui::CompareAsk {
            local_root: "/a".into(),
            remote_root: "/b".to_string(),
            names: None,
            opts: CompareOptions::preset(),
            sel: 0,
        });
        for (w, h) in [(120, 30), (60, 16)] {
            // 낮은 화면에서는 목록을 밀어야 보이는 줄이 있다 — 처음과 끝을 함께 본다.
            let mut text = String::new();
            for sel in [0, 13] {
                if let Modal::CompareAsk(st) = &mut app.modal {
                    st.sel = sel;
                }
                text += &draw_to_rows(&mut app, w, h).join("\n");
            }
            assert_eq!(text.contains("↓ more"), h == 16, "{text}");
            for want in [
                "[x] Skip log folders: log, logs",
                "[x] Skip temp folders: tmp, temp",
                "[x] Skip *.log files",
                "[x] Skip *.txt files",
                "[x] Skip Node folders: node_modules, .next",
                "[x] Skip Rust folders: target",
                "[x] Skip Python folders: __pycache__",
                "[ ] Skip Node/Python output folders: dist, build",
                "[ ] Skip Java/Kotlin folders: build",
                "[ ] Skip C/C++ folders: build",
                "[ ] Skip C# folders: bin, obj",
                "[ ] Skip Dart/Flutter folders: build",
                "[ ] Skip Godot folders: .godot, .import",
                "[ ] Compare file contents",
                "size and modified time",
            ] {
                assert!(text.contains(want), "{w}x{h} {want}:\n{text}");
            }
        }
        if let Modal::CompareAsk(st) = &mut app.modal {
            st.toggle();
        }
        let text = draw_to_rows(&mut app, 120, 30).join("\n");
        assert!(text.contains("[x] Compare file contents"), "{text}");
        assert!(text.contains("downloaded and read"), "{text}");

        // 언어 줄에서는 그 언어의 폴더 이름이 좁은 화면에서도 모두 보인다.
        for (i, build) in crate::ssh::compare::BUILD_DIRS.iter().enumerate() {
            if let Modal::CompareAsk(st) = &mut app.modal {
                st.sel = 4 + i;
            }
            let rows = draw_to_rows(&mut app, 60, 16);
            let notes = rows[rows.len() - 3..].join("\n");
            for dir in build.dirs {
                assert!(notes.contains(dir), "{} {dir}:\n{notes}", build.lang);
            }
        }

        app.local_compare_folders("/nonexistent/one".into(), "/nonexistent/two".into());
        let job = app.compare_job.as_ref().unwrap();
        while let Err(std::sync::mpsc::TryRecvError::Empty) = job.rx.try_recv() {
            std::thread::yield_now();
        }
        {
            let mut p = job.progress.lock().unwrap();
            p.phase = "Comparing contents";
            (p.done, p.total, p.bytes) = (3, 9, (50, 100));
        }
        let text = draw_to_rows(&mut app, 120, 30).join("\n");
        for want in [
            "/nonexistent/one",
            "/nonexistent/two",
            "3/9 files",
            "Esc: cancel",
            "█",
        ] {
            assert!(text.contains(want), "{want}:\n{text}");
        }
    }

    /// 로컬 폴더끼리 비교하면 머리줄에 `LOCAL`/`REMOTE` 대신 두 폴더의 전체 경로를 보여 준다.
    #[test]
    fn local_folder_compare_header_shows_full_paths() {
        let base = std::env::temp_dir().join(format!("ndir_cmphead_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (left, right) = (base.join("left"), base.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("a.txt"), b"x").unwrap();
        std::fs::write(right.join("b.txt"), b"y").unwrap();
        let mut app = App::new(Config::default(), Some(left.clone()));
        app.refresh();
        app.local_compare_now(left.clone(), right.clone());
        let rows = draw_to_rows(&mut app, 160, 30);
        let header = rows
            .iter()
            .find(|r| r.contains("SIZE") && r.contains("MODIFIED"))
            .unwrap_or_else(|| panic!("머리줄이 없다: {rows:?}"));
        assert!(
            header.contains("/left") || header.contains("\\left"),
            "왼쪽 폴더 경로: {header}"
        );
        assert!(
            header.contains("/right") || header.contains("\\right"),
            "오른쪽 폴더 경로: {header}"
        );
        assert!(
            !header.contains("LOCAL") && !header.contains("REMOTE"),
            "로컬끼리 비교는 LOCAL/REMOTE 대신 경로: {header}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 폴더 비교 목록 스크롤 — 커서가 화면 안에 있으면 화면(top)은 그대로이고, 커서가
    /// 화면 밖으로 나가야 화면이 따라 내려가며, 다시 올릴 때도 화면 맨 위에 닿아야 스크롤된다.
    #[test]
    fn folder_compare_scrolls_only_when_the_cursor_leaves_the_view() {
        let dir = std::env::temp_dir().join(format!("ndir_cmpscroll_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let entry = |rel: &str| TreeEntry {
            rel: rel.to_string(),
            size: 1,
            mtime: Some(100),
            is_dir: false,
        };
        let mut result = CompareResult::default();
        for i in 0..12 {
            let name = format!("f{i:02}.txt");
            result.rows.push(CompareRow {
                rel: name.clone(),
                state: CS::Same,
                local: Some(entry(&name)),
                remote: Some(entry(&name)),
            });
        }
        let mut st = crate::remote_ui::CompareState::new(result, "Compare a ↔ b");
        st.page = 4;
        app.modal = Modal::Compare(st);
        let key =
            |code| crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        let pos = |app: &App| -> (usize, usize) {
            match &app.modal {
                Modal::Compare(st) => (st.sel, st.top),
                _ => panic!("비교 창"),
            }
        };
        // 화면 안 이동(0→3)은 커서만 움직이고 top 은 0 그대로.
        for _ in 0..3 {
            app.handle_key(key(crossterm::event::KeyCode::Down));
        }
        assert_eq!(pos(&app), (3, 0), "화면 안 이동은 스크롤하지 않는다");
        // 한 칸 더 내려가면 화면이 한 줄 내려간다.
        app.handle_key(key(crossterm::event::KeyCode::Down));
        assert_eq!(pos(&app), (4, 1), "끝을 넘으면 스크롤");
        for _ in 0..6 {
            app.handle_key(key(crossterm::event::KeyCode::Down));
        }
        assert_eq!(pos(&app), (10, 7), "끝까지 내려가면 마지막 줄이 보이게");
        // 위로 — 화면은 그대로 두고 커서만 올라간다.
        app.handle_key(key(crossterm::event::KeyCode::Up));
        assert_eq!(pos(&app), (9, 7), "위로는 커서만");
        app.handle_key(key(crossterm::event::KeyCode::Up));
        app.handle_key(key(crossterm::event::KeyCode::Up));
        assert_eq!(pos(&app), (7, 7), "화면 맨 위 줄까지는 커서 이동");
        // 맨 위 줄을 넘어가면 그때부터 화면이 따라 올라간다.
        app.handle_key(key(crossterm::event::KeyCode::Up));
        assert_eq!(pos(&app), (6, 6), "맨 위를 넘으면 위로 스크롤");
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// 파일 비교 — 커서 줄에 선택 막대가 칠해지고, 맨 아래 두 줄에는 커서가 놓인 줄의
    /// 왼쪽·오른쪽 문자열이 화면 너비로 길게(좁은 칸에서 잘리던 긴 줄까지) 보인다.
    #[test]
    fn file_compare_shows_the_cursor_bar_and_both_lines_at_the_bottom() {
        use crate::diff::DiffState;
        use ratatui::style::Color as C;
        let dir = std::env::temp_dir().join(format!("ndir_diffbot_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        // 좌우 칸 절반 폭보다는 길고 팝업 전체 폭보다는 짧은 긴 줄 — 하단에서 온전히 보여야 한다.
        let long_left = format!("left-{}", "L".repeat(70));
        let long_right = format!("right-{}", "R".repeat(70));
        let left = format!("one\n{long_left}\nthree\n");
        let right = format!("one\n{long_right}\nthree\n");
        app.modal = Modal::FileDiff(DiffState::new(
            "l.txt",
            "r.txt",
            left.as_bytes(),
            right.as_bytes(),
        ));
        let rows = draw_to_rows(&mut app, 120, 24);
        let bottom2 = rows[rows.len() - 3..rows.len() - 1].join("\n");
        assert!(
            rows[rows.len() - 4].contains("◀ one") && rows[rows.len() - 3].contains("▶ one"),
            "커서가 첫 줄에 있을 때 하단 두 줄: {bottom2}"
        );
        // 커서를 아래(긴 줄)로 → 하단 두 줄에 긴 문자열이 잘리지 않고 온전히 나온다.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Down,
            crossterm::event::KeyModifiers::NONE,
        ));
        let rows = draw_to_rows(&mut app, 120, 24);
        // 바뀐 줄 가운데 칸에 → 와 ← — 줄 복사 방향(→ 오른쪽으로, ← 왼쪽으로).
        let changed_row = rows.iter().find(|r| r.contains("left-L")).expect("바뀐 줄");
        assert_eq!(
            changed_row.matches('→').count(),
            1,
            "바뀐 줄 →: {changed_row}"
        );
        assert_eq!(
            changed_row.matches('←').count(),
            1,
            "바뀐 줄 ←: {changed_row}"
        );
        let same_row = rows
            .iter()
            .find(|r| r.contains("one") && !r.contains('◀') && !r.contains('▶'))
            .expect("같은 줄");
        assert_eq!(
            same_row.matches('→').count(),
            0,
            "같은 줄엔 → 없음: {same_row}"
        );
        assert_eq!(
            same_row.matches('←').count(),
            0,
            "같은 줄엔 ← 없음: {same_row}"
        );
        let left_bottom = &rows[rows.len() - 4];
        let right_bottom = &rows[rows.len() - 3];
        assert!(
            left_bottom.contains(&long_left),
            "왼쪽 긴 줄이 하단에 온전히: {left_bottom:?}"
        );
        assert!(
            right_bottom.contains(&long_right),
            "오른쪽 긴 줄이 하단에 온전히: {right_bottom:?}"
        );
        // 커서 줄(1번)에는 선택 막대 배경이, 나머지 바뀐 줄(2번? same)에는 아니다.
        let backend = TestBackend::new(120, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        let buf = terminal.backend().buffer();
        let bg_of = |needle: &str| -> C {
            let y = rows
                .iter()
                .position(|r| r.contains(needle))
                .unwrap_or_else(|| panic!("{needle} 줄이 없다: {rows:?}"))
                as u16;
            let x = rows[y as usize].find(needle).unwrap() as u16;
            buf[(x, y)].bg
        };
        // 커서 막대는 왼쪽(파랑)·오른쪽(자주)이 서로 다르고, 하단 두 줄도 같은 색을 쓴다.
        let left_bg = bg_of("left-L");
        let right_bg = bg_of("right-R");
        assert_eq!(left_bg, C::Indexed(25), "왼쪽 커서 막대는 파랑");
        assert_eq!(right_bg, C::Indexed(91), "오른쪽 커서 막대는 자주");
        let left_detail_y = (rows.len() - 4) as u16;
        let right_detail_y = (rows.len() - 3) as u16;
        let mark_bg = |y: u16, mark: char| -> C {
            let x = rows[y as usize].find(mark).expect("표시") as u16;
            buf[(x, y)].bg
        };
        assert_eq!(
            mark_bg(left_detail_y, '◀'),
            left_bg,
            "하단 왼쪽 줄은 커서 막대와 같은 색"
        );
        assert_eq!(
            mark_bg(right_detail_y, '▶'),
            right_bg,
            "하단 오른쪽 줄은 커서 막대와 같은 색"
        );
        assert_ne!(bg_of("one"), left_bg, "커서가 아닌 줄에는 막대가 없다");
        assert_ne!(bg_of("one"), right_bg, "커서가 아닌 줄에는 막대가 없다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 파일 비교 스크롤 — 화면 안 이동은 커서만 움직이고, 화면 밖으로 나갈 때만 스크롤된다
    /// (폴더 비교와 같은 규칙). 위로 올릴 때도 맨 위 보이는 줄까지는 커서만 올라간다.
    #[test]
    fn file_compare_scrolls_only_when_the_cursor_leaves_the_view() {
        use crate::diff::DiffState;
        let dir = std::env::temp_dir().join(format!("ndir_diffscroll_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let text: String = (0..14).map(|i| format!("line {i}\n")).collect();
        app.modal = Modal::FileDiff(DiffState::new(
            "l.txt",
            "r.txt",
            text.as_bytes(),
            text.as_bytes(),
        ));
        app.hits.diff_h = 4;
        let key =
            |code| crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        let pos = |app: &App| -> (usize, usize) {
            match &app.modal {
                Modal::FileDiff(st) => (st.sel, st.top),
                _ => panic!("파일 비교 창"),
            }
        };
        for _ in 0..3 {
            app.handle_key(key(crossterm::event::KeyCode::Down));
        }
        assert_eq!(pos(&app), (3, 0), "화면 안 이동은 스크롤하지 않는다");
        app.handle_key(key(crossterm::event::KeyCode::Down));
        assert_eq!(pos(&app), (4, 1), "끝을 넘으면 스크롤");
        for _ in 0..7 {
            app.handle_key(key(crossterm::event::KeyCode::Down));
        }
        assert_eq!(pos(&app), (11, 8), "끝까지 내려가면 마지막 줄이 보이게");
        for _ in 0..3 {
            app.handle_key(key(crossterm::event::KeyCode::Up));
        }
        assert_eq!(pos(&app), (8, 8), "맨 위 보이는 줄까지는 커서만 올라간다");
        app.handle_key(key(crossterm::event::KeyCode::Up));
        assert_eq!(pos(&app), (7, 7), "맨 위를 넘으면 위로 스크롤");
        app.handle_key(key(crossterm::event::KeyCode::End));
        assert_eq!(pos(&app), (13, 10), "End → 마지막 줄, 화면도 끝까지");
        app.handle_key(key(crossterm::event::KeyCode::Home));
        assert_eq!(pos(&app), (0, 0), "Home → 처음");
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// 복사하는 동안 비교 창 위에 몇 번째 파일인지와 그 파일의 진행률이 보인다.
    #[test]
    fn copy_progress_is_drawn_over_the_folder_compare() {
        let base = std::env::temp_dir().join(format!("ndir_cmpprog_over_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (left, right) = (base.join("left"), base.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("aaa.txt"), b"x").unwrap();
        let mut app = App::new(Config::default(), Some(left.clone()));
        app.local_compare_now(left, right);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.task = Some(crate::task::TaskHandle {
            title: "Upload".to_string(),
            rx,
            cancel: Default::default(),
            done: 1,
            total: 3,
            done_bytes: 1470,
            total_bytes: 3000,
            current: "sub/big.bin".to_string(),
            file_bytes: (470, 1000),
        });
        for (w, h) in [(120, 30), (50, 12)] {
            let text = draw_to_rows(&mut app, w, h).join("\n");
            for want in [
                "Upload in progress",
                "File 2 of 3: sub/big.bin",
                " 47%",
                " 49%",
            ] {
                assert!(text.contains(want), "{w}x{h} {want}:\n{text}");
            }
        }
        let text = draw_to_rows(&mut app, 120, 30).join("\n");
        assert!(
            text.contains("aaa.txt"),
            "비교 창이 뒤에 그대로 있다:\n{text}"
        );
        // 끝난 파일을 보여 주는 동안 번호가 다음 파일로 넘어가지 않는다.
        let task = app.task.as_mut().unwrap();
        (task.done, task.file_bytes) = (2, (1000, 1000));
        let text = draw_to_rows(&mut app, 120, 30).join("\n");
        assert!(
            text.contains("File 2 of 3") && text.contains("100%"),
            "{text}"
        );
        // 실패한 항목을 알리는 창이 떠도 비교 창은 뒤에 보인다.
        app.task = None;
        app.refresh_compare("bad.txt: permission denied");
        let text = draw_to_rows(&mut app, 120, 30).join("\n");
        for want in [
            "Task result",
            "bad.txt: permission denied",
            "[ Comp",
            "+ aaa",
        ] {
            assert!(text.contains(want), "{want}:\n{text}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 폴더 비교 복사 확인창은 비교 화면 **위에** 뜬다 — 비교창이 닫히고 빈 화면 위에 뜨지
    /// 않는다. 같은 파일도 스페이스로 표시하면 가운데 화살표가 떠서 복사할 수 있다.
    #[test]
    fn compare_copy_confirm_is_drawn_over_the_folder_compare() {
        let base = std::env::temp_dir().join(format!("ndir_cmpoverlay_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (left, right) = (base.join("left"), base.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("same.txt"), b"same\n").unwrap();
        std::fs::write(right.join("same.txt"), b"same\n").unwrap();
        // 크기를 다르게 해 폴더 비교에서 바뀐 줄(≠)이 되게 한다.
        std::fs::write(left.join("diff.txt"), b"a-longer\n").unwrap();
        std::fs::write(right.join("diff.txt"), b"b\n").unwrap();
        let mut app = App::new(Config::default(), Some(left.clone()));
        app.refresh();
        app.local_compare_now(left.clone(), right.clone());
        let key =
            |code| crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        // 보이는 순서: diff.txt(0), same.txt(1).
        let rows = draw_to_rows(&mut app, 120, 30);
        let diff_row = rows
            .iter()
            .find(|r| r.contains("diff.txt"))
            .expect("diff 줄")
            .clone();
        assert!(
            diff_row.contains("│→│≠│←│"),
            "바뀐 줄의 가운데 3칸 띠: {diff_row}"
        );
        let same_row = rows
            .iter()
            .find(|r| r.contains("same.txt"))
            .expect("same 줄")
            .clone();
        assert!(
            same_row.contains("│ │=│ │"),
            "같은 줄은 = 이고 화살표가 없다: {same_row}"
        );

        // same.txt 로 커서를 옮겨 스페이스로 표시 — 같은 파일이어도 화살표가 뜬다.
        app.handle_key(key(crossterm::event::KeyCode::Down));
        app.handle_key(key(crossterm::event::KeyCode::Char(' ')));
        let rows = draw_to_rows(&mut app, 120, 30);
        let same_row = rows
            .iter()
            .find(|r| r.contains("same.txt"))
            .expect("same 줄")
            .clone();
        assert!(
            same_row.contains("│→│=│←│"),
            "표시하면 같은 줄에도 화살표: {same_row}"
        );
        assert!(same_row.contains("*same.txt"), "표시 표시 *: {same_row}");

        // Right → 확인창은 비교 화면 **위에** 뜬다(비교 화면이 뒤에 그대로 보인다).
        app.handle_key(key(crossterm::event::KeyCode::Right));
        assert!(
            matches!(app.modal, Modal::Confirm(_)),
            "복사 확인창이어야 한다"
        );
        let rows = draw_to_rows(&mut app, 120, 30);
        let text = rows.join("\n");
        assert!(text.contains("[ Copy ]"), "확인창 제목: {text}");
        assert!(
            text.contains("[ Compare "),
            "뒤에 비교 창 제목이 그대로: {text}"
        );
        assert!(
            text.contains("diff.txt"),
            "비교 화면 내용이 확인창 뒤에 보인다: {text}"
        );
        // Esc → 취소하면 비교 화면으로 돌아온다.
        app.handle_key(key(crossterm::event::KeyCode::Esc));
        assert!(matches!(app.modal, Modal::Compare(_)), "취소하면 비교 화면");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 가운데 화살표는 마우스로 클릭해도 복사된다 — 폴더 비교는 확인창이 뜨고,
    /// 파일 비교는 그 줄을 복사한다(커서도 그 줄로 옮긴다).
    #[test]
    fn compare_copy_arrows_are_clickable_with_the_mouse() {
        use crate::diff::DiffState;
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let base = std::env::temp_dir().join(format!("ndir_cmpclick_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (left, right) = (base.join("left"), base.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("a.txt"), b"left\n").unwrap();
        std::fs::write(right.join("b.txt"), b"right\n").unwrap();
        let mut app = App::new(Config::default(), Some(left.clone()));
        app.refresh();
        app.local_compare_now(left.clone(), right.clone());
        let _rows = draw_to_rows(&mut app, 120, 30);
        // a.txt(0) 의 `→` 화살표 칸을 찾아 클릭한다.
        let hit = app
            .hits
            .copy_arrows
            .iter()
            .find(|(_, h)| h.row == 0 && h.to_right)
            .map(|(r, _)| *r)
            .expect("a.txt → 화살표 클릭 영역");
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x,
            row: hit.y,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        assert!(
            matches!(app.modal, Modal::Confirm(_)),
            "화살표 클릭 → 복사 확인창: {}",
            "other"
        );
        // 취소하고 파일 비교로 넘어간다.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        app.modal = Modal::FileDiff(DiffState::new("l.txt", "r.txt", b"a\nb\n", b"a\nB\n"));
        let _rows = draw_to_rows(&mut app, 120, 24);
        let hit = app
            .hits
            .copy_arrows
            .iter()
            .find(|(_, h)| h.row == 1 && h.to_right)
            .map(|(r, _)| *r)
            .expect("바뀐 줄(1번) 의 → 화살표 클릭 영역");
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x,
            row: hit.y,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        match &app.modal {
            Modal::FileDiff(st) => {
                assert_eq!(
                    st.right_bytes(),
                    b"a\nb\n",
                    "클릭한 줄이 오른쪽으로 복사됐다"
                );
                assert_eq!(st.sel, 1, "커서도 그 줄로");
            }
            _ => panic!("파일 비교 창이어야 한다"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }
    /// 파일 비교에서 고친 뒤 Esc 로 닫을 때 뜨는 저장 확인창도 차이 화면 위에 뜬다.
    #[test]
    fn diff_save_confirm_is_drawn_over_the_file_compare() {
        let base = std::env::temp_dir().join(format!("ndir_diffsaveui_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (left, right) = (base.join("left"), base.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("a.txt"), b"one\ntwo\n").unwrap();
        std::fs::write(right.join("a.txt"), b"one\nTWO\n").unwrap();
        let mut app = App::new(Config::default(), Some(left.clone()));
        app.refresh();
        app.local_compare_now(left.clone(), right.clone());
        let key =
            |code| crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        // a.txt 에서 Enter → 파일 비교.
        app.handle_key(key(crossterm::event::KeyCode::Enter));
        assert!(matches!(app.modal, Modal::FileDiff(_)), "파일 비교 창");
        app.handle_key(key(crossterm::event::KeyCode::Down));
        app.handle_key(key(crossterm::event::KeyCode::Right));
        app.handle_key(key(crossterm::event::KeyCode::Esc));
        assert!(matches!(app.modal, Modal::Confirm(_)), "저장 확인창");
        let rows = draw_to_rows(&mut app, 120, 30);
        let text = rows.join("\n");
        assert!(text.contains("[ Save ]"), "저장 확인창 제목: {text}");
        assert!(
            text.contains("[ Compare a.txt"),
            "뒤에 파일 비교 창이 그대로: {text}"
        );
        // 줄을 복사했으니 이제 두 줄이 같다 — 가운데 띠 `=` 와 줄 내용이 확인창 뒤에 보인다.
        assert!(
            text.contains("│ │=│ │"),
            "차이 화면의 가운데 띠가 확인창 뒤에 보인다: {text}"
        );
        assert!(
            text.contains("two"),
            "차이 화면 내용이 확인창 뒤에 보인다: {text}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 폴더 비교 중 원격 창 하단에 진행 바(확인 파일/전체 파일)와 취소 안내가 보인다.
    #[test]
    fn net_pane_shows_compare_progress_bar_with_file_counts() {
        use crate::ssh::compare::CompareProgress;
        use crate::ssh::transfer::CompareJob;
        let dir = std::env::temp_dir().join(format!("ndir_cmpprog_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let mut st = net_pane();
        st.busy = true;
        st.status = "Comparing…".to_string();
        app.net = Some(st);
        app.net_focus = true;
        let progress = std::sync::Arc::new(std::sync::Mutex::new(CompareProgress {
            phase: "Scanning remote",
            done: 120,
            total: 350,
            bytes: (0, 0),
            started: None,
        }));
        let (_tx, rx) = std::sync::mpsc::channel();
        app.compare_job = Some(CompareJob {
            rx,
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            progress: progress.clone(),
        });
        let rows = draw_to_rows(&mut app, 160, 30);
        let text = rows.join("\n");
        assert!(text.contains("Comparing"), "진행 바 제목: {text}");
        assert!(text.contains("120/350 files"), "확인/전체 파일 수: {text}");
        assert!(
            text.contains('█') && text.contains('░'),
            "채워진/빈 막대: {text}"
        );
        assert!(text.contains("Esc: cancel"), "취소 안내: {text}");
        assert!(
            !text.contains("Comparing…"),
            "예전 'Comparing…' 한 줄 상태는 진행 바로 대체된다: {text}"
        );

        // 전체를 아직 모르면(total 0) 흐르는 막대와 확인한 파일 수만 보여 준다.
        if let Some(job) = app.compare_job.as_ref() {
            let mut p = job.progress.lock().unwrap();
            p.total = 0;
            p.done = 25;
        }
        let rows = draw_to_rows(&mut app, 160, 30);
        let text = rows.join("\n");
        assert!(text.contains("25 files"), "확인한 파일 수: {text}");
        assert!(!text.contains("25/"), "전체를 모르면 분수 없이: {text}");
        assert!(
            text.contains('▒') && text.contains('░'),
            "흐르는(불확정) 막대: {text}"
        );

        // 원격이 로컬 추정(10)보다 많아지면(12) 100% 로 단정하지 않고 불확정 막대 + `12+ files`.
        if let Some(job) = app.compare_job.as_ref() {
            let mut p = job.progress.lock().unwrap();
            p.phase = "Scanning remote";
            p.total = 10;
            p.done = 12;
        }
        let rows = draw_to_rows(&mut app, 160, 30);
        let text = rows.join("\n");
        assert!(
            text.contains("12+ files (est. 10)"),
            "추정치를 넘으면 + 와 추정치 표시: {text}"
        );
        assert!(
            text.contains('▒') && text.contains('░'),
            "추정치를 넘으면 불확정 막대: {text}"
        );
        assert!(
            !text.contains('█'),
            "추정치를 넘었는데 100% 채워진 막대로 보이면 안 된다: {text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 짝 고르기(Pick counterpart) 중 원격 창의 선택 목적지 커서는 노란 배경, 평소 선택은 빨간 배경.
    #[test]
    fn net_pane_pick_counterpart_cursor_is_yellow_instead_of_red() {
        let dir = std::env::temp_dir().join(format!("ndir_pickcursor_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let mut st = net_pane();
        st.sel = 1; // ..(0), docs(1)
        app.net = Some(st);
        app.net_focus = true;
        let docs_cell_bg = |app: &mut App| -> ratatui::style::Color {
            let (w, h) = (160u16, 30u16);
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
            let buf = terminal.backend().buffer();
            for y in 0..h {
                let row: String = (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect();
                if let Some(x0) = row.find("docs") {
                    // 제목줄(`Network ... docs`)이 아니라 네트워크 창 목록의 docs 행.
                    if x0 > (w as usize) / 2
                        && row.contains("<DIR>")
                        && !row.contains("Network nas")
                    {
                        return buf[(x0 as u16, y)].bg;
                    }
                }
            }
            panic!("docs row not found");
        };
        // 평소 원격 창 선택은 빨간 배경.
        assert_eq!(docs_cell_bg(&mut app), ratatui::style::Color::Red);
        // 짝 고르기(왼쪽 원본 → 오른쪽 원격에서 고르기)면 노란 배경.
        app.compare_pick = Some(crate::remote_ui::ComparePick {
            want_dir: true,
            source_name: "proj".to_string(),
            source_path: "/local/proj".to_string(),
            from_local: true,
        });
        assert_eq!(
            docs_cell_bg(&mut app),
            ratatui::style::Color::LightYellow,
            "선택 목적지 커서는 노란색"
        );
        // 테마의 hotkey 색을 검정/빨강으로 바꿔도 고정 노란색 유지(글자 사라짐·원본 혼동 없음).
        app.cfg.theme.fkey_key = crate::config::ColorName::Black;
        assert_eq!(
            docs_cell_bg(&mut app),
            ratatui::style::Color::LightYellow,
            "테마와 무관하게 고정 노란색"
        );
        app.cfg.theme.fkey_key = crate::config::ColorName::Red;
        assert_eq!(
            docs_cell_bg(&mut app),
            ratatui::style::Color::LightYellow,
            "테마와 무관하게 고정 노란색(빨강 테마)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// 폴더 비교 — 키보드 포커스가 있는 쪽은 커서 막대가 밝게(현재 선택 색)이고 머리줄도 흰색,
    /// 포커스가 없는 쪽은 커서 막대를 어두운 빨강으로 그린다. Tab 으로 좌우 포커스를 바꾼다.
    #[test]
    fn folder_compare_focus_brightens_one_side_and_dims_the_other_to_dark_red() {
        use ratatui::style::Color as C;
        let dir = std::env::temp_dir().join(format!("ndir_cmpfocus_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.refresh();
        let entry = |rel: &str| TreeEntry {
            rel: rel.to_string(),
            size: 4,
            mtime: Some(100),
            is_dir: false,
        };
        let result = CompareResult {
            rows: vec![
                CompareRow {
                    rel: "a.txt".to_string(),
                    state: CS::Same,
                    local: Some(entry("a.txt")),
                    remote: Some(entry("a.txt")),
                },
                CompareRow {
                    rel: "b.txt".to_string(),
                    state: CS::Same,
                    local: Some(entry("b.txt")),
                    remote: Some(entry("b.txt")),
                },
            ],
            same: 2,
            ..Default::default()
        };
        app.modal = Modal::Compare(crate::remote_ui::CompareState::new(result, "Compare"));
        let bright = crate::ui::color(app.cfg.theme.sel_bg);
        let dim = C::Indexed(52);

        // 선택 줄의 한쪽 칸 이름 글자 셀의 배경/글자색 — nth(0=왼쪽, 1=오른쪽).
        let render = |app: &mut App| -> (Vec<String>, ratatui::buffer::Buffer) {
            let rows = draw_to_rows(app, 120, 24);
            let backend = TestBackend::new(120, 24);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
            let buf = terminal.backend().buffer().clone();
            (rows, buf)
        };
        let cell_of =
            |rows: &[String], buf: &ratatui::buffer::Buffer, needle: &str, nth: usize| -> (C, C) {
                let y = rows
                    .iter()
                    .position(|r| r.contains(needle))
                    .unwrap_or_else(|| panic!("{needle} 줄이 없다: {rows:?}"))
                    as u16;
                let chars: Vec<(u16, char)> = (0..120u16)
                    .filter_map(|x| buf[(x, y)].symbol().chars().next().map(|c| (x, c)))
                    .collect();
                let hay: String = chars.iter().map(|(_, c)| *c).collect();
                let byte = hay
                    .match_indices(needle)
                    .nth(nth)
                    .unwrap_or_else(|| panic!("{needle}#{nth} 없음: {hay}"))
                    .0;
                let cidx = hay[..byte].chars().count();
                let cell = &buf[(chars[cidx].0, y)];
                (cell.fg, cell.bg)
            };
        let header_fg = |rows: &[String], buf: &ratatui::buffer::Buffer, label: &str| -> C {
            let (fg, _) = cell_of(rows, buf, label, 0);
            fg
        };

        // 기본 포커스는 왼쪽 — 왼쪽 커서 막대는 현재 선택 색(밝게), 오른쪽은 어두운 빨강.
        let (rows, buf) = render(&mut app);
        let (_, left_bg) = cell_of(&rows, &buf, "a.txt", 0);
        let (_, right_bg) = cell_of(&rows, &buf, "a.txt", 1);
        assert_eq!(left_bg, bright, "포커스가 있는 왼쪽은 밝은 현재 선택 색");
        assert_eq!(right_bg, dim, "포커스가 없는 오른쪽은 어두운 빨강");
        assert_eq!(
            header_fg(&rows, &buf, "LOCAL"),
            C::White,
            "포커스 쪽 머리줄은 밝게"
        );
        assert_eq!(
            header_fg(&rows, &buf, "REMOTE"),
            C::Gray,
            "포커스 없는 쪽 머리줄은 회색"
        );

        // Tab — 오른쪽으로 포커스가 옮겨가면 반대가 된다.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.modal {
            Modal::Compare(st) => assert!(st.focus_right, "Tab → 오른쪽 포커스"),
            _ => panic!("비교 창이어야 한다"),
        }
        let (rows, buf) = render(&mut app);
        let (_, left_bg) = cell_of(&rows, &buf, "a.txt", 0);
        let (_, right_bg) = cell_of(&rows, &buf, "a.txt", 1);
        assert_eq!(left_bg, dim, "포커스가 없는 왼쪽은 어두운 빨강");
        assert_eq!(right_bg, bright, "포커스가 있는 오른쪽은 밝은 현재 선택 색");
        assert_eq!(header_fg(&rows, &buf, "LOCAL"), C::Gray, "왼쪽 머리줄 회색");
        assert_eq!(
            header_fg(&rows, &buf, "REMOTE"),
            C::White,
            "오른쪽 머리줄 밝게"
        );

        // Tab 한 번 더 — 다시 왼쪽 포커스.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.modal {
            Modal::Compare(st) => assert!(!st.focus_right, "다시 왼쪽 포커스"),
            _ => panic!("비교 창이어야 한다"),
        }
        // 포커스는 화면 상태로 보관된다(다시 비교해도 유지).
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        ));
        app.refresh_compare("");
        match &app.modal {
            Modal::Compare(st) => assert!(st.focus_right, "다시 비교해도 포커스 유지"),
            _ => panic!("비교 창이 그대로 있어야 한다"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod json_and_code_viewer_tests {
    use crate::app::{App, Modal};
    use crate::config::Config;
    use crate::viewer::ViewState;
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::Color;
    use ratatui::Terminal;

    /// 화면을 그려 칸을 그대로 준다. (2026-12-23)
    fn draw(app: &mut App) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(160, 20)).unwrap();
        terminal.draw(|f| crate::ui::draw(app, f)).unwrap();
        terminal.backend().buffer().clone()
    }

    /// 화면에서 글자가 나온 첫 칸. (2026-12-23)
    fn find(buf: &Buffer, text: &str) -> Option<(u16, u16)> {
        let wanted: Vec<String> = text.chars().map(String::from).collect();
        (0..20).find_map(|y| {
            (0..160 - wanted.len() as u16)
                .find(|x| (*x..).zip(&wanted).all(|(x, s)| buf[(x, y)].symbol() == s))
                .map(|x| (x, y))
        })
    }

    /// 키 하나를 누른다. (2026-12-23)
    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// 그 칸을 왼쪽 클릭한다. (2026-12-23)
    fn click(app: &mut App, (column, row): (u16, u16)) {
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
    }

    /// 파일 비교에서 같은 줄은 뷰어와 같은 색, 바뀐 줄과 커서 줄은 바탕색 위의 옅은 색이다. (26-12-31)
    #[test]
    fn the_file_compare_colours_code_like_the_viewer() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        let (left, right) = (
            b"let x = 1;\nlet cursor = 2;\nlet same = 3;\nlet a = \"left\";\n",
            b"let x = 1;\nlet cursor = 2;\nlet same = 3;\nlet a = \"other\";\n",
        );
        let mut st = crate::diff::DiffState::new("a.rs", "b.rs", left, right);
        st.sel = 1;
        app.modal = Modal::FileDiff(st);
        let buf = draw(&mut app);
        let at = |text: &str, skip: u16| {
            let (x, y) = find(&buf, text).unwrap_or_else(|| panic!("{text}"));
            &buf[(x + skip, y)]
        };
        assert_eq!(at("let same", 0).fg, Color::LightMagenta);
        assert_eq!(at("same = 3", 7).fg, Color::LightRed);
        // 커서 줄과 맨 아래 두 줄.
        assert_eq!(at("let cursor", 0).fg, Color::Indexed(225));
        assert_eq!(at("let cursor", 0).bg, super::DIFF_CURSOR_LEFT_BG);
        assert_eq!(at("▶ let cursor", 2).fg, Color::Indexed(225));
        assert_eq!(at("▶ let cursor", 0).fg, Color::White);
        // 바뀐 줄의 바탕색은 그대로다.
        for text in ["\"left\"", "\"other\""] {
            assert_eq!(at(text, 1).fg, Color::Indexed(157), "{text}");
            assert_eq!(at(text, 1).bg, super::DIFF_CURRENT_BG, "{text}");
        }
    }

    /// JSON 은 트리로 열려 화살표와 클릭으로 열고 닫고, F2 로 원문을 본다. (2026-12-23)
    #[test]
    fn json_opens_as_a_tree_and_f2_shows_the_text() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        let text = "{\n  \"list\": [10, 20],\n  \"z\": 1\n}";
        app.modal = Modal::View(ViewState::from_bytes("a.json", text.as_bytes()));
        let buf = draw(&mut app);
        assert!(find(&buf, "list: [2 items]").is_some() && find(&buf, "0: 10").is_none());
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Right);
        let buf = draw(&mut app);
        assert!(find(&buf, "0: 10").is_some() && find(&buf, "F2 source").is_some());
        let row = find(&buf, "list: [").unwrap();
        assert_ne!(
            buf[row].bg,
            buf[(row.0, row.1 + 1)].bg,
            "커서 줄은 바탕이 다르다"
        );
        click(&mut app, row);
        assert!(find(&draw(&mut app), "0: 10").is_none(), "클릭하면 닫힌다");
        press(&mut app, KeyCode::F(2));
        let buf = draw(&mut app);
        let key = find(&buf, "\"list\": [10, 20],").unwrap();
        assert_eq!(buf[key].fg, Color::LightCyan);
        assert!(find(&buf, "F2 tree").is_some());
        press(&mut app, KeyCode::F(2));
        press(&mut app, KeyCode::Enter);
        assert!(find(&draw(&mut app), "1: 20").is_some());
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.modal, Modal::None));
    }

    /// 좌우 창의 트리는 누른 쪽만 움직이고 그 창이 포커스를 받는다. (2026-12-23)
    #[test]
    fn clicking_a_pane_tree_moves_the_focus() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        let mut st =
            crate::remote_ui::RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
        st.view = Some(ViewState::from_bytes("r.json", b"{\"remote\":[7]}"));
        app.net = Some(st);
        app.local_view = Some(ViewState::from_bytes("l.json", b"{\"local\":[8]}"));
        app.net_focus = false;
        let at = find(&draw(&mut app), "remote: [").unwrap();
        click(&mut app, at);
        let buf = draw(&mut app);
        assert!(app.net_focus && find(&buf, "0: 7").is_some());
        assert!(find(&buf, "0: 8").is_none());
        press(&mut app, KeyCode::Left);
        assert!(find(&draw(&mut app), "0: 7").is_none());
    }

    /// 트리로 열 수 없는 JSON 은 이유와 함께 원문으로 연다. (2026-12-23)
    #[test]
    fn broken_json_shows_the_reason() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        app.modal = Modal::View(ViewState::from_bytes("a.json", b"{\"a\":\n1,,}"));
        let buf = draw(&mut app);
        assert!(find(&buf, "Not a JSON tree: missing key at line 2").is_some());
        assert!(find(&buf, "1,,}").is_some());
    }

    /// 코드는 라인번호와 함께 색으로 구분되고, 화면 아래의 여러 줄 주석도 이어진다. (2026-12-23)
    #[test]
    fn code_is_drawn_with_colors() {
        let mut app = App::new(Config::default(), Some(std::env::temp_dir()));
        let text = format!(
            "fn 한글run() {{ let s = \"text\"; }} // note\n/*{}\nstill\n*/ let",
            "\n".repeat(60)
        );
        app.modal = Modal::View(ViewState::from_bytes("a.rs", text.as_bytes()));
        let buf = draw(&mut app);
        let color = |buf: &Buffer, text: &str| buf[find(buf, text).unwrap()].fg;
        assert_eq!(color(&buf, "fn "), Color::LightMagenta);
        assert_eq!(color(&buf, "run()"), Color::LightYellow);
        assert_eq!(color(&buf, "\"text\""), Color::LightGreen);
        assert_eq!(color(&buf, "// note"), Color::Gray);
        press(&mut app, KeyCode::End);
        let buf = draw(&mut app);
        assert_eq!(color(&buf, "still"), Color::Gray);
        assert_eq!(color(&buf, "let"), Color::LightMagenta);
    }
}
