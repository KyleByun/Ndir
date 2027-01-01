//! 파일 두 개의 줄 단위 차이 — 나란히 보기(compare 화면)용 계산과 상태.
//!
//! `FileDiff::build_bytes` 가 두 파일의 **바이트**를 받아 줄 단위로 맞춘 행 목록을 만든다.
//! 줄 끝의 CR 은 무시하고(CRLF 와 LF 는 같은 줄) 파일 끝의 개행 유무는 견주며, 잘못된 UTF-8
//! 바이트도 잃지 않고 `\xNN` 으로 보여 준다. 같은 줄은 양쪽에 나란히, 다른 부분은 바뀐
//! 묶음(hunk)으로 잇고 F3/F4 로 묶음 사이를 옮겨 다닌다.
//!
//! 계산은 공통 앞/뒤 줄을 먼저 떼고(difflib 의 longest-match) 남은 구간을 가장 긴 공통
//! 줄 묶음으로 나눠 가며 맞춘다. 연산 예산을 넘기면 그 구간은 "같음/다름을 단정하지 않는
//! 구간"(Uncertain)으로 표시하고 `limited` 를 세워 화면에 알린다.

use std::collections::HashMap;

use ratatui::style::Style;

use crate::diff_color::SideColors;

/// 줄 맞추기 연산 예산(안쪽 후보 비교 횟수). 넘으면 남은 구간을 Uncertain 으로 둔다.
const MATCH_BUDGET: i64 = 8_000_000;

/// 나란히 보기 한 행의 종류.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// 양쪽이 같은 줄.
    Same,
    /// 양쪽에 줄이 있지만 내용이 다르다.
    Changed,
    /// 왼쪽에만 있는 줄.
    LeftOnly,
    /// 오른쪽에만 있는 줄.
    RightOnly,
    /// 계산 예산을 넘겨 정확히 가리지 못한 구간 — 같음/다름을 단정하지 않는다.
    Uncertain,
}

impl RowKind {
    /// 같은 줄이 아닌지(차이를 이루는 행인지).
    pub fn is_diff(self) -> bool {
        !matches!(self, RowKind::Same)
    }
}

/// 나란히 보기 한 행 — 양쪽 각각 (0부터 세는 줄 번호, 화면에 보일 글).
#[derive(Clone, Debug)]
pub struct DiffRow {
    pub left: Option<(usize, String)>,
    pub right: Option<(usize, String)>,
    pub kind: RowKind,
}

/// 두 파일의 줄 단위 차이.
#[derive(Clone, Debug, Default)]
pub struct FileDiff {
    pub rows: Vec<DiffRow>,
    /// 바뀐 묶음(연속된 차이 행)의 시작 행 번호들 — F3/F4 이동에 쓴다.
    pub hunks: Vec<usize>,
    /// 계산을 끝까지 하지 못한 구간이 있으면 true.
    pub limited: bool,
    /// 모든 줄이 같고 줄 끝의 CR 만 다르면 true.
    pub cr_only: bool,
}

impl FileDiff {
    /// 두 바이트를 줄 단위로 비교해 나란히 보기 행을 만든다.
    ///
    /// 줄 끝의 CR 만 무시하고, 마지막 개행 유무와 잘못된 UTF-8 바이트는 원본 그대로 견준다.
    pub fn build_bytes(left: &[u8], right: &[u8]) -> FileDiff {
        Self::build_bytes_with_budget(left, right, MATCH_BUDGET)
    }

    /// 예산을 직접 지정해 차이를 계산한다(시험에서 한도 초과 경로를 싸게 확인할 때 쓴다).
    fn build_bytes_with_budget(left: &[u8], right: &[u8], budget: i64) -> FileDiff {
        let a: Vec<&[u8]> = split_lines(left);
        let b: Vec<&[u8]> = split_lines(right);
        let akeys: Vec<LineKey> = a.iter().map(|l| line_key(l)).collect();
        let bkeys: Vec<LineKey> = b.iter().map(|l| line_key(l)).collect();
        let (ops, limited) = line_ops(&akeys, &bkeys, budget);
        let mut rows: Vec<DiffRow> = Vec::new();
        let mut i = 0usize;
        while i < ops.len() {
            match ops[i] {
                Op::Equal(x, y) => {
                    rows.push(DiffRow {
                        left: Some((x, display_line(a[x]))),
                        right: Some((y, display_line(b[y]))),
                        kind: RowKind::Same,
                    });
                    i += 1;
                }
                _ => {
                    // 연속된 지움/끼움을 한 묶음으로 모아 순서대로 짝지어 놓는다.
                    let mut dels: Vec<(usize, bool)> = Vec::new();
                    let mut ins: Vec<(usize, bool)> = Vec::new();
                    while i < ops.len() {
                        match ops[i] {
                            Op::Delete(x, u) => dels.push((x, u)),
                            Op::Insert(y, u) => ins.push((y, u)),
                            Op::Equal(..) => break,
                        }
                        i += 1;
                    }
                    let n = dels.len().max(ins.len());
                    for k in 0..n {
                        let dl = dels.get(k).copied();
                        let ir = ins.get(k).copied();
                        let left = dl.map(|(x, _)| (x, display_line(a[x])));
                        let right = ir.map(|(y, _)| (y, display_line(b[y])));
                        let uncertain = dl.is_some_and(|(_, u)| u) || ir.is_some_and(|(_, u)| u);
                        // 예산 초과 구간은 한쪽만 있는 행도 확정(LeftOnly/RightOnly)으로
                        // 표시하지 않는다 — 그 줄이 다른 쪽에 짝이 있을 수도 있다.
                        let kind = if uncertain {
                            RowKind::Uncertain
                        } else {
                            match (&left, &right) {
                                (Some(_), Some(_)) => RowKind::Changed,
                                (Some(_), None) => RowKind::LeftOnly,
                                _ => RowKind::RightOnly,
                            }
                        };
                        rows.push(DiffRow { left, right, kind });
                    }
                }
            }
        }
        let mut hunks = Vec::new();
        let mut prev_diff = false;
        for (idx, row) in rows.iter().enumerate() {
            if row.kind.is_diff() && !prev_diff {
                hunks.push(idx);
            }
            prev_diff = row.kind.is_diff();
        }
        FileDiff {
            cr_only: hunks.is_empty() && left != right,
            rows,
            hunks,
            limited,
        }
    }

    /// 차이 묶음의 수.
    pub fn diff_count(&self) -> usize {
        self.hunks.len()
    }

    /// `hunk` 번째 묶음이 걸치는 행 범위(시작 포함, 끝 미포함).
    pub fn hunk_range(&self, hunk: usize) -> (usize, usize) {
        let Some(&start) = self.hunks.get(hunk) else {
            return (0, 0);
        };
        let mut end = start;
        while end < self.rows.len() && self.rows[end].kind.is_diff() {
            end += 1;
        }
        (start, end)
    }

    /// 왼쪽/오른쪽 줄 수(줄 번호 자리수 계산에 쓴다).
    pub fn max_lines(&self) -> (usize, usize) {
        let mut l = 0usize;
        let mut r = 0usize;
        for row in &self.rows {
            if let Some((x, _)) = &row.left {
                l = l.max(x + 1);
            }
            if let Some((y, _)) = &row.right {
                r = r.max(y + 1);
            }
        }
        (l, r)
    }
}

/// 파일 내용을 줄로 나눈다 — 줄 끝(`\n`)을 **줄에 포함**한 채 자른다.
///
/// `"a\nb\n"` → `["a\n", "b\n"]`, `"a\nb"` → `["a\n", "b"]`(마지막 개행 없음이 드러난다),
/// 빈 파일은 줄이 없다. `\r\n` 은 두 바이트가 그대로 줄에 남는다.
fn split_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            out.push(&bytes[start..=i]);
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push(&bytes[start..]);
    }
    out
}

/// 줄을 견줄 때 보는 값 — (줄 끝의 CR·개행을 뺀 내용, 개행이 있는지).
type LineKey<'a> = (&'a [u8], bool);

/// 줄의 비교 값. 줄 끝의 CR 은 내용이 아니므로 뺀다(줄 가운데의 CR 은 남는다). (26-12-30)
fn line_key(line: &[u8]) -> LineKey<'_> {
    let (mut body, newline) = match line.strip_suffix(b"\n") {
        Some(body) => (body, true),
        None => (line, false),
    };
    while let Some(rest) = body.strip_suffix(b"\r") {
        body = rest;
    }
    (body, newline)
}

/// 복사할 줄의 줄 끝을 받는 파일에 맞춘다 — 덮는 줄(`old`)의 줄 끝, 없으면 그 파일 첫 줄의
/// 줄 끝을 따른다. CR 차이는 화면에 안 보이므로 줄 끝이 몰래 섞이지 않게 한다. (26-12-30)
fn fit_line_end(line: &[u8], old: Option<&[u8]>, target: &[Vec<u8>]) -> Vec<u8> {
    let (body, newline) = line_key(line);
    let model = old
        .filter(|l| l.ends_with(b"\n"))
        .or_else(|| target.first().map(|l| l.as_slice()))
        .filter(|l| l.ends_with(b"\n"));
    match model {
        Some(model) if newline => {
            let end: &[u8] = if model.ends_with(b"\r\n") {
                b"\r\n"
            } else {
                b"\n"
            };
            [body, end].concat()
        }
        _ => line.to_vec(),
    }
}

/// 바이트를 줄 단위로 나눠 소유하는 목록으로 만든다(줄 끝 포함 — `split_lines` 와 같은 규칙).
fn split_lines_owned(bytes: &[u8]) -> Vec<Vec<u8>> {
    split_lines(bytes).into_iter().map(|l| l.to_vec()).collect()
}

/// 줄 목록을 다시 한 덩어리 바이트로 잇는다.
fn join_lines(lines: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in lines {
        out.extend_from_slice(line);
    }
    out
}

/// 한 줄을 화면에 보일 글로 바꾼다 — 잃는 바이트 없이, **서로 다른 입력은 서로 다른 글로**.
///
/// - `\` → `\\`, 탭 → `\t`, 그 밖의 제어 문자 → `\xNN` (탭과 공백 네 칸이, 실제 `\x80`
///   글자와 잘못된 바이트 0x80 이 화면에서 같아 보이지 않게).
/// - 잘못된 UTF-8 바이트 → `\xNN`.
/// - 줄 끝 표시: `\r\n` 이면 끝에 `␍`, 마지막인데 개행이 없으면 끝에 `∎`. 내용에 원래
///   들어 있는 `␍`·`∎` 글자는 `\u{240d}`·`\u{220e}` 로 적어 줄 끝 표시와 구분한다.
fn display_line(line: &[u8]) -> String {
    let (body, marker): (&[u8], &str) = if line.ends_with(b"\r\n") {
        (&line[..line.len() - 2], "␍")
    } else if line.ends_with(b"\n") {
        (&line[..line.len() - 1], "")
    } else {
        (line, "∎")
    };
    let mut out = display_bytes(body);
    out.push_str(marker);
    out
}

/// 바이트를 잃지 않고 보일 글로 바꾼다(제어 문자·잘못된 UTF-8 은 `\xNN`).
fn display_bytes(body: &[u8]) -> String {
    let mut out = String::with_capacity(body.len());
    let mut i = 0usize;
    while i < body.len() {
        match std::str::from_utf8(&body[i..]) {
            Ok(s) => {
                push_visible(&mut out, s);
                break;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                if valid > 0 {
                    let s = std::str::from_utf8(&body[i..i + valid]).unwrap_or("");
                    push_visible(&mut out, s);
                }
                let bad = e.error_len().unwrap_or(body.len() - i - valid);
                let end = (i + valid + bad).min(body.len());
                for &b in &body[i + valid..end] {
                    out.push_str(&format!("\\x{b:02x}"));
                }
                i = end;
            }
        }
    }
    out
}

/// 유효한 UTF-8 글을 모호하지 않게 보이게 한다.
///
/// `\`·탭·제어 문자를 이스케이프하고, 줄 끝 표시로 쓰는 `␍`·`∎` 글자도 이스케이프해
/// 서로 다른 입력이 화면에서 같은 글로 보이지 않게 한다.
fn push_visible(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\u{240d}' => out.push_str("\\u{240d}"),
            '\u{220e}' => out.push_str("\\u{220e}"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
}

/// 없는 파일 쪽의 제목. (26-12-31)
pub const MISSING_TITLE: &str = "(missing)";

/// 색을 고를 파일 이름 — 없는 파일이면 반대쪽 이름을 쓴다(줄을 복사해 넣을 수 있다). (26-12-31)
fn name_of<'a>(title: &'a str, other: &'a str) -> &'a str {
    if title == MISSING_TITLE {
        other
    } else {
        title
    }
}

/// 한 글자가 비교 화면에서 차지하는 글자 수(이스케이프하면 늘어난다). (26-12-31)
pub fn shown_width(c: char) -> usize {
    let mut out = String::new();
    push_visible(&mut out, c.encode_utf8(&mut [0; 4]));
    out.chars().count()
}

/// 차이 계산의 한 단계. `uncertain` 은 예산 초과로 정확히 가리지 못한 구간의 지움/끼움이다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Equal(usize, usize),
    Delete(usize, bool),
    Insert(usize, bool),
}

/// 계산할 일 — 구간(양쪽 범위) 또는 같은 줄 하나.
#[derive(Clone, Copy, Debug)]
enum Task {
    Region(usize, usize, usize, usize),
    Equal(usize, usize),
}

/// 줄 차이를 계산한다 — 같은 줄은 최대한 찾아내고, 예산을 넘은 구간만 표시한다.
fn line_ops(a: &[LineKey], b: &[LineKey], budget: i64) -> (Vec<Op>, bool) {
    let akeys: Vec<u64> = a.iter().map(hash_line).collect();
    let mut bmap: HashMap<u64, Vec<usize>> = HashMap::new();
    for (j, l) in b.iter().enumerate() {
        bmap.entry(hash_line(l)).or_default().push(j);
    }
    let mut budget = budget;
    let mut limited = false;
    let mut ops: Vec<Op> = Vec::new();
    let mut stack = vec![Task::Region(0, a.len(), 0, b.len())];
    while let Some(task) = stack.pop() {
        match task {
            Task::Equal(i, j) => ops.push(Op::Equal(i, j)),
            Task::Region(mut a0, mut a1, mut b0, mut b1) => {
                // 공통 앞줄 — 바로 내보낸다(이 구간에서 가장 앞이다).
                while a0 < a1 && b0 < b1 && a[a0] == b[b0] {
                    ops.push(Op::Equal(a0, b0));
                    a0 += 1;
                    b0 += 1;
                }
                // 공통 뒷줄 — 남은 구간을 처리한 **뒤**에 나오도록 스택에 쌓아 둔다.
                let mut suffix = 0usize;
                while a0 < a1 - suffix
                    && b0 < b1 - suffix
                    && a[a1 - 1 - suffix] == b[b1 - 1 - suffix]
                {
                    suffix += 1;
                }
                a1 -= suffix;
                b1 -= suffix;
                for k in (0..suffix).rev() {
                    stack.push(Task::Equal(a1 + k, b1 + k));
                }
                if a0 == a1 {
                    for j in b0..b1 {
                        ops.push(Op::Insert(j, false));
                    }
                    continue;
                }
                if b0 == b1 {
                    for i in a0..a1 {
                        ops.push(Op::Delete(i, false));
                    }
                    continue;
                }
                let (mi, mj, size) =
                    longest_match(a, &akeys, a0, a1, b, &bmap, b0, b1, &mut budget);
                if budget <= 0 {
                    // 예산을 다 썼다 — 이 구간은 정확히 가리지 못한다(단정하지 않는 표시).
                    limited = true;
                    for i in a0..a1 {
                        ops.push(Op::Delete(i, true));
                    }
                    for j in b0..b1 {
                        ops.push(Op::Insert(j, true));
                    }
                    continue;
                }
                if size == 0 {
                    // 공통 줄이 정말로 없다 — 지움/끼움 전체가 정확하다.
                    for i in a0..a1 {
                        ops.push(Op::Delete(i, false));
                    }
                    for j in b0..b1 {
                        ops.push(Op::Insert(j, false));
                    }
                    continue;
                }
                // 오른쪽 → 같음(묶음 전체) → 왼쪽 순으로 쌓아 왼쪽부터 처리되게 한다.
                stack.push(Task::Region(mi + size, a1, mj + size, b1));
                for k in (0..size).rev() {
                    stack.push(Task::Equal(mi + k, mj + k));
                }
                stack.push(Task::Region(a0, mi, b0, mj));
            }
        }
    }
    (ops, limited)
}

/// 구간 `a[a0..a1]` 과 `b[b0..b1]` 에서 가장 긴 공통 연속 줄 묶음 `(a시작, b시작, 길이)`.
///
/// difflib 의 longest-match: b 의 줄 위치 표를 두고 a 를 훑으며 이어지는 길이를 센다.
/// 같은 자리에서 가장 길고 가장 앞선 묶음을 고른다. 연산 예산을 넘으면 지금까지의 최선을
/// 돌려주고 예산을 0 이하로 만든다(호출자가 Uncertain 으로 처리).
#[allow(clippy::too_many_arguments)]
fn longest_match(
    a: &[LineKey],
    akeys: &[u64],
    a0: usize,
    a1: usize,
    b: &[LineKey],
    bmap: &HashMap<u64, Vec<usize>>,
    b0: usize,
    b1: usize,
    budget: &mut i64,
) -> (usize, usize, usize) {
    let mut best_i = a0;
    let mut best_j = b0;
    let mut best_size = 0usize;
    let mut j2len: HashMap<usize, usize> = HashMap::new();
    for i in a0..a1 {
        if *budget <= 0 {
            return (best_i, best_j, best_size);
        }
        *budget -= 1;
        let mut newj2len: HashMap<usize, usize> = HashMap::new();
        if let Some(cands) = bmap.get(&akeys[i]) {
            let lo = cands.partition_point(|&j| j < b0);
            for &j in &cands[lo..] {
                if j >= b1 {
                    break;
                }
                if a[i] != b[j] {
                    continue; // 해시가 같아도 내용이 다르면 다른 줄
                }
                *budget -= 1;
                if *budget <= 0 {
                    return (best_i, best_j, best_size);
                }
                let k = if j > b0 {
                    j2len.get(&(j - 1)).copied().unwrap_or(0) + 1
                } else {
                    1
                };
                newj2len.insert(j, k);
                if k > best_size {
                    best_i = i + 1 - k;
                    best_j = j + 1 - k;
                    best_size = k;
                }
            }
        }
        j2len = newj2len;
    }
    (best_i, best_j, best_size)
}

/// 줄의 해시(FNV-1a 64bit) — 줄 표를 빨리 찾기 위한 값(같은 해시라도 바이트를 다시 본다).
fn hash_line(line: &LineKey) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in line.0.iter().chain(&[u8::from(line.1)]) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// 파일 비교에서 한쪽(왼쪽·오른쪽) 내용을 되돌려 저장할 대상.
///
/// 로컬 파일이면 그 자리에 쓰고, 원격(SFTP) 파일이면 임시 파일로 받아 올린다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffSideTarget {
    Local(std::path::PathBuf),
    Remote { dir: String, name: String },
}

/// 비교 화면(모달) 상태 — 좌우 분할 diff.
#[derive(Clone)]
pub struct DiffState {
    /// 왼쪽(로컬) 파일 이름.
    pub left_title: String,
    /// 오른쪽(원격/비교 대상) 파일 이름.
    pub right_title: String,
    pub diff: FileDiff,
    /// 화면 맨 위에 보이는 행 번호(커서가 화면 밖으로 나갈 때만 움직인다).
    pub top: usize,
    /// 커서(선택) 행 번호 — 위/아래로 옮기고, 고른 줄을 하단 두 줄에 길게 보여 준다.
    pub sel: usize,
    /// 지금 보고 있는 차이 묶음 번호(F3/F4 로 옮긴다).
    pub cur_hunk: usize,
    /// 지금 문서 — 줄마다 바이트(줄 끝 포함). 줄 복사(→/←)로 고친 내용이 여기 쌓인다.
    left_lines: Vec<Vec<u8>>,
    right_lines: Vec<Vec<u8>>,
    /// 처음 연 내용 — 바뀌었는지 판단한다.
    orig_left: Vec<u8>,
    orig_right: Vec<u8>,
    /// 저장 대상(폴더 비교·Alt-P 에서 연 파일만 있다). 없으면 고쳐도 저장할 수 없다.
    pub left_target: Option<DiffSideTarget>,
    pub right_target: Option<DiffSideTarget>,
    /// 줄을 복사해 넣을 수 없는 쪽(커밋의 내용처럼 고칠 수 없는 것) — (왼쪽, 오른쪽).
    pub locked: (bool, bool),
    /// 화면 맨 위에 적을 양쪽의 설명(언제 것인지) — (왼쪽, 오른쪽).
    pub heads: Option<(String, String)>,
    /// 뷰어와 같은 글자 색(색을 입히지 않는 파일이면 None).
    left_colors: Option<SideColors>,
    right_colors: Option<SideColors>,
}

impl DiffState {
    /// 두 파일의 **바이트**로 차이 화면 상태를 만든다(줄 끝·개행·잘못된 UTF-8 도 보존).
    pub fn new(left_title: &str, right_title: &str, left: &[u8], right: &[u8]) -> DiffState {
        let left_lines = split_lines_owned(left);
        let right_lines = split_lines_owned(right);
        DiffState {
            left_title: left_title.to_string(),
            right_title: right_title.to_string(),
            left_colors: SideColors::new(name_of(left_title, right_title), left, &left_lines),
            right_colors: SideColors::new(name_of(right_title, left_title), right, &right_lines),
            diff: FileDiff::build_bytes(left, right),
            top: 0,
            sel: 0,
            cur_hunk: 0,
            left_lines,
            right_lines,
            orig_left: left.to_vec(),
            orig_right: right.to_vec(),
            left_target: None,
            right_target: None,
            locked: (false, false),
            heads: None,
        }
    }

    /// 화면에 보일 행(`top` 부터 `height` 개)과 커서 행의 색을 계산할 준비를 한다. (26-12-31)
    pub fn prepare_colors(&mut self, top: usize, height: usize) {
        let shown = self.diff.rows.iter().skip(top).take(height);
        let (mut left, mut right) = (0, 0);
        for row in shown.chain(self.diff.rows.get(self.sel)) {
            left = left.max(row.left.as_ref().map_or(0, |(n, _)| n + 1));
            right = right.max(row.right.as_ref().map_or(0, |(n, _)| n + 1));
        }
        for (colors, end) in [
            (&mut self.left_colors, left),
            (&mut self.right_colors, right),
        ] {
            if let Some(colors) = colors {
                colors.prepare(end);
            }
        }
    }

    /// 한쪽 `line` 번째 줄의 (문자 수, 스타일) 구간. 색이 없으면 비어 있다. (26-12-31)
    pub fn line_runs(&self, left: bool, line: usize) -> Vec<(usize, Style)> {
        let (colors, lines) = if left {
            (&self.left_colors, &self.left_lines)
        } else {
            (&self.right_colors, &self.right_lines)
        };
        match (colors, lines.get(line)) {
            (Some(colors), Some(raw)) => colors.line_runs(line, raw),
            _ => Vec::new(),
        }
    }

    /// 왼쪽 문서의 현재 내용(줄 복사로 고친 것 포함).
    pub fn left_bytes(&self) -> Vec<u8> {
        join_lines(&self.left_lines)
    }

    /// 오른쪽 문서의 현재 내용.
    pub fn right_bytes(&self) -> Vec<u8> {
        join_lines(&self.right_lines)
    }

    /// 저장을 마친 두 파일의 내용이 같은지(줄 끝 CR 은 무시). 저장하지 않은 쪽은 처음 내용이다. (26-12-31)
    pub fn same_after_save(&self, left_saved: bool, right_saved: bool) -> bool {
        let (left, right) = (self.left_bytes(), self.right_bytes());
        let left = if left_saved { &left } else { &self.orig_left };
        let right = if right_saved {
            &right
        } else {
            &self.orig_right
        };
        FileDiff::build_bytes(left, right).hunks.is_empty()
    }

    /// 왼쪽 문서가 처음 연 내용과 다른가.
    pub fn left_changed(&self) -> bool {
        self.left_bytes() != self.orig_left
    }

    /// 오른쪽 문서가 처음 연 내용과 다른가.
    pub fn right_changed(&self) -> bool {
        self.right_bytes() != self.orig_right
    }

    /// 고친 내용이 있는가(어느 쪽이든).
    pub fn changed(&self) -> bool {
        self.left_changed() || self.right_changed()
    }

    /// 그 방향으로는 줄을 복사할 수 없는지(받는 쪽을 고칠 수 없다). (27-01-01)
    pub fn copy_locked(&self, to_right: bool) -> bool {
        if to_right {
            self.locked.1
        } else {
            self.locked.0
        }
    }

    /// 커서가 놓인 줄의 문자열을 반대쪽으로 복사한다(→: 왼쪽 → 오른쪽, ←: 오른쪽 → 왼쪽).
    ///
    /// 한쪽에만 있는 줄(왼쪽만/오른쪽만)이면 반대쪽에 그 줄을 끼워 넣는다. 줄 끝은
    /// 받는 파일에 맞추고(`fit_line_end`) 차이를 다시 계산한다. 복사할 줄이 없으면 false.
    pub fn copy_row(&mut self, to_right: bool, page: usize) -> bool {
        if self.copy_locked(to_right) {
            return false;
        }
        let Some(row) = self.diff.rows.get(self.sel).cloned() else {
            return false;
        };
        if row.kind == RowKind::Same {
            return false;
        }
        if to_right {
            let Some((li, _)) = row.left else {
                return false;
            };
            let old = row
                .right
                .as_ref()
                .map(|(ri, _)| self.right_lines[*ri].as_slice());
            let line = fit_line_end(&self.left_lines[li], old, &self.right_lines);
            match row.right {
                Some((ri, _)) => self.right_lines[ri] = line,
                None => {
                    let at = self.insert_index(self.sel, true);
                    self.right_lines.insert(at, line);
                }
            }
        } else {
            let Some((ri, _)) = row.right else {
                return false;
            };
            let old = row
                .left
                .as_ref()
                .map(|(li, _)| self.left_lines[*li].as_slice());
            let line = fit_line_end(&self.right_lines[ri], old, &self.left_lines);
            match row.left {
                Some((li, _)) => self.left_lines[li] = line,
                None => {
                    let at = self.insert_index(self.sel, false);
                    self.left_lines.insert(at, line);
                }
            }
        }
        self.rebuild_diff(to_right, page);
        true
    }

    /// 한쪽에만 있는 줄을 반대쪽에 끼워 넣을 위치 — 그 줄 다음에 오는 반대쪽 줄 번호 앞.
    fn insert_index(&self, sel: usize, to_right: bool) -> usize {
        let index_of = |row: &DiffRow| -> Option<usize> {
            if to_right {
                row.right.as_ref().map(|(i, _)| *i)
            } else {
                row.left.as_ref().map(|(i, _)| *i)
            }
        };
        let len = if to_right {
            self.right_lines.len()
        } else {
            self.left_lines.len()
        };
        for row in self.diff.rows.iter().skip(sel + 1) {
            if let Some(i) = index_of(row) {
                return i;
            }
        }
        for row in self.diff.rows.iter().take(sel).rev() {
            if let Some(i) = index_of(row) {
                return i + 1;
            }
        }
        len
    }

    /// 고친 문서로 차이와 줄을 받은 쪽의 색을 다시 계산하고 커서·스크롤을 범위 안으로 맞춘다.
    fn rebuild_diff(&mut self, to_right: bool, page: usize) {
        let (left, right) = (self.left_bytes(), self.right_bytes());
        self.diff = FileDiff::build_bytes(&left, &right);
        let (left_name, right_name) = (&self.left_title, &self.right_title);
        if to_right {
            let name = name_of(right_name, left_name);
            self.right_colors = SideColors::new(name, &right, &self.right_lines);
        } else {
            let name = name_of(left_name, right_name);
            self.left_colors = SideColors::new(name, &left, &self.left_lines);
        }
        self.cur_hunk = 0;
        self.sel = self.sel.min(self.diff.rows.len().saturating_sub(1));
        self.adjust_top_for(page);
    }

    /// 커서가 보이는 화면 안에 있도록 `top` 만 맞춘다(화면 안이면 그대로 — 커서만 움직인다).
    pub fn adjust_top_for(&mut self, page: usize) {
        let page = page.max(1);
        let total = self.diff.rows.len();
        self.top = self.top.min(total.saturating_sub(page));
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + page {
            self.top = self.sel + 1 - page;
        }
    }

    /// 커서를 그 행으로 옮긴다 — 화면 안이면 스크롤하지 않고, 화면 밖으로 나갈 때만 `top` 을 민다.
    pub fn set_sel(&mut self, sel: usize, page: usize) {
        let total = self.diff.rows.len();
        self.sel = sel.min(total.saturating_sub(1));
        self.adjust_top_for(page);
    }

    /// 위/아래 이동(보이는 줄 기준, 끝에서 멈춤).
    pub fn move_sel(&mut self, delta: i32, page: usize) {
        if self.diff.rows.is_empty() {
            self.sel = 0;
            self.top = 0;
            return;
        }
        let last = self.diff.rows.len() - 1;
        let next = (self.sel as i32 + delta).clamp(0, last as i32) as usize;
        self.set_sel(next, page);
    }

    /// 다음(forward)/이전 차이 묶음으로 옮기고 커서를 그 묶음 첫 줄에 둔다(보이게 스크롤).
    /// 차이가 없으면 false.
    pub fn jump_hunk(&mut self, forward: bool, height: usize) -> bool {
        let n = self.diff.hunks.len();
        if n == 0 {
            return false;
        }
        self.cur_hunk = if forward {
            (self.cur_hunk + 1) % n
        } else {
            (self.cur_hunk + n - 1) % n
        };
        let (start, end) = self.diff.hunk_range(self.cur_hunk);
        self.sel = start;
        let h = height.max(1);
        if start < self.top || end > self.top + h {
            // 묶음이 화면 밖이면 위쪽에 조금 여유를 두고 보여 준다.
            self.top = start.saturating_sub(1);
        }
        self.adjust_top_for(height);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_bytes_have_no_differences() {
        let d = FileDiff::build_bytes(b"a\nb\nc\n", b"a\nb\nc\n");
        assert_eq!(d.diff_count(), 0);
        assert_eq!(d.rows.len(), 3);
        assert!(!d.limited);
        assert!(d.rows.iter().all(|r| r.kind == RowKind::Same));
    }

    #[test]
    fn changed_line_is_paired_and_marked() {
        let d = FileDiff::build_bytes(b"one\ntwo\nthree\n", b"one\nTWO\nthree\n");
        assert_eq!(d.diff_count(), 1);
        assert_eq!(d.hunks, vec![1]);
        let row = &d.rows[1];
        assert_eq!(row.kind, RowKind::Changed);
        assert_eq!(row.left.as_ref().unwrap().1, "two");
        assert_eq!(row.right.as_ref().unwrap().1, "TWO");
        assert_eq!(row.left.as_ref().unwrap().0, 1, "줄 번호 0부터");
    }

    #[test]
    fn added_and_removed_lines_appear_on_one_side_only() {
        let d = FileDiff::build_bytes(b"keep\ngone\nend\n", b"keep\nend\n");
        assert_eq!(d.diff_count(), 1);
        let gone = d.rows.iter().find(|r| r.kind == RowKind::LeftOnly).unwrap();
        assert_eq!(gone.left.as_ref().unwrap().1, "gone");
        assert!(gone.right.is_none());

        let d = FileDiff::build_bytes(b"keep\nend\n", b"keep\nnew\nend\n");
        let added = d
            .rows
            .iter()
            .find(|r| r.kind == RowKind::RightOnly)
            .unwrap();
        assert_eq!(added.right.as_ref().unwrap().1, "new");
        assert!(added.left.is_none());
    }

    #[test]
    fn hunks_are_separated_by_equal_lines() {
        let left = "a\nb\nc\nd\ne\n";
        let right = "a\nB\nc\nd\nE\n";
        let d = FileDiff::build_bytes(left.as_bytes(), right.as_bytes());
        assert_eq!(d.diff_count(), 2, "두 군데가 따로 떨어져 있다");
        assert_eq!(d.hunk_range(0), (1, 2));
        let (s, e) = d.hunk_range(1);
        assert_eq!(d.rows[s].kind, RowKind::Changed);
        assert!(s >= 2 && e <= d.rows.len());
    }

    #[test]
    fn jump_hunk_cycles_and_scrolls_into_view() {
        let mut st = DiffState::new("l", "r", b"a\nb\nc\nd\ne\n", b"a\nB\nc\nd\nE\n");
        assert_eq!(st.cur_hunk, 0);
        assert!(st.jump_hunk(true, 2));
        assert_eq!(st.cur_hunk, 1);
        let (start, _) = st.diff.hunk_range(1);
        assert!(
            start >= st.top && start < st.top + 2,
            "옮긴 묶음이 화면에 보인다: top={} start={start}",
            st.top
        );
        assert!(st.jump_hunk(true, 2));
        assert_eq!(st.cur_hunk, 0, "끝에서 처음으로 돈다");
        assert!(st.jump_hunk(false, 2));
        assert_eq!(st.cur_hunk, 1, "처음에서 끝으로 돈다");
        let mut same = DiffState::new("l", "r", b"x\n", b"x\n");
        assert!(!same.jump_hunk(true, 5), "차이가 없으면 이동하지 않는다");
    }

    /// 줄 복사 — 바뀐 줄은 반대쪽 글자를 바꾸고, 한쪽에만 있는 줄은 반대쪽에 끼워 넣는다.
    #[test]
    fn copy_row_edits_the_other_side_and_rebuilds_the_diff() {
        let mut st = DiffState::new("l", "r", b"a\nb\nc\n", b"a\nB\nc\n");
        assert!(!st.changed());
        st.sel = 1;
        assert!(st.copy_row(true, 10), "→ 왼쪽 줄을 오른쪽으로");
        assert!(st.right_changed() && !st.left_changed());
        assert_eq!(st.right_bytes(), b"a\nb\nc\n");
        assert_eq!(st.diff.diff_count(), 0, "복사 뒤에는 같아진다");
        assert!(!st.copy_row(true, 10), "같아진 줄은 복사할 것이 없다");
        // ← 반대 방향 — 오른쪽 줄을 왼쪽으로.
        let mut back = DiffState::new("l", "r", b"a\nb\nc\n", b"a\nB\nc\n");
        back.sel = 1;
        assert!(back.copy_row(false, 10), "← 오른쪽 줄을 왼쪽으로");
        assert!(back.left_changed() && !back.right_changed());
        assert_eq!(back.left_bytes(), b"a\nB\nc\n");
        assert_eq!(back.diff.diff_count(), 0);

        // 한쪽에만 있는 줄 — 오른쪽에 없던 줄이면 오른쪽에 끼워 넣는다.
        let mut st = DiffState::new("l", "r", b"a\nonly\nc\n", b"a\nc\n");
        let left_only = st
            .diff
            .rows
            .iter()
            .position(|r| r.kind == RowKind::LeftOnly)
            .unwrap();
        st.sel = left_only;
        assert!(st.copy_row(true, 10));
        assert_eq!(st.right_bytes(), b"a\nonly\nc\n");
        assert_eq!(st.diff.diff_count(), 0, "끼워 넣은 줄과 왼쪽이 같아진다");

        // 오른쪽만 있는 줄 — 왼쪽에 끼워 넣는다.
        let mut fresh = DiffState::new("l", "r", b"a\nc\n", b"a\nonly\nc\n");
        let right_only = fresh
            .diff
            .rows
            .iter()
            .position(|r| r.kind == RowKind::RightOnly)
            .unwrap();
        fresh.sel = right_only;
        assert!(fresh.copy_row(false, 10));
        assert_eq!(fresh.left_bytes(), b"a\nonly\nc\n");
        // 복사할 줄이 없는 행(빈 줄)에서는 false.
        let mut empty = DiffState::new("l", "r", b"a\n", b"a\n");
        empty.sel = 0;
        assert!(!empty.copy_row(true, 10), "같은 줄은 바뀌지 않는다");
    }

    /// 마지막 개행 유무가 다르면 다른 파일이다 — 예전에는 lines() 가 지워 같다고 했다.
    #[test]
    fn trailing_newline_difference_is_a_difference() {
        let d = FileDiff::build_bytes(b"hello\n", b"hello");
        assert_eq!(d.diff_count(), 1, "개행이 없으면 차이다");
        assert_eq!(d.rows.len(), 1);
        assert_eq!(d.rows[0].kind, RowKind::Changed);
        assert_eq!(d.rows[0].left.as_ref().unwrap().1, "hello");
        assert_eq!(
            d.rows[0].right.as_ref().unwrap().1,
            "hello∎",
            "개행 없음 표시"
        );
        // 반대 방향도 차이다.
        let d = FileDiff::build_bytes(b"hello", b"hello\n");
        assert_eq!(d.diff_count(), 1);
    }

    /// 줄 끝의 CR 만 다르면 같은 줄이다. 내용이 다른 줄만 차이로 나온다.
    #[test]
    fn a_cr_before_the_line_end_is_not_a_difference() {
        let d = FileDiff::build_bytes(b"a\r\nb\r\nc\r", b"a\nb\nc");
        assert_eq!(d.diff_count(), 0);
        assert!(d.rows.iter().all(|r| r.kind == RowKind::Same));
        assert!(d.cr_only, "바이트까지 같은 것과는 구분한다");
        assert!(!FileDiff::build_bytes(b"a\r\n", b"a\r\n").cr_only);

        let d = FileDiff::build_bytes(b"a\r\nold\r\nc\r\n\r\n", b"a\nnew\nc\n\nadded\n");
        let kinds: Vec<RowKind> = d.rows.iter().map(|r| r.kind).collect();
        use RowKind::{Changed, RightOnly, Same};
        assert_eq!(kinds, [Same, Changed, Same, Same, RightOnly]);
        assert!(!d.cr_only);

        // 줄 가운데의 CR 과 마지막 개행 유무는 여전히 차이다.
        assert_eq!(FileDiff::build_bytes(b"a\rb\n", b"ab\n").diff_count(), 1);
        assert_eq!(FileDiff::build_bytes(b"a\r\n", b"a").diff_count(), 1);
    }

    /// 줄을 복사해도 받는 파일의 줄 끝(CRLF/LF)은 바뀌지 않는다.
    #[test]
    fn copied_lines_take_the_line_end_of_the_target_file() {
        let (crlf, lf): (&[u8], &[u8]) = (b"a\r\nold\r\nx\r\n", b"a\nnew\n");
        let mut st = DiffState::new("l", "r", crlf, lf);
        st.sel = 1;
        assert!(st.copy_row(true, 10));
        assert_eq!(st.right_bytes(), b"a\nold\n");
        st.sel = 2;
        assert!(st.copy_row(true, 10), "한쪽에만 있는 줄");
        assert_eq!(st.right_bytes(), b"a\nold\nx\n");
        assert!(st.diff.cr_only);

        let mut st = DiffState::new("l", "r", crlf, lf);
        st.sel = 1;
        assert!(st.copy_row(false, 10));
        assert_eq!(st.left_bytes(), b"a\r\nnew\r\nx\r\n");
        // 빈 파일에는 맞출 줄 끝이 없으므로 그대로 옮긴다.
        let mut st = DiffState::new("l", "r", b"a\r\n", b"");
        assert!(st.copy_row(true, 10));
        assert_eq!(st.right_bytes(), b"a\r\n");
    }

    /// NUL 이 없는 잘못된 UTF-8 도 잃지 않고 비교·표시한다(0x80 과 0x81 은 다르다).
    #[test]
    fn invalid_utf8_bytes_differ_and_are_shown_escaped() {
        let d = FileDiff::build_bytes(b"x\x80y\n", b"x\x81y\n");
        assert_eq!(d.diff_count(), 1, "0x80 과 0x81 은 다른 바이트다");
        assert_eq!(d.rows[0].kind, RowKind::Changed);
        assert_eq!(d.rows[0].left.as_ref().unwrap().1, "x\\x80y");
        assert_eq!(d.rows[0].right.as_ref().unwrap().1, "x\\x81y");
        // 같은 잘못된 바이트 끼리는 같다고 본다.
        let d = FileDiff::build_bytes(b"x\x80y\n", b"x\x80y\n");
        assert_eq!(d.diff_count(), 0);
    }

    /// 큰 파일에서 멀리 떨어진 두 줄만 바꾸면 정확히 두 줄·두 묶음만 차이다.
    #[test]
    fn large_files_with_few_distant_changes_are_exact() {
        let left: Vec<String> = (0..4000).map(|i| format!("line {i}\n")).collect();
        let mut right = left.clone();
        right[10] = "changed at 10\n".to_string();
        right[3990] = "changed at 3990\n".to_string();
        let d = FileDiff::build_bytes(left.join("").as_bytes(), right.join("").as_bytes());
        assert!(!d.limited, "예산 안에서 정확히 계산된다");
        let changed = d.rows.iter().filter(|r| r.kind == RowKind::Changed).count();
        assert_eq!(changed, 2, "실제로 바뀐 두 줄만");
        assert_eq!(d.diff_count(), 2, "멀리 떨어진 두 묶음");
        assert_eq!(d.rows.len(), 4000);
        let (s0, e0) = d.hunk_range(0);
        let (s1, e1) = d.hunk_range(1);
        assert_eq!((s0, e0), (10, 11));
        assert_eq!((s1, e1), (3990, 3991));
    }

    /// 같은 줄이 되풀이되는 큰 파일에서 하나만 바꿔도 그 한 줄만 차이다.
    #[test]
    fn repeated_lines_in_a_large_file_stay_exact() {
        let left: String = std::iter::repeat_n("same\n", 3000).collect();
        let mut right_lines: Vec<&str> = vec!["same\n"; 3000];
        right_lines[1500] = "different\n";
        let right: String = right_lines.concat();
        let d = FileDiff::build_bytes(left.as_bytes(), right.as_bytes());
        assert!(!d.limited);
        let changed = d.rows.iter().filter(|r| r.kind != RowKind::Same).count();
        assert_eq!(changed, 1, "바뀐 한 줄만 차이");
        assert_eq!(d.diff_count(), 1);
    }

    /// 정말로 공통 줄이 없는 큰 두 파일은 한 묶음 전체가 차이로 나온다(정확한 결과).
    #[test]
    fn completely_different_files_are_all_changed_and_exact() {
        let a: Vec<String> = (0..3000).map(|i| format!("a{i}\n")).collect();
        let b: Vec<String> = (0..3000).map(|i| format!("b{i}\n")).collect();
        let d = FileDiff::build_bytes(a.join("").as_bytes(), b.join("").as_bytes());
        assert!(!d.limited, "공통 줄이 없으면 지움+끼움 전체가 정확하다");
        assert_eq!(d.diff_count(), 1);
        assert_eq!(d.rows.len(), 3000);
        assert!(d.rows.iter().all(|r| r.kind == RowKind::Changed));
    }

    /// 연산 예산을 넘기면 같은 줄을 변경으로 단정하지 않고 Uncertain 으로 표시한다.
    #[test]
    fn budget_exhaustion_marks_the_region_uncertain() {
        // 줄 수가 아주 많고 서로 섞여 있어 longest-match 예산이 바닥나는 입력.
        let a: Vec<String> = (0..6000).map(|i| format!("{} x\n", i % 50)).collect();
        let b: Vec<String> = (0..6000).map(|i| format!("{} y\n", i % 50)).collect();
        let d = FileDiff::build_bytes(a.join("").as_bytes(), b.join("").as_bytes());
        assert!(d.rows.iter().all(|r| r.kind != RowKind::Same));
        // 예산이 바닥난 경우에는 limited 와 Uncertain 이 함께 서야 한다(정확하면 나오지 않는다).
        if d.limited {
            assert!(
                d.rows.iter().any(|r| r.kind == RowKind::Uncertain),
                "예산 초과 구간은 단정하지 않는 표시"
            );
        }
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    /// 서로 다른 바이트는 화면에서도 서로 다른 글로 보여야 한다(같아 보이면 뭐가 바뀐지 알 수 없다).
    #[test]
    fn distinct_bytes_render_as_distinct_text() {
        // 탭 하나 vs 공백 네 개.
        let d = FileDiff::build_bytes(b"a\tb\n", b"a    b\n");
        assert_eq!(d.diff_count(), 1, "탭과 공백은 다른 바이트다");
        let (l, r) = (
            d.rows[0].left.as_ref().unwrap().1.clone(),
            d.rows[0].right.as_ref().unwrap().1.clone(),
        );
        assert_eq!(l, "a\\tb");
        assert_eq!(r, "a    b");
        assert_ne!(l, r, "화면에서도 달라야 한다");

        // 잘못된 바이트 0x80 vs 실제 글자 `\x80`.
        let d = FileDiff::build_bytes(b"v=\x80\n", b"v=\\x80\n");
        assert_eq!(d.diff_count(), 1);
        let l = d.rows[0].left.as_ref().unwrap().1.clone();
        let r = d.rows[0].right.as_ref().unwrap().1.clone();
        assert_eq!(l, "v=\\x80", "잘못된 바이트는 \\x80");
        assert_eq!(r, "v=\\\\x80", "실제 백슬래시는 \\\\ 로 구분");
        assert_ne!(l, r);

        // CRLF 줄 vs 내용에 실제 `␍` 글자가 있고 LF 로 끝나는 줄.
        let d = FileDiff::build_bytes("x\r\n".as_bytes(), "x\u{240d}\n".as_bytes());
        assert_eq!(d.diff_count(), 1);
        let l = d.rows[0].left.as_ref().unwrap().1.clone();
        let r = d.rows[0].right.as_ref().unwrap().1.clone();
        assert_eq!(l, "x␍", "CRLF 표시");
        assert_eq!(r, "x\\u{240d}", "실제 ␍ 글자는 이스케이프");
        assert_ne!(l, r);

        // 마지막 개행 없음(∎) vs 내용에 실제 `∎` 글자가 있는 줄.
        let d = FileDiff::build_bytes("end".as_bytes(), "end\u{220e}\n".as_bytes());
        let l = d.rows[0].left.as_ref().unwrap().1.clone();
        let r = d.rows[0].right.as_ref().unwrap().1.clone();
        assert_eq!(l, "end∎");
        assert_eq!(r, "end\\u{220e}");
        assert_ne!(l, r);
    }

    /// 한도 초과 구간에서는 한쪽만 있는 행도 Uncertain 으로 표시한다 —
    /// 짝이 없는 줄을 "확정된 한쪽만" 으로 단정할 수 없다.
    #[test]
    fn limited_diff_never_labels_a_one_sided_row_as_certain() {
        let mut left = String::from("start-a\n");
        for _ in 0..4000 {
            left.push_str("A\n");
        }
        left.push_str("end-a\n");
        let mut right = String::from("start-b\n");
        for _ in 0..4001 {
            right.push_str("A\n");
        }
        right.push_str("end-b\n");
        // 시험 시간을 아끼려고 예산만 작게 준다 — 한도 초과 경로는 같다.
        let d = FileDiff::build_bytes_with_budget(left.as_bytes(), right.as_bytes(), 2000);
        assert!(d.limited, "예산을 넘으면 한도 초과로 표시한다");
        assert!(
            d.rows.iter().any(|r| r.kind == RowKind::Uncertain),
            "불확정 행이 있어야 한다"
        );
        for row in &d.rows {
            assert!(
                row.kind != RowKind::LeftOnly && row.kind != RowKind::RightOnly,
                "한도 초과 구간의 한쪽 행이 확정 표시됐다: {row:?}"
            );
        }
        // 양쪽 줄 수가 다른 만큼 한쪽만 있는 불확정 행이 있어야 한다(짝이 없는 줄).
        assert!(
            d.rows
                .iter()
                .any(|r| r.kind == RowKind::Uncertain && (r.left.is_none() || r.right.is_none())),
            "짝 없는 불확정 행이 있어야 한다: {:?}",
            d.rows.last()
        );
    }
}
