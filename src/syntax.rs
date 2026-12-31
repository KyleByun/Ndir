//! 코드 파일에 색을 입힌다(뷰어).
//!
//! 언어마다 표(`Lang`)로 규칙을 적고 한 스캐너가 모두 처리한다. 여러 줄에 걸친 주석과 문자열은
//! 줄마다 시작 상태를 기억해 두고, 색은 화면에 보이는 줄만 그때그때 계산한다.

use ratatui::style::{Color, Modifier, Style};

use crate::syntax_langs::{self as langs, Family, Lang};

/// 이보다 긴 줄은 색 없이 보여 준다(그릴 때마다 줄 전체를 해석하므로).
const LONG_LINE: usize = 20_000;
/// JS 템플릿 문자열 `${}` 안의 문자열을 구분하는 최대 깊이.
const MAX_TEMPLATES: usize = 4;
/// C++ 원시 문자열의 구분자 최대 길이.
const MAX_DELIMITER: usize = 16;
/// 뒤에 정규식이 올 수 있는 JS·Ruby 키워드.
const BEFORE_REGEX: &str = "return typeof case in of delete void throw new else do yield await if \
                            unless while until and or not when then";

/// 글자의 문법적 종류.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Plain,
    Keyword,
    Type,
    Function,
    Str,
    Number,
    Constant,
    Comment,
    /// 전처리기·데코레이터·매크로.
    Attr,
    Variable,
    /// 속성 이름(JSON·YAML 키, HTML 속성, CSS 속성).
    Key,
}

/// 종류별 색. 마크다운 화면과 같은 밝은 색을 쓴다. (2026-12-23)
pub fn style(kind: Kind) -> Style {
    let fg = match kind {
        Kind::Plain => Color::White,
        Kind::Keyword => Color::LightMagenta,
        Kind::Type | Kind::Key => Color::LightCyan,
        Kind::Function => Color::LightYellow,
        Kind::Str => Color::LightGreen,
        Kind::Number | Kind::Constant => Color::LightRed,
        Kind::Comment => Color::Gray,
        Kind::Attr => Color::Yellow,
        Kind::Variable => Color::LightBlue,
    };
    let style = Style::default().fg(fg);
    match kind {
        Kind::Comment => style.add_modifier(Modifier::ITALIC),
        Kind::Keyword => style.add_modifier(Modifier::BOLD),
        _ => style,
    }
}

/// 줄 사이에 이어지는 문법 상태.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Normal,
    /// 블록 주석 — (규칙 번호, 중첩 깊이).
    Block(u8, u16),
    /// 문자열 — 규칙 번호.
    Str(u8),
    /// Rust 원시 문자열 — `#` 의 수.
    RustRaw(u16),
    /// C++ 원시 문자열 — 구분자의 해시.
    CppRaw(u32),
    /// Lua 긴 괄호 — (`=` 의 수, 주석인지).
    Long(u16, bool),
    /// 여기 문서 — 끝 표시의 해시.
    Heredoc(u32),
    /// YAML 블록 글 — 키 줄의 들여쓰기.
    Scalar(u16),
}

/// HTML·XML 에서 지금 어디에 있는지.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Text,
    Tag,
    /// 속성 값 — 여는 따옴표.
    Value(char),
    Comment,
    Cdata,
    Script,
    Style,
}

/// 한 줄이 시작할 때의 상태.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct State {
    mode: Mode,
    page: Page,
    /// 지금 태그가 닫히면 들어갈 곳(`<script>`, `<style>`).
    next_page: Page,
    /// `<?php` 안인지와, 밖으로 나가면 되돌릴 상태.
    php: bool,
    outside: Mode,
    /// JS 템플릿 `${}` 마다 열린 중괄호 수.
    templates: [u8; MAX_TEMPLATES],
    template_depth: u8,
    /// CSS 중괄호 깊이.
    css_depth: u8,
}

/// 뷰어가 들고 있는 색칠 상태.
#[derive(Clone)]
pub struct CodeView {
    lang: &'static Lang,
    /// 해석을 마친 줄마다 시작 상태. 필요한 줄까지만 늘린다.
    states: Vec<State>,
}

impl CodeView {
    /// 파일 이름이나 첫 줄(`#!`)로 언어를 고른다. 모르는 파일이면 None. (2026-12-23)
    pub fn for_file(name: &str, first_line: &str) -> Option<CodeView> {
        langs::find(name, first_line).map(|lang| CodeView {
            lang,
            states: vec![State::default()],
        })
    }

    /// `end` 줄 앞까지의 시작 상태를 준비한다. (2026-12-23)
    pub fn prepare(&mut self, lines: &[String], end: usize) {
        let mut chars: Vec<char> = Vec::new();
        while self.states.len() < end.min(lines.len()) {
            let line = self.states.len() - 1;
            let mut state = self.states[line];
            chars.clear();
            chars.extend(lines[line].chars());
            Scan::new(&chars, &mut state, None).line(self.lang);
            self.states.push(state);
        }
    }

    /// 한 줄의 (문자 수, 스타일) 구간. 너무 긴 줄이면 비어 있다. (2026-12-23)
    pub fn line_runs(&self, line: usize, text: &str) -> Vec<(usize, Style)> {
        if text.len() > LONG_LINE {
            return Vec::new();
        }
        let Some(mut state) = self.states.get(line).copied() else {
            return Vec::new();
        };
        let chars: Vec<char> = text.chars().collect();
        let mut out = Vec::new();
        Scan::new(&chars, &mut state, Some(&mut out)).line(self.lang);
        out.into_iter().map(|(n, k)| (n, style(k))).collect()
    }
}

/// 공백으로 나눈 낱말 목록에 있는지. (2026-12-23)
fn listed(words: &str, word: &str) -> bool {
    !word.is_empty() && words.split_ascii_whitespace().any(|w| w == word)
}

/// 상태에 담을 끝 표시의 해시(FNV-1a). (2026-12-23)
fn hash(text: &[char]) -> u32 {
    text.iter().fold(0x811c_9dc5, |h, c| {
        (h ^ *c as u32).wrapping_mul(0x0100_0193)
    })
}

/// 이름에 쓰는 글자인지. (2026-12-23)
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 이름을 시작할 수 있는 글자인지. (2026-12-23)
fn starts_word(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

/// 바로 앞에 나온 선언 키워드가 정하는 다음 이름의 종류.
#[derive(Clone, Copy, PartialEq)]
enum Declares {
    Nothing,
    Function,
    Type,
}

/// 한 줄을 훑는 스캐너. `out` 이 없으면 다음 줄의 상태만 구한다.
struct Scan<'a> {
    c: &'a [char],
    st: &'a mut State,
    out: Option<&'a mut Vec<(usize, Kind)>>,
}

impl<'a> Scan<'a> {
    /// 한 줄을 훑을 준비를 한다. (2026-12-23)
    fn new(c: &'a [char], st: &'a mut State, out: Option<&'a mut Vec<(usize, Kind)>>) -> Scan<'a> {
        Scan { c, st, out }
    }

    /// 다음 `n` 글자의 종류를 적는다. (2026-12-23)
    fn put(&mut self, n: usize, kind: Kind) {
        let Some(out) = self.out.as_mut().filter(|_| n > 0) else {
            return;
        };
        match out.last_mut() {
            Some((count, last)) if *last == kind => *count += n,
            _ => out.push((n, kind)),
        }
    }

    /// `i` 번째 글자. (2026-12-23)
    fn at(&self, i: usize) -> Option<char> {
        self.c.get(i).copied()
    }

    /// `i` 부터 `text` 가 나오는지. `text` 는 ASCII 다. (2026-12-23)
    fn starts(&self, i: usize, text: &str) -> bool {
        self.c.len() >= i + text.len() && text.chars().zip(&self.c[i..]).all(|(a, b)| a == *b)
    }

    /// 대소문자를 가리지 않고 본다. (2026-12-23)
    fn starts_fold(&self, i: usize, text: &str) -> bool {
        self.c.len() >= i + text.len()
            && text
                .chars()
                .zip(&self.c[i..])
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
    }

    /// `from..to` 에서 `text` 가 처음 나오는 위치. (2026-12-23)
    fn find(&self, from: usize, to: usize, text: &str) -> Option<usize> {
        (from..to).find(|i| i + text.len() <= to && self.starts(*i, text))
    }

    /// 조건이 맞는 동안 나아간 위치. (2026-12-23)
    fn skip(&self, from: usize, to: usize, ok: impl Fn(char) -> bool) -> usize {
        (from..to).find(|i| !ok(self.c[*i])).unwrap_or(to)
    }

    /// `from..to` 의 글자. (2026-12-23)
    fn word(&self, from: usize, to: usize) -> String {
        self.c[from..to].iter().collect()
    }

    /// 줄 하나를 언어에 맞게 훑는다. (2026-12-23)
    fn line(&mut self, lang: &'static Lang) {
        let end = self.c.len();
        match lang.family {
            Family::Php => self.php_line(lang, end),
            Family::Html | Family::Xml => self.page(0, end, lang),
            _ => {
                self.code(0, end, lang, true);
            }
        }
    }

    // ------------------------------------------------------------ HTML·PHP

    /// PHP 파일 — `<?php ... ?>` 안은 PHP, 밖은 HTML 이다. (2026-12-23)
    fn php_line(&mut self, lang: &'static Lang, end: usize) {
        let mut i = 0;
        loop {
            if self.st.php {
                i = self.code(i, end, lang, i == 0);
                if i >= end {
                    return;
                }
                self.put(2, Kind::Attr);
                i += 2;
                self.st.php = false;
                self.st.mode = self.st.outside;
            }
            let open = (i..end).find(|k| {
                self.starts(*k, "<?=")
                    || self.starts_fold(*k, "<?php")
                    || (self.starts(*k, "<?") && self.at(k + 2).is_none_or(|c| c == ' '))
            });
            self.page(i, open.unwrap_or(end), &langs::HTML);
            let Some(open) = open else {
                return;
            };
            i = self.skip(open + 2, end, |c| c.is_ascii_alphabetic() || c == '=');
            self.put(i - open, Kind::Attr);
            self.st.php = true;
            self.st.outside = std::mem::take(&mut self.st.mode);
        }
    }

    /// HTML·XML 구간을 훑는다. (2026-12-23)
    fn page(&mut self, mut i: usize, end: usize, lang: &'static Lang) {
        while i < end {
            i = match self.st.page {
                Page::Text => self.page_text(i, end, lang),
                Page::Tag => self.page_tag(i, end),
                Page::Value(quote) => {
                    self.page_until(i, end, &quote.to_string(), Kind::Str, Page::Tag)
                }
                Page::Comment => self.page_until(i, end, "-->", Kind::Comment, Page::Text),
                Page::Cdata => self.page_until(i, end, "]]>", Kind::Str, Page::Text),
                Page::Script | Page::Style => self.page_embedded(i, end),
            };
        }
    }

    /// `close` 까지 한 종류로 칠하고, 나오면 `next` 로 넘어간다. (2026-12-23)
    fn page_until(&mut self, i: usize, end: usize, close: &str, kind: Kind, next: Page) -> usize {
        let stop = self.find(i, end, close).map(|at| at + close.len());
        if stop.is_some() {
            self.st.page = next;
        }
        let stop = stop.unwrap_or(end);
        self.put(stop - i, kind);
        stop
    }

    /// `<script>`·`<style>` 의 속을 JS·CSS 로 훑는다. (2026-12-23)
    fn page_embedded(&mut self, i: usize, end: usize) -> usize {
        let (close, lang) = if self.st.page == Page::Script {
            ("</script", &langs::JS)
        } else {
            ("</style", &langs::SCSS)
        };
        let stop = (i..end).find(|k| self.starts_fold(*k, close));
        self.code(i, stop.unwrap_or(end), lang, i == 0);
        if stop.is_some() {
            self.st.mode = Mode::Normal;
            self.st.template_depth = 0;
            self.st.css_depth = 0;
            self.st.page = Page::Text;
        }
        stop.unwrap_or(end)
    }

    /// 태그 밖의 글. (2026-12-23)
    fn page_text(&mut self, i: usize, end: usize, lang: &'static Lang) -> usize {
        if self.starts(i, "<!--") {
            self.st.page = Page::Comment;
            self.put(4, Kind::Comment);
            return i + 4;
        }
        if self.starts(i, "<![CDATA[") {
            self.st.page = Page::Cdata;
            self.put(9, Kind::Keyword);
            return i + 9;
        }
        if self.c[i] == '<' {
            let name = self.skip(i + 1, end, |c| matches!(c, '/' | '!' | '?'));
            let stop = self.skip(name, end, |c| is_word(c) || matches!(c, '-' | ':' | '.'));
            if stop > name && starts_word(self.c[name]) {
                self.put(name - i, Kind::Plain);
                self.put(stop - name, Kind::Keyword);
                self.st.page = Page::Tag;
                let tag = self.word(name, stop).to_ascii_lowercase();
                self.st.next_page = match tag.as_str() {
                    "script" if name == i + 1 && lang.family == Family::Html => Page::Script,
                    "style" if name == i + 1 && lang.family == Family::Html => Page::Style,
                    _ => Page::Text,
                };
                return stop;
            }
        }
        if self.c[i] == '&' {
            let stop = self.skip(i + 1, end, |c| c.is_ascii_alphanumeric() || c == '#');
            if stop > i + 1 && self.at(stop) == Some(';') && stop < end {
                self.put(stop + 1 - i, Kind::Constant);
                return stop + 1;
            }
        }
        let stop = self.skip(i + 1, end, |c| !matches!(c, '<' | '&'));
        self.put(stop - i, Kind::Plain);
        stop
    }

    /// 태그 안의 속성. (2026-12-23)
    fn page_tag(&mut self, i: usize, end: usize) -> usize {
        let c = self.c[i];
        if c == '>' {
            let closed = i > 0 && self.c[i - 1] == '/';
            self.st.page = if closed {
                Page::Text
            } else {
                self.st.next_page
            };
            self.put(1, Kind::Plain);
            return i + 1;
        }
        if matches!(c, '"' | '\'') {
            self.st.page = Page::Value(c);
            self.put(1, Kind::Str);
            return i + 1;
        }
        let stop = self.skip(i, end, |c| {
            !c.is_whitespace() && !matches!(c, '=' | '>' | '"' | '\'' | '/' | '?')
        });
        if stop > i {
            let value = i > 0 && self.c[i - 1] == '=';
            self.put(stop - i, if value { Kind::Str } else { Kind::Key });
            return stop;
        }
        self.put(1, Kind::Plain);
        i + 1
    }

    // ------------------------------------------------------------ 코드

    /// 코드 구간을 훑고 멈춘 위치를 준다. PHP 는 `?>` 앞에서 멈춘다. (2026-12-23)
    fn code(&mut self, mut i: usize, end: usize, lang: &'static Lang, line_start: bool) -> usize {
        let mut heredoc = None;
        if line_start {
            i = self.line_head(i, end, lang);
        }
        let mut token = Token {
            value: false,
            declares: Declares::Nothing,
        };
        while i < end {
            if self.st.mode != Mode::Normal {
                i = self.inside(i, end, lang);
                token.value = true;
                continue;
            }
            if lang.family == Family::Php && self.starts(i, "?>") {
                return i;
            }
            let next = self.normal(i, end, lang, &mut token, &mut heredoc);
            debug_assert!(next > i);
            i = next;
        }
        if let Mode::Str(rule) = self.st.mode {
            // 한 줄짜리 문자열은 줄 끝의 `\` 로만 이어진다.
            let slashes = self.c[..end]
                .iter()
                .rev()
                .take_while(|c| **c == '\\')
                .count();
            let rule = &lang.strings[rule as usize];
            if !rule.multi && !(rule.escape && slashes % 2 == 1) {
                self.st.mode = Mode::Normal;
            }
        }
        if let (Some(tag), Mode::Normal) = (heredoc, self.st.mode) {
            self.st.mode = Mode::Heredoc(tag);
        }
        i
    }

    /// 여러 줄에 걸친 주석·문자열의 속을 닫힐 때까지 훑는다. (2026-12-23)
    fn inside(&mut self, i: usize, end: usize, lang: &'static Lang) -> usize {
        let (stop, kind) = match self.st.mode {
            Mode::Normal => return i,
            Mode::Block(rule, depth) => (self.block(i, end, lang, rule, depth), Kind::Comment),
            Mode::Str(rule) => return self.read_string(i, i, end, lang, rule),
            Mode::RustRaw(count) => {
                let close = "\"".to_string() + &"#".repeat(count as usize);
                (self.close_at(i, end, &close), Kind::Str)
            }
            Mode::CppRaw(delimiter) => {
                let close = (i..end).filter(|k| self.c[*k] == ')').find_map(|k| {
                    let to = (k + 2 + MAX_DELIMITER).min(end);
                    let quote = (k + 1..to).find(|q| self.c[*q] == '"')?;
                    (hash(&self.c[k + 1..quote]) == delimiter).then_some(quote + 1)
                });
                if close.is_some() {
                    self.st.mode = Mode::Normal;
                }
                (close.unwrap_or(end), Kind::Str)
            }
            Mode::Long(level, comment) => {
                let close = "]".to_string() + &"=".repeat(level as usize) + "]";
                let kind = if comment { Kind::Comment } else { Kind::Str };
                (self.close_at(i, end, &close), kind)
            }
            Mode::Heredoc(tag) => {
                let from = self.skip(0, end, char::is_whitespace);
                let to = self.skip(from, end, is_word);
                let rest = self.c[to..end].iter();
                let ends = to > from
                    && hash(&self.c[from..to]) == tag
                    && rest
                        .clone()
                        .all(|c| c.is_whitespace() || ";,)`".contains(*c));
                if ends {
                    self.st.mode = Mode::Normal;
                    self.put(to - i, Kind::Attr);
                    return to;
                }
                (end, Kind::Str)
            }
            Mode::Scalar(_) => (end, Kind::Str),
        };
        self.put(stop - i, kind);
        stop
    }

    /// `close` 바로 뒤의 위치. 있으면 보통 상태로 돌아간다. (2026-12-23)
    fn close_at(&mut self, i: usize, end: usize, close: &str) -> usize {
        match self.find(i, end, close) {
            Some(at) => {
                self.st.mode = Mode::Normal;
                at + close.len()
            }
            None => end,
        }
    }

    /// 블록 주석의 속. (2026-12-23)
    fn block(&mut self, i: usize, end: usize, lang: &Lang, rule: u8, mut depth: u16) -> usize {
        let (open, close) = lang.block_comments[rule as usize];
        let mut k = i;
        while k < end {
            if self.starts(k, close) {
                k += close.len();
                depth -= 1;
                if depth == 0 {
                    self.st.mode = Mode::Normal;
                    return k.min(end);
                }
            } else if lang.nested_comments && self.starts(k, open) {
                k += open.len();
                depth = depth.saturating_add(1);
            } else {
                k += 1;
            }
        }
        self.st.mode = Mode::Block(rule, depth);
        end
    }

    /// 문자열의 속. 템플릿의 `${` 를 만나 코드로 들어가면 둘째 값이 true. (2026-12-23)
    fn string(&mut self, i: usize, end: usize, lang: &Lang, rule: u8) -> (usize, bool) {
        let rule = &lang.strings[rule as usize];
        let mut k = i;
        while k < end {
            if rule.escape && self.c[k] == lang.escape {
                k += 2;
            } else if self.starts(k, rule.close) {
                self.st.mode = Mode::Normal;
                return ((k + rule.close.len()).min(end), false);
            } else if lang.templates
                && rule.close == "`"
                && self.starts(k, "${")
                && (self.st.template_depth as usize) < MAX_TEMPLATES
            {
                self.st.templates[self.st.template_depth as usize] = 0;
                self.st.template_depth += 1;
                self.st.mode = Mode::Normal;
                return (k + 2, true);
            } else {
                k += 1;
            }
        }
        (end, false)
    }

    /// 방금 끝난 문자열이 `"이름":` 꼴의 키인지. (2026-12-23)
    fn is_key(&self, stop: usize, end: usize, lang: &Lang) -> bool {
        let next = if lang.family == Family::Json {
            self.skip(stop, end, char::is_whitespace)
        } else {
            stop
        };
        next < end && self.c[next] == ':'
    }

    /// 보통 상태에서 토큰 하나를 읽는다. (2026-12-23)
    fn normal(
        &mut self,
        i: usize,
        end: usize,
        lang: &'static Lang,
        token: &mut Token,
        heredoc: &mut Option<u32>,
    ) -> usize {
        let c = self.c[i];
        if c.is_whitespace() {
            let stop = self.skip(i, end, char::is_whitespace);
            self.put(stop - i, Kind::Plain);
            return stop;
        }
        let before = i.checked_sub(1).map(|k| self.c[k]);
        if let Some(stop) = self.comment(i, end, lang, before) {
            return stop;
        }
        if lang.family == Family::Css {
            if let Some(stop) = self.css(i, end) {
                return stop;
            }
        }
        if let Some(stop) = self.string_start(i, end, lang) {
            token.value = true;
            return stop;
        }
        if let Some((stop, tag)) = self.heredoc_start(i, end, lang) {
            *heredoc = Some(tag);
            self.put(stop - i, Kind::Attr);
            return stop;
        }
        if let Some(stop) = self.include_path(i, end, lang) {
            self.put(stop - i, Kind::Str);
            return stop;
        }
        if let Some(stop) = self.node_path(i, end, lang, token) {
            self.put(stop - i, Kind::Variable);
            token.value = true;
            return stop;
        }
        if let Some((stop, kind)) = self.marked_word(i, end, lang, before) {
            self.put(stop - i, kind);
            token.value = true;
            return stop;
        }
        let digit = c.is_ascii_digit()
            || (c == '.'
                && self.at(i + 1).is_some_and(|d| d.is_ascii_digit())
                && !before.is_some_and(|b| is_word(b) || b == '.'));
        if digit {
            let stop = self.number(i, end, lang);
            self.put(stop - i, Kind::Number);
            token.value = true;
            return stop;
        }
        if starts_word(c) || (c == '$' && lang.dollar_words) {
            return self.name(i, end, lang, token);
        }
        if c == '/' && lang.regex && !token.value && before != Some('<') {
            if let Some(stop) = self.regex(i, end) {
                self.put(stop - i, Kind::Str);
                token.value = true;
                return stop;
            }
        }
        if self.st.template_depth > 0 && self.template_brace(c) {
            self.put(1, Kind::Attr);
            return i + 1;
        }
        // 셸의 `\"` 는 문자열을 열지 않는다.
        let len = if c == '\\' && lang.family == Family::Shell {
            2.min(end - i)
        } else {
            1
        };
        self.put(len, Kind::Plain);
        token.value = matches!(c, ')' | ']' | '}');
        token.declares = Declares::Nothing;
        i + len
    }

    /// 템플릿 `${}` 속의 중괄호를 센다. 템플릿을 닫는 `}` 면 true. (2026-12-23)
    fn template_brace(&mut self, c: char) -> bool {
        let level = self.st.template_depth as usize - 1;
        let open = &mut self.st.templates[level];
        match c {
            '{' => *open = open.saturating_add(1),
            '}' if *open > 0 => *open -= 1,
            '}' => {
                self.st.template_depth -= 1;
                self.st.mode = Mode::Str(langs::TEMPLATE_RULE);
                return true;
            }
            _ => {}
        }
        false
    }

    /// 주석이면 끝난 위치를 준다. (2026-12-23)
    fn comment(
        &mut self,
        i: usize,
        end: usize,
        lang: &Lang,
        before: Option<char>,
    ) -> Option<usize> {
        if lang.family == Family::Lua && self.starts(i, "--[") {
            if let Some((stop, level)) = self.long_bracket(i + 2, end) {
                self.st.mode = Mode::Long(level, true);
                self.put(stop - i, Kind::Comment);
                return Some(stop);
            }
        }
        for (n, (open, _)) in lang.block_comments.iter().enumerate() {
            // Ruby `=begin`, Perl `=pod` 는 줄 처음에서만 주석이다.
            if self.starts(i, open) && (i == 0 || !open.starts_with('=')) {
                self.st.mode = Mode::Block(n as u8, 1);
                self.put(open.len(), Kind::Comment);
                return Some(i + open.len());
            }
        }
        let open = lang
            .line_comments
            .iter()
            .find(|open| self.starts(i, open))?;
        let spaced = before.is_none_or(|c| c.is_whitespace() || ";(|&".contains(c));
        if (lang.spaced_comments && !spaced)
            || (lang.family == Family::Css && before == Some(':'))
            || (lang.family == Family::Php && self.starts(i, "#["))
        {
            return None;
        }
        // Haskell 의 `-->` 같은 연산자는 주석이 아니다.
        if *open == "--" && lang.family == Family::Haskell {
            let after = self.skip(i, end, |c| c == '-');
            if self
                .at(after)
                .is_some_and(|c| "!#$%&*+./<=>?@\\^|~:".contains(c))
            {
                return None;
            }
        }
        let stop = if lang.family == Family::Php {
            self.find(i, end, "?>").unwrap_or(end)
        } else {
            end
        };
        self.put(stop - i, Kind::Comment);
        Some(stop)
    }

    /// Lua `[==[` 이면 (끝난 위치, `=` 의 수). (2026-12-23)
    fn long_bracket(&self, i: usize, end: usize) -> Option<(usize, u16)> {
        if self.at(i) != Some('[') {
            return None;
        }
        let stop = self.skip(i + 1, end, |c| c == '=');
        (stop < end && self.c[stop] == '[').then_some((stop + 1, (stop - i - 1) as u16))
    }

    /// 문자열이 시작하면 여는 기호까지 읽는다. (2026-12-23)
    fn string_start(&mut self, i: usize, end: usize, lang: &Lang) -> Option<usize> {
        let c = self.c[i];
        if lang.family == Family::Lua {
            if let Some((stop, level)) = self.long_bracket(i, end) {
                self.st.mode = Mode::Long(level, false);
                self.put(stop - i, Kind::Str);
                return Some(stop);
            }
        }
        if lang.family == Family::Rust && matches!(c, 'r' | 'b' | 'c') {
            let hashes = self.skip(i, end, |c| matches!(c, 'b' | 'c'));
            if self.at(hashes) == Some('r') && hashes <= i + 1 {
                let quote = self.skip(hashes + 1, end, |c| c == '#');
                if quote < end && self.c[quote] == '"' {
                    self.st.mode = Mode::RustRaw((quote - hashes - 1) as u16);
                    self.put(quote + 1 - i, Kind::Str);
                    return Some(quote + 1);
                }
            }
        }
        if lang.family == Family::Cpp && matches!(c, 'R' | 'u' | 'U' | 'L') {
            let r = self.skip(i, end.min(i + 3), |c| matches!(c, 'u' | '8' | 'U' | 'L'));
            if self.starts(r, "R\"") {
                let to = (r + 3 + MAX_DELIMITER).min(end);
                if let Some(paren) = (r + 2..to).find(|k| self.c[*k] == '(') {
                    self.st.mode = Mode::CppRaw(hash(&self.c[r + 2..paren]));
                    self.put(paren + 1 - i, Kind::Str);
                    return Some(paren + 1);
                }
            }
        }
        if c == '\'' && lang.char_literals {
            return Some(self.char_literal(i, end, lang));
        }
        let rule = lang.strings.iter().position(|s| self.starts(i, s.open))?;
        self.st.mode = Mode::Str(rule as u8);
        let from = i + lang.strings[rule].open.len();
        Some(self.read_string(i, from, end, lang, rule as u8))
    }

    /// 문자열을 `from` 부터 읽고, 여는 기호가 있는 `i` 부터 칠한다. (2026-12-23)
    fn read_string(&mut self, i: usize, from: usize, end: usize, lang: &Lang, rule: u8) -> usize {
        let (stop, opened) = self.string(from.min(end), end, lang, rule);
        if opened {
            // `${` 는 문자열과 구분되게 칠한다.
            self.put(stop - 2 - i, Kind::Str);
            self.put(2, Kind::Attr);
            return stop;
        }
        let key = lang.string_keys && self.is_key(stop, end, lang);
        self.put(stop - i, if key { Kind::Key } else { Kind::Str });
        stop
    }

    /// `'a'` 는 문자, Rust 의 `'a` 는 수명이다. (2026-12-23)
    fn char_literal(&mut self, i: usize, end: usize, lang: &Lang) -> usize {
        let close = if self.at(i + 1) == Some('\\') {
            (i + 3..end).find(|k| self.c[*k] == '\'')
        } else {
            (i + 2 < end && self.c[i + 2] == '\'').then_some(i + 2)
        };
        if let Some(close) = close {
            self.put(close + 1 - i, Kind::Str);
            return close + 1;
        }
        if lang.family == Family::Rust {
            let stop = self.skip(i + 1, end, is_word);
            self.put(stop - i, Kind::Attr);
            return stop;
        }
        self.put(1, Kind::Plain);
        i + 1
    }

    /// 여기 문서의 시작이면 (끝난 위치, 끝 표시의 해시). (2026-12-23)
    fn heredoc_start(&self, i: usize, end: usize, lang: &Lang) -> Option<(usize, u32)> {
        if !lang.heredocs || !self.starts(i, "<<") {
            return None;
        }
        let mut k = i + 2;
        match lang.family {
            Family::Shell => {
                // `<<<` 는 한 줄 입력이고, `((1 << N))` 은 계산이다.
                if self.at(k) == Some('<') || self.find(0, i, "((").is_some() {
                    return None;
                }
                k += usize::from(self.at(k) == Some('-'));
                k = self.skip(k, end, |c| c == ' ');
            }
            Family::Php => {
                if self.at(k) != Some('<') {
                    return None;
                }
                k = self.skip(k + 1, end, |c| c == ' ');
            }
            _ => {
                let marked = matches!(self.at(k), Some('~' | '-'));
                k += usize::from(marked);
                let ok = |c: char| c.is_uppercase() || matches!(c, '"' | '\'') || marked;
                if !self.at(k).is_some_and(ok) {
                    return None;
                }
            }
        }
        let quoted = matches!(self.at(k), Some('"' | '\'' | '\\'));
        k += usize::from(quoted);
        let stop = self.skip(k.min(end), end, is_word);
        if stop <= k || !starts_word(self.c[k]) {
            return None;
        }
        let close = usize::from(quoted && matches!(self.at(stop), Some('"' | '\'')));
        Some((stop + close, hash(&self.c[k..stop])))
    }

    /// 기호로 시작하는 이름 — 전처리기, 데코레이터, 변수, 심볼. (2026-12-23)
    fn marked_word(
        &self,
        i: usize,
        end: usize,
        lang: &Lang,
        before: Option<char>,
    ) -> Option<(usize, Kind)> {
        let c = self.c[i];
        let next = self.at(i + 1).filter(|_| i + 1 < end);
        let word_next = next.is_some_and(starts_word);
        if c == '#' && lang.directives && self.c[..i].iter().all(|c| c.is_whitespace()) {
            let from = self.skip(i + 1, end, |c| c == ' ');
            let stop = self.skip(from, end, is_word);
            return Some((stop, Kind::Attr));
        }
        if c == '#' && matches!(lang.family, Family::Rust | Family::Php) {
            let open = i + 1 + usize::from(next == Some('!'));
            if self.at(open) == Some('[') {
                let stop = self.skip(open + 1, end, |c| is_word(c) || matches!(c, ':' | '\\'));
                return Some((stop, Kind::Attr));
            }
        }
        if c == '@' && (word_next || next == Some('@')) {
            if lang.at_words {
                let stop = self.skip(i + 1, end, |c| is_word(c) || c == '.');
                return Some((stop, Kind::Attr));
            }
            if lang.at_variables {
                let from = self.skip(i, end, |c| c == '@');
                return Some((self.skip(from, end, is_word), Kind::Variable));
            }
        }
        if c == '$' && lang.dollar_variables {
            let stop = match next {
                Some('{') => self.find(i, end, "}").map_or(end, |k| k + 1),
                Some(n) if starts_word(n) => {
                    self.skip(i + 1, end, |c| is_word(c) || (c == ':' && lang.fold))
                }
                Some(n) if n.is_ascii_digit() || "?!@#*$-".contains(n) => i + 2,
                Some('(') if lang.family == Family::Make => {
                    let stop = self.skip(i + 2, end, |c| is_word(c) || "-.@<^*?%".contains(c));
                    stop + usize::from(stop < end && self.c[stop] == ')')
                }
                Some(n) if "@<^*%".contains(n) && lang.family == Family::Make => i + 2,
                _ => return None,
            };
            return Some((stop, Kind::Variable));
        }
        if c == '%' && lang.family == Family::Batch {
            if let Some(close) = self.find(i + 1, end, "%").filter(|k| *k > i + 1) {
                return Some((close + 1, Kind::Variable));
            }
        }
        let symbol = c == ':' && lang.symbols && word_next && before != Some(':');
        if symbol && !before.is_some_and(is_word) {
            return Some((self.skip(i + 1, end, is_word), Kind::Constant));
        }
        None
    }

    /// Godot 의 `$노드/경로`, `$"경로"`, `%고유노드` 이면 끝난 위치. (2026-12-23)
    /// 앞이 값이면 `%` 는 나머지 연산이다.
    fn node_path(&self, i: usize, end: usize, lang: &Lang, token: &Token) -> Option<usize> {
        let unique = self.c[i] == '%' && !token.value;
        if lang.family != Family::Godot || !(self.c[i] == '$' || unique) {
            return None;
        }
        if let Some(quote) = self.at(i + 1).filter(|c| matches!(c, '"' | '\'')) {
            let close = (i + 2..end).find(|k| self.c[*k] == quote)?;
            return Some(close + 1);
        }
        let mut k = i + 1;
        while k < end {
            let part = self.c[k] == '%' && matches!(self.c[k - 1], '$' | '/');
            if self.starts(k, "..") && matches!(self.c[k - 1], '$' | '/') {
                k += 2;
            } else if is_word(self.c[k]) || self.c[k] == '/' || part {
                k += 1;
            } else {
                break;
            }
        }
        (k > i + 1).then_some(k.min(end))
    }

    /// `#include <파일>` 의 `<파일>` 이면 끝난 위치. (2026-12-23)
    fn include_path(&self, i: usize, end: usize, lang: &Lang) -> Option<usize> {
        if self.c[i] != '<' || !lang.directives {
            return None;
        }
        let from = self.skip(0, end, |c| c.is_whitespace() || c == '#');
        let word = self.word(from, self.skip(from, end, is_word));
        let directive = self.c[..from].contains(&'#');
        if !directive || !matches!(word.as_str(), "include" | "import") {
            return None;
        }
        self.find(i, end, ">").map(|close| close + 1)
    }

    /// 숫자의 끝. (2026-12-23)
    fn number(&self, i: usize, end: usize, lang: &Lang) -> usize {
        let radix = self.c[i] == '0' && matches!(self.at(i + 1), Some('x' | 'X' | 'b' | 'o'));
        let mut k = i;
        while k < end {
            let c = self.c[k];
            let next_digit = k + 1 < end && self.c[k + 1].is_ascii_digit();
            let ok = c.is_ascii_alphanumeric()
                || c == '_'
                || (c == '.' && next_digit)
                || (c == '\'' && lang.family == Family::Cpp && next_digit)
                || (matches!(c, '+' | '-')
                    && !radix
                    && next_digit
                    && k > i
                    && matches!(self.c[k - 1], 'e' | 'E'))
                || (c == '%' && lang.family == Family::Css);
            if !ok {
                break;
            }
            k += 1;
        }
        k.max(i + 1)
    }

    /// 같은 줄에서 닫히는 정규식의 끝. (2026-12-23)
    fn regex(&self, i: usize, end: usize) -> Option<usize> {
        let mut in_class = false;
        let mut k = i + 1;
        while k < end {
            match self.c[k] {
                '\\' => k += 1,
                '[' => in_class = true,
                ']' => in_class = false,
                '/' if !in_class => {
                    return Some(self.skip(k + 1, end, |c| c.is_ascii_alphabetic()));
                }
                _ => {}
            }
            k += 1;
        }
        None
    }

    /// 이름을 읽어 키워드·함수·타입 등으로 나눈다. (2026-12-23)
    fn name(&mut self, i: usize, end: usize, lang: &'static Lang, token: &mut Token) -> usize {
        let mut stop = self.skip(i, end, |c| is_word(c) || (c == '$' && lang.dollar_words));
        while lang.dashes
            && stop + 1 < end
            && self.c[stop] == '-'
            && self.c[stop + 1].is_alphabetic()
        {
            stop = self.skip(stop + 1, end, is_word);
        }
        let word = self.word(i, stop);
        let next = self.at(stop).filter(|_| stop < end);
        let prefix = match lang.family {
            Family::Python => word.len() <= 2 && word.chars().all(|c| "rRbBfFuUtT".contains(c)),
            Family::Godot => word == "r",
            _ => false,
        };
        let prefix = prefix && matches!(next, Some('"' | '\''));
        if prefix {
            self.put(stop - i, Kind::Str);
            return stop;
        }
        let operator = (lang.regex && listed(BEFORE_REGEX, &word))
            || (lang.family == Family::Godot && listed(lang.keywords, &word));
        token.value = !operator;
        if lang.family == Family::Batch && word.eq_ignore_ascii_case("rem") {
            let first = self.c[..i].iter().all(|c| c.is_whitespace() || *c == '@');
            if first {
                self.put(end - i, Kind::Comment);
                return end;
            }
        }
        if self.out.is_some() {
            let kind = self.classify(i, stop, end, &word, lang, token);
            self.put(stop - i, kind);
        }
        stop
    }

    /// 이름의 종류. (2026-12-23)
    fn classify(
        &self,
        i: usize,
        stop: usize,
        end: usize,
        word: &str,
        lang: &Lang,
        token: &mut Token,
    ) -> Kind {
        let declares = std::mem::replace(&mut token.declares, Declares::Nothing);
        let folded = lang.fold.then(|| word.to_ascii_lowercase());
        let word = folded.as_deref().unwrap_or(word);
        let next = self.at(stop).filter(|_| stop < end);
        let after = self.at(stop + 1).filter(|_| stop + 1 < end);
        let call = if lang.spaced_calls {
            let k = self.skip(stop, end, |c| c == ' ');
            k < end && self.c[k] == '('
        } else {
            next == Some('(')
        };
        // `a.type` 처럼 점 뒤의 이름은 키워드가 아니다.
        let member = i > 0 && self.c[i - 1] == '.' && !(i > 1 && self.c[i - 2] == '.');
        if member && !(lang.family == Family::Rust && word == "await") {
            return if call { Kind::Function } else { Kind::Plain };
        }
        if lang.string_keys && next == Some(':') && after != Some(':') && word != "default" {
            return Kind::Key;
        }
        if listed(lang.keywords, word) {
            token.declares = if listed("fn def func function fun sub defp defmacro proc", word) {
                Declares::Function
            } else if listed(
                "class class_name struct enum trait interface union namespace module protocol object record \
                 extends implements new type package defmodule",
                word,
            ) {
                Declares::Type
            } else {
                Declares::Nothing
            };
            return Kind::Keyword;
        }
        if listed(lang.constants, word) {
            return Kind::Constant;
        }
        if listed(lang.types, word) {
            return Kind::Type;
        }
        if lang.family == Family::Rust && next == Some('!') && after != Some('=') {
            return Kind::Attr;
        }
        match declares {
            Declares::Function => return Kind::Function,
            Declares::Type => return Kind::Type,
            Declares::Nothing => {}
        }
        if call {
            return Kind::Function;
        }
        let upper = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
        if lang.fold || matches!(lang.family, Family::Plain | Family::Yaml | Family::Ini) {
            Kind::Plain
        } else if word.len() > 1
            && word.chars().all(upper)
            && word.chars().any(|c| c.is_ascii_uppercase())
        {
            Kind::Constant
        } else if (lang.capital_types && word.starts_with(char::is_uppercase))
            || (lang.family == Family::Cpp && word.ends_with("_t"))
        {
            Kind::Type
        } else {
            Kind::Plain
        }
    }

    // ------------------------------------------------------------ 줄 처음에 뜻이 있는 언어

    /// 줄 처음의 키·구역·목표를 읽고 나머지가 시작하는 위치를 준다. (2026-12-23)
    fn line_head(&mut self, i: usize, end: usize, lang: &'static Lang) -> usize {
        match (lang.family, self.st.mode) {
            (Family::Yaml, Mode::Normal | Mode::Scalar(_)) => self.yaml_head(i, end),
            (Family::Ini, Mode::Normal) => self.ini_head(i, end),
            (Family::Make, Mode::Normal) => self.make_head(i, end),
            (Family::Batch, Mode::Normal) => {
                let from = self.skip(i, end, char::is_whitespace);
                if self.starts(from, "::") {
                    self.put(end - i, Kind::Comment);
                    return end;
                }
                if self.at(from) == Some(':') {
                    self.put(end - i, Kind::Function);
                    return end;
                }
                i
            }
            _ => i,
        }
    }

    /// `[구역]` 이나 `키 =`. (2026-12-23)
    fn ini_head(&mut self, i: usize, end: usize) -> usize {
        let from = self.skip(i, end, char::is_whitespace);
        if self.at(from) == Some('[') {
            let close = (from..end).rev().find(|k| self.c[*k] == ']');
            let section = close.filter(|k| {
                let rest = self.skip(k + 1, end, char::is_whitespace);
                (rest == end || matches!(self.c[rest], '#' | ';'))
                    && !self.c[from..*k].contains(&',')
            });
            if let Some(close) = section {
                self.put(close + 1 - i, Kind::Type);
                return close + 1;
            }
            return i;
        }
        let Some(equal) = self.find(from, end, "=") else {
            return i;
        };
        let key = &self.c[from..equal];
        let key: String = key.iter().collect();
        let key = key.trim_end();
        let bare = |c: char| is_word(c) || " .-/:\\*+".contains(c);
        let quoted = key.len() > 1
            && key.starts_with(['"', '\''])
            && key.ends_with(['"', '\''])
            && key.matches(['"', '\'']).count() == 2;
        if key.is_empty() || !(quoted || key.chars().all(bare)) {
            return i;
        }
        self.put(equal - i, Kind::Key);
        equal
    }

    /// `목표:` 나 `변수 =`. (2026-12-23)
    fn make_head(&mut self, i: usize, end: usize) -> usize {
        if !self.at(i).is_some_and(|c| !c.is_whitespace() && c != '#') {
            return i;
        }
        let stop = self.skip(i, end, |c| !matches!(c, ':' | '=' | '?' | '+' | '#'));
        if stop == end || self.c[stop] == '#' {
            return i;
        }
        let assigned = self.c[stop] != ':' || self.at(stop + 1) == Some('=');
        let words = self.word(i, stop);
        if words.starts_with("if") || words.starts_with("export ") || words.contains('$') {
            return i;
        }
        self.put(stop - i, if assigned { Kind::Key } else { Kind::Function });
        stop
    }

    /// `- 키: 값`. 값이 `|` 나 `>` 면 다음 줄부터 블록 글이다. (2026-12-23)
    fn yaml_head(&mut self, i: usize, end: usize) -> usize {
        let indent = self.skip(i, end, |c| c == ' ');
        if let Mode::Scalar(outer) = self.st.mode {
            if indent == end || indent > outer as usize {
                return i;
            }
            self.st.mode = Mode::Normal;
        }
        let mut from = indent;
        while self.at(from) == Some('-') && self.at(from + 1).is_none_or(|c| c == ' ') {
            from = self.skip(from + 1, end, |c| c == ' ');
        }
        self.put(from - i, Kind::Plain);
        let mut value = from;
        let quote = self.at(from).filter(|c| matches!(c, '"' | '\''));
        let scan = match quote {
            Some(q) => (from + 1..end)
                .find(|k| self.c[*k] == q)
                .map_or(end, |k| k + 1),
            None => from,
        };
        let flow = self.at(from).is_some_and(|c| "[{#&*!|>".contains(c));
        if !flow {
            let colon = (scan..end).find(|k| {
                (self.c[*k] == ':' && (k + 1 == end || self.c[k + 1] == ' '))
                    || self.starts(*k, " #")
                    || (quote.is_some() && self.c[*k] != ' ')
            });
            if let Some(colon) = colon.filter(|k| self.c[*k] == ':') {
                self.put(colon - from, Kind::Key);
                self.put(1, Kind::Plain);
                value = self.skip(colon + 1, end, |c| c == ' ');
                self.put(value - colon - 1, Kind::Plain);
            }
        }
        let Some(first) = self.at(value) else {
            return end;
        };
        if matches!(first, '|' | '>') {
            let stop = self.skip(value + 1, end, |c| "+-0123456789".contains(c));
            let rest = self.skip(stop, end, |c| c == ' ');
            if rest == end || self.c[rest] == '#' {
                self.put(stop - value, Kind::Keyword);
                self.put(rest - stop, Kind::Plain);
                self.put(end - rest, Kind::Comment);
                self.st.mode = Mode::Scalar(indent as u16);
                return end;
            }
        }
        if "\"'[{&*!#".contains(first) {
            return value;
        }
        // 따옴표 없는 글은 통째로 하나의 값이다(`don't` 가 문자열을 열지 않게).
        let stop = self.find(value, end, " #").unwrap_or(end);
        let text = self.word(value, stop);
        let text = text.trim_end();
        let kind = if listed(langs::YAML_CONSTANTS, text) {
            Kind::Constant
        } else if text.starts_with(|c: char| c.is_ascii_digit() || c == '-')
            && text.parse::<f64>().is_ok()
        {
            Kind::Number
        } else {
            Kind::Plain
        };
        self.put(stop - value, kind);
        stop
    }

    /// CSS 에만 있는 토큰. 아니면 None. (2026-12-23)
    fn css(&mut self, i: usize, end: usize) -> Option<usize> {
        let c = self.c[i];
        match c {
            '{' => self.st.css_depth = self.st.css_depth.saturating_add(1),
            '}' => self.st.css_depth = self.st.css_depth.saturating_sub(1),
            _ => {}
        }
        if matches!(c, '{' | '}') {
            self.put(1, Kind::Plain);
            return Some(i + 1);
        }
        let name = |c: char| is_word(c) || c == '-';
        let next_name = i + 1 < end && name(self.c[i + 1]);
        let marked = matches!(c, '@' | '$' | '.' | '#' | ':') && next_name;
        let word = starts_word(c) || (c == '-' && next_name && !self.c[i + 1].is_ascii_digit());
        if !marked && !word {
            return None;
        }
        let stop = self.skip(i + 1, end, name);
        if self.out.is_none() {
            return Some(stop);
        }
        // 값(`키: 값;`)인지 선택자(`이름 {`)인지는 먼저 나오는 기호로 가른다.
        let ends = (i..end).find(|k| matches!(self.c[*k], '{' | ';' | '}'));
        let has_colon = self.find(0, end, ":").is_some();
        let declared = self.st.css_depth > 0 && ends.map_or(has_colon, |k| self.c[k] != '{');
        let colon = self.skip(stop, end, |c| c == ' ');
        let before_value = colon < end && self.c[colon] == ':';
        let kind = match c {
            '@' => Kind::Keyword,
            '$' => Kind::Variable,
            _ if self.starts(i, "--") => Kind::Variable,
            '.' if declared && self.c[i + 1].is_ascii_digit() => return None,
            '#' if declared => Kind::Number,
            '.' | '#' => Kind::Type,
            ':' if declared => {
                self.put(1, Kind::Plain);
                return Some(i + 1);
            }
            ':' => Kind::Attr,
            _ if declared && before_value => Kind::Key,
            _ if stop < end && self.c[stop] == '(' => Kind::Function,
            _ if declared => Kind::Plain,
            _ => Kind::Keyword,
        };
        self.put(stop - i, kind);
        Some(stop)
    }
}

/// 토큰 사이에 이어지는 정보.
struct Token {
    /// 앞이 값이면 `/` 는 나눗셈이고, 아니면 정규식일 수 있다.
    value: bool,
    declares: Declares,
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    /// 파일 전체를 칠해 (글자 묶음, 종류) 목록으로 만든다. (2026-12-23)
    fn paint(name: &str, text: &str) -> Vec<(String, Kind)> {
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let mut view = CodeView::for_file(name, &lines[0]).unwrap();
        view.prepare(&lines, usize::MAX);
        let mut all = Vec::new();
        for (n, line) in lines.iter().enumerate() {
            let chars: Vec<char> = line.chars().collect();
            let mut state = view.states[n];
            let mut out = Vec::new();
            Scan::new(&chars, &mut state, Some(&mut out)).line(view.lang);
            let total: usize = out.iter().map(|r| r.0).sum();
            assert_eq!(total, chars.len(), "모든 글자를 한 번씩 칠한다: {line}");
            // 색 없이 상태만 구해도 결과가 같아야 다음 줄이 어긋나지 않는다.
            if let Some(next) = view.states.get(n + 1) {
                assert!(*next == state, "{line}");
            }
            let mut rest = chars.into_iter();
            for (count, kind) in out {
                all.push((rest.by_ref().take(count).collect(), kind));
            }
        }
        all
    }

    /// 각 글자 묶음이 그 종류로 칠해졌는지 본다. (2026-12-23)
    fn check(name: &str, text: &str, wanted: &[(&str, Kind)]) {
        let all = paint(name, text);
        for (part, kind) in wanted {
            assert!(
                all.iter().any(|(t, k)| {
                    let same = t.trim() == *part || (*kind == Plain && t.contains(part));
                    same && k == kind
                }),
                "{name}: {part:?} 는 {kind:?} 여야 한다\n{all:?}"
            );
        }
    }

    /// 많이 쓰는 언어의 함수·키워드·문자열·주석을 구분한다. (2026-12-23)
    #[test]
    fn common_languages_are_colored() {
        check(
            "a.c",
            "#include <stdio.h>\n/* a\n \" b */\nstatic int main(void) { char *s = \"x // y\\\"\"; return 0x1F; } // end\n#define MAX 10\nuint32_t n = MAX;",
            &[
                ("#include", Attr), ("<stdio.h>", Str), ("/* a", Comment), ("\" b */", Comment),
                ("static", Keyword), ("int", Type), ("main", Function), ("\"x // y\\\"\"", Str),
                ("return", Keyword), ("0x1F", Number), ("// end", Comment), ("uint32_t", Type), ("MAX", Constant),
            ],
        );
        check(
            "a.py",
            "@app.route(\"/\")\nasync def 한글(self, x: int = None):\n    \"\"\"doc\n    it's # not\n    \"\"\"\n    return f'{x}' + foo(1.5e-3)  # 주석\nclass Foo(Bar): pass",
            &[
                ("@app.route", Attr), ("def", Keyword), ("한글", Function), ("int", Type), ("None", Constant),
                ("it's # not", Str), ("f'{x}'", Str), ("foo", Function), ("1.5e-3", Number), ("# 주석", Comment),
                ("Foo", Type),
            ],
        );
        check(
            "a.rs",
            "/* a /* b */ c */ #[derive(Debug)]\nfn run<'a>(s: &'a str) -> Option<u8> { let c = 'x'; let q = '\\''; println!(\"{}\", r#\"a\"b\"#); 0..10 }\nlet m = \"two\nlines\"; // z",
            &[
                ("/* a /* b */ c */", Comment), ("#[derive", Attr), ("fn", Keyword), ("run", Function), ("'a", Attr),
                ("str", Type), ("Option", Type), ("'x'", Str), ("'\\''", Str), ("println", Attr),
                ("r#\"a\"b\"#", Str), ("0", Number), ("10", Number), ("lines\"", Str), ("// z", Comment),
            ],
        );
        check(
            "a.js",
            "const re = /[/'\"`]+/gi, n = a / b / c;\nfunction go() { return `a ${f({x: `in ${y}`})} b\n// text`; } // done\nx.class = null;",
            &[
                ("const", Keyword), ("/[/'\"`]+/gi", Str), ("a / b / c;", Plain), ("go", Function), ("f", Function),
                ("`in", Str), ("y", Plain), ("// text`", Str), ("// done", Comment), ("null", Constant),
            ],
        );
        check(
            "a.ts",
            "interface A { name: string }\n@Injectable()\nexport class B<T> extends C {}",
            &[
                ("interface", Keyword),
                ("name", Key),
                ("string", Type),
                ("@Injectable", Attr),
                ("B", Type),
            ],
        );
        check(
            "a.go",
            "func (s *Srv) Get(id int) error { x := `raw\\`; return nil }",
            &[
                ("func", Keyword),
                ("Get", Function),
                ("`raw\\`", Str),
                ("nil", Constant),
                ("error", Type),
            ],
        );
        check(
            "A.java",
            "@Override public String get() { return new Foo('c', 1_000L); }",
            &[
                ("@Override", Attr),
                ("public", Keyword),
                ("String", Type),
                ("get", Function),
                ("'c'", Str),
                ("1_000L", Number),
            ],
        );
        check(
            "a.sql",
            "SELECT count(*) FROM t WHERE a = 'it''s' -- note",
            &[
                ("SELECT", Keyword),
                ("count", Function),
                ("'it''s'", Str),
                ("-- note", Comment),
            ],
        );
    }

    /// 셸·루비·PHP·Lua 등 스크립트 언어의 고유 문법. (2026-12-23)
    #[test]
    fn script_languages_are_colored() {
        check(
            "run",
            "#!/usr/bin/env bash\nif [ $# -gt 0 ]; then echo \"a # $X\" 'b' ${Y#z}; fi # c\ncat <<'EOF' | sort\nit's \"raw\nEOF\nmk() { echo it\\'s; }\necho $((1 << N))\necho ok",
            &[
                ("#!/usr/bin/env bash", Comment), ("if", Keyword), ("$#", Variable), ("\"a # $X\"", Str),
                ("${Y#z}", Variable), ("# c", Comment), ("it's \"raw", Str), ("EOF", Attr), ("mk", Function),
                ("ok", Plain),
            ],
        );
        check(
            "a.rb",
            "=begin\nx\n=end\ndef hi?(a) = @b + :sym\ns = <<~SQL\n  it's\nSQL\nputs s if s =~ /\"/",
            &[
                ("x", Comment),
                ("def", Keyword),
                ("hi", Function),
                ("@b", Variable),
                (":sym", Constant),
                ("it's", Str),
                ("/\"/", Str),
            ],
        );
        check(
            "a.php",
            "<p class=\"<?= $a ?>\">it's</p>\n<?php\nfunction f($x) { return '<?xml ?>'; } # c\n?>\n<b>",
            &[
                ("p", Keyword), ("class", Key), ("$a", Variable), ("it's", Plain), ("f", Function), ("$x", Variable),
                ("'<?xml ?>'", Str), ("# c", Comment), ("b", Keyword),
            ],
        );
        check(
            "a.lua",
            "--[[ a\nb ]] local s = [==[ x\n]] ]==] -- c",
            &[
                ("b ]]", Comment),
                ("local", Keyword),
                ("]] ]==]", Str),
                ("-- c", Comment),
            ],
        );
        check(
            "a.ps1",
            "<# a\nb #> function Get-It { $x = \"a`\"b\"; Write-Host $env:PATH }",
            &[
                ("b #>", Comment),
                ("Get-It", Function),
                ("$x", Variable),
                ("\"a`\"b\"", Str),
                ("$env:PATH", Variable),
            ],
        );
        check(
            "a.bat",
            "@echo off\nREM it's\n:run\necho %PATH%",
            &[
                ("REM it's", Comment),
                (":run", Function),
                ("%PATH%", Variable),
            ],
        );
    }

    /// Godot 의 GDScript — 노드 경로와 나머지 연산, 줄을 넘는 문자열을 구분한다. (2026-12-23)
    #[test]
    fn gdscript_is_colored() {
        check(
            "player.gd",
            r##"@tool
class_name Player extends CharacterBody2D
## 설명 "
signal hit(amount: int)
@export_range(0, 10) var speed := 1_000.5
@onready var label = $UI/%Score
var far = $"../A B".text
const NAMES = [&"idle", ^"A/B", r"\d\""]
static func _ready() -> void:
	if not %Bar.visible: return %Baz
	var n = speed % count; var s = "%d" % total
	position = Vector2(PI, -0x1F)
	move_and_slide() # 끝
	var t = "one
two" + '''a
' b'''
	await self.done
"##,
            &[
                ("@tool", Attr),
                ("class_name", Keyword),
                ("Player", Type),
                ("extends", Keyword),
                ("CharacterBody2D", Type),
                ("## 설명 \"", Comment),
                ("signal", Keyword),
                ("hit", Function),
                ("int", Type),
                ("@export_range", Attr),
                ("1_000.5", Number),
                ("$UI/%Score", Variable),
                ("$\"../A B\"", Variable),
                ("NAMES", Constant),
                ("&\"idle\"", Str),
                ("^\"A/B\"", Str),
                ("r\"\\d\\\"\"", Str),
                ("func", Keyword),
                ("_ready", Function),
                ("void", Type),
                ("%Bar", Variable),
                ("%Baz", Variable),
                ("% count", Plain),
                ("\"%d\"", Str),
                ("% total", Plain),
                ("Vector2", Type),
                ("PI", Constant),
                ("0x1F", Number),
                ("move_and_slide", Function),
                ("# 끝", Comment),
                ("two\"", Str),
                ("' b'''", Str),
                ("await", Keyword),
                ("self", Constant),
            ],
        );
    }

    /// HTML 속의 스크립트와 스타일, CSS, 설정 파일. (2026-12-23)
    #[test]
    fn markup_and_config_files_are_colored() {
        check(
            "a.html",
            "<!-- a\nb --><a href=\"x\" hidden>it's &amp;</a>\n<script type=\"module\">let s = '</b>'; // c</script><i>\n<style>\n.box { color: #fff; }\n</style>if",
            &[
                ("b -->", Comment), ("a", Keyword), ("href", Key), ("\"x\"", Str), ("&amp;", Constant), ("let", Keyword),
                ("'</b>'", Str), ("// c", Comment), ("i", Keyword), (".box", Type), ("color", Key), ("#fff", Number), ("if", Plain),
            ],
        );
        check(
            "a.xml",
            "<a:b c='1'/><![CDATA[ <x> ]]>",
            &[("a:b", Keyword), ("c", Key), ("'1'", Str), ("<x> ]]>", Str)],
        );
        check(
            "a.scss",
            "@media (min-width: 10px) {\n  a:hover { margin: -1.5em $x; background: url(http://a) } // c\n}",
            &[("@media", Keyword), ("a", Keyword), (":hover", Attr), ("margin", Key), ("$x", Variable), ("url", Function), ("// c", Comment)],
        );
        check(
            "a.yaml",
            "# c\n- name: don't # x\n  on: true\n  run: |\n    key: \"v\n\n    # t\n  url: http://a\n  n: 3\n  l: [\"a\", b]",
            &[
                ("# c", Comment), ("name", Key), ("don't", Plain), ("# x", Comment), ("true", Constant), ("|", Keyword),
                ("key: \"v", Str), ("# t", Str), ("url", Key), ("http://a", Plain), ("3", Number), ("\"a\"", Str),
            ],
        );
        check(
            "a.toml",
            "[a.b] # c\nk = \"v # x\"\nl = [\n  \"a=b\",\n]\nt = true",
            &[
                ("[a.b]", Type),
                ("# c", Comment),
                ("k", Key),
                ("\"v # x\"", Str),
                ("\"a=b\"", Str),
                ("true", Constant),
            ],
        );
        check(
            "a.json",
            "{\"a\" : \"b\", \"c\": [1, true]}",
            &[
                ("\"a\"", Key),
                ("\"b\"", Str),
                ("1", Number),
                ("true", Constant),
            ],
        );
        check(
            "Makefile",
            "CC := gcc\nall: a.o\n    $(CC) -o $@ # c",
            &[
                ("CC", Key),
                ("all", Function),
                ("$(CC)", Variable),
                ("$@", Variable),
                ("# c", Comment),
            ],
        );
        check(
            "Dockerfile",
            "FROM a:1\nRUN echo \"x\"",
            &[("FROM", Keyword), ("\"x\"", Str)],
        );
    }

    /// 모르는 파일은 칠하지 않고, 언어는 이름과 `#!` 로 고른다. (2026-12-23)
    #[test]
    fn languages_are_chosen_by_name_or_shebang() {
        assert!(CodeView::for_file("a.txt", "if").is_none());
        assert!(CodeView::for_file("~/x.d/notes", "if").is_none());
        assert!(CodeView::for_file("~/src/A.CPP", "").is_some());
        assert!(CodeView::for_file("C:\\x\\Makefile", "").is_some());
        assert!(CodeView::for_file("run", "#!/usr/bin/python3 -u").is_some());
    }

    /// 어떤 글이 와도 멈추거나 글자를 빠뜨리지 않는다. (2026-12-23)
    #[test]
    fn every_language_survives_broken_input() {
        let parts = [
            "\"",
            "'",
            "`",
            "${",
            "}",
            "/*",
            "*/",
            "//",
            "#",
            "<",
            ">",
            "<<",
            "EOF",
            "\\",
            "/",
            "[",
            "]",
            "(",
            ")",
            "=",
            ":",
            "-",
            "--",
            "--[[",
            "r#\"",
            "R\"(",
            "@",
            "$",
            "%",
            "<?php",
            "?>",
            "<script>",
            "</script>",
            "<style>",
            "<!--",
            "-->",
            "가",
            "a",
            "1",
            ".",
            "0x",
            "e+",
            " ",
            "    ",
            "\n",
            "|",
            "&",
            "\"\"\"",
            "'''",
            "{",
            ";",
            "!",
            "=begin",
            "e",
        ];
        let mut seed = 7u32;
        for lang in langs::all() {
            for _ in 0..150 {
                let mut text = String::from("x");
                for _ in 0..60 {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    text.push_str(parts[(seed >> 16) as usize % parts.len()]);
                }
                paint(lang, &text);
                paint(lang, &text[1..]);
            }
        }
    }
}
