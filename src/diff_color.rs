//! 파일 비교 화면의 글자 색 — 뷰어(F2)와 같은 규칙으로 칠한다. (26-12-31)
//!
//! 뷰어처럼 탭을 공백 네 칸으로 바꾼 글을 해석한 뒤, 그 색을 비교 화면의 글(탭은 `\t`, 깨진
//! 바이트는 `\xNN`)에 옮긴다. 마크다운은 줄이 어긋나지 않게 원문 그대로 두고, 정리한 화면에서
//! 쓰는 색만 원문의 같은 글자에 입힌다.

use ratatui::style::{Color, Modifier, Style};

use crate::diff::shown_width;
use crate::markdown;
use crate::syntax::CodeView;

/// 한쪽 파일의 색.
#[derive(Clone)]
pub struct SideColors {
    /// 해석할 글 — 줄 끝을 떼고 탭을 공백으로 바꾼 것.
    text: Vec<String>,
    by: By,
}

/// 색을 정하는 방법 — 코드는 그릴 때 해석하고, 마크다운은 줄마다 미리 구해 둔다.
#[derive(Clone)]
enum By {
    Code(CodeView),
    Markdown(Vec<Vec<(usize, Style)>>),
}

/// 줄 끝(`\n`, `\r\n`)을 뗀 내용. (26-12-31)
fn body_of(line: &[u8]) -> &[u8] {
    let body = line.strip_suffix(b"\n").unwrap_or(line);
    match body.strip_suffix(b"\r") {
        Some(rest) if body.len() < line.len() => rest,
        _ => body,
    }
}

/// 뷰어가 해석하는 글로 바꾼다. (26-12-31)
fn viewer_text(line: &[u8]) -> String {
    String::from_utf8_lossy(body_of(line)).replace('\t', "    ")
}

impl SideColors {
    /// 뷰어가 색을 입히는 파일이면 색을 준비한다. 아니면 None. (26-12-31)
    pub fn new(name: &str, bytes: &[u8], lines: &[Vec<u8>]) -> Option<SideColors> {
        let first = viewer_text(lines.first()?);
        let md = markdown::is_markdown_name(name);
        let code = CodeView::for_file(name, &first);
        if (!md && code.is_none()) || crate::viewer::looks_binary(bytes) {
            return None;
        }
        let text: Vec<String> = lines.iter().map(|l| viewer_text(l)).collect();
        let by = if md {
            if bytes.len() > markdown::RENDER_LIMIT {
                return None;
            }
            By::Markdown(markdown::source_styles(&text)?)
        } else {
            By::Code(code?)
        };
        Some(SideColors { text, by })
    }

    /// `end` 줄 앞까지 해석해 둔다(그리기 직전에 부른다). (26-12-31)
    pub fn prepare(&mut self, end: usize) {
        if let By::Code(code) = &mut self.by {
            code.prepare(&self.text, end);
        }
    }

    /// 비교 화면에 보이는 한 줄의 (문자 수, 스타일) 구간. 색이 없는 줄이면 비어 있다. (26-12-31)
    pub fn line_runs(&self, line: usize, raw: &[u8]) -> Vec<(usize, Style)> {
        let runs = match (&self.by, self.text.get(line)) {
            (By::Code(code), Some(text)) => code.line_runs(line, text),
            (By::Markdown(lines), _) => lines.get(line).cloned().unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut styles = runs
            .iter()
            .flat_map(|(n, style)| std::iter::repeat_n(*style, *n));
        let mut out: Vec<(usize, Style)> = Vec::new();
        let mut push = |shown: usize, style: Style| match out.last_mut() {
            Some((n, last)) if *last == style => *n += shown,
            _ => out.push((shown, style)),
        };
        for chunk in body_of(raw).utf8_chunks() {
            for c in chunk.valid().chars() {
                let Some(style) = styles.next() else {
                    return out;
                };
                if c == '\t' {
                    // 뷰어의 글에서는 탭이 네 글자다.
                    styles.by_ref().take(3).for_each(drop);
                }
                push(shown_width(c), style);
            }
            if !chunk.invalid().is_empty() {
                let Some(style) = styles.next() else {
                    return out;
                };
                push(chunk.invalid().len() * 4, style);
            }
        }
        out
    }
}

/// 바탕색이 있는 줄(바뀐 줄·커서 줄)에서도 읽히게 같은 계열의 옅은 색으로 바꾼다. (26-12-31)
pub fn on_background(style: Style, back: Style) -> Style {
    if style.bg.is_some() {
        return style;
    }
    let fg = match style.fg {
        Some(Color::LightRed) => Color::Indexed(217),
        Some(Color::LightGreen) => Color::Indexed(157),
        Some(Color::LightYellow) => Color::Indexed(229),
        Some(Color::LightBlue) => Color::Indexed(153),
        Some(Color::LightMagenta) => Color::Indexed(225),
        Some(Color::LightCyan) => Color::Indexed(159),
        Some(Color::Yellow) => Color::Indexed(222),
        Some(Color::Gray) => Color::Indexed(252),
        _ => Color::White,
    };
    let bold = back.add_modifier & Modifier::BOLD;
    Style {
        bg: back.bg,
        ..style.fg(fg).add_modifier(bold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::DiffState;
    use crate::viewer::ViewState;

    /// 비교 화면 한 줄의 (글자, 색) 목록. (26-12-31)
    fn cells(st: &DiffState, left: bool, line: usize) -> Vec<(char, Style)> {
        let row = |r: &crate::diff::DiffRow| {
            let cell = if left { &r.left } else { &r.right };
            cell.clone().filter(|(n, _)| *n == line)
        };
        let text = st.diff.rows.iter().find_map(row).unwrap().1;
        let runs = st.line_runs(left, line);
        let styles = runs
            .iter()
            .flat_map(|(n, s)| std::iter::repeat_n(*s, *n))
            .chain(std::iter::repeat(Style::default()));
        text.chars().zip(styles).collect()
    }

    /// 코드는 뷰어와 글자마다 같은 색이다 — 여러 줄 주석, 탭, 역슬래시, 한글, 깨진 글자가 있어도. (26-12-31)
    #[test]
    fn code_has_the_same_colours_as_the_viewer() {
        let mut source =
            b"/* one\r\n two */ fn main() {\n\tlet s = \"a\\n\xff\xed\x95\x9c\"; // hi\n}\n"
                .to_vec();
        // 깨진 글자의 비율이 높으면 뷰어가 이진 파일로 본다.
        source.extend(b"// more\n".repeat(30));
        let source = source.as_slice();
        for name in ["a.rs", "sub/a.rs"] {
            let mut st = DiffState::new(name, "b.txt", source, source);
            st.prepare_colors(0, 10);
            let mut view = ViewState::from_bytes(name, source);
            view.fit_code(10);
            for line in 0..4 {
                // 비교 화면에서 한 글자가 여러 칸이 되는 것(탭·`\`·깨진 바이트)을 빼고 견준다.
                let plain = |c: &char| c.is_alphanumeric() && *c != 'n' && *c != 't';
                let runs = view.line_runs(line);
                let styles = runs.iter().flat_map(|(n, s)| std::iter::repeat_n(*s, *n));
                let want: Vec<(char, Style)> = view.lines[line].chars().zip(styles).collect();
                let want: Vec<_> = want.into_iter().filter(|(c, _)| plain(c)).collect();
                let got: Vec<_> = cells(&st, true, line)
                    .into_iter()
                    .filter(|(c, _)| plain(c))
                    .collect();
                let got: Vec<_> = match line {
                    // `\xff` 로 보이는 글자는 뷰어에 없다.
                    2 => got
                        .into_iter()
                        .filter(|(c, _)| !matches!(c, 'x' | 'f'))
                        .collect(),
                    _ => got,
                };
                assert!(line == 3 || !want.is_empty(), "{line}");
                assert_eq!(got, want, "{name} {line}");
            }
            assert!(st.line_runs(false, 1).is_empty(), "txt 는 색이 없다");
            let shown = cells(&st, true, 2);
            let comment = shown.iter().position(|(c, _)| *c == '/').unwrap();
            let style = crate::syntax::style(crate::syntax::Kind::Comment);
            assert_eq!(shown[comment].1, style, "앞 글자 수가 달라도 자리가 맞는다");
        }
    }

    /// 마크다운은 정리한 화면의 색을 원문에 입히고, 줄은 원문 그대로다. (26-12-31)
    #[test]
    fn markdown_source_has_the_colours_of_the_formatted_view() {
        let source =
            "# Big *t*\n\n- one **two** `three`\n\n```\n\tcode\n```\n| h |\n|---|\n| c |\n";
        let mut st = DiffState::new("a.md", "b.md", source.as_bytes(), b"## Other\n");
        st.prepare_colors(0, 20);
        let style = |line: usize, part: &str| {
            let cells = cells(&st, true, line);
            let text: String = cells.iter().map(|c| c.0).collect();
            let at = text[..text.find(part).unwrap()].chars().count();
            cells[at].1
        };
        let bold = |c| Style::default().fg(c).add_modifier(Modifier::BOLD);
        assert_eq!(style(0, "Big"), bold(Color::LightYellow));
        assert_eq!(style(0, "#"), bold(Color::LightYellow));
        assert_eq!(style(2, "-").fg, Some(Color::LightCyan));
        assert_eq!(style(2, "one").fg, Some(Color::White));
        assert_eq!(style(2, "two"), bold(Color::White));
        assert_eq!(style(2, "**").fg, Some(Color::Gray));
        assert_eq!(style(2, "three").fg, Some(Color::LightGreen));
        assert_eq!(style(4, "```").fg, Some(Color::Gray));
        assert_eq!(style(5, "code").fg, Some(Color::LightGreen));
        assert_eq!(cells(&st, false, 0)[3].1, bold(Color::LightCyan));
        // 줄을 복사하면 받은 쪽의 색도 새 내용으로 바뀐다.
        st.set_sel(0, 20);
        assert!(st.copy_row(true, 20));
        assert_eq!(cells(&st, false, 0)[2].1, bold(Color::LightYellow));
    }

    /// 한쪽에만 있는 파일의 줄을 없는 쪽으로 복사해도 색이 있다. (26-12-31)
    #[test]
    fn a_line_copied_to_the_missing_side_is_coloured() {
        let title = crate::diff::MISSING_TITLE;
        let mut st = DiffState::new("a.rs", title, b"let a = 1;\n", b"");
        assert!(st.copy_row(true, 10));
        st.prepare_colors(0, 10);
        let keyword = crate::syntax::style(crate::syntax::Kind::Keyword);
        assert_eq!(cells(&st, false, 0)[0], ('l', keyword));
    }
}
