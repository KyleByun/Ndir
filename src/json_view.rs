//! JSON 을 열고 닫을 수 있는 트리로 보여 준다(뷰어).
//!
//! 키 순서·중복 키·숫자 표기를 원문 그대로 보여 주려고 직접 해석한다. 재귀를 쓰지 않아서
//! 아무리 깊은 파일도 스택이 넘치지 않는다. 설정 파일에 흔한 주석과 끝 쉼표는 받아 준다.

use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Style};

use crate::syntax::{self, Kind as Token};
use crate::viewer::ViewState;

/// 항목이 이보다 많으면 트리를 만들지 않고 원문으로만 보여 준다.
const MAX_NODES: usize = 1_000_000;
/// 들여쓰기를 더 늘리지 않는 깊이(깊은 항목도 화면 안에 보이게).
const MAX_INDENT: u32 = 20;
/// 상위 항목이 없음을 뜻하는 번호.
const NO_PARENT: u32 = u32::MAX;
/// 원문에서 보던 위치를 화면 위에서 몇 줄 아래에 둘지.
const CONTEXT_ROWS: usize = 3;
/// 좌우 키 한 번에 옆으로 넘기는 글자 수.
const SIDE_STEP: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Object,
    Array,
    Text,
    Number,
    Word,
}

/// 트리의 한 항목. 앞에서부터(부모가 먼저) 늘어놓으며, 하위 항목은 `end` 앞까지다.
struct Node {
    parent: u32,
    depth: u32,
    /// 부모 안에서 몇 번째인지.
    index: u32,
    /// 바로 아래 항목 수.
    count: u32,
    end: u32,
    /// 원문 안의 키(따옴표 제외) 위치. 키가 없으면 빈 구간.
    key: (u32, u32),
    has_key: bool,
    /// 원문 안의 값 위치. 묶음이면 여는 괄호의 위치다.
    value: (u32, u32),
    kind: Kind,
    open: bool,
}

impl Node {
    /// 객체나 배열인지. (2026-12-23)
    fn is_container(&self) -> bool {
        matches!(self.kind, Kind::Object | Kind::Array)
    }

    /// 열고 닫을 것이 있는지. (2026-12-23)
    fn can_open(&self) -> bool {
        self.count > 0
    }

    /// 원문에서 시작하는 위치(키가 있으면 키의 따옴표). (2026-12-23)
    fn start(&self) -> usize {
        if self.has_key {
            self.key.0 as usize - 1
        } else {
            self.value.0 as usize
        }
    }
}

/// 해석한 JSON 문서.
struct Tree {
    text: String,
    /// 원문 줄마다 시작하는 바이트 위치.
    line_starts: Vec<usize>,
    nodes: Vec<Node>,
}

/// 다음에 와야 하는 것.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    Value,
    ValueOrEnd,
    KeyOrEnd,
    CommaOrEnd,
}

/// 이름의 확장자로 JSON 파일인지 본다. 줄마다 값이 하나씩인 형식이면 Some(true). (2026-12-23)
pub fn json_name(name: &str) -> Option<bool> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "json" | "jsonc" | "geojson" | "webmanifest" | "ipynb" => Some(false),
        "jsonl" | "ndjson" => Some(true),
        _ => None,
    }
}

/// 공백과 주석을 건너뛴 위치. 닫히지 않은 주석이면 파일 끝이다. (2026-12-23)
fn skip_blank(b: &[u8], mut i: usize) -> usize {
    loop {
        while b.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        let rest = &b[i..];
        if rest.starts_with(b"//") {
            i += rest.iter().position(|c| *c == b'\n').unwrap_or(rest.len());
        } else if rest.starts_with(b"/*") {
            let close = rest[2..].windows(2).position(|w| w == b"*/");
            i += close.map_or(rest.len(), |n| n + 4);
        } else {
            return i;
        }
    }
}

/// 여는 따옴표가 `i` 에 있는 문자열의 닫는 따옴표 위치. (2026-12-23)
fn string_end(b: &[u8], i: usize) -> Option<usize> {
    let mut k = i + 1;
    loop {
        match b.get(k)? {
            b'"' => return Some(k),
            b'\n' => return None,
            b'\\' => k += 2,
            _ => k += 1,
        }
    }
}

/// JSON 숫자 표기가 맞는지. (2026-12-23)
fn is_number(word: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    let body = word.strip_prefix('-').unwrap_or(word);
    let (body, exponent) = match body.split_once(['e', 'E']) {
        Some((b, e)) => (b, Some(e.strip_prefix(['+', '-']).unwrap_or(e))),
        None => (body, None),
    };
    let (whole, fraction) = match body.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (body, None),
    };
    digits(whole)
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.is_none_or(digits)
        && exponent.is_none_or(digits)
}

impl Tree {
    /// 원문을 해석한다. `many` 면 값이 여러 개 이어져도 된다. (2026-12-23)
    /// 실패하면 사용자에게 보여 줄 이유를 준다.
    fn parse(source: &[String], many: bool) -> Result<Tree, String> {
        let text = source.join("\n");
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
        match parse_nodes(&text, many) {
            Ok(nodes) => Ok(Tree {
                text,
                line_starts,
                nodes,
            }),
            Err((at, why)) => {
                let line = line_starts.partition_point(|s| *s <= at);
                Err(format!("{why} at line {line}"))
            }
        }
    }

    /// 원문 바이트 위치의 (줄, 글자 위치). (2026-12-23)
    fn place(&self, at: usize) -> (usize, usize) {
        let line = self.line_starts.partition_point(|s| *s <= at) - 1;
        let column = self.text[self.line_starts[line]..at].chars().count();
        (line, column)
    }

    /// 원문 (줄, 글자 위치)에 있는 항목. 줄 처음이면 그 줄에서 시작하는 첫 항목이다. (2026-12-23)
    fn node_at(&self, (line, column): (usize, usize)) -> usize {
        let Some(&start) = self.line_starts.get(line) else {
            return self.nodes.len() - 1;
        };
        let row = self.text[start..].lines().next().unwrap_or("");
        let skipped: usize = row.chars().take(column).map(char::len_utf8).sum();
        let lead = row.len() - row.trim_start().len();
        let at = start + skipped.max(lead);
        self.nodes
            .partition_point(|n| n.start() <= at)
            .saturating_sub(1)
    }

    /// 항목 앞의 들여쓰기·표식·이름과 그 색. (2026-12-23)
    fn head(&self, id: usize) -> (String, Vec<(usize, Style)>) {
        let node = &self.nodes[id];
        let mark = match (node.can_open(), node.open) {
            (false, _) => "  ",
            (true, true) => "▾ ",
            (true, false) => "▸ ",
        };
        let mut text = "  ".repeat(node.depth.min(MAX_INDENT) as usize) + mark;
        let mut runs = vec![(text.chars().count(), Style::default().fg(Color::White))];
        if node.has_key {
            let key = readable(&self.text[node.key.0 as usize..node.key.1 as usize]);
            runs.push((key.chars().count(), syntax::style(Token::Key)));
            text.push_str(&key);
        } else if node.parent != NO_PARENT || self.nodes[0].end as usize != self.nodes.len() {
            let index = node.index.to_string();
            runs.push((index.len(), Style::default().fg(Color::Gray)));
            text.push_str(&index);
        } else {
            return (text, runs);
        }
        text.push_str(": ");
        runs.push((2, Style::default().fg(Color::White)));
        (text, runs)
    }

    /// 화면에 보일 한 줄. (2026-12-23)
    fn row_text(&self, id: usize) -> String {
        let node = &self.nodes[id];
        let mut text = self.head(id).0;
        let s = if node.count == 1 { "" } else { "s" };
        match node.kind {
            Kind::Object => text.push_str(&format!("{{{} key{s}}}", node.count)),
            Kind::Array => text.push_str(&format!("[{} item{s}]", node.count)),
            _ => text.push_str(&readable(
                &self.text[node.value.0 as usize..node.value.1 as usize],
            )),
        }
        text
    }

    /// 한 줄의 (문자 수, 스타일) 구간. 마지막 구간은 줄 끝까지다. (2026-12-23)
    fn runs(&self, id: usize) -> Vec<(usize, Style)> {
        let mut runs = self.head(id).1;
        let style = match self.nodes[id].kind {
            Kind::Object | Kind::Array => Style::default().fg(Color::Gray),
            Kind::Text => syntax::style(Token::Str),
            Kind::Number => syntax::style(Token::Number),
            Kind::Word => syntax::style(Token::Constant),
        };
        runs.push((usize::MAX, style));
        runs
    }

    /// 검색할 글자 구간 — 이름과 값만 찾고 표식·순번·개수는 뺀다. (2026-12-23)
    fn searchable(&self, id: usize) -> Range<usize> {
        let node = &self.nodes[id];
        let runs = self.head(id).1;
        let mark = runs[0].0;
        let head: usize = runs.iter().map(|r| r.0).sum();
        let from = if node.has_key { mark } else { head };
        let to = match (node.is_container(), node.has_key) {
            (false, _) => usize::MAX,
            (true, true) => head - 2,
            (true, false) => from,
        };
        from..to
    }

    /// `from..to` 항목 중 지금 보이는 것(닫힌 묶음의 속은 빼고). (2026-12-23)
    fn visible(&self, from: usize, to: usize) -> Vec<u32> {
        let mut out = Vec::new();
        let mut id = from;
        while id < to {
            out.push(id as u32);
            let node = &self.nodes[id];
            id = if node.is_container() && !node.open {
                node.end as usize
            } else {
                id + 1
            };
        }
        out
    }

    /// 그 항목이 보이도록 상위 묶음을 모두 연다. 새로 연 것이 있으면 true. (2026-12-23)
    fn open_parents(&mut self, id: usize) -> bool {
        let mut changed = false;
        let mut up = self.nodes[id].parent;
        while up != NO_PARENT {
            let node = &mut self.nodes[up as usize];
            changed |= !node.open;
            node.open = true;
            up = node.parent;
        }
        changed
    }
}

/// 원문을 항목 목록으로 바꾼다. 실패하면 (바이트 위치, 이유). (2026-12-23)
fn parse_nodes(text: &str, many: bool) -> Result<Vec<Node>, (usize, &'static str)> {
    let b = text.as_bytes();
    let mut nodes: Vec<Node> = Vec::new();
    let mut stack: Vec<u32> = Vec::new();
    let mut key: Option<(u32, u32)> = None;
    let mut roots = 0;
    let mut want = Want::Value;
    let mut i = if text.starts_with('\u{FEFF}') { 3 } else { 0 };
    loop {
        i = skip_blank(b, i);
        let Some(&c) = b.get(i) else { break };
        let parent = stack.last().copied();
        let in_object = parent.is_some_and(|p| nodes[p as usize].kind == Kind::Object);
        if want == Want::CommaOrEnd {
            if parent.is_none() {
                if !many {
                    return Err((i, "extra text after the value"));
                }
                want = Want::Value;
                continue;
            }
            if c == b',' {
                i += 1;
                want = if in_object {
                    Want::KeyOrEnd
                } else {
                    Want::ValueOrEnd
                };
                continue;
            }
        }
        let close = if in_object { b'}' } else { b']' };
        if want != Want::Value && c == close {
            if let Some(p) = stack.pop() {
                nodes[p as usize].end = nodes.len() as u32;
            }
            i += 1;
            want = Want::CommaOrEnd;
            continue;
        }
        if want == Want::CommaOrEnd {
            return Err((i, "missing comma or closing bracket"));
        }
        if want == Want::KeyOrEnd {
            if c != b'"' {
                return Err((i, "missing key"));
            }
            let end = string_end(b, i).ok_or((i, "unclosed string"))?;
            key = Some((i as u32 + 1, end as u32));
            i = skip_blank(b, end + 1);
            if b.get(i) != Some(&b':') {
                return Err((i, "missing colon"));
            }
            i += 1;
            want = Want::Value;
            continue;
        }
        let (kind, end) = match c {
            b'{' => (Kind::Object, i + 1),
            b'[' => (Kind::Array, i + 1),
            b'"' => (
                Kind::Text,
                string_end(b, i).ok_or((i, "unclosed string"))? + 1,
            ),
            _ => {
                let len = b[i..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || b"+-._".contains(c))
                    .count();
                let word = &text[i..i + len];
                match word {
                    "true" | "false" | "null" | "NaN" | "Infinity" | "-Infinity" => {
                        (Kind::Word, i + len)
                    }
                    _ if is_number(word) => (Kind::Number, i + len),
                    _ => return Err((i, "unexpected text")),
                }
            }
        };
        if nodes.len() >= MAX_NODES {
            return Err((i, "too many items"));
        }
        let id = nodes.len() as u32;
        let index = match parent {
            Some(p) => {
                nodes[p as usize].count += 1;
                nodes[p as usize].count - 1
            }
            None => {
                roots += 1;
                roots - 1
            }
        };
        nodes.push(Node {
            parent: parent.unwrap_or(NO_PARENT),
            depth: stack.len() as u32,
            index,
            count: 0,
            end: id + 1,
            has_key: key.is_some(),
            key: key.take().unwrap_or((0, 0)),
            value: (i as u32, end as u32),
            kind,
            open: false,
        });
        i = end;
        want = match kind {
            Kind::Object => Want::KeyOrEnd,
            Kind::Array => Want::ValueOrEnd,
            _ => Want::CommaOrEnd,
        };
        if want != Want::CommaOrEnd {
            stack.push(id);
        }
    }
    if !stack.is_empty() || (want == Want::Value && !nodes.is_empty()) {
        return Err((b.len(), "unexpected end"));
    }
    Ok(nodes)
}

/// `\uXXXX` 로 적힌 글자(한글 등)를 읽을 수 있게 푼다. (2026-12-23)
/// 줄바꿈·제어 문자·폭 없는 글자와 다른 이스케이프는 원문 표기를 그대로 둔다.
fn readable(raw: &str) -> String {
    use unicode_width::UnicodeWidthChar;
    let unit = |s: &str| -> Option<u16> {
        let hex = s.strip_prefix("\\u")?.get(..4)?;
        hex.bytes().all(|c| c.is_ascii_hexdigit()).then_some(())?;
        u16::from_str_radix(hex, 16).ok()
    };
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let units = [unit(rest), rest.get(6..).and_then(unit)];
        let decoded = units[0].and_then(|first| {
            if let Some(c) = char::from_u32(u32::from(first)) {
                return Some((c, 6));
            }
            let pair = char::decode_utf16([first, units[1]?]).next()?.ok()?;
            Some((pair, 12))
        });
        match decoded.filter(|(c, _)| c.width().unwrap_or(0) > 0 && !matches!(c, '"' | '\\')) {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                // 역슬래시와 그 다음 글자는 한 묶음이다(`\\u0041` 은 글자 A 가 아니다).
                let len = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                out.push_str(&rest[..len]);
                rest = &rest[len..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 뷰어가 들고 있는 JSON 트리 상태. 화면 글자는 `ViewState::lines` 에 둔다.
pub struct JsonView {
    tree: Tree,
    /// 트리를 보여 주는 중인지(아니면 원문).
    shown: bool,
    /// 화면 줄마다 항목 번호.
    rows: Vec<u32>,
    /// 커서가 있는 화면 줄.
    sel: usize,
    /// 지금 화면에 없는 쪽의 줄 — 트리를 볼 때는 원문.
    source: Vec<String>,
    /// 원문으로 바꿨을 때의 원문 위치와 트리의 맨 윗줄. 원문을 움직이지 않고 돌아오면
    /// 보던 화면을 그대로 되살린다.
    left_at: Option<(SourcePlace, usize)>,
    /// 이 검색어가 있는 항목은 이미 모두 열어 두었다(다음 찾기마다 전체를 다시 훑지 않게).
    opened_for: String,
}

/// 원문 화면의 위치 — 맨 윗줄, 가로 스크롤, 한 줄만 넘긴 위치, 검색 결과 번호.
type SourcePlace = (usize, usize, Option<(usize, usize)>, usize);

impl JsonView {
    /// 원문 줄로 트리를 만든다. 값이 없는 파일이면 None. (2026-12-23)
    pub fn new(source: &[String], many: bool) -> Result<Option<JsonView>, String> {
        let mut tree = Tree::parse(source, many)?;
        if tree.nodes.is_empty() {
            return Ok(None);
        }
        // 값이 하나면 첫 단계를 열어 두고, 여러 개면 목록만 보여 준다.
        if tree.nodes[0].end as usize == tree.nodes.len() {
            tree.nodes[0].open = true;
        }
        Ok(Some(JsonView {
            tree,
            shown: false,
            rows: Vec::new(),
            sel: 0,
            source: Vec::new(),
            left_at: None,
            opened_for: String::new(),
        }))
    }

    /// 트리를 보여 주는 중인지. (2026-12-23)
    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// 화면 줄의 (문자 수, 스타일) 구간. (2026-12-23)
    pub fn line_runs(&self, line: usize) -> Vec<(usize, Style)> {
        self.rows
            .get(line)
            .map_or_else(Vec::new, |id| self.tree.runs(*id as usize))
    }

    /// 그 줄에서 검색할 글자 구간. (2026-12-23)
    pub fn searchable(&self, line: usize) -> Range<usize> {
        self.rows
            .get(line)
            .map_or(0..0, |id| self.tree.searchable(*id as usize))
    }
}

/// 뷰어의 JSON 트리 조작.
impl ViewState {
    /// 트리를 보여 주는 중이면 커서가 있는 줄. (2026-12-23)
    pub fn tree_cursor(&self) -> Option<usize> {
        self.json.as_ref().filter(|j| j.shown).map(|j| j.sel)
    }

    /// 트리와 원문을 바꾼다. JSON 이 아니면 false. (2026-12-23)
    /// 커서가 있던 항목이 바뀐 화면에서도 보이고, 열고 닫은 상태는 그대로 남는다.
    pub fn toggle_json(&mut self, height: usize) -> bool {
        let height = self.real_height(height);
        let Some(json) = self.json.as_ref() else {
            return false;
        };
        if json.shown {
            self.show_json_source(height);
        } else {
            self.show_json_tree(height);
        }
        true
    }

    /// 커서가 있는 항목의 자리로 원문을 연다. (2026-12-23)
    fn show_json_source(&mut self, height: usize) {
        let Some(json) = self.json.as_mut() else {
            return;
        };
        let place = json
            .tree
            .place(json.tree.nodes[json.rows[json.sel] as usize].start());
        let tree_top = self.top;
        json.shown = false;
        self.lines = std::mem::take(&mut json.source);
        self.hscroll = 0;
        self.shift = None;
        self.top = place.0.saturating_sub(CONTEXT_ROWS);
        self.scroll(0, height);
        let gutter = crate::ui_dialogs::line_number_width(self.lines.len()) as usize;
        self.width = (self.width + 1).saturating_sub(gutter);
        self.reveal_column(place, self.width);
        self.search_again();
        self.cur = self
            .hits
            .iter()
            .position(|h| (h.line, h.start) >= place)
            .unwrap_or(0);
        let here = self.source_place();
        if let Some(json) = self.json.as_mut() {
            json.left_at = Some((here, tree_top));
        }
    }

    /// 지금 원문 화면의 위치. (2026-12-23)
    fn source_place(&self) -> SourcePlace {
        (self.top, self.hscroll, self.shift, self.cur)
    }

    /// 원문에서 보던 자리의 항목을 커서로 잡아 트리를 연다. (2026-12-23)
    pub(crate) fn show_json_tree(&mut self, height: usize) {
        let here = self.source_place();
        let hit = self.hits.get(self.cur).copied();
        let hit = hit.filter(|h| (self.top..self.top + height).contains(&h.line));
        let line = self.shift.map_or(self.top, |s| s.0);
        let place = hit.map_or((line, self.offset_of(line)), |h| (h.line, h.start));
        let gutter = crate::ui_dialogs::line_number_width(self.lines.len()) as usize;
        let Some(json) = self.json.as_mut() else {
            return;
        };
        json.shown = true;
        json.source = std::mem::take(&mut self.lines);
        if self.width > 0 {
            self.width = (self.width + gutter).saturating_sub(1);
        }
        self.hscroll = 0;
        self.shift = None;
        let back = json.left_at.take().filter(|(place, _)| *place == here);
        if let Some((_, top)) = back {
            // 원문을 움직이지 않았으면 커서와 화면을 그대로 되살린다.
            self.top = top;
            let id = json.rows[json.sel] as usize;
            self.lay_out_tree(id, height);
            return;
        }
        let id = json.tree.node_at(place);
        json.tree.open_parents(id);
        self.top = 0;
        self.lay_out_tree(id, height);
        self.top = self.cursor_row().saturating_sub(CONTEXT_ROWS);
        self.show_cursor(height);
    }

    /// 보이는 줄을 모두 다시 만들고 `id` 항목에 커서를 둔다. (2026-12-23)
    fn lay_out_tree(&mut self, id: usize, height: usize) {
        let Some(json) = self.json.as_mut() else {
            return;
        };
        json.rows = json.tree.visible(0, json.tree.nodes.len());
        self.lines = json
            .rows
            .iter()
            .map(|id| json.tree.row_text(*id as usize))
            .collect();
        // 닫힌 묶음 속의 항목이면 그것을 품은 줄에 선다.
        json.sel = json
            .rows
            .partition_point(|r| *r as usize <= id)
            .saturating_sub(1);
        self.shift = None;
        self.search_again();
        self.point_at_cursor_hit();
        self.show_cursor(height);
    }

    /// 커서가 있는 줄. 트리가 아니면 0. (2026-12-23)
    fn cursor_row(&self) -> usize {
        self.tree_cursor().unwrap_or(0)
    }

    /// 실제로 그린 줄 수. 아직 그리지 않았으면 받은 값을 쓴다. (2026-12-23)
    fn real_height(&self, height: usize) -> usize {
        if self.height > 0 {
            self.height
        } else {
            height.max(1)
        }
    }

    /// 커서 줄부터 처음 나오는 결과를 현재 검색 결과로 삼는다. (2026-12-23)
    fn point_at_cursor_hit(&mut self) {
        let row = self.cursor_row();
        let next = self.hits.partition_point(|h| h.line < row);
        self.cur = if next < self.hits.len() { next } else { 0 };
    }

    /// 커서 줄이 화면 안에 오도록 맨 윗줄을 맞춘다. (2026-12-23)
    pub fn show_cursor(&mut self, height: usize) {
        let Some(row) = self.tree_cursor() else {
            return;
        };
        let height = height.max(1);
        if row < self.top {
            self.top = row;
        } else if row >= self.top + height {
            self.top = row + 1 - height;
        }
        self.top = self.top.min(self.lines.len().saturating_sub(height));
    }

    /// 휠로 넘긴 뒤 커서가 화면 밖이면 화면 끝줄로 데려온다. (2026-12-23)
    pub(crate) fn drag_cursor(&mut self, height: usize) {
        let last = self.lines.len().saturating_sub(1);
        let height = self.real_height(height);
        let top = self.top;
        if let Some(json) = self.json.as_mut().filter(|j| j.shown) {
            json.sel = json.sel.clamp(top, top + height - 1).min(last);
        }
    }

    /// 커서를 그 줄로 옮긴다. 옆으로 넘겨 둔 줄은 되돌린다. (2026-12-23)
    pub(crate) fn set_cursor(&mut self, row: usize, height: usize) {
        let last = self.lines.len().saturating_sub(1);
        if let Some(json) = self.json.as_mut().filter(|j| j.shown) {
            json.sel = row.min(last);
            self.shift = self.shift.filter(|s| s.0 == json.sel);
            self.show_cursor(height);
        }
    }

    /// 닫힌 묶음 속까지 찾아, 검색어가 있는 항목이 모두 보이게 연다. (2026-12-23)
    pub(crate) fn open_matches(&mut self, height: usize) {
        let query = self.query.clone();
        let Some(json) = self.json.as_mut().filter(|j| j.shown) else {
            return;
        };
        if query.is_empty() || query == json.opened_for {
            return;
        }
        // 하위 항목의 번호가 늘 더 크므로, 뒤에서부터 한 번만 훑으면 상위까지 모두 열린다.
        let mut inside = vec![false; json.tree.nodes.len()];
        let mut changed = false;
        for id in (0..json.tree.nodes.len()).rev() {
            let range = json.tree.searchable(id);
            let found = !range.is_empty()
                && crate::viewer::has_match(&json.tree.row_text(id), &query, &range);
            let node = &mut json.tree.nodes[id];
            if inside[id] {
                changed |= !node.open;
                node.open = true;
            }
            if (found || inside[id]) && node.parent != NO_PARENT {
                inside[node.parent as usize] = true;
            }
        }
        json.opened_for = query;
        if changed {
            let current = self
                .hits
                .get(self.cur)
                .map(|h| (json.rows[h.line], h.start));
            let id = json.rows[json.sel] as usize;
            self.lay_out_tree(id, height);
            // 새 줄이 끼어도 보고 있던 결과에서 이어서 찾는다.
            if let (Some((id, start)), Some(json)) = (current, self.json.as_ref()) {
                let row = json.rows.partition_point(|r| *r < id);
                let same = self
                    .hits
                    .iter()
                    .position(|h| (h.line, h.start) == (row, start));
                self.cur = same.unwrap_or(self.cur);
            }
        }
    }

    /// 커서가 있는 묶음을 열거나 닫는다. 열고 닫을 것이 없으면 false. (2026-12-23)
    fn set_open(&mut self, open: bool, height: usize) -> bool {
        let Some(json) = self.json.as_mut().filter(|j| j.shown) else {
            return false;
        };
        let row = json.sel;
        let id = json.rows[row] as usize;
        if !json.tree.nodes[id].can_open() || json.tree.nodes[id].open == open {
            return false;
        }
        if !open {
            json.opened_for.clear();
        }
        let end = json.tree.nodes[id].end as usize;
        // 큰 문서에서도 빠르도록 바뀌는 줄만 갈아 끼운다.
        let after = json.rows.partition_point(|r| (*r as usize) < end);
        let inside = if open {
            json.tree.visible(id + 1, end)
        } else {
            Vec::new()
        };
        json.tree.nodes[id].open = open;
        let texts: Vec<String> = inside
            .iter()
            .map(|id| json.tree.row_text(*id as usize))
            .collect();
        self.lines.splice(row + 1..after, texts);
        json.rows.splice(row + 1..after, inside);
        self.lines[row] = json.tree.row_text(id);
        self.shift = None;
        self.search_again();
        self.point_at_cursor_hit();
        self.show_cursor(height);
        true
    }

    /// 모두 열거나, 첫 단계만 남기고 모두 닫는다. (2026-12-23)
    fn set_all_open(&mut self, open: bool, height: usize) {
        let Some(json) = self.json.as_mut() else {
            return;
        };
        let id = json.rows[json.sel] as usize;
        let single = json.tree.nodes[0].end as usize == json.tree.nodes.len();
        json.opened_for.clear();
        for (n, node) in json.tree.nodes.iter_mut().enumerate() {
            node.open = open || (single && n == 0);
        }
        self.lay_out_tree(id, height);
    }

    /// 상위 묶음 줄로 커서를 옮긴다. (2026-12-23)
    fn go_to_parent(&mut self, height: usize) {
        let Some(json) = self.json.as_ref() else {
            return;
        };
        let parent = json.tree.nodes[json.rows[json.sel] as usize].parent;
        if parent != NO_PARENT {
            let row = json.rows.partition_point(|r| *r < parent);
            self.set_cursor(row, height);
        }
    }

    /// 마우스로 누른 화면 줄에 커서를 두고, 묶음이면 열거나 닫는다. (2026-12-23)
    pub fn click_tree(&mut self, line_on_screen: usize) {
        let row = self.top + line_on_screen;
        if self.tree_cursor().is_none() || row >= self.lines.len() {
            return;
        }
        let height = self.real_height(1);
        self.set_cursor(row, height);
        if !self.set_open(true, height) {
            self.set_open(false, height);
        }
    }

    /// 트리의 키를 처리한다. 트리가 아니거나 쓰지 않는 키면 false. (2026-12-23)
    pub fn tree_key(&mut self, key: KeyEvent, height: usize) -> bool {
        let Some(row) = self.tree_cursor() else {
            return false;
        };
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let height = self.real_height(height);
        match key.code {
            KeyCode::Up => self.set_cursor(row.saturating_sub(1), height),
            KeyCode::Down => self.set_cursor(row + 1, height),
            KeyCode::PageUp => self.set_cursor(row.saturating_sub(height), height),
            KeyCode::PageDown => self.set_cursor(row + height, height),
            KeyCode::Home => {
                self.hscroll = 0;
                self.shift = None;
                self.set_cursor(0, height);
            }
            KeyCode::End => self.set_cursor(usize::MAX, height),
            // 화면 전체를 옆으로 넘긴다.
            KeyCode::Left if shift => self.hscroll(-(SIDE_STEP as i32)),
            KeyCode::Right if shift => self.hscroll(SIDE_STEP as i32),
            KeyCode::Right => self.tree_right(row, height),
            KeyCode::Left => self.tree_left(row, height),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if !self.set_open(true, height) {
                    self.set_open(false, height);
                }
            }
            KeyCode::Char('+' | '=') => self.set_all_open(true, height),
            KeyCode::Char('-') => self.set_all_open(false, height),
            _ => return false,
        }
        true
    }

    /// 오른쪽 키 — 묶음은 열고, 열려 있으면 첫 항목으로 간다. 긴 값은 옆으로 넘긴다. (2026-12-23)
    fn tree_right(&mut self, row: usize, height: usize) {
        if self.set_open(true, height) {
            return;
        }
        let can_open = self
            .json
            .as_ref()
            .is_some_and(|j| j.tree.nodes[j.rows[row] as usize].can_open());
        if can_open {
            self.set_cursor(row + 1, height);
            return;
        }
        let offset = self.offset_of(row);
        if self.width_between(row, offset, usize::MAX) > self.width {
            self.hscroll = 0;
            self.shift = Some((row, offset + SIDE_STEP));
        }
    }

    /// 왼쪽 키 — 넘긴 값을 되돌리고, 묶음은 닫고, 그 밖에는 상위 묶음으로 간다. (2026-12-23)
    fn tree_left(&mut self, row: usize, height: usize) {
        if let Some((line, column)) = self.shift.filter(|s| s.0 == row) {
            let next = column.saturating_sub(SIDE_STEP);
            self.shift = (next > 0).then_some((line, next));
        } else if !self.set_open(false, height) {
            self.go_to_parent(height);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 그 이름의 파일로 뷰어를 연다. (2026-12-23)
    fn open(name: &str, text: &str) -> ViewState {
        ViewState::from_bytes(name, text.as_bytes())
    }

    /// 트리에서 키 하나를 누른다. (2026-12-23)
    fn press(v: &mut ViewState, code: KeyCode) {
        assert!(v.tree_key(KeyEvent::new(code, KeyModifiers::NONE), 10));
    }

    /// 트리로 열 수 있는 문서인지. (2026-12-23)
    fn valid(text: &str) -> bool {
        Tree::parse(&[text.to_string()], false).is_ok_and(|t| !t.nodes.is_empty())
    }

    /// 순서·중복 키·숫자 표기가 원문 그대로 남는다. (2026-12-23)
    #[test]
    fn the_tree_keeps_order_duplicates_and_numbers() {
        let v = open(
            "a.json",
            r#"{"b":1,"a":1.0,"a":2,"n":123456789012345678901234,"e":[],"s":"x\n\ud55c\\u0041"}"#,
        );
        assert_eq!(
            v.lines,
            [
                "▾ {6 keys}",
                "    b: 1",
                "    a: 1.0",
                "    a: 2",
                "    n: 123456789012345678901234",
                "    e: [0 items]",
                r#"    s: "x\n한\\u0041""#,
            ]
        );
    }

    /// 객체와 배열을 화살표로 열고 닫고 상위로 돌아간다. (2026-12-23)
    #[test]
    fn arrows_open_and_close_objects_and_arrays() {
        let mut v = open("a.json", r#"{"list":[{"x":1},2],"z":true}"#);
        assert_eq!(
            v.lines,
            ["▾ {2 keys}", "  ▸ list: [2 items]", "    z: true"]
        );
        press(&mut v, KeyCode::Down);
        press(&mut v, KeyCode::Right);
        assert_eq!(
            v.lines[1..],
            [
                "  ▾ list: [2 items]",
                "    ▸ 0: {1 key}",
                "      1: 2",
                "    z: true"
            ]
        );
        press(&mut v, KeyCode::Right);
        press(&mut v, KeyCode::Right);
        press(&mut v, KeyCode::Right);
        assert_eq!(
            (v.tree_cursor(), v.lines[3].as_str()),
            (Some(3), "        x: 1")
        );
        press(&mut v, KeyCode::Left);
        assert_eq!(v.tree_cursor(), Some(2), "값에서 왼쪽은 상위 묶음");
        press(&mut v, KeyCode::Left);
        assert_eq!(v.lines.len(), 5, "열린 묶음에서 왼쪽은 닫기");
        press(&mut v, KeyCode::Left);
        press(&mut v, KeyCode::Enter);
        assert_eq!(v.lines.len(), 3);
        press(&mut v, KeyCode::Char('+'));
        assert_eq!(v.lines.len(), 6);
        assert_eq!(v.tree_cursor(), Some(1));
        press(&mut v, KeyCode::Char('-'));
        assert_eq!(v.lines.len(), 3);
        // 바꿔 끼운 줄이 전체를 다시 만든 것과 같다.
        for code in [KeyCode::Right, KeyCode::Down, KeyCode::Right, KeyCode::Up] {
            press(&mut v, code);
            let j = v.json.as_ref().unwrap();
            let rows = j.tree.visible(0, j.tree.nodes.len());
            assert_eq!(rows, j.rows);
            let texts: Vec<_> = rows.iter().map(|r| j.tree.row_text(*r as usize)).collect();
            assert_eq!(texts, v.lines);
        }
    }

    /// F2 를 오가도 연 상태와 커서가 남고, 원문에서 움직이면 그 자리의 항목으로 온다. (2026-12-23)
    #[test]
    fn toggling_keeps_the_open_items_and_the_cursor() {
        let body: String = (0..50)
            .map(|n| format!("  \"k{n}\": [\n    {n}\n  ],\n"))
            .collect();
        let mut v = open("a.json", &format!("{{\n{body}  \"end\": 0\n}}"));
        for _ in 0..41 {
            press(&mut v, KeyCode::Down);
        }
        press(&mut v, KeyCode::Right);
        let before = (v.lines.clone(), v.top, v.tree_cursor());
        assert!(v.toggle_json(10));
        assert_eq!(v.tree_cursor(), None);
        assert!(v.lines[v.top..v.top + 10].contains(&"  \"k40\": [".to_string()));
        v.toggle_json(10);
        assert_eq!((v.lines.clone(), v.top, v.tree_cursor()), before);
        v.toggle_json(10);
        v.goto(false, 10);
        v.scroll(31, 10);
        v.toggle_json(10);
        assert_eq!(v.lines[v.tree_cursor().unwrap()], "  ▸ k10: [1 item]");
    }

    /// 한 줄로 붙은 JSON 도 커서 항목의 글자 위치를 보여 준다. (2026-12-23)
    #[test]
    fn toggling_a_one_line_file_shows_the_item() {
        let body: Vec<String> = (0..90).map(|n| format!("\"키{n}\":{n}")).collect();
        let mut v = open("a.json", &format!("{{{}}}", body.join(",")));
        v.width = 40;
        for _ in 0..71 {
            press(&mut v, KeyCode::Down);
        }
        v.toggle_json(10);
        let shown: String = v.lines[0].chars().skip(v.offset_of(0)).collect();
        assert!(shown.starts_with("\"키70\":70"), "{shown}");
        v.hscroll(12);
        v.toggle_json(10);
        assert_eq!(v.lines[v.tree_cursor().unwrap()], "    키71: 71");
    }

    /// 닫힌 묶음 속의 글자도 찾아 열고 커서를 옮긴다. 순번과 개수는 찾지 않는다. (2026-12-23)
    #[test]
    fn search_opens_closed_items() {
        let mut v = open(
            "a.json",
            r#"{"a":{"b":["needle",{"c":"needle"}]},"items":3}"#,
        );
        v.set_query("needle");
        assert!(v.find_from_view(10));
        assert_eq!(v.hits.len(), 2);
        assert_eq!(v.tree_cursor(), Some(v.hits[0].line));
        v.find(true, 10);
        assert_eq!(v.lines[v.tree_cursor().unwrap()], "          c: \"needle\"");
        // 다시 닫아도 다음 찾기가 열어 준다.
        press(&mut v, KeyCode::Char('-'));
        assert!(v.hits.is_empty());
        assert!(v.find(true, 10));
        assert!(v.lines[v.tree_cursor().unwrap()].contains("needle"));
        v.set_query("item");
        v.find_from_view(10);
        assert_eq!(v.hits.len(), 1, "키 items 만 찾는다");
    }

    /// 휠로 넘기면 커서가 화면 안으로 따라오고, 긴 값은 좌우 키로 본다. (2026-12-23)
    #[test]
    fn the_cursor_stays_on_screen_and_long_values_scroll() {
        let text = format!("[{}\"{}\"]", "1,".repeat(100), "긴값".repeat(50));
        let mut v = open("a.json", &text);
        v.width = 30;
        v.height = 11;
        v.scroll(30, 10);
        assert_eq!((v.top, v.tree_cursor()), (30, Some(30)));
        v.scroll(-30, 10);
        assert_eq!(v.tree_cursor(), Some(10));
        press(&mut v, KeyCode::End);
        press(&mut v, KeyCode::Right);
        assert_eq!(v.shift, Some((101, 4)));
        press(&mut v, KeyCode::Left);
        assert_eq!((v.shift, v.tree_cursor()), (None, Some(101)));
        press(&mut v, KeyCode::Right);
        press(&mut v, KeyCode::Up);
        assert_eq!(v.shift, None);
    }

    /// serde_json 이 받는 문서는 모두 받고, 틀린 문서는 이유를 알리며 원문으로 연다. (2026-12-23)
    #[test]
    fn validity_matches_serde_json() {
        for text in [
            "1",
            "-0.5e+3",
            "\"\"",
            "[]",
            "{}",
            "[1,[2,{\"a\":null}]]",
            " [ true , false ] ",
            "[1 2]",
            "[1,,2]",
            "[,1]",
            "{\"a\"}",
            "{\"a\":}",
            "{a:1}",
            "01",
            "1.",
            ".5",
            "-",
            "+1",
            "[1",
            "{\"a\":1",
            "]",
            "[}",
            "{]",
            "\"a",
            "\"a\\\"",
            "nul",
            "1 2",
            "[1]]",
            "{\"a\":1 \"b\":2}",
            "가",
            "[\"\\",
            "/",
            "1e",
            "{\"a\":1}}",
            "\u{1}",
        ] {
            let serde = serde_json::from_str::<serde_json::Value>(text).is_ok();
            assert_eq!(valid(text), serde, "{text}");
        }
        assert!(
            valid("// c\n{\"a\": 1, /* x */ \"b\": [1,],}"),
            "주석과 끝 쉼표"
        );
        let bad = open("a.json", "{\n  \"a\": 1\n  \"b\": 2\n}");
        assert!(bad.json.is_none());
        assert_eq!(bad.lines.len(), 4);
        assert!(
            bad.note.as_deref().unwrap().contains("line 3"),
            "{:?}",
            bad.note
        );
        assert!(open("a.json", "").json.is_none());
        assert!(open("a.json", "\u{FEFF}[1]").json.is_some());
        assert!(open("a.txt", "[1]").json.is_none());
    }

    /// 줄마다 값이 하나인 파일은 줄별 항목으로 보여 준다. (2026-12-23)
    #[test]
    fn json_lines_show_one_item_per_line() {
        let v = open("a.jsonl", "{\"a\":1}\n{\"a\":2}\n");
        assert_eq!(v.lines, ["▸ 0: {1 key}", "▸ 1: {1 key}"]);
    }

    /// 아주 깊거나 항목이 많은 파일도 멈추지 않는다. (2026-12-23)
    #[test]
    fn deep_and_large_files_are_safe() {
        let deep = 100_000;
        let mut v = open("a.json", &("[".repeat(deep) + &"]".repeat(deep)));
        press(&mut v, KeyCode::Char('+'));
        assert_eq!(v.lines.len(), deep);
        assert!(v.lines[deep - 1].len() < 100);
        // 깊은 곳에 결과가 많아도 상위 묶음을 되풀이해 열지 않는다.
        let leaves = "7,".repeat(100_000);
        let text = "[".repeat(deep) + &leaves + "7" + &"]".repeat(deep);
        let mut v = open("a.json", &text);
        v.set_query("7");
        assert!(v.find_from_view(10));
        assert_eq!((v.hits.len(), v.lines.len()), (100_001, deep + 100_001));
        let many = open("a.json", &format!("[{}1]", "1,".repeat(MAX_NODES)));
        assert!(many.json.is_none() && many.note.is_some());
    }
}
