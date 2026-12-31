use std::borrow::Cow;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use zip::ZipArchive;

use crate::json_view::{self, JsonView};
use crate::markdown;
use crate::syntax::CodeView;

pub const VIEW_LIMIT: u64 = 16 * 1024 * 1024;
/// 이진 파일을 hex 로 보여 줄 때 읽는 최대 크기.
const HEX_LIMIT: u64 = 4 * 1024 * 1024;
/// hex 한 줄에 담는 바이트 수.
const HEX_COLS: usize = 16;
/// 화면 폭을 알기 전(첫 그리기 전)에 마크다운을 배치하는 폭.
const MD_DEFAULT_WIDTH: usize = 80;

/// 검색 결과 하나. `line` 은 줄 번호, `start`/`len` 은 그 줄 안의 문자 위치.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub line: usize,
    pub start: usize,
    pub len: usize,
}

/// 마크다운 문서의 원문과 정리한 화면의 정보. 화면 글자는 `ViewState::lines` 에 둔다.
pub struct MdView {
    /// 원문 줄.
    source: Vec<String>,
    /// 정리한 화면을 보여 주는 중인지(아니면 원문).
    formatted: bool,
    /// 지금 배치한 폭.
    width: usize,
    /// 정리한 줄마다 (문자 수, 스타일) 구간. 원문을 볼 때는 비어 있다.
    runs: Vec<Vec<(usize, Style)>>,
    /// 정리한 줄마다 시작하는 원문 위치. 원문을 볼 때는 비어 있다.
    src: Vec<markdown::Pos>,
    /// 정리한 줄마다 글자와 원문 위치의 대응. 원문을 볼 때는 비어 있다.
    spans: Vec<Vec<markdown::Span>>,
    /// 마지막으로 다시 배치했을 때의 화면 위치와 보던 원문 위치. 스크롤하지 않고 다시
    /// 배치하면 이 위치를 그대로 써서, 되풀이해도 조금씩 밀리지 않는다.
    anchor: Option<(Place, markdown::Pos)>,
}

/// 화면 위치 — 맨 윗줄, 전체 가로 스크롤, 한 줄만 넘긴 위치.
type Place = (usize, usize, Option<(usize, usize)>);

pub struct ViewState {
    pub title: String,
    pub lines: Vec<String>,
    pub top: usize,
    pub hscroll: usize,
    /// 이 줄만 옆으로 넘겨 그린다 — (줄, 첫 글자 위치). 긴 줄의 먼 곳을 보여 줄 때 쓰며,
    /// 다른 줄은 처음부터 보인다. 이 값이 있으면 `hscroll` 은 0 이다.
    pub shift: Option<(usize, usize)>,
    /// 마지막으로 그린 본문 폭(칸). 아직 그리지 않았으면 0.
    pub width: usize,
    /// 마지막으로 그린 본문 줄 수. 아직 그리지 않았으면 0.
    pub height: usize,
    /// 마지막 검색어. 비어 있으면 검색 중이 아니다.
    pub query: String,
    /// 검색어가 나오는 모든 위치(줄 순서, 앞에서부터).
    pub hits: Vec<Hit>,
    /// 지금 보고 있는 검색 결과의 인덱스(F3 / Shift-F3 로 움직인다).
    pub cur: usize,
    /// 이진 파일을 hex 로 보여 주는 중인지.
    pub hex: bool,
    /// 마크다운 파일이면 원문과 정리 상태.
    pub md: Option<MdView>,
    /// JSON 파일이면 트리와 원문의 상태.
    pub json: Option<Box<JsonView>>,
    /// 색을 입혀 보여 줄 코드 파일이면 그 언어의 상태.
    pub code: Option<CodeView>,
    /// 하단에 덧붙일 알림(JSON 을 트리로 열지 못한 이유).
    pub note: Option<String>,
    /// 마지막으로 그린 본문의 왼쪽 위 칸(마우스 클릭 위치 계산용).
    pub origin: (u16, u16),
}

impl ViewState {
    /// 텍스트 파일은 그대로, 이진 파일은 hex 덤프로 읽어 보관한다.
    pub fn from_file(path: &Path) -> io::Result<ViewState> {
        let md = fs::metadata(path)?;
        if md.len() > VIEW_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("File too large ({} bytes)", md.len()),
            ));
        }
        let bytes = fs::read(path)?;
        let name = crate::fsutil::short_path(path);
        Ok(Self::from_bytes(&name, &bytes))
    }

    /// 이미 읽어 온 바이트로 뷰어 상태를 만든다(원격 파일 보기 — F2/Ctrl-V).
    pub fn from_bytes(name: &str, bytes: &[u8]) -> ViewState {
        let binary = looks_binary(bytes);
        let (lines, hex) = if binary {
            // 큰 이진 파일은 앞부분만 hex 로 보여 준다.
            let cut = bytes.len().min(HEX_LIMIT as usize);
            let mut lines = hex_lines(&bytes[..cut]);
            if cut < bytes.len() {
                lines.push(format!(
                    "... truncated: showing {cut} of {} bytes",
                    bytes.len()
                ));
            }
            (lines, true)
        } else {
            let text = String::from_utf8_lossy(bytes);
            let mut lines: Vec<String> = text.lines().map(|l| l.replace('\t', "    ")).collect();
            if lines.is_empty() {
                lines.push(String::new());
            }
            (lines, false)
        };
        let md = !hex && bytes.len() <= markdown::RENDER_LIMIT && markdown::is_markdown_name(name);
        let mut st = ViewState {
            title: if hex {
                format!("{name} (hex)")
            } else {
                name.to_string()
            },
            lines,
            top: 0,
            hscroll: 0,
            shift: None,
            width: 0,
            height: 0,
            query: String::new(),
            hits: Vec::new(),
            cur: 0,
            hex,
            md: None,
            json: None,
            code: None,
            note: None,
            origin: (0, 0),
        };
        if !hex {
            st.code = CodeView::for_file(name, &st.lines[0]);
            if let Some(many) = json_view::json_name(name) {
                match JsonView::new(&st.lines, many) {
                    Ok(json) => st.json = json.map(Box::new),
                    Err(why) => st.note = Some(format!("Not a JSON tree: {why}")),
                }
                st.toggle_json(1);
            }
        }
        if md {
            st.md = Some(MdView {
                source: st.lines.clone(),
                formatted: true,
                width: MD_DEFAULT_WIDTH,
                runs: Vec::new(),
                src: Vec::new(),
                spans: Vec::new(),
                anchor: None,
            });
            st.rebuild_markdown((0, 0));
        }
        st
    }

    /// 정리한 화면(마크다운이나 JSON 트리)을 보여 주는 중인지 본다. 2026-12-22
    pub fn is_formatted(&self) -> bool {
        self.md.as_ref().is_some_and(|md| md.formatted) || self.tree_cursor().is_some()
    }

    /// 정리한 화면과 원문을 바꾼다. 바꿀 화면이 없는 파일이면 그대로 둔다. (2026-12-23)
    pub fn toggle_view(&mut self, height: usize) {
        if !self.toggle_json(height) {
            self.toggle_markdown(height);
        }
    }

    /// 검색 결과가 없을 때의 알림. 정리 화면에는 기호가 없고 줄도 나뉘므로 원문을 권한다. 2026-12-22
    pub fn not_found(&self) -> String {
        let hint = if self.is_formatted() {
            "  (F2 searches the source)"
        } else {
            ""
        };
        format!("Not found: {}{hint}", self.query)
    }

    /// 정리한 줄이나 코드 줄의 (문자 수, 스타일) 구간. 색이 없는 줄이면 비어 있다. 2026-12-22
    pub fn line_runs(&self, line: usize) -> Cow<'_, [(usize, Style)]> {
        if let Some(md) = &self.md {
            return Cow::Borrowed(md.runs.get(line).map_or(&[], Vec::as_slice));
        }
        if let Some(json) = self.json.as_ref().filter(|json| json.is_shown()) {
            return Cow::Owned(json.line_runs(line));
        }
        match (&self.code, self.lines.get(line)) {
            (Some(code), Some(text)) => Cow::Owned(code.line_runs(line, text)),
            _ => Cow::Borrowed(&[]),
        }
    }

    /// 그리기 직전에 부른다 — 화면에 보이는 코드 줄까지 해석해 둔다. (2026-12-23)
    pub fn fit_code(&mut self, height: usize) {
        if self.tree_cursor().is_none() {
            if let Some(code) = self.code.as_mut() {
                code.prepare(&self.lines, self.top + height);
            }
        }
    }

    /// 마크다운이면 정리 화면과 원문을 바꾼다. 마크다운이 아니면 false. 2026-12-22
    /// 보던 문서 위치와 검색어를 유지하고, 보이던 검색 결과는 바뀐 화면에서도 보이게 한다.
    pub fn toggle_markdown(&mut self, height: usize) -> bool {
        let anchor = self.markdown_anchor();
        let seen = self.hit_on_screen(height);
        let seen = self
            .hits
            .get(self.cur)
            .filter(|_| seen)
            .and_then(|hit| self.source_of_hit(hit));
        let Some(md) = self.md.as_mut() else {
            return false;
        };
        md.formatted = !md.formatted;
        let width = md.width;
        self.hscroll = 0;
        self.replace_markdown(anchor, height);
        // 다시 그리기 전이라 본문 폭을 직접 구한다 — 정리 화면은 여백 한 칸, 원문은 라인번호 바.
        if self.is_formatted() {
            self.width = width + 1;
        } else {
            let gutter = crate::ui_dialogs::line_number_width(self.lines.len()) as usize;
            self.width = (width + 2).saturating_sub(gutter);
            self.reveal_column(anchor, self.width);
        }
        if let Some(same) = seen.and_then(|at| self.hit_at(at)) {
            self.cur = same;
            self.reveal(height);
        } else {
            self.cur = self
                .hits
                .iter()
                .position(|h| h.line >= self.top)
                .unwrap_or(0);
        }
        self.remember_anchor(anchor);
        true
    }

    /// 현재 검색 결과가 지금 화면에 일부라도 보이는지. 2026-12-22
    fn hit_on_screen(&self, height: usize) -> bool {
        self.hits.get(self.cur).is_some_and(|hit| {
            let offset = self.offset_of(hit.line);
            self.rows_on_screen(height).contains(&hit.line)
                && offset < hit.start + hit.len
                && (self.width == 0 || self.width_between(hit.line, offset, hit.start) < self.width)
        })
    }

    /// 화면에 그려지는 줄의 범위. 2026-12-22
    /// 스크롤 단위 `height` 는 실제로 그린 줄 수보다 작을 수 있다.
    fn rows_on_screen(&self, height: usize) -> std::ops::Range<usize> {
        self.top..self.top + height.max(self.height).max(1)
    }

    /// 한 줄의 `from` 글자부터 `to` 글자 앞까지의 표시 폭. 2026-12-22
    pub(crate) fn width_between(&self, line: usize, from: usize, to: usize) -> usize {
        let text = self.lines.get(line).map_or("", String::as_str);
        text.chars()
            .skip(from)
            .take(to.saturating_sub(from))
            .map(|c| c.width().unwrap_or(0))
            .sum()
    }

    /// 검색 결과의 첫 글자가 나온 원문 위치. 원문에 없는 장식이면 None. 2026-12-22
    fn source_of_hit(&self, hit: &Hit) -> Option<markdown::Pos> {
        let md = self.md.as_ref()?;
        if md.src.is_empty() {
            return Some((hit.line, hit.start));
        }
        markdown::source_of(md.spans.get(hit.line)?, hit.start)
    }

    /// 원문 위치 `at` 에서 시작하는 검색 결과의 번호. 2026-12-22
    /// 링크 주소처럼 지금 화면에 없는 글자였으면 None — 다른 결과로 대신하지 않는다.
    fn hit_at(&self, at: markdown::Pos) -> Option<usize> {
        let md = self.md.as_ref()?;
        if md.src.is_empty() {
            return self
                .hits
                .binary_search_by_key(&at, |h| (h.line, h.start))
                .ok();
        }
        // 그 원문 줄에서 나온 화면 줄들과, 앞줄에서 이어져 그 줄을 품은 화면 줄만 본다.
        let from = md.src.partition_point(|s| *s < (at.0, 0)).saturating_sub(1);
        let to = md.src.partition_point(|s| *s < (at.0 + 1, 0));
        let first = self.hits.partition_point(|h| h.line < from);
        let last = self.hits.partition_point(|h| h.line < to);
        (first..last).find(|k| self.source_of_hit(&self.hits[*k]) == Some(at))
    }

    /// 그리기 직전에 부른다 — 창 폭이 바뀌었으면 다시 배치한다. 2026-12-22
    pub fn fit_markdown(&mut self, width: usize, height: usize) {
        let Some(md) = self
            .md
            .as_mut()
            .filter(|md| md.formatted && md.width != width)
        else {
            return;
        };
        md.width = width;
        let cur = self.cur;
        let anchor = self.markdown_anchor();
        self.replace_markdown(anchor, height);
        self.cur = cur.min(self.hits.len().saturating_sub(1));
    }

    /// 원문 위치 `anchor` 가 맨 위에 오게 다시 배치하고 그 위치를 기억한다. 2026-12-22
    fn replace_markdown(&mut self, anchor: markdown::Pos, height: usize) {
        self.rebuild_markdown(anchor);
        self.scroll(0, height);
        self.remember_anchor(anchor);
    }

    /// 지금 화면이 원문 위치 `anchor` 를 보여 주고 있다고 적어 둔다. 2026-12-22
    fn remember_anchor(&mut self, anchor: markdown::Pos) {
        let place = (self.top, self.hscroll, self.shift);
        if let Some(md) = self.md.as_mut() {
            md.anchor = Some((place, anchor));
        }
    }

    /// 원문의 긴 줄에서 보던 글자가 화면 밖이면 그 줄만 그 글자까지 넘긴다. 2026-12-22
    /// `room` 은 본문 폭이다. 앞쪽 절반 안에 보이면 줄 처음부터 보여 준다.
    pub(crate) fn reveal_column(&mut self, (line, column): markdown::Pos, room: usize) {
        let Some(text) = self.lines.get(line) else {
            return;
        };
        let before: String = text.chars().take(column).collect();
        if text.width() > room && before.width() > room / 2 {
            self.shift = Some((line, column));
        }
    }

    /// 지금 보고 있는 원문 위치. 다시 배치한 뒤 움직이지 않았으면 그때 위치다. 2026-12-22
    fn markdown_anchor(&self) -> markdown::Pos {
        let Some(md) = self.md.as_ref() else {
            return (self.top, 0);
        };
        if md.src.is_empty() {
            return self.source_anchor(md.anchor);
        }
        match md.anchor {
            Some((place, pos)) if place.0 == self.top => pos,
            _ if self.top == 0 => (0, 0),
            _ => md.src.get(self.top).copied().unwrap_or((self.top, 0)),
        }
    }

    /// 원문 화면에서 보고 있는 위치. 2026-12-22
    /// 문서 끝에서는 보던 줄이 맨 윗줄이 아닐 수 있으므로, 위아래로 움직이지 않았으면
    /// 보던 줄을 기준으로 옆으로 움직인 만큼만 반영한다.
    fn source_anchor(&self, last: Option<(Place, markdown::Pos)>) -> markdown::Pos {
        let Some((place, pos)) = last.filter(|(place, _)| place.0 == self.top) else {
            let line = self.shift.map_or(self.top, |s| s.0);
            return (line, self.offset_of(line));
        };
        if place == (self.top, self.hscroll, self.shift) {
            return pos;
        }
        let line = self.shift.map_or(pos.0, |s| s.0);
        let offset = self.offset_of(line);
        let still_seen = line == pos.0
            && offset <= pos.1
            && self.width_between(line, offset, pos.1 + 1) <= self.width;
        if still_seen {
            pos
        } else {
            (line, offset)
        }
    }

    /// 그 줄을 몇 번째 글자부터 그리는지. 2026-12-22
    pub fn offset_of(&self, line: usize) -> usize {
        match self.shift {
            Some((shifted, column)) if shifted == line => column,
            _ => self.hscroll,
        }
    }

    /// 화면 줄을 다시 만들고, `anchor` 가 있는 맨 윗줄과 검색 결과를 새 줄에 맞춘다. 2026-12-22
    fn rebuild_markdown(&mut self, anchor: markdown::Pos) {
        let Some(md) = self.md.as_mut() else {
            return;
        };
        self.shift = None;
        md.runs.clear();
        md.src.clear();
        md.spans.clear();
        if md.formatted {
            let Some(rendered) = markdown::render(&md.source, md.width) else {
                // 정리하면 너무 커지는 문서는 원문으로만 보여 준다.
                self.lines = std::mem::take(&mut md.source);
                self.top = anchor.0.min(self.lines.len().saturating_sub(1));
                self.md = None;
                let query = std::mem::take(&mut self.query);
                self.set_query(&query);
                return;
            };
            self.lines.clear();
            for line in rendered {
                self.lines.push(line.text);
                md.runs.push(line.runs);
                md.src.push(line.src);
                md.spans.push(line.spans);
            }
        } else {
            self.lines.clone_from(&md.source);
        }
        self.top = if md.formatted {
            // 그 위치에서 시작하는 줄이 없으면 그 위치를 품은 앞줄로 간다.
            let next = md.src.partition_point(|s| *s < anchor);
            if md.src.get(next) == Some(&anchor) {
                next
            } else {
                next.saturating_sub(1)
            }
        } else {
            anchor.0
        };
        self.top = self.top.min(self.lines.len().saturating_sub(1));
        let query = std::mem::take(&mut self.query);
        self.set_query(&query);
    }

    /// 위아래로 움직인다. 처음과 끝에서 멈춘다. 2026-12-22
    pub fn scroll(&mut self, delta: i32, height: usize) {
        let max = self.lines.len().saturating_sub(height.max(1));
        let next = self.top as i32 + delta;
        self.top = next.clamp(0, max as i32) as usize;
        self.drop_shift(height);
        self.drag_cursor(height);
    }

    /// 옆으로 넘긴 줄이 화면을 벗어났으면 되돌린다. 2026-12-22
    fn drop_shift(&mut self, height: usize) {
        let rows = self.rows_on_screen(height);
        self.shift = self.shift.filter(|(line, _)| rows.contains(line));
    }

    /// 옆으로 넘긴다. 한 줄만 넘겨 둔 상태면 그 줄만 움직인다. 2026-12-22
    pub fn hscroll(&mut self, delta: i32) {
        if let Some((line, column)) = self.shift {
            // 줄 처음까지 돌아와도 어느 줄을 보고 있었는지는 남긴다.
            let next = column as i32 + delta;
            self.shift = Some((line, next.max(0) as usize));
            return;
        }
        let next = self.hscroll as i32 + delta;
        self.hscroll = next.max(0) as usize;
    }

    /// 처음이나 끝으로 간다. 처음으로 가면 옆으로 넘긴 것도 되돌린다. 2026-12-22
    pub fn goto(&mut self, end: bool, height: usize) {
        if end {
            self.top = self.lines.len().saturating_sub(height.max(1));
        } else {
            self.top = 0;
            self.hscroll = 0;
            self.shift = None;
        }
        self.drop_shift(height);
    }

    /// 검색어를 정하고 결과를 다시 계산한다. 빈 검색어면 검색을 끈다.
    /// 대문자가 없는 검색어는 대소문자를 무시한다(스마트 케이스).
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
        self.hits.clear();
        self.cur = 0;
        if self.query.is_empty() {
            return;
        }
        let needle: Vec<char> = self.query.chars().collect();
        let ignore_case = !self.query.chars().any(char::is_uppercase);
        for (line_no, line) in self.lines.iter().enumerate() {
            // 트리에서는 이름과 값만 찾는다(표식·순번·항목 수는 문서의 글자가 아니다).
            let tree = self.json.as_ref().filter(|json| json.is_shown());
            let range = tree.map(|json| json.searchable(line_no));
            for start in line_matches(line, &needle, ignore_case) {
                if range
                    .as_ref()
                    .is_some_and(|r| !holds(r, start, needle.len()))
                {
                    continue;
                }
                self.hits.push(Hit {
                    line: line_no,
                    start,
                    len: needle.len(),
                });
            }
        }
    }

    /// 화면 줄이 바뀐 뒤 같은 검색어의 결과를 다시 계산한다. (2026-12-23)
    pub(crate) fn search_again(&mut self) {
        let query = std::mem::take(&mut self.query);
        self.set_query(&query);
    }

    /// 현재 화면 위치에서 가장 가까운 검색 결과로 이동한다.
    pub fn find_from_view(&mut self, height: usize) -> bool {
        self.open_matches(height);
        if self.hits.is_empty() {
            return false;
        }
        self.cur = self
            .hits
            .iter()
            .position(|h| h.line >= self.top)
            .unwrap_or(0);
        self.reveal(height);
        true
    }

    /// 다음(forward) / 이전 검색 결과로 이동하고 그 줄이 보이게 스크롤한다.
    pub fn find(&mut self, forward: bool, height: usize) -> bool {
        if self.hits.is_empty() && self.tree_cursor().is_some() {
            // 닫힌 묶음 속에만 있던 결과는 지금 처음 보이므로 건너뛰지 않는다.
            return self.find_from_view(height);
        }
        self.open_matches(height);
        if self.hits.is_empty() {
            return false;
        }
        let len = self.hits.len();
        self.cur = if forward {
            (self.cur + 1) % len
        } else {
            (self.cur + len - 1) % len
        };
        self.reveal(height);
        true
    }

    /// 현재 결과가 화면 안에 오도록 위쪽 줄과 가로 위치를 맞춘다. 2026-12-22
    fn reveal(&mut self, height: usize) {
        let Some(&hit) = self.hits.get(self.cur) else {
            return;
        };
        let h = height.max(1);
        if hit.line < self.top {
            self.top = hit.line;
        } else if hit.line >= self.top + h {
            self.top = hit.line + 1 - h;
        }
        self.drop_shift(height);
        self.reveal_hit(hit);
        self.set_cursor(hit.line, h);
    }

    /// 검색 결과가 가로로 화면 밖이거나 잘렸으면 전체가 보이게 한다. 2026-12-22
    /// 줄 처음부터 그려서 보이면 되돌리고, 아니면 앞 글을 조금 남기고 그 줄만 넘긴다.
    /// 화면보다 긴 결과는 첫 글자를 왼쪽 끝에 둔다.
    fn reveal_hit(&mut self, hit: Hit) {
        let room = self.width;
        let end = hit.start + hit.len;
        let length = self.width_between(hit.line, hit.start, end);
        let offset = self.offset_of(hit.line);
        let shown = if length > room {
            offset == hit.start
        } else {
            offset <= hit.start && self.width_between(hit.line, offset, end) <= room
        };
        if room == 0 || shown {
            return;
        }
        self.hscroll = 0;
        self.shift = None;
        if self.width_between(hit.line, 0, end) <= room {
            return;
        }
        // 앞 글은 폭의 1/3 까지, 결과가 길면 남는 만큼만 보여 준다.
        let mut context = (room / 3).min(room.saturating_sub(length));
        let before: Vec<char> = self.lines[hit.line].chars().take(hit.start).collect();
        let mut from = hit.start;
        while from > 0 {
            let w = before[from - 1].width().unwrap_or(0);
            if w > context {
                break;
            }
            context -= w;
            from -= 1;
        }
        self.shift = (from > 0).then_some((hit.line, from));
    }
}

/// 이진 파일로 볼지 판단한다. NUL, 제어문자 비율, 깨진 UTF-8 을 함께 본다.
pub(crate) fn looks_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0) {
        return true;
    }
    let control = sample
        .iter()
        .filter(|b| **b < 0x20 && !matches!(**b, b'\t' | b'\n' | b'\r' | 0x0c | 0x08))
        .count();
    if control * 10 > sample.len() {
        return true;
    }
    let text = String::from_utf8_lossy(sample);
    let chars = text.chars().count();
    let broken = text.chars().filter(|c| *c == '\u{FFFD}').count();
    broken * 100 > chars
}

/// 바이트를 16개씩 끊어 `오프셋  16진수  문자` 형태의 줄로 만든다.
fn hex_lines(bytes: &[u8]) -> Vec<String> {
    if bytes.is_empty() {
        return vec![String::new()];
    }
    let mut out = Vec::with_capacity(bytes.len().div_ceil(HEX_COLS));
    for (i, chunk) in bytes.chunks(HEX_COLS).enumerate() {
        let mut line = format!("{:08x}  ", i * HEX_COLS);
        for k in 0..HEX_COLS {
            match chunk.get(k) {
                Some(b) => line.push_str(&format!("{b:02x} ")),
                None => line.push_str("   "),
            }
            if k + 1 == HEX_COLS / 2 {
                line.push(' ');
            }
        }
        line.push(' ');
        for b in chunk {
            let c = if (0x20..0x7f).contains(b) {
                *b as char
            } else {
                '.'
            };
            line.push(c);
        }
        out.push(line);
    }
    out
}

/// 검색 결과가 그 글자 구간 안에 온전히 있는지. (2026-12-23)
fn holds(range: &std::ops::Range<usize>, start: usize, len: usize) -> bool {
    range.start <= start && start + len <= range.end
}

/// 한 줄의 `range` 글자 안에 검색어가 있는지(`set_query` 와 같은 규칙). (2026-12-23)
pub(crate) fn has_match(line: &str, query: &str, range: &std::ops::Range<usize>) -> bool {
    let needle: Vec<char> = query.chars().collect();
    let ignore_case = !needle.iter().any(|c| c.is_uppercase());
    line_matches(line, &needle, ignore_case)
        .iter()
        .any(|start| holds(range, *start, needle.len()))
}

/// 한 줄에서 바늘이 나오는 시작 위치(문자 인덱스)를 앞에서부터 모두 찾는다.
fn line_matches(line: &str, needle: &[char], ignore_case: bool) -> Vec<usize> {
    let chars: Vec<char> = line.chars().collect();
    if needle.is_empty() || needle.len() > chars.len() {
        return Vec::new();
    }
    let same = |a: char, b: char| {
        if ignore_case {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        }
    };
    let mut out = Vec::new();
    let last = chars.len() - needle.len();
    let mut i = 0;
    while i <= last {
        if needle
            .iter()
            .enumerate()
            .all(|(k, nc)| same(chars[i + k], *nc))
        {
            out.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct ZipEntry {
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    pub is_dir: bool,
}

pub struct ZipState {
    pub path: PathBuf,
    pub entries: Vec<ZipEntry>,
    pub sel: usize,
    pub offset: usize,
    /// Space로 지정된 항목 이름들
    pub marked: std::collections::HashSet<String>,
}

impl ZipState {
    /// zip 아카이브를 열어 항목 목록을 만든다.
    pub fn open(path: &Path) -> Result<ZipState, String> {
        let file = fs::File::open(path).map_err(|e| format!("Open failed: {e}"))?;
        let mut ar = ZipArchive::new(file).map_err(|e| format!("Not a zip: {e}"))?;
        let mut entries = Vec::with_capacity(ar.len());
        for i in 0..ar.len() {
            let Ok(f) = ar.by_index(i) else { continue };
            entries.push(ZipEntry {
                name: f.name().unwrap_or_default().to_string(),
                size: f.size(),
                compressed: f.compressed_size(),
                is_dir: f.is_dir(),
            });
        }
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(ZipState {
            path: path.to_path_buf(),
            entries,
            sel: 0,
            offset: 0,
            marked: std::collections::HashSet::new(),
        })
    }

    /// 현재 선택 항목을 지정/해제한다. 디렉토리는 그 하위 전체를 함께 지정한다.
    pub fn toggle_mark(&mut self) {
        let Some(e) = self.entries.get(self.sel) else {
            return;
        };
        let name = e.name.clone();
        if self.marked.contains(&name) {
            self.marked.remove(&name);
            if e.is_dir {
                let prefix = name.clone();
                let keys: Vec<String> = self
                    .marked
                    .iter()
                    .filter(|m| m.starts_with(&prefix))
                    .cloned()
                    .collect();
                for k in keys {
                    self.marked.remove(&k);
                }
            }
            return;
        }
        self.marked.insert(name.clone());
        if e.is_dir && !name.ends_with('/') {
            self.marked.remove(&name);
            self.marked.insert(format!("{name}/"));
        }
        self.move_sel(1);
    }

    /// 지정된 항목 수와 원본 크기 합계.
    pub fn marked_summary(&self) -> (usize, u64) {
        let mut count = 0usize;
        let mut bytes = 0u64;
        for e in &self.entries {
            if e.is_dir {
                continue;
            }
            if self.marked.contains(&e.name) {
                count += 1;
                bytes += e.size;
            }
        }
        if count == 0 {
            // 디렉토리만 지정된 경우도 개수에 포함한다.
            count = self.marked.len();
        }
        (count, bytes)
    }

    pub fn move_sel(&mut self, delta: i32) {
        if self.entries.is_empty() {
            return;
        }
        let next = self.sel as i32 + delta;
        self.sel = next.clamp(0, self.entries.len() as i32 - 1) as usize;
    }
}

pub struct MessageState {
    pub title: String,
    pub lines: Vec<String>,
    pub top: usize,
    /// 클릭하면 열리는 줄 — (줄 번호, 열 URL). 그 줄은 밑줄로 표시한다.
    pub links: Vec<(usize, String)>,
    /// 표시할 때 실제 창 폭으로 다시 접는다(긴 경로·이유를 좁은 화면에서도 자르지 않게).
    pub wrap: bool,
}

impl MessageState {
    pub fn new(title: impl Into<String>, body: &str) -> MessageState {
        MessageState {
            title: title.into(),
            lines: body.lines().map(|s| s.to_string()).collect(),
            top: 0,
            links: Vec::new(),
            wrap: false,
        }
    }

    /// 논리 줄을 주고 그리기 시점의 실제 폭으로 접히게 한다(창 크기가 바뀌어도 온전히 보인다).
    pub fn wrapped(title: impl Into<String>, lines: Vec<String>) -> MessageState {
        MessageState {
            title: title.into(),
            lines,
            top: 0,
            links: Vec::new(),
            wrap: true,
        }
    }

    /// 줄에 링크를 붙인다(그 줄을 클릭하면 `url` 을 연다).
    pub fn with_links(mut self, links: Vec<(usize, String)>) -> MessageState {
        self.links = links;
        self
    }

    /// 이 줄에 걸린 링크.
    pub fn link_at(&self, line: usize) -> Option<&str> {
        self.links
            .iter()
            .find(|(l, _)| *l == line)
            .map(|(_, u)| u.as_str())
    }

    pub fn scroll(&mut self, delta: i32) {
        let next = self.top as i32 + delta;
        self.top = next.max(0) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_shows_binary_as_hex() {
        let p = std::env::temp_dir().join("ndir_view_bin.bin");
        fs::write(&p, [0u8, 1, 2, 3]).unwrap();
        let v = ViewState::from_file(&p).unwrap();
        assert!(v.hex, "이진 파일은 hex 로 연다");
        assert!(
            v.lines[0].starts_with("00000000  00 01 02 03"),
            "{}",
            v.lines[0]
        );
        assert!(v.title.ends_with("(hex)"));
        let _ = fs::remove_file(p);
    }

    #[test]
    fn viewer_reads_text() {
        let p = std::env::temp_dir().join("ndir_view_txt.txt");
        fs::write(&p, "a\nb\n").unwrap();
        let v = ViewState::from_file(&p).unwrap();
        assert!(!v.hex);
        assert_eq!(v.lines.len(), 2);
        let _ = fs::remove_file(p);
    }

    fn search_view(lines: &[&str]) -> ViewState {
        ViewState {
            title: "t".to_string(),
            lines: lines.iter().map(|s| s.to_string()).collect(),
            top: 0,
            hscroll: 0,
            shift: None,
            width: 0,
            height: 0,
            query: String::new(),
            hits: Vec::new(),
            cur: 0,
            hex: false,
            md: None,
            json: None,
            code: None,
            note: None,
            origin: (0, 0),
        }
    }

    /// 이름이 마크다운인 텍스트만 정리한다. 2026-12-22
    #[test]
    fn only_markdown_text_is_formatted() {
        let text = b"# T\n\n**b** x";
        assert!(ViewState::from_bytes("a.MD", text).is_formatted());
        let plain = ViewState::from_bytes("a.txt", text);
        assert!(plain.md.is_none());
        assert_eq!(plain.lines, ["# T", "", "**b** x"]);
        assert!(ViewState::from_bytes("a.md", &[0, 1, 2]).hex);
        let big = vec![b'a'; markdown::RENDER_LIMIT + 1];
        assert!(ViewState::from_bytes("a.md", &big).md.is_none());
        let huge = ViewState::from_bytes("a.md", "---\n".repeat(200_000).as_bytes());
        assert!(
            huge.md.is_none() && huge.lines[0] == "---",
            "너무 불어나면 원문"
        );
    }

    /// 원문을 오가도 보던 곳과 검색어가 남는다. 2026-12-22
    #[test]
    fn markdown_toggle_keeps_place_and_query() {
        let text: String = (0..50)
            .map(|n| format!("## 제목{n}\n\n본문 **글{n}**\n\n"))
            .collect();
        let mut v = ViewState::from_bytes("a.md", text.as_bytes());
        v.set_query("글30");
        assert!(v.find_from_view(10));
        assert!(v.toggle_markdown(10));
        assert!(!v.is_formatted() && v.line_runs(0).is_empty());
        assert_eq!(v.lines[v.hits[v.cur].line], "본문 **글30**");
        assert!((v.top..v.top + 10).contains(&v.hits[0].line));
        assert!(v.toggle_markdown(10));
        assert_eq!(v.lines[v.hits[v.cur].line], "본문 글30");
        assert!((v.top..v.top + 10).contains(&v.hits[0].line));
        assert!(!search_view(&["a"]).toggle_markdown(10));
    }

    /// 여러 줄을 합친 문단 안에서도 보던 곳이 남고, 되풀이해도 밀리지 않는다. 2026-12-22
    #[test]
    fn markdown_keeps_place_inside_a_joined_paragraph() {
        let text: String = (0..100).map(|n| format!("w{n} **alpha** beta\n")).collect();
        let mut v = ViewState::from_bytes("a.md", text.as_bytes());
        v.fit_markdown(50, 5);
        v.scroll(25, 5);
        let (top, first) = (v.top, v.lines[v.top].clone());
        assert!(top > 20);
        for _ in 0..5 {
            v.toggle_markdown(5);
            let word = first.split(' ').find(|w| w.starts_with('w')).unwrap();
            let near = v.lines[v.top..v.top + 2].join(" ");
            assert!(near.contains(word), "{near} / {first}");
            v.toggle_markdown(5);
            assert_eq!((v.top, &v.lines[v.top]), (top, &first));
        }
        // 끝에서 원문으로 바꾸면 원문도 끝 부근이다.
        v.goto(true, 5);
        v.toggle_markdown(5);
        assert!(v.top > 80, "{}", v.top);
    }

    /// 긴 원문 한 줄도 폭을 바꾸거나 원문을 오간 뒤 같은 글자 부근을 보인다. 2026-12-22
    #[test]
    fn markdown_keeps_place_inside_one_long_line() {
        let text: String = (0..400).map(|n| format!("w{n} ")).collect();
        let mut v = ViewState::from_bytes("a.md", text.as_bytes());
        v.fit_markdown(60, 5);
        v.scroll(15, 5);
        let (top, first) = (v.top, v.lines[v.top].clone());
        let word = first.split(' ').next().unwrap().to_string();
        for width in [30, 83, 41, 60] {
            v.fit_markdown(width, 5);
            assert!(
                v.lines[v.top].split(' ').any(|w| w == word),
                "{width}: {} / {word}",
                v.lines[v.top]
            );
        }
        assert_eq!((v.top, &v.lines[v.top]), (top, &first));
        v.toggle_markdown(5);
        assert_eq!(v.top, 0);
        v.toggle_markdown(5);
        assert_eq!((v.top, v.hscroll, &v.lines[v.top]), (top, 0, &first));
        // 원문에서 옆으로 넘긴 곳도 정리 화면이 따라간다.
        v.toggle_markdown(5);
        v.hscroll(400);
        let shown: String = v.lines[0].chars().skip(v.offset_of(0)).take(20).collect();
        let word = shown.split(' ').nth(1).unwrap().to_string();
        v.toggle_markdown(5);
        let near = v.lines[v.top..v.top + 2].join(" ");
        assert!(near.split(' ').any(|w| w == word), "{near} / {word}");
    }

    /// 가로로 먼 검색 결과는 그 줄만 넘겨 보이고, 나머지 줄은 처음부터 보인다. 2026-12-22
    #[test]
    fn far_hits_shift_only_their_own_line() {
        let long = format!("{}한글needle{}", "가".repeat(100), " tail".repeat(50));
        let mut v = search_view(&["needle", &long, "short needle"]);
        v.width = 40;
        v.set_query("needle");
        v.cur = 2;
        assert!(v.find(true, 3));
        assert_eq!((v.shift, v.hscroll), (None, 0));
        v.find(true, 3);
        let (line, from) = v.shift.unwrap();
        assert_eq!(line, 1);
        let shown: String = v.lines[1].chars().skip(from).collect();
        assert!(shown[..shown.find("needle").unwrap()].width() < 40);
        assert_eq!((v.offset_of(0), v.offset_of(2)), (0, 0));
        // 전체를 넘겨 둔 상태에서 짧은 줄의 결과로 가면 되돌린다.
        v.shift = None;
        v.hscroll(60);
        v.find(true, 3);
        assert_eq!((v.cur, v.shift, v.hscroll), (2, None, 0));
        // 한 줄만 넘긴 상태의 좌우 키는 그 줄만 움직이고, Home 은 모두 되돌린다.
        v.find(false, 3);
        let from = v.shift.unwrap().1;
        v.hscroll(4);
        assert_eq!((v.shift, v.hscroll), (Some((1, from + 4)), 0));
        v.goto(false, 3);
        assert_eq!((v.shift, v.hscroll), (None, 0));
    }

    /// 폭이 바뀌면 다시 배치하고 검색 결과를 맞춘다. 2026-12-22
    #[test]
    fn markdown_refits_when_the_width_changes() {
        let text = "가나다 ".repeat(40) + "끝말";
        let mut v = ViewState::from_bytes("a.md", text.as_bytes());
        v.set_query("끝말");
        let before = v.lines.len();
        v.fit_markdown(20, 5);
        assert!(v.lines.len() > before);
        assert_eq!(
            v.hits[0].line,
            v.lines.len() - 1,
            "검색 결과도 새 줄을 가리킨다"
        );
        v.goto(true, 5);
        v.fit_markdown(200, 5);
        assert_eq!(v.top, 0, "줄이 줄어들면 맨 윗줄이 범위 안으로 온다");
    }

    #[test]
    fn search_ignores_case_for_lowercase_query() {
        let mut v = search_view(&["first ERROR here", "second error here", "nothing"]);
        v.set_query("error");
        assert_eq!(v.hits.len(), 2, "소문자만 있으면 대소문자를 무시한다");
        assert_eq!(
            v.hits[0],
            Hit {
                line: 0,
                start: 6,
                len: 5
            }
        );
    }

    #[test]
    fn search_keeps_case_for_uppercase_query() {
        let mut v = search_view(&["first ERROR here", "second error here"]);
        v.set_query("Error");
        assert!(
            v.hits.is_empty(),
            "대문자가 섞이면 정확히 일치하는 것만 찾는다"
        );
    }

    #[test]
    fn find_moves_between_hits_and_wraps() {
        let mut v = search_view(&["x", "hit", "x", "hit"]);
        v.set_query("hit");
        assert_eq!(v.hits.len(), 2);
        assert_eq!(v.cur, 0);
        assert!(v.find(true, 2));
        assert_eq!(v.cur, 1, "F3 은 다음 결과로");
        assert!(v.find(true, 2));
        assert_eq!(v.cur, 0, "마지막에서 다음은 처음으로 돌아온다");
        assert!(v.find(false, 2));
        assert_eq!(v.cur, 1, "Shift-F3 은 이전 결과로");
    }

    #[test]
    fn find_scrolls_the_hit_into_view() {
        let mut v = search_view(&["a", "b", "c", "d", "e", "needle"]);
        v.set_query("needle");
        v.find_from_view(2);
        assert!(v.top <= 5 && 5 < v.top + 2, "결과 줄이 화면 안에 와야 한다");
    }

    #[test]
    fn hit_ranges_are_grouped_by_line() {
        let mut v = search_view(&["ab ab", "ab"]);
        v.set_query("ab");
        assert_eq!(v.hits.iter().filter(|h| h.line == 0).count(), 2);
        assert_eq!(v.hits.iter().filter(|h| h.line == 1).count(), 1);
    }
}
