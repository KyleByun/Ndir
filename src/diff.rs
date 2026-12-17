//! 파일 두 개의 줄 단위 차이 — 나란히 보기(compare 화면)용 계산과 상태.
//!
//! `FileDiff::build` 가 두 파일의 글을 받아 줄 단위로 맞춘 행 목록을 만든다. 같은 줄은
//! 양쪽에 나란히, 다른 부분은 바뀐 묶음(hunk)으로 잇고, F3/F4 로 묶음 사이를 옮겨 다닌다.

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
}

impl RowKind {
    /// 같은 줄이 아닌지(차이를 이루는 행인지).
    pub fn is_diff(self) -> bool {
        !matches!(self, RowKind::Same)
    }
}

/// 나란히 보기 한 행 — 양쪽 각각 (0부터 세는 줄 번호, 내용).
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
}

impl FileDiff {
    /// 두 글을 줄 단위로 비교해 나란히 보기 행을 만든다.
    pub fn build(left: &str, right: &str) -> FileDiff {
        let a: Vec<&str> = left.lines().collect();
        let b: Vec<&str> = right.lines().collect();
        let ops = line_ops(&a, &b);
        let mut rows: Vec<DiffRow> = Vec::new();
        let mut i = 0usize;
        while i < ops.len() {
            match ops[i] {
                Op::Equal(x, y) => {
                    rows.push(DiffRow {
                        left: Some((x, a[x].to_string())),
                        right: Some((y, b[y].to_string())),
                        kind: RowKind::Same,
                    });
                    i += 1;
                }
                _ => {
                    // 연속된 지움/끼움을 한 묶음으로 모아 순서대로 짝지어 놓는다.
                    let mut dels: Vec<usize> = Vec::new();
                    let mut ins: Vec<usize> = Vec::new();
                    while i < ops.len() {
                        match ops[i] {
                            Op::Delete(x) => dels.push(x),
                            Op::Insert(y) => ins.push(y),
                            Op::Equal(..) => break,
                        }
                        i += 1;
                    }
                    let n = dels.len().max(ins.len());
                    for k in 0..n {
                        let left = dels.get(k).map(|&x| (x, a[x].to_string()));
                        let right = ins.get(k).map(|&y| (y, b[y].to_string()));
                        let kind = match (&left, &right) {
                            (Some(_), Some(_)) => RowKind::Changed,
                            (Some(_), None) => RowKind::LeftOnly,
                            _ => RowKind::RightOnly,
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
        FileDiff { rows, hunks }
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

/// 차이 계산의 한 단계.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

/// Myers O(ND) 줄 차이 — 차이가 너무 크면(계산 한도 초과) 앞뒤 공통 부분만 남기고
/// 가운데는 통째로 지움/끼움으로 본다(화면 표시에는 충분하다).
fn line_ops(a: &[&str], b: &[&str]) -> Vec<Op> {
    const MAX_D: usize = 400;
    const MAX_SUM: usize = 6000;
    let n = a.len();
    let m = b.len();
    if n + m > MAX_SUM {
        return fallback_ops(a, b);
    }
    if n == 0 {
        return (0..m).map(Op::Insert).collect();
    }
    if m == 0 {
        return (0..n).map(Op::Delete).collect();
    }
    let max = n + m;
    let offset = max as isize;
    let mut v = vec![0isize; 2 * max + 2];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found_d: Option<usize> = None;
    'outer: for d in 0..=max.min(MAX_D) {
        trace.push(v.clone());
        let mut k = -(d as isize);
        while k <= d as isize {
            let idx = (k + offset) as usize;
            let mut x = if k == -(d as isize) || (k != d as isize && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x < n as isize && y < m as isize && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n as isize && y >= m as isize {
                found_d = Some(d);
                break 'outer;
            }
            k += 2;
        }
    }
    let Some(d_end) = found_d else {
        return fallback_ops(a, b);
    };
    if d_end == 0 {
        return (0..n).map(|i| Op::Equal(i, i)).collect();
    }
    // 되짚어 오며 명령을 거꾸로 모은다.
    let mut rev: Vec<Op> = Vec::new();
    let mut x = n as isize;
    let mut y = m as isize;
    for d in (1..=d_end).rev() {
        let v = &trace[d];
        let k = x - y;
        let idx = (k + offset) as usize;
        let prev_k = if k == -(d as isize) || (k != d as isize && v[idx - 1] < v[idx + 1]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v[(prev_k + offset) as usize];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            rev.push(Op::Equal(x as usize, y as usize));
        }
        if x == prev_x {
            y -= 1;
            rev.push(Op::Insert(y as usize));
        } else {
            x -= 1;
            rev.push(Op::Delete(x as usize));
        }
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        rev.push(Op::Equal(x as usize, y as usize));
    }
    while x > 0 {
        x -= 1;
        rev.push(Op::Delete(x as usize));
    }
    while y > 0 {
        y -= 1;
        rev.push(Op::Insert(y as usize));
    }
    rev.reverse();
    rev
}

/// 계산 한도를 넘었을 때: 앞뒤의 같은 줄만 남기고 가운데는 지움+끼움으로 본다.
fn fallback_ops(a: &[&str], b: &[&str]) -> Vec<Op> {
    let mut prefix = 0;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a.len() - prefix
        && suffix < b.len() - prefix
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let mut ops: Vec<Op> = Vec::new();
    for i in 0..prefix {
        ops.push(Op::Equal(i, i));
    }
    for i in prefix..a.len() - suffix {
        ops.push(Op::Delete(i));
    }
    for j in prefix..b.len() - suffix {
        ops.push(Op::Insert(j));
    }
    for k in 0..suffix {
        ops.push(Op::Equal(a.len() - suffix + k, b.len() - suffix + k));
    }
    ops
}

/// 비교 화면(모달) 상태 — 좌우 분할 diff.
#[derive(Clone, Debug)]
pub struct DiffState {
    /// 왼쪽(로컬) 파일 이름.
    pub left_title: String,
    /// 오른쪽(원격/비교 대상) 파일 이름.
    pub right_title: String,
    pub diff: FileDiff,
    /// 화면 맨 위에 보이는 행 번호.
    pub top: usize,
    /// 지금 보고 있는 차이 묶음 번호(F3/F4 로 옮긴다).
    pub cur_hunk: usize,
}

impl DiffState {
    pub fn new(
        left_title: &str,
        right_title: &str,
        left_text: &str,
        right_text: &str,
    ) -> DiffState {
        DiffState {
            left_title: left_title.to_string(),
            right_title: right_title.to_string(),
            diff: FileDiff::build(left_text, right_text),
            top: 0,
            cur_hunk: 0,
        }
    }

    /// 화면 높이 `height` 를 기준으로 `top` 을 행 범위 안으로 맞춘다.
    pub fn clamp_top(&mut self, height: usize) {
        let max = self.diff.rows.len().saturating_sub(height.max(1));
        self.top = self.top.min(max);
    }

    /// 스크롤(행 단위).
    pub fn scroll(&mut self, delta: i32, height: usize) {
        let max = self.diff.rows.len().saturating_sub(height.max(1));
        let next = self.top as i32 + delta;
        self.top = next.clamp(0, max as i32) as usize;
    }

    /// 맨 위/맨 아래로.
    pub fn goto(&mut self, end: bool, height: usize) {
        self.top = if end {
            self.diff.rows.len().saturating_sub(height.max(1))
        } else {
            0
        };
    }

    /// 다음(forward)/이전 차이 묶음으로 옮기고 그 묶음이 보이게 스크롤한다.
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
        let h = height.max(1);
        if start < self.top || end > self.top + h {
            // 묶음이 화면 밖이면 위쪽에 조금 여유를 두고 보여 준다.
            self.top = start.saturating_sub(1);
        }
        self.clamp_top(height);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_texts_have_no_differences() {
        let d = FileDiff::build("a\nb\nc\n", "a\nb\nc\n");
        assert_eq!(d.diff_count(), 0);
        assert_eq!(d.rows.len(), 3);
        assert!(d.rows.iter().all(|r| r.kind == RowKind::Same));
    }

    #[test]
    fn changed_line_is_paired_and_marked() {
        let d = FileDiff::build("one\ntwo\nthree\n", "one\nTWO\nthree\n");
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
        // 왼쪽에만 있는 줄, 오른쪽에만 있는 줄.
        let d = FileDiff::build("keep\ngone\nend\n", "keep\nend\n");
        assert_eq!(d.diff_count(), 1);
        let gone = d.rows.iter().find(|r| r.kind == RowKind::LeftOnly).unwrap();
        assert_eq!(gone.left.as_ref().unwrap().1, "gone");
        assert!(gone.right.is_none());

        let d = FileDiff::build("keep\nend\n", "keep\nnew\nend\n");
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
        let d = FileDiff::build(left, right);
        assert_eq!(d.diff_count(), 2, "두 군데가 따로 떨어져 있다");
        assert_eq!(d.hunk_range(0), (1, 2));
        let (s, e) = d.hunk_range(1);
        assert_eq!(d.rows[s].kind, RowKind::Changed);
        assert!(s >= 2 && e <= d.rows.len());
    }

    #[test]
    fn jump_hunk_cycles_and_scrolls_into_view() {
        let mut st = DiffState::new("l", "r", "a\nb\nc\nd\ne\n", "a\nB\nc\nd\nE\n");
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
        let mut same = DiffState::new("l", "r", "x\n", "x\n");
        assert!(!same.jump_hunk(true, 5), "차이가 없으면 이동하지 않는다");
    }

    #[test]
    fn fallback_keeps_prefix_and_suffix() {
        // 한도(MAX_D)를 넘기도록 아주 많이 다른 두 목록을 만든다.
        let a: Vec<String> = (0..3000).map(|i| format!("a{i}")).collect();
        let b: Vec<String> = (0..3000).map(|i| format!("b{i}")).collect();
        let ar: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        let br: Vec<&str> = b.iter().map(|s| s.as_str()).collect();
        let ops = fallback_ops(&ar, &br);
        assert!(ops
            .iter()
            .all(|o| matches!(o, Op::Delete(_) | Op::Insert(_))));
        // 실제 build 도 한도 안에서 끝난다.
        let d = FileDiff::build(&a.join("\n"), &b.join("\n"));
        assert_eq!(d.diff_count(), 1, "가운데 전체가 한 묶음");
    }
}
