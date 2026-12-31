//! 마크다운을 터미널 폭에 맞춘 줄로 정리한다(뷰어 F2 용).
//!
//! 문법 규칙은 mdview(`assets/app.js`)를 따르고, 의존성 없이 문자 스캐너로 처리한다.
//! 화면 스레드에서 돌기 때문에 중첩 깊이와 닫는 기호 탐색 거리에 상한을 둔다.

use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 이보다 큰 문서는 정리하지 않고 원문 그대로 보여 준다.
pub const RENDER_LIMIT: usize = 2 * 1024 * 1024;
/// 인용·목록이 중첩될 수 있는 최대 깊이(재귀로 스택이 넘치지 않게).
const MAX_DEPTH: usize = 12;
/// 강조 안의 강조를 풀어 주는 최대 깊이.
const MAX_INLINE_DEPTH: usize = 6;
/// 강조·코드의 닫는 기호를 찾는 최대 거리(문자 수).
const SCAN_LIMIT: usize = 1000;
/// 이보다 칸이 많으면 표로 보지 않는다.
const MAX_COLUMNS: usize = 32;
/// 정리한 화면이 쓸 수 있는 칸 수. 짧은 원문이 폭만큼 늘어나는 구분선·빈 표 같은 문서가
/// 메모리를 다 쓰지 않게 하고, 넘으면 정리를 포기한다.
const CELL_BUDGET: usize = 8_000_000;
/// 줄 하나가 글자 수와 별도로 쓰는 예산(빈 줄도 메모리를 쓴다).
const ROW_COST: usize = 8;
/// 좁은 화면에서도 표 한 칸에 남겨 두는 최소 폭.
const MIN_CELL: usize = 6;
/// 중첩으로 줄어든 본문의 최소 폭.
const MIN_WIDTH: usize = 8;

/// 화면에 그릴 한 줄.
pub struct MdLine {
    /// 화면에 보이는 글자 그대로(검색도 이 글자를 쓴다).
    pub text: String,
    /// 앞에서부터 이어지는 (문자 수, 스타일) 구간.
    pub runs: Vec<(usize, Style)>,
    /// 이 줄이 시작하는 원문 위치. 뒤로 가지 않는다.
    pub src: Pos,
    /// 원문에서 이어지는 글자들의 구간. 장식만 있는 줄이면 비어 있다.
    pub spans: Vec<Span>,
}

/// 화면 줄의 `from` 번째 글자부터 원문의 어디와 이어지는지. 다음 구간 앞까지 한 글자씩 나아간다.
#[derive(Clone, Copy)]
pub struct Span {
    from: u32,
    at: At,
}

/// 화면 줄의 `index` 번째 글자가 나온 원문 위치. 덧붙인 장식이면 None. 2026-12-22
pub fn source_of(spans: &[Span], index: usize) -> Option<Pos> {
    let k = spans.partition_point(|s| s.from as usize <= index);
    let span = spans.get(k.checked_sub(1)?)?;
    (span.at != DECORATION).then(|| {
        (
            span.at.0 as usize,
            span.at.1 as usize + index - span.from as usize,
        )
    })
}

/// 원문 위치 — (줄 번호, 그 줄 안의 글자 위치). 둘 다 0부터.
/// 블록이나 원문 줄의 첫 글자에서 시작하는 화면 줄은 앞 기호까지 보이도록 0 을 쓴다.
pub type Pos = (usize, usize);

/// 글자마다 들고 다니는 원문 위치(`Pos` 를 작게 담은 것).
type At = (u32, u32);
/// 테두리·글머리처럼 원문에 없는 글자의 위치.
const DECORATION: At = (u32::MAX, u32::MAX);

/// 글자, 스타일, 원문 위치.
type Cell = (char, Style, At);
/// 해석할 글이 원문의 어디에서 왔는지 — (글 안의 글자 위치, 원문 위치). 0 에서 시작한다.
type Starts = [(usize, Pos)];
/// 원문 줄 번호, 그 줄의 내용(중첩 블록은 앞 기호를 뗀 나머지), 원문 줄의 글자 수.
/// 내용은 늘 원문 줄의 뒷부분이라 글자 수의 차이로 원문 위치를 안다(`column_of`).
type SrcLine = (usize, String, usize);

/// 배치 중인 한 줄.
struct Row {
    cells: Vec<Cell>,
    src: Pos,
}

/// 인라인 해석 단위. `literal` 이면 코드·이스케이프라서 문법 기호로 보지 않는다.
#[derive(Clone, Copy)]
struct Tok {
    ch: char,
    literal: bool,
    code: bool,
    at: At,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

/// 목록 표식을 해석한 결과.
struct Marker {
    indent: usize,
    /// 순서 있는 목록이면 번호.
    number: Option<u64>,
    /// 본문이 시작하는 칸.
    content: usize,
}

/// 이름의 확장자로 마크다운 파일인지 본다(대소문자 무시). 2026-12-22
pub fn is_markdown_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    ["md", "markdown", "mdown", "mkd", "mdx"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
}

/// 남은 출력 예산. 모든 블록이 함께 쓴다.
struct Budget(usize);

impl Budget {
    /// 칸 `n` 개를 쓴다. 예산이 바닥나면 false. 2026-12-22
    fn spend(&mut self, n: usize) -> bool {
        self.0 = self.0.saturating_sub(n);
        self.0 > 0
    }
}

/// 원문 줄(탭은 미리 공백으로 바꾼 것)을 폭에 맞춰 정리한다. 2026-12-22
/// 결과는 비어 있지 않다. 출력이 너무 커지는 문서면 None.
pub fn render(source: &[String], width: usize) -> Option<Vec<MdLine>> {
    let mut rows = layout(source, width)?;
    if rows.is_empty() {
        rows.push(blank(0));
    }
    // 테두리 줄은 글자 위치를 모르므로 바로 앞 줄보다 뒤로 가지 않게만 맞춘다.
    let mut last = (0, 0);
    for row in &mut rows {
        last = last.max(row.src);
        row.src = last;
    }
    Some(rows.into_iter().map(finish).collect())
}

/// 정리한 화면의 색을 원문의 같은 글자에 입힌다 — 원문 줄마다 (문자 수, 스타일) 구간. (26-12-31)
/// 정리하면 사라지는 기호는 흐리게(제목·글머리는 그 색으로) 칠한다. 너무 큰 문서면 None.
pub fn source_styles(source: &[String]) -> Option<Vec<Vec<(usize, Style)>>> {
    // 원문 줄마다 (시작, 길이, 스타일).
    let mut found: Vec<Vec<(usize, usize, Style)>> = vec![Vec::new(); source.len()];
    for row in layout(source, 80)? {
        for (_, style, at) in row.cells {
            let Some(line) = found.get_mut(at.0 as usize).filter(|_| at != DECORATION) else {
                continue;
            };
            let column = at.1 as usize;
            match line.last_mut() {
                Some((from, n, last)) if *last == style && *from + *n == column => *n += 1,
                _ => line.push((column, 1, style)),
            }
        }
    }
    let runs = source.iter().zip(found).map(|(text, mut line)| {
        line.sort_by_key(|part| part.0);
        let marks = mark_styles(text, line.first().map(|part| part.2));
        let mut out: Vec<(usize, Style)> = Vec::new();
        let mut at = 0;
        let end = (text.chars().count(), 0, base());
        for (from, n, style) in line.into_iter().chain([end]) {
            // 기호 자리 — 글머리까지와 그 뒤의 색이 다를 수 있다.
            for (until, mark) in marks {
                let stop = until.min(from);
                if stop > at {
                    out.push((stop - at, mark));
                    at = stop;
                }
            }
            let stop = from + n;
            if stop > at {
                out.push((stop - at, style));
                at = stop;
            }
        }
        out
    });
    Some(runs.collect())
}

/// 원문 줄에서 정리하면 사라지는 기호의 색 — (어디까지, 스타일) 두 구간. (26-12-31)
fn mark_styles(text: &str, first: Option<Style>) -> [(usize, Style); 2] {
    let all = usize::MAX;
    if let (Some(style), Some(_)) = (first, heading(text)) {
        return [(all, style); 2];
    }
    if let Some((_, color)) = quote_text(text).and_then(callout) {
        return [(all, Style::default().fg(color)); 2];
    }
    match list_marker(text).filter(|_| !is_rule(text)) {
        Some(marker) => {
            let bullet = text[..marker.content].chars().count();
            [
                (bullet, Style::default().fg(Color::LightCyan)),
                (all, dim()),
            ]
        }
        None => [(all, dim()); 2],
    }
}

/// 원문을 블록으로 나눠 폭에 맞춰 배치한다. 출력이 너무 커지면 None. (26-12-31)
fn layout(source: &[String], width: usize) -> Option<Vec<Row>> {
    let mut lines: Vec<SrcLine> = source
        .iter()
        .enumerate()
        .map(|(n, line)| (n, line.clone(), line.chars().count()))
        .collect();
    // 메모장이 붙이는 BOM 이 남아 있으면 첫 줄 제목을 알아보지 못한다.
    if let Some(rest) = lines.first().and_then(|l| l.1.strip_prefix('\u{FEFF}')) {
        lines[0].1 = rest.to_string();
    }
    let mut budget = Budget(CELL_BUDGET);
    let rows = render_blocks(&lines, width.max(MIN_WIDTH), 0, &mut budget);
    (budget.0 > 0).then_some(rows)
}

/// 배치한 줄을 글자와 스타일 구간으로 나눈다. 2026-12-22
fn finish(row: Row) -> MdLine {
    let mut runs: Vec<(usize, Style)> = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut expected = DECORATION;
    for (from, (_, style, at)) in (0u32..).zip(&row.cells) {
        match runs.last_mut() {
            Some((n, last)) if last == style => *n += 1,
            _ => runs.push((1, *style)),
        }
        if spans.is_empty() || *at != expected {
            spans.push(Span { from, at: *at });
        }
        expected = if *at == DECORATION {
            DECORATION
        } else {
            (at.0, at.1 + 1)
        };
    }
    if spans.iter().all(|s| s.at == DECORATION) {
        spans = Vec::new();
    }
    MdLine {
        text: row.cells.iter().map(|c| c.0).collect(),
        runs,
        src: row.src,
        spans,
    }
}

/// 원문 위치를 작게 담는다. 원문은 RENDER_LIMIT 이하라 넘치지 않는다. 2026-12-22
fn pack((line, column): Pos) -> At {
    let small = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    (small(line), small(column))
}

/// 빈 줄. 2026-12-22
fn blank(src: usize) -> Row {
    Row {
        cells: Vec::new(),
        src: (src, 0),
    }
}

/// 본문 기본 스타일. 2026-12-22
fn base() -> Style {
    Style::default().fg(Color::White)
}

/// 테두리·기호처럼 뒤로 물러나야 하는 부분의 스타일. 2026-12-22
fn dim() -> Style {
    Style::default().fg(Color::Gray)
}

/// 문자열을 한 가지 스타일의 칸으로 바꾼다. 2026-12-22
fn cells(text: &str, style: Style) -> Vec<Cell> {
    text.chars().map(|c| (c, style, DECORATION)).collect()
}

/// 칸들이 화면에서 차지하는 폭(한글은 2칸). 2026-12-22
fn width_of(cells: &[Cell]) -> usize {
    cells.iter().map(|c| c.0).collect::<String>().width()
}

// ---------------------------------------------------------------- 블록

/// `rest` 가 원문 줄의 몇 번째 글자에서 시작하는지. `rest` 는 줄의 뒷부분이어야 한다. 2026-12-22
fn column_of(line: &SrcLine, rest: &str) -> usize {
    line.2.saturating_sub(rest.chars().count())
}

/// 줄 앞 공백 수. 2026-12-22
fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// 앞 공백이 3칸 이하일 때 공백을 뗀 나머지를 준다(제목·코드·인용·구분선). 2026-12-22
fn block_text(line: &str) -> Option<&str> {
    (indent_of(line) <= 3).then(|| line.trim_start_matches(' '))
}

/// 코드 블록 시작이면 (기호, 개수, 언어)를 준다. 2026-12-22
fn fence_open(line: &str) -> Option<(char, usize, &str)> {
    let s = block_text(line)?;
    let mark = s.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = s.trim_start_matches(mark);
    let count = s.len() - rest.len();
    // ``` 뒤에 ` 가 또 있으면 한 줄짜리 인라인 코드다.
    if count < 3 || rest.contains('`') {
        return None;
    }
    Some((mark, count, rest.split_whitespace().next().unwrap_or("")))
}

/// 코드 블록을 닫는 줄인지 본다. 2026-12-22
fn fence_close(line: &str, mark: char, count: usize) -> bool {
    block_text(line).is_some_and(|s| {
        let rest = s.trim_start_matches(mark);
        s.len() - rest.len() >= count && rest.trim().is_empty()
    })
}

/// 제목이면 (단계, 내용)을 준다. 끝의 닫는 `#` 은 앞에 공백이 있을 때만 뗀다. 2026-12-22
fn heading(line: &str) -> Option<(usize, &str)> {
    let s = block_text(line)?;
    let rest = s.trim_start_matches('#');
    let level = s.len() - rest.len();
    if !(1..=6).contains(&level) || !rest.starts_with(' ') {
        return None;
    }
    let text = rest.trim();
    let open = text.trim_end_matches('#');
    if open.is_empty() || open.ends_with(' ') {
        return Some((level, open.trim_end()));
    }
    Some((level, text))
}

/// `---`, `***`, `___` 구분선인지 본다. 2026-12-22
fn is_rule(line: &str) -> bool {
    let Some(s) = block_text(line) else {
        return false;
    };
    let Some(mark) = s.chars().next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    s.chars().all(|c| c == mark || c == ' ') && s.chars().filter(|c| *c == mark).count() >= 3
}

/// 인용이면 앞의 `>` 를 뗀 내용을 준다. 2026-12-22
fn quote_text(line: &str) -> Option<&str> {
    let s = block_text(line)?.strip_prefix('>')?;
    Some(s.strip_prefix(' ').unwrap_or(s))
}

/// 목록 항목이면 표식 정보를 준다. 2026-12-22
fn list_marker(line: &str) -> Option<Marker> {
    let indent = indent_of(line);
    let s = &line[indent..];
    let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (number, mark_len) = if digits == 0 {
        s.starts_with(['-', '*', '+']).then_some((None, 1))?
    } else {
        if digits > 9 || !s[digits..].starts_with(['.', ')']) {
            return None;
        }
        (Some(s[..digits].parse().ok()?), digits + 1)
    };
    let gap = indent_of(&s[mark_len..]);
    (gap > 0).then_some(Marker {
        indent,
        number,
        content: indent + mark_len + gap,
    })
}

/// 표의 한 칸. `starts` 는 (내용 안의 글자 위치, 앞 공백을 뺀 줄 안의 글자 위치)이다.
struct TableCell {
    text: String,
    starts: Vec<(usize, usize)>,
}

/// 표 한 줄을 칸으로 나눈다. `\|` 는 칸을 나누지 않는다. 2026-12-22
fn split_row(line: &str) -> Vec<TableCell> {
    let line = line.trim();
    let s = line.strip_prefix('|').unwrap_or(line);
    let first = usize::from(s.len() < line.len());
    let open = |at: usize| TableCell {
        text: String::new(),
        starts: vec![(0, at)],
    };
    let mut out = Vec::new();
    let mut cell = open(first);
    let mut len = 0;
    let mut chars = (first..).zip(s.chars()).peekable();
    while let Some((at, c)) = chars.next() {
        if c == '|' {
            // 줄 끝의 `|` 는 닫는 테두리라 새 칸을 만들지 않는다.
            if chars.peek().is_some() {
                out.push(std::mem::replace(&mut cell, open(at + 1)));
                len = 0;
            }
            continue;
        }
        if c == '\\' && chars.next_if(|n| n.1 == '|').is_some() {
            cell.starts.push((len, at + 1));
            cell.text.push('|');
        } else if len > 0 || c != ' ' {
            cell.text.push(c);
        } else {
            // 칸 앞의 공백은 건너뛴다.
            cell.starts[0].1 = at + 1;
            continue;
        }
        len += 1;
    }
    out.push(cell);
    for cell in &mut out {
        cell.text.truncate(cell.text.trim_end().len());
    }
    out
}

/// 표의 둘째 줄(`|---|:-:|`)이면 칸별 정렬을 준다. 2026-12-22
fn table_aligns(line: &str) -> Option<Vec<Align>> {
    if !line.contains('-') || !line.contains('|') {
        return None;
    }
    let row = split_row(line);
    if row.len() > MAX_COLUMNS {
        return None;
    }
    row.iter()
        .map(|TableCell { text: cell, .. }| {
            let (left, right) = (cell.starts_with(':'), cell.ends_with(':'));
            let dashes = cell.strip_prefix(':').unwrap_or(cell.as_str());
            let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
            if dashes.is_empty() || !dashes.chars().all(|c| c == '-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => Align::Center,
                (false, true) => Align::Right,
                _ => Align::Left,
            })
        })
        .collect()
}

/// `i` 번째 줄에서 표가 시작하면 정렬 정보를 준다. 2026-12-22
fn table_start(lines: &[SrcLine], i: usize) -> Option<Vec<Align>> {
    if !lines[i].1.contains('|') {
        return None;
    }
    table_aligns(&lines.get(i + 1)?.1)
}

/// 문단을 끊고 새 블록이 시작하는 줄인지 본다. 2026-12-22
fn starts_block(lines: &[SrcLine], i: usize) -> bool {
    let line = &lines[i].1;
    line.trim().is_empty()
        || fence_open(line).is_some()
        || heading(line).is_some()
        || is_rule(line)
        || quote_text(line).is_some()
        || list_marker(line).is_some()
        || table_start(lines, i).is_some()
}

/// 여러 줄을 블록으로 나눠 차례로 배치한다. 블록 사이는 한 줄 띄운다. 2026-12-22
/// 너무 깊이 중첩된 인용·목록은 문단으로 본다.
fn render_blocks(lines: &[SrcLine], width: usize, depth: usize, budget: &mut Budget) -> Vec<Row> {
    let width = width.max(MIN_WIDTH);
    let mut out: Vec<Row> = Vec::new();
    let mut i = 0;
    while i < lines.len() && budget.0 > 0 {
        let before = out.len();
        let (src, line) = (lines[i].0, &lines[i].1);
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        // 목록·인용 안에서는 원문에 빈 줄이 있을 때만 띄운다(하위 목록이 벌어지지 않게).
        let gap = depth == 0 || lines[i.saturating_sub(1)].1.trim().is_empty();
        if gap && !out.is_empty() {
            out.push(blank(src));
        }
        if let Some((mark, count, lang)) = fence_open(line) {
            i = render_code(lines, i, (mark, count, lang), width, &mut out);
        } else if let Some((level, text)) = heading(line) {
            let rest = line.trim_start().trim_start_matches('#').trim_start();
            let at = (src, column_of(&lines[i], rest));
            render_heading(level, text, at, width, &mut out);
            i += 1;
        } else if is_rule(line) {
            out.push(Row {
                cells: cells(&"─".repeat(width), dim()),
                src: (src, 0),
            });
            i += 1;
        } else if depth < MAX_DEPTH && quote_text(line).is_some() {
            i = render_quote(lines, i, (width, depth), budget, &mut out);
        } else if let Some(aligns) = table_start(lines, i) {
            i = render_table(lines, i, (&aligns, width), budget, &mut out);
        } else if let Some(marker) = list_marker(line).filter(|_| depth < MAX_DEPTH) {
            i = render_list(lines, i, &marker, (width, depth), budget, &mut out);
        } else {
            i = render_paragraph(lines, i, width, &mut out);
        }
        budget.spend(out[before..].iter().map(|r| r.cells.len() + ROW_COST).sum());
    }
    out
}

/// 앞 공백을 뺀 내용이 시작하는 원문 위치. 2026-12-22
fn line_start(line: &SrcLine) -> Pos {
    (line.0, column_of(line, line.1.trim_start()))
}

/// 이어지는 줄을 한 문단으로 합쳐 줄바꿈한다. 다음 블록의 위치를 준다. 2026-12-22
fn render_paragraph(lines: &[SrcLine], start: usize, width: usize, out: &mut Vec<Row>) -> usize {
    // 첫 줄은 무조건 문단에 넣는다(깊이 상한에 걸린 인용·목록에서도 앞으로 나아가게).
    let mut text = lines[start].1.trim().to_string();
    let mut starts = vec![(0, line_start(&lines[start]))];
    let mut len = text.chars().count();
    let mut i = start + 1;
    while i < lines.len() && !starts_block(lines, i) {
        let line = lines[i].1.trim();
        text.push(' ');
        text.push_str(line);
        starts.push((len + 1, line_start(&lines[i])));
        len += 1 + line.chars().count();
        i += 1;
    }
    push_wrapped(&inline(&text, base(), &starts), width, &starts, out);
    i
}

/// 제목을 단계별 색으로 그리고, 1·2단계는 아래에 줄을 긋는다. 2026-12-22
fn render_heading(level: usize, text: &str, at: Pos, width: usize, out: &mut Vec<Row>) {
    let (color, rule) = match level {
        1 => (Color::LightYellow, Some("═")),
        2 => (Color::LightCyan, Some("─")),
        3 => (Color::LightGreen, None),
        _ => (Color::White, None),
    };
    let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
    let starts = [(0, at)];
    push_wrapped(&inline(text, style, &starts), width, &starts, out);
    if let Some(rule) = rule {
        out.push(Row {
            cells: cells(&rule.repeat(width), Style::default().fg(color)),
            src: (at.0, 0),
        });
    }
}

/// 코드 블록 — 줄바꿈하지 않고 원문 그대로 둔다(긴 줄은 좌우 스크롤). 2026-12-22
/// 닫는 줄이 없으면 끝까지 코드로 본다.
fn render_code(
    lines: &[SrcLine],
    start: usize,
    (mark, count, lang): (char, usize, &str),
    width: usize,
    out: &mut Vec<Row>,
) -> usize {
    let title = if lang.is_empty() {
        "┌─".to_string()
    } else {
        format!("┌─ {lang} ")
    };
    let fill = width.saturating_sub(title.width());
    out.push(Row {
        cells: cells(&format!("{title}{}", "─".repeat(fill)), dim()),
        src: (lines[start].0, 0),
    });
    let code = Style::default().fg(Color::LightGreen);
    let mut i = start + 1;
    let mut last = lines[start].0;
    while i < lines.len() {
        let (src, line, _) = &lines[i];
        let start = (*src, column_of(&lines[i], line));
        i += 1;
        last = *src;
        if fence_close(line, mark, count) {
            break;
        }
        let mut row = cells("│ ", dim());
        row.extend(
            (0..)
                .zip(line.chars())
                .map(|(n, c)| (c, code, pack((start.0, start.1 + n)))),
        );
        out.push(Row {
            cells: row,
            src: (*src, 0),
        });
    }
    out.push(Row {
        cells: cells(&format!("└{}", "─".repeat(width.saturating_sub(1))), dim()),
        src: (last, 0),
    });
    i
}

/// `[!NOTE]` 같은 알림 상자의 이름과 색. 2026-12-22
fn callout(line: &str) -> Option<(&'static str, Color)> {
    let name = line.trim().strip_prefix("[!")?.strip_suffix(']')?;
    [
        ("Note", Color::LightBlue),
        ("Tip", Color::LightGreen),
        ("Important", Color::LightMagenta),
        ("Warning", Color::LightYellow),
        ("Caution", Color::LightRed),
    ]
    .into_iter()
    .find(|(label, _)| label.eq_ignore_ascii_case(name))
}

/// 인용과 알림 상자 — 왼쪽에 세로줄을 붙인다. 2026-12-22
fn render_quote(
    lines: &[SrcLine],
    start: usize,
    (width, depth): (usize, usize),
    budget: &mut Budget,
    out: &mut Vec<Row>,
) -> usize {
    let mut inner: Vec<SrcLine> = Vec::new();
    let mut i = start;
    while let Some(text) = lines.get(i).and_then(|l| quote_text(&l.1)) {
        inner.push((lines[i].0, text.to_string(), lines[i].2));
        i += 1;
    }
    let mut bar = cells("│ ", dim());
    if let Some((label, color)) = callout(&inner[0].1) {
        let style = Style::default().fg(color);
        bar = cells("▌ ", style);
        let mut row = bar.clone();
        row.extend(cells(label, style.add_modifier(Modifier::BOLD)));
        out.push(Row {
            cells: row,
            src: (inner[0].0, 0),
        });
        inner.remove(0);
    }
    for mut row in render_blocks(&inner, width.saturating_sub(2), depth + 1, budget) {
        row.cells.splice(0..0, bar.iter().copied());
        out.push(row);
    }
    i
}

/// 한 목록 항목에 속한 줄을 모은다. (내용, 다음 위치, 빈 줄이 끼었는지)를 준다. 2026-12-22
fn collect_item(lines: &[SrcLine], start: usize, marker: &Marker) -> (Vec<SrcLine>, usize, bool) {
    let (first, text, len) = &lines[start];
    let mut item = vec![(*first, text[marker.content..].to_string(), *len)];
    let mut loose = false;
    let mut i = start + 1;
    while i < lines.len() {
        let (src, line, len) = &lines[i];
        if line.trim().is_empty() {
            let mut next = i;
            while next < lines.len() && lines[next].1.trim().is_empty() {
                next += 1;
            }
            // 빈 줄 다음이 더 들여쓴 줄이면 같은 항목이 이어진다.
            let Some(after) = lines.get(next) else {
                return (item, next, loose);
            };
            let indent = indent_of(&after.1);
            if indent <= marker.indent {
                let same = list_marker(&after.1).is_some_and(|m| {
                    m.indent == marker.indent && m.number.is_some() == marker.number.is_some()
                });
                return (item, if same { next } else { i }, loose || same);
            }
            item.extend((i..next).map(|k| (lines[k].0, String::new(), 0)));
            loose = true;
            i = next;
            continue;
        }
        let indent = indent_of(line);
        if indent > marker.indent {
            item.push((*src, line[indent.min(marker.content)..].to_string(), *len));
        } else if !starts_block(lines, i) {
            item.push((*src, line.trim_start().to_string(), *len));
        } else {
            break;
        }
        i += 1;
    }
    (item, i, loose)
}

/// `[ ]` / `[x]` 할 일 표시면 (완료 여부, 나머지)를 준다. 2026-12-22
fn task_box(text: &str) -> Option<(bool, &str)> {
    let done = match text.get(..4)? {
        "[ ] " => false,
        "[x] " | "[X] " => true,
        _ => return None,
    };
    Some((done, text[4..].trim_start()))
}

/// 목록 — 이어지는 줄은 글머리 기호만큼 들여쓴다. 다음 블록의 위치를 준다. 2026-12-22
fn render_list(
    lines: &[SrcLine],
    start: usize,
    first: &Marker,
    (width, depth): (usize, usize),
    budget: &mut Budget,
    out: &mut Vec<Row>,
) -> usize {
    let mut items = Vec::new();
    let mut loose = false;
    let mut i = start;
    while i < lines.len() {
        let Some(marker) = list_marker(&lines[i].1).filter(|m| {
            m.indent == first.indent
                && m.number.is_some() == first.number.is_some()
                && !is_rule(&lines[i].1)
        }) else {
            break;
        };
        let (item, next, gap) = collect_item(lines, i, &marker);
        items.push(item);
        loose |= gap;
        i = next;
    }
    let last_number = first.number.unwrap_or(0) + items.len() as u64;
    let number_width = last_number.saturating_sub(1).to_string().len();
    for (k, mut item) in items.into_iter().enumerate() {
        let src = item[0].0;
        if loose && k > 0 {
            out.push(blank(src));
        }
        let bullet = match first.number {
            Some(n) => format!("{:>number_width$}. ", n + k as u64),
            None => format!("{} ", ["•", "◦", "▪"][depth % 3]),
        };
        let mut lead = cells(&bullet, Style::default().fg(Color::LightCyan));
        let boxed = task_box(&item[0].1).map(|(done, rest)| (done, rest.to_string()));
        if let Some((done, rest)) = boxed {
            let (mark, color) = if done {
                ("[x] ", Color::LightGreen)
            } else {
                ("[ ] ", Color::Gray)
            };
            lead = cells(mark, Style::default().fg(color));
            item[0].1 = rest;
        }
        let pad = width_of(&lead);
        let mut rows = render_blocks(&item, width.saturating_sub(pad), depth + 1, budget);
        if rows.is_empty() {
            rows.push(blank(src));
        }
        let rest = cells(&" ".repeat(pad), base());
        for (n, mut row) in rows.into_iter().enumerate() {
            let prefix = if n == 0 { &lead } else { &rest };
            row.cells.splice(0..0, prefix.iter().copied());
            out.push(row);
        }
    }
    i
}

// ---------------------------------------------------------------- 표

/// 칸마다 필요한 폭을 화면 폭에 맞춰 줄인다. 2026-12-22
/// 좁은 칸은 그대로 두고 넓은 칸끼리 남은 폭을 나눈다.
fn fit_columns(natural: &[usize], width: usize) -> Vec<usize> {
    let n = natural.len();
    let avail = width.saturating_sub(3 * n + 1).max(n * MIN_CELL);
    let mut out = natural.to_vec();
    if natural.iter().sum::<usize>() <= avail {
        return out;
    }
    let mut wide: Vec<usize> = (0..n).collect();
    let mut left = avail;
    loop {
        let share = left / wide.len().max(1);
        let before = wide.len();
        wide.retain(|&c| {
            let keep = natural[c] > share;
            if !keep {
                left -= natural[c];
            }
            keep
        });
        if wide.len() == before || wide.is_empty() {
            break;
        }
    }
    for (k, &c) in wide.iter().enumerate() {
        out[c] = left / wide.len() + usize::from(k < left % wide.len());
    }
    out
}

/// 표의 가로줄(`├─┼─┤` 등). 2026-12-22
fn table_rule(widths: &[usize], (left, mid, right): (char, char, char), src: usize) -> Row {
    let body: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
    Row {
        cells: cells(
            &format!("{left}{}{right}", body.join(&mid.to_string())),
            dim(),
        ),
        src: (src, 0),
    }
}

/// 해석한 표 한 행.
struct TableRow {
    src: usize,
    cells: Vec<Vec<Cell>>,
}

/// 원문 한 줄을 `columns` 칸짜리 표 행으로 해석한다. 2026-12-22
fn parse_table_row(line: &SrcLine, columns: usize, style: Style) -> TableRow {
    let row = split_row(&line.1);
    let (src, column) = line_start(line);
    let parse = |cell: &TableCell| {
        let starts: Vec<(usize, Pos)> = cell
            .starts
            .iter()
            .map(|(n, at)| (*n, (src, column + at)))
            .collect();
        inline(&cell.text, style, &starts)
    };
    TableRow {
        src,
        cells: (0..columns)
            .map(|c| row.get(c).map(parse).unwrap_or_default())
            .collect(),
    }
}

/// 표 한 행을 그린다. 칸이 좁으면 칸 안에서 줄바꿈한다. 2026-12-22
/// 둘째 줄부터의 위치는 가장 길게 나뉜 칸의 글자로 정한다.
fn table_row(row: &TableRow, widths: &[usize], aligns: &[Align]) -> Vec<Row> {
    let wrapped: Vec<Vec<Vec<Cell>>> = row
        .cells
        .iter()
        .zip(widths)
        .map(|(cell, w)| wrap(cell, *w))
        .collect();
    let tallest = (0..wrapped.len()).max_by_key(|c| wrapped[*c].len());
    let height = tallest.map_or(1, |c| wrapped[c].len());
    (0..height)
        .map(|n| {
            let mut line = cells("│", dim());
            for (c, w) in widths.iter().enumerate() {
                let part = wrapped[c].get(n).map(Vec::as_slice).unwrap_or(&[]);
                let gap = w.saturating_sub(width_of(part));
                let before = match aligns[c] {
                    Align::Left => 0,
                    Align::Center => gap / 2,
                    Align::Right => gap,
                };
                line.extend(cells(&" ".repeat(before + 1), base()));
                line.extend_from_slice(part);
                line.extend(cells(&" ".repeat(gap - before + 1), base()));
                line.extend(cells("│", dim()));
            }
            let at = tallest.filter(|_| n > 0).map_or(0, |c| {
                wrapped[c][n].first().map_or(0, |cell| cell.2 .1 as usize)
            });
            Row {
                cells: line,
                src: (row.src, at),
            }
        })
        .collect()
}

/// 표 — 행의 칸 수는 머리글에 맞춘다. 다음 블록의 위치를 준다. 2026-12-22
fn render_table(
    lines: &[SrcLine],
    start: usize,
    (aligns, width): (&[Align], usize),
    budget: &mut Budget,
    out: &mut Vec<Row>,
) -> usize {
    let head = base().fg(Color::LightYellow).add_modifier(Modifier::BOLD);
    let columns = split_row(&lines[start].1).len().min(MAX_COLUMNS);
    let mut aligns = aligns.to_vec();
    aligns.resize(columns, Align::Left);
    let mut rows = vec![parse_table_row(&lines[start], columns, head)];
    let mut i = start + 2;
    while i < lines.len() && lines[i].1.contains('|') && budget.spend(columns) {
        rows.push(parse_table_row(&lines[i], columns, base()));
        i += 1;
    }
    let natural: Vec<usize> = (0..columns)
        .map(|c| {
            rows.iter()
                .map(|r| width_of(&r.cells[c]))
                .max()
                .unwrap_or(0)
        })
        .map(|w| w.max(1))
        .collect();
    let widths = fit_columns(&natural, width);
    // 칸 안에서 줄이 나뉘면 행 경계가 헷갈리므로 행마다 줄을 긋는다.
    let ruled = widths != natural;
    out.push(table_rule(&widths, ('┌', '┬', '┐'), lines[start].0));
    let row_cells = widths.iter().map(|w| w + 3).sum::<usize>();
    for (k, row) in rows.iter().enumerate() {
        if !budget.spend(row_cells) {
            break;
        }
        if k == 1 || (k > 1 && ruled) {
            out.push(table_rule(&widths, ('├', '┼', '┤'), row.src));
        }
        out.extend(table_row(row, &widths, &aligns));
    }
    out.push(table_rule(&widths, ('└', '┴', '┘'), lines[i - 1].0));
    i
}

// ---------------------------------------------------------------- 인라인

/// 한 문단의 글자에 강조·코드·링크 스타일을 입힌다. 2026-12-22
fn inline(text: &str, style: Style, starts: &Starts) -> Vec<Cell> {
    let mut out = Vec::new();
    emphasis(&tokenize(text, starts), style, 0, &mut out);
    out
}

/// `i` 부터 같은 글자가 이어지는 개수(코드·이스케이프는 세지 않는다). 2026-12-22
fn run_len(toks: &[Tok], i: usize) -> usize {
    toks[i..]
        .iter()
        .take_while(|t| !t.literal && t.ch == toks[i].ch)
        .count()
}

/// 코드 스팬과 `\*` 를 먼저 골라내 문법 기호로 해석되지 않게 한다. 2026-12-22
fn tokenize(text: &str, starts: &Starts) -> Vec<Tok> {
    let chars: Vec<char> = text.chars().collect();
    let ticks = |i: usize| chars[i..].iter().take_while(|c| **c == '`').count();
    let mut out = Vec::with_capacity(chars.len());
    let mut k = 0;
    let mut push = |ch: char, literal: bool, code: bool, at: usize| {
        // 위치는 앞으로만 나아가므로 지금 원문 줄에서 이어서 찾는다.
        while starts.get(k + 1).is_some_and(|s| s.0 <= at) {
            k += 1;
        }
        let (from, (line, column)) = starts[k];
        let at = pack((line, column + at - from));
        out.push(Tok {
            ch,
            literal,
            code,
            at,
        });
    };
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && chars.get(i + 1).is_some_and(char::is_ascii_punctuation) {
            push(chars[i + 1], true, false, i + 1);
            i += 2;
            continue;
        }
        if chars[i] != '`' {
            push(chars[i], false, false, i);
            i += 1;
            continue;
        }
        let n = ticks(i);
        let start = i + n;
        let limit = chars.len().min(start + SCAN_LIMIT);
        let mut j = start;
        while j < limit {
            let m = ticks(j);
            if m == n {
                break;
            }
            j += m.max(1);
        }
        if j >= limit {
            (0..n).for_each(|k| push('`', true, false, i + k));
            i = start;
            continue;
        }
        let mut code = &chars[start..j];
        let mut from = start;
        if code.len() > 2 && code[0] == ' ' && code[code.len() - 1] == ' ' {
            code = &code[1..code.len() - 1];
            from += 1;
        }
        (from..)
            .zip(code)
            .for_each(|(at, c)| push(*c, true, true, at));
        i = j + n;
    }
    out
}

/// 여는 기호가 될 수 있는지 본다 — 단어 안의 `_` 등은 강조가 아니다. 2026-12-22
fn can_open(toks: &[Tok], i: usize, n: usize) -> bool {
    let Some(next) = toks.get(i + n) else {
        return false;
    };
    let prev = i.checked_sub(1).map(|p| toks[p].ch);
    let after_word = match (toks[i].ch, n) {
        ('_', 1..=3) => prev.is_some_and(char::is_alphanumeric),
        ('*', 1) | ('=', 2) => prev.is_some_and(|c| c.is_ascii_alphanumeric()),
        ('*', 2..=3) | ('~', 2) => false,
        _ => return false,
    };
    next.ch != ' ' && !after_word
}

/// 짝이 되는 닫는 기호의 위치를 찾는다. 2026-12-22
/// `**굵게 *기울임***` 처럼 붙어 있으면 뒤쪽 기호를 바깥 강조가 가져간다.
/// 못 찾으면 Err 로 살펴본 끝을 준다 — 같은 기호는 거기서부터 다시 찾으면 된다.
fn find_close(toks: &[Tok], from: usize, ch: char, n: usize) -> Result<usize, usize> {
    let limit = toks.len().min(from + SCAN_LIMIT);
    let mut j = from;
    while j < limit {
        if toks[j].literal || toks[j].ch != ch {
            j += 1;
            continue;
        }
        let run = run_len(toks, j);
        let at = j + run - n.min(run);
        let inside_word = ch == '_' && toks.get(j + run).is_some_and(|t| t.ch.is_alphanumeric());
        if (run == n || (run == 3 && n < 3)) && at > from && toks[j - 1].ch != ' ' && !inside_word {
            return Ok(at);
        }
        j += run;
    }
    Err(j)
}

/// 여는 괄호마다 짝이 되는 닫는 괄호의 위치를 한 번에 구한다. 2026-12-22
fn match_brackets(toks: &[Tok]) -> Vec<Option<usize>> {
    if !toks.iter().any(|t| !t.literal && t.ch == '[') {
        return Vec::new();
    }
    let mut pairs = vec![None; toks.len()];
    let (mut square, mut round) = (Vec::new(), Vec::new());
    for (i, t) in toks.iter().enumerate().filter(|(_, t)| !t.literal) {
        let open = match t.ch {
            '[' => {
                square.push(i);
                None
            }
            '(' => {
                round.push(i);
                None
            }
            ']' => square.pop(),
            ')' => round.pop(),
            _ => None,
        };
        if let Some(open) = open {
            pairs[open] = Some(i);
        }
    }
    pairs
}

/// `[글자](주소)` 를 해석해 (글자 끝, 주소의 범위, 닫는 괄호)를 준다. `i` 는 `[` 위치. 2026-12-22
fn parse_link(
    toks: &[Tok],
    pairs: &[Option<usize>],
    i: usize,
) -> Option<(usize, std::ops::Range<usize>, usize)> {
    let end = (*pairs.get(i)?)?;
    toks.get(end + 1).filter(|t| !t.literal && t.ch == '(')?;
    let close = pairs[end + 1]?;
    // 주소 뒤의 "제목" 은 보여 주지 않는다.
    let is_space = |k: &usize| toks[*k].ch.is_whitespace();
    let mut from = (end + 2..close).find(|k| !is_space(k))?;
    let mut to = (from..close).find(is_space).unwrap_or(close);
    while from < to && toks[from].ch == '<' {
        from += 1;
    }
    while from < to && toks[to - 1].ch == '>' {
        to -= 1;
    }
    Some((end, from..to, close))
}

/// 덧붙인 글자에 원문 위치를 매긴다. 2026-12-22
fn place(at: At) -> impl Fn(Cell) -> Cell {
    move |(ch, style, _)| (ch, style, at)
}

/// 링크·이미지면 그려 넣고 다음 위치를 준다. 2026-12-22
/// 터미널에서는 누를 수 없으므로 문서 안 링크(`#`)가 아니면 주소를 함께 보여 준다.
fn push_link(
    toks: &[Tok],
    pairs: &[Option<usize>],
    i: usize,
    style: Style,
    depth: usize,
    out: &mut Vec<Cell>,
) -> Option<usize> {
    let image = toks[i].ch == '!';
    let open = i + usize::from(image);
    if toks.get(open).is_none_or(|t| t.literal || t.ch != '[') {
        return None;
    }
    let (end, url, close) = parse_link(toks, pairs, open)?;
    let url = &toks[url];
    let label = &toks[open + 1..end];
    if image {
        out.extend(cells("[image: ", dim()).into_iter().map(place(toks[i].at)));
        out.extend(label.iter().map(|t| (t.ch, style, t.at)));
        out.extend(cells("]", dim()).into_iter().map(place(toks[end].at)));
    } else {
        let link = style
            .fg(Color::LightCyan)
            .add_modifier(Modifier::UNDERLINED);
        emphasis(label, link, depth + 1, out);
    }
    let same = label.iter().map(|t| t.ch).eq(url.iter().map(|t| t.ch));
    if !same && url.first().is_none_or(|t| t.ch != '#') {
        out.extend(cells(" (", dim()).into_iter().map(place(toks[end].at)));
        out.extend(url.iter().map(|t| (t.ch, dim(), t.at)));
        out.extend(cells(")", dim()).into_iter().map(place(toks[close].at)));
    }
    Some(close + 1)
}

/// 강조 기호를 풀어 스타일을 입힌다. 짝이 없으면 기호를 글자로 남긴다. 2026-12-22
fn emphasis(toks: &[Tok], style: Style, depth: usize, out: &mut Vec<Cell>) {
    let pairs = match_brackets(toks);
    // 짝이 없던 (기호, 개수)를 어디까지 살펴봤는지 — 같은 곳을 되풀이해 찾지 않는다.
    let mut searched: Vec<((char, usize), usize)> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if t.literal || !matches!(t.ch, '*' | '_' | '~' | '=' | '[' | '!') {
            let s = if t.code {
                style.fg(Color::LightGreen)
            } else {
                style
            };
            out.push((t.ch, s, t.at));
            i += 1;
            continue;
        }
        if matches!(t.ch, '[' | '!') {
            let next = (depth < MAX_INLINE_DEPTH)
                .then(|| push_link(toks, &pairs, i, style, depth, out))
                .flatten();
            if next.is_none() {
                out.push((t.ch, style, t.at));
            }
            i = next.unwrap_or(i + 1);
            continue;
        }
        let n = run_len(toks, i);
        let key = (t.ch, n);
        let mut close = None;
        if depth < MAX_INLINE_DEPTH && can_open(toks, i, n) {
            let seen = searched.iter().position(|s| s.0 == key);
            let from = seen.map_or(i + n, |s| searched[s].1.max(i + n));
            match (find_close(toks, from, t.ch, n), seen) {
                (Ok(at), _) => close = Some(at),
                (Err(end), Some(s)) => searched[s].1 = end,
                (Err(end), None) => searched.push((key, end)),
            }
        }
        let Some(close) = close else {
            out.extend(toks[i..i + n].iter().map(|t| (t.ch, style, t.at)));
            i += n;
            continue;
        };
        let inner = match (t.ch, n) {
            // 취소선을 못 그리는 터미널에서도 구분되게 색도 흐리게 한다.
            ('~', _) => style.fg(Color::Gray).add_modifier(Modifier::CROSSED_OUT),
            ('=', _) => style.fg(Color::Black).bg(Color::Yellow),
            (_, 1) => style.add_modifier(Modifier::ITALIC),
            (_, 2) => style.add_modifier(Modifier::BOLD),
            _ => style.add_modifier(Modifier::BOLD | Modifier::ITALIC),
        };
        emphasis(&toks[i + n..close], inner, depth + 1, out);
        i = close + n;
    }
}

// ---------------------------------------------------------------- 줄바꿈

/// 줄바꿈한 결과를 출력에 붙인다. 2026-12-22
/// 원문 줄의 첫 글자에서 시작하는 줄은 앞 기호까지 보이게 글자 위치를 0 으로 둔다.
fn push_wrapped(text: &[Cell], width: usize, starts: &Starts, out: &mut Vec<Row>) {
    out.extend(wrap(text, width).into_iter().enumerate().map(|(n, cells)| {
        let first = cells.first().map_or(pack(starts[0].1), |c| c.2);
        let src = (first.0 as usize, first.1 as usize);
        let k = starts.partition_point(|s| s.1 <= src);
        let opens = n == 0 || k.checked_sub(1).is_some_and(|k| starts[k].1 == src);
        Row {
            src: (src.0, if opens { 0 } else { src.1 }),
            cells,
        }
    }));
}

/// 표시 폭에 맞춰 공백에서 줄을 바꾸고, 한 줄보다 긴 낱말은 중간에서 자른다. 2026-12-22
fn wrap(text: &[Cell], width: usize) -> Vec<Vec<Cell>> {
    let mut out: Vec<Vec<Cell>> = Vec::new();
    let mut line: Vec<Cell> = Vec::new();
    let mut used = 0usize;
    for &cell in text {
        let w = cell.0.width().unwrap_or(0);
        if used + w > width && !line.is_empty() {
            if cell.0 == ' ' {
                out.push(std::mem::take(&mut line));
                used = 0;
                continue;
            }
            let rest = match line.iter().rposition(|c| c.0 == ' ') {
                Some(p) if p > 0 => line.split_off(p + 1),
                _ => Vec::new(),
            };
            while line.last().is_some_and(|c| c.0 == ' ') {
                line.pop();
            }
            out.push(std::mem::replace(&mut line, rest));
            used = line.iter().map(|c| c.0.width().unwrap_or(0)).sum();
        }
        if cell.0 == ' ' && line.is_empty() {
            continue;
        }
        line.push(cell);
        used += w;
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 원문을 정리해 줄 목록으로 만든다. 2026-12-22
    fn show(text: &str, width: usize) -> Vec<MdLine> {
        let source: Vec<String> = text.lines().map(str::to_string).collect();
        render(&source, width).unwrap()
    }

    /// 화면 글자만 뽑는다. 2026-12-22
    fn texts(text: &str, width: usize) -> Vec<String> {
        show(text, width).into_iter().map(|l| l.text).collect()
    }

    /// 보이는 글자 `part` 에 입힌 스타일을 찾는다. 2026-12-22
    fn style_of(text: &str, part: &str) -> Style {
        for line in show(text, 80) {
            if let Some(at) = line.text.find(part) {
                let mut skip = line.text[..at].chars().count();
                for (n, style) in line.runs {
                    if skip < n {
                        return style;
                    }
                    skip -= n;
                }
            }
        }
        panic!("{part} not found in {text}");
    }

    /// 확장자로만 마크다운을 알아본다. 2026-12-22
    #[test]
    fn names_are_matched_by_extension() {
        assert!(is_markdown_name("~/a/README.MD"));
        assert!(is_markdown_name("x.markdown"));
        assert!(!is_markdown_name("md"));
        assert!(!is_markdown_name("a.md.txt"));
    }

    /// 강조 기호는 사라지고 스타일이 된다. 2026-12-22
    #[test]
    fn inline_markers_become_styles() {
        assert_eq!(
            texts("**굵게**와 *기울임* ~~취소~~ ==표시== `*.txt`", 80),
            ["굵게와 기울임 취소 표시 *.txt"]
        );
        assert!(style_of("a **굵게**", "굵게")
            .add_modifier
            .contains(Modifier::BOLD));
        let both = style_of("**굵게 *기울임***", "기울임").add_modifier;
        assert!(both.contains(Modifier::BOLD | Modifier::ITALIC));
        assert_eq!(texts("**굵게 *기울임***", 80), ["굵게 기울임"]);
    }

    /// 강조가 아닌 기호는 글자로 남는다. 2026-12-22
    #[test]
    fn literal_markers_are_kept() {
        for s in [
            "copy_file_local",
            "2 * 3 * 4",
            "a == b",
            "**열림",
            "a`b",
            "[x] y",
        ] {
            assert_eq!(texts(s, 80), [s]);
        }
        assert_eq!(texts(r"\*그대로\*", 80), ["*그대로*"]);
        assert_eq!(texts("# C#", 9)[0], "C#");
    }

    /// 링크와 그림은 주소를 함께 보여 준다. 2026-12-22
    #[test]
    fn links_show_their_address() {
        assert_eq!(
            texts("[문서](https://a.b/c_(d)) [위](#top) ![그림](x.png)", 80),
            ["문서 (https://a.b/c_(d)) 위 [image: 그림] (x.png)"]
        );
    }

    /// 중첩 목록과 내어쓰기. 2026-12-22
    #[test]
    fn lists_nest_and_keep_hanging_indent() {
        let out = texts("- one two three\n  - [x] done\n- b\n\n3. x\n4. y", 10);
        assert_eq!(
            out,
            [
                "• one two",
                "  three",
                "  [x] done",
                "• b",
                "",
                "3. x",
                "4. y"
            ]
        );
    }

    /// 코드는 그대로 두고, 닫지 않으면 끝까지 코드다. 2026-12-22
    #[test]
    fn code_is_verbatim_and_may_stay_open() {
        let out = texts("```rust title=x\n**a**  b\n\n# c", 12);
        assert_eq!(
            out,
            ["┌─ rust ────", "│ **a**  b", "│ ", "│ # c", "└───────────"]
        );
    }

    /// 인용과 알림 상자의 세로줄. 2026-12-22
    #[test]
    fn quotes_and_callouts_have_a_bar() {
        assert_eq!(
            texts("> [!WARNING]\n> 조심\n\n> a\n> > b", 20),
            ["▌ Warning", "▌ 조심", "", "│ a", "│ │ b"]
        );
    }

    /// 한글이 든 표의 칸이 맞는다. 2026-12-22
    #[test]
    fn korean_tables_line_up() {
        let src = "| 이름 | n |\n|:--|--:|\n| 가나다 | 1 | 남음 |\n| a\\|b |";
        let out = texts(src, 40);
        assert_eq!(out[1], "│ 이름   │ n │");
        assert_eq!(out[3], "│ 가나다 │ 1 │");
        assert_eq!(out[4], "│ a|b    │   │");
        assert!(out.iter().all(|l| l.width() == out[0].width()));
    }

    /// 넓은 표는 칸 안에서 줄을 바꾼다. 2026-12-22
    #[test]
    fn wide_tables_wrap_inside_cells() {
        let src = "| # | 내용 |\n|---|---|\n| 1 | 아주 긴 설명이 여러 줄로 나뉘어야 합니다 |";
        let out = texts(src, 24);
        assert!(out.len() > 6, "{out:?}");
        assert!(out.iter().all(|l| l.width() == 24), "{out:?}");
    }

    /// 출력이 폭발하는 문서는 정리를 포기한다. 2026-12-22
    #[test]
    fn documents_that_blow_up_are_left_as_source() {
        let head = format!("{}\n{}\n", "|a".repeat(30), "|-".repeat(30));
        let wide = format!("|{}|\n|-|\n", "a".repeat(300));
        for (head, unit) in [
            (head.as_str(), "|\n"),
            (wide.as_str(), "|x\n"),
            ("", "---\n"),
            ("", "# a\n"),
            ("", "> ---\n"),
            ("- ```\n", "\n"),
        ] {
            let text = head.to_string() + &unit.repeat(1_000_000 / unit.len()) + "  x";
            let source: Vec<String> = text.lines().map(str::to_string).collect();
            assert!(render(&source, 200).is_none(), "{unit:?}");
        }
    }

    /// BOM 이 있어도 첫 제목을 알아본다. 2026-12-22
    #[test]
    fn byte_order_mark_does_not_hide_the_first_heading() {
        assert_eq!(texts("\u{FEFF}# 제목", 10)[0], "제목");
    }

    /// 문단은 표시 폭을 넘지 않고 글자를 잃지 않는다. 2026-12-22
    #[test]
    fn paragraphs_wrap_to_display_width() {
        let text =
            "한글 문장은 두 칸씩 차지하므로 폭 계산이 중요하다 averyveryverylongwordwithoutspaces";
        for width in [8, 20, 40] {
            let out = texts(text, width);
            assert!(out.iter().all(|l| l.width() <= width), "{out:?}");
            let joined: String = out.concat().replace(' ', "");
            assert_eq!(joined, text.replace(' ', ""));
        }
    }

    /// 악의적인 입력에도 넘치거나 멈추지 않는다. 2026-12-22
    #[test]
    fn hostile_input_finishes() {
        let mut inputs = vec![">".repeat(20_000), "- ".repeat(20_000)];
        for unit in ["*a ", "[", "`a``", "_a", "![", "**a*", "|"] {
            inputs.push(unit.repeat(20_000));
        }
        inputs.push(
            (0..500)
                .map(|n| format!("{}- x\n", " ".repeat(n)))
                .collect(),
        );
        inputs.push(format!("{}\n{}", "|a".repeat(5000), "|-".repeat(5000)));
        for text in inputs {
            assert!(!show(&text, 40).is_empty());
        }
        assert_eq!(texts("", 40), [""]);
        assert_eq!(texts("- \n>", 40)[0], "• ");
    }

    /// 원문 줄 번호는 뒤로 가지 않는다(위치 유지의 전제). 2026-12-22
    #[test]
    fn source_lines_never_go_backwards() {
        let text = "\n# t\n\n- a\n  - b\n\n  c\n\n> q\n\n|a|b|\n|-|-|\n|1|2|\n\n```\nx\n```\nend";
        let out = show(text, 30);
        assert!(out.windows(2).all(|w| w[0].src <= w[1].src));
    }

    /// 화면 줄이 가리키는 원문 위치에 그 줄의 첫 낱말이 있다(앞 기호·들여쓰기 포함). 2026-12-22
    #[test]
    fn wrapped_rows_know_where_they_start() {
        let words = |from: usize| -> String {
            (from..from + 30)
                .map(|n| format!("**w{n}** 가나{n} `c{n}` "))
                .collect()
        };
        let inputs = [
            format!("{}\n   {}", words(100), words(200)),
            format!("## {}", words(100)),
            format!("- a\n  - [x] {}\n    {}", words(100), words(200)),
            format!("> > {}\n> {}", words(100), words(200)),
            format!("  | a | b |\n|-|-|\n| x y | {}|", words(100)),
            format!("[{}](http://{}) end", words(100), "x".repeat(200)),
        ];
        for text in inputs {
            let source: Vec<Vec<char>> = text.lines().map(|l| l.chars().collect()).collect();
            for width in [24, 40, 77] {
                let mut checked = 0;
                for line in show(&text, width).iter().filter(|l| l.src.1 > 0) {
                    let Some(word) = line
                        .text
                        .split([' ', '│'])
                        .find(|w| w.starts_with(['w', 'c', '가', 'x']))
                    else {
                        continue;
                    };
                    let rest: String = source[line.src.0][line.src.1..].iter().collect();
                    let at = rest.find(word).unwrap_or(usize::MAX);
                    assert!(at < 12, "{width}: {} / {rest}", line.text);
                    checked += 1;
                }
                assert!(checked > 2, "{width}: {text}");
            }
        }
    }

    /// 화면의 글자마다 가리키는 원문 위치에 같은 글자가 있다. 2026-12-22
    #[test]
    fn every_character_points_at_its_source() {
        let text = concat!(
            "\u{FEFF}# 제목 **굵게** `코드` #\n\n",
            "  문단 *하나* [글](<http://a/b> \"t\") \\*별\\* `` a`b ``\n   이어지는 줄 ~~지움~~ ==표시==\n\n",
            "- 목록 **a** b\n  - [x] 할 일 [c](d) 그리고 긴 글이 이어져 줄이 나뉜다\n    둘째 줄\n늘어진 줄\n\n",
            "> > 인용 _q_ 둘\n> 셋\n\n> [!NOTE]\n> 알림 글\n\n",
            "  | 가 | b \\| c |\n|-|-|\n|  x \\| `y` \\| z  | 긴 칸의 글이 여러 줄로 나뉘어 배치된다 \\| 끝 |\n\n",
            "```rs\n  let a = 1; // 글\n```\n\n1. 하나\n2. 둘 <b>\n",
        );
        let source: Vec<Vec<char>> = text.lines().map(|l| l.chars().collect()).collect();
        for width in [20, 34, 80] {
            let mut checked = 0;
            for line in show(text, width) {
                for (n, c) in line.text.chars().enumerate() {
                    let Some((row, column)) = source_of(&line.spans, n) else {
                        assert!(!('가'..='힣').contains(&c), "{c}: {}", line.text);
                        continue;
                    };
                    // 줄을 이어 붙인 공백과 링크 주소를 감싼 괄호만 원문과 다르다.
                    if !matches!(c, ' ' | '(' | ')') {
                        assert_eq!(source[row].get(column), Some(&c), "{width}: {}", line.text);
                        checked += 1;
                    }
                }
            }
            assert!(checked > 100, "{width}: {checked}");
        }
    }
}
