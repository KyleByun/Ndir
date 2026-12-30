use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    #[default]
    Name,
    Ext,
    Size,
    Time,
    None,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Name",
            SortKey::Ext => "Ext",
            SortKey::Size => "Size",
            SortKey::Time => "Date",
            SortKey::None => "None",
        }
    }

    pub fn cycle(self, step: i32) -> SortKey {
        const ALL: [SortKey; 5] = [
            SortKey::Name,
            SortKey::Ext,
            SortKey::Size,
            SortKey::Time,
            SortKey::None,
        ];
        let idx = ALL.iter().position(|k| *k == self).unwrap_or(0) as i32;
        let next = (idx + step).rem_euclid(ALL.len() as i32) as usize;
        ALL[next]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Dir,
    Exe,
    Bat,
    Archive,
    Image,
    Media,
    Doc,
    Source,
    Link,
    Other,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub lower: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_parent: bool,
    pub is_exec: bool,
    #[allow(dead_code)]
    pub readonly: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub ext: String,
}

impl Entry {
    pub fn category(&self) -> Category {
        if self.is_dir || self.is_parent {
            return Category::Dir;
        }
        if self.is_symlink {
            return Category::Link;
        }
        match self.ext.as_str() {
            "exe" | "com" | "msi" | "app" | "run" | "elf" | "bin" => Category::Exe,
            "bat" | "cmd" | "sh" | "zsh" | "fish" | "ps1" => Category::Bat,
            "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "lzh" | "arj" | "alz" | "egg"
            | "cab" | "iso" | "tgz" | "zst" => Category::Archive,
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif" | "tiff"
            | "psd" | "heic" => Category::Image,
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "mp4" | "mkv" | "avi" | "mov" | "webm"
            | "wmv" | "ts" => Category::Media,
            "txt" | "md" | "pdf" | "doc" | "docx" | "hwp" | "hwpx" | "odt" | "rtf" | "xls"
            | "xlsx" | "ppt" | "pptx" | "csv" => Category::Doc,
            "rs" | "c" | "h" | "cpp" | "cc" | "hpp" | "py" | "js" | "jsx" | "tsx" | "go"
            | "java" | "kt" | "swift" | "rb" | "php" | "html" | "htm" | "css" | "scss" | "json"
            | "toml" | "yaml" | "yml" | "xml" | "ini" | "conf" | "sql" | "lua" | "vim" => {
                Category::Source
            }
            _ => Category::Other,
        }
    }

    /// 파일 크기를 1000 단위 K/M/G로 표기한다. 예: 999, 1.2K, 12M, 3.4G
    pub fn size_label(&self) -> String {
        if self.is_dir {
            "<DIR>".to_string()
        } else {
            size_with_unit(self.size)
        }
    }

    /// 수정 시각을 `fmt`(chrono 형식) 로 표기한다. 없으면 `-`.
    pub fn short_time(&self, fmt: &str) -> String {
        match self.modified {
            Some(t) => {
                let dt: DateTime<Local> = t.into();
                dt.format(fmt).to_string()
            }
            None => "-".to_string(),
        }
    }

    pub fn attrs(&self) -> String {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut s = String::new();
            s.push(if self.is_dir { 'd' } else { '-' });
            if let Ok(md) = fs::metadata(&self.path) {
                let mode = md.permissions().mode();
                for bit in [
                    0o400, 0o200, 0o100, 0o040, 0o020, 0o010, 0o004, 0o002, 0o001,
                ] {
                    s.push(if mode & bit != 0 { 'r' } else { '-' });
                }
                s
            } else {
                s
            }
        }
        #[cfg(not(unix))]
        {
            let mut s = String::new();
            s.push(if self.is_dir { 'd' } else { '-' });
            s.push(if self.readonly { 'r' } else { 'w' });
            s
        }
    }
}

pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// 목록 시간 칸의 기본 형식 — 연도를 두 자리로 보여 준다(`26-12-12 15:04`).
pub const DEFAULT_DATE_FORMAT: &str = "%y-%m-%d %H:%M";
/// 설정에서 고를 수 있는 시간 형식들(첫 항목이 `auto`).
pub const DATE_FORMATS: [(&str, &str); 6] = [
    ("auto", "Auto (from the system)"),
    ("%y-%m-%d %H:%M", "26-12-12 15:04"),
    ("%Y-%m-%d %H:%M", "2026-12-12 15:04"),
    ("%m-%d %H:%M", "12-12 15:04"),
    ("%y-%m-%d", "26-12-12"),
    ("%H:%M", "15:04"),
];

/// 설정 값(`auto` 또는 형식 문자열)을 실제 chrono 형식으로 푼다.
pub fn resolve_date_format(setting: &str) -> String {
    let trimmed = setting.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return detect_date_format();
    }
    trimmed.to_string()
}

/// OS 의 짧은 날짜 표기를 읽어 형식을 정한다. 못 읽으면 `DEFAULT_DATE_FORMAT`.
///
/// Unix 는 `LC_TIME` 등 로케일을 따르는 `date +%x` 출력을 보고 **연·월·일 순서**만
/// 가져온다(구분자는 앱의 `-` 로 통일, 연도는 두 자리). Windows 는 로케일 API 를 쓰지
/// 않고 같은 기본값을 쓴다 — 지역 설정 문자열을 읽는 표준 방법이 없기 때문이다.
pub fn detect_date_format() -> String {
    #[cfg(unix)]
    {
        if let Some(order) = os_date_order() {
            return match order {
                DateOrder::YearMonthDay => "%y-%m-%d %H:%M",
                DateOrder::MonthDayYear => "%m-%d-%y %H:%M",
                DateOrder::DayMonthYear => "%d-%m-%y %H:%M",
            }
            .to_string();
        }
    }
    DEFAULT_DATE_FORMAT.to_string()
}

/// OS 가 보여 주는 날짜의 연·월·일 순서.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateOrder {
    YearMonthDay,
    MonthDayYear,
    DayMonthYear,
}

/// `date +%x` 출력에서 순서를 알아낸다(Unix).
///
/// 로케일이 실제로 설치되어 있지 않으면 `%x` 가 C 로케일 기본값(`12/14/26`)을 돌려준다.
/// 그 값을 '시스템 설정 정보'로 오해하지 않도록, C 로케일 출력과 **같으면 정보 없음**으로
/// 보고 기본값(YY-MM-DD)을 쓴다.
#[cfg(unix)]
fn os_date_order() -> Option<DateOrder> {
    let out = std::process::Command::new("date")
        .arg("+%x")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let c_locale = std::process::Command::new("date")
        .env("LC_ALL", "C")
        .arg("+%x")
        .output()
        .ok()?;
    if text.trim() == String::from_utf8_lossy(&c_locale.stdout).trim() {
        // 사용자가 정한 로케일이 실제로 적용되지 않았다 — 기본값을 쓴다.
        return None;
    }
    // 오늘의 월·일 값으로 어느 자리가 월인지 확인한다(2/2 자리 조합을 가릴 수 있다).
    let month = std::process::Command::new("date")
        .arg("+%m")
        .output()
        .ok()?;
    let day = std::process::Command::new("date")
        .arg("+%d")
        .output()
        .ok()?;
    let month: u32 = String::from_utf8_lossy(&month.stdout).trim().parse().ok()?;
    let day: u32 = String::from_utf8_lossy(&day.stdout).trim().parse().ok()?;
    parse_date_order(text.trim(), month, day)
}

/// 날짜 문자열의 숫자 덩어리를 보고 순서를 판단한다.
///
/// 예: `12/14/2026` → 월·일·연, `2026. 12. 14.` → 연·월·일, `14.12.2026` → 일·월·연.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn parse_date_order(text: &str, month: u32, day: u32) -> Option<DateOrder> {
    let runs: Vec<(usize, u32)> = split_number_runs(text);
    if runs.len() != 3 {
        return None;
    }
    // 1) 네 자리 이상인 자리가 있으면 그 자리가 연도다.
    // 2) 두 자리 연도면 오늘의 월·일이 아닌 자리를 연도로 본다.
    let year_at = match runs.iter().position(|(len, _)| *len >= 3) {
        Some(i) => i,
        None => {
            let month_at = runs.iter().position(|(_, v)| *v == month)?;
            let day_at = runs
                .iter()
                .position(|(_, v)| *v == day && runs[month_at].1 != day)?;
            (0..3).find(|i| *i != month_at && *i != day_at)?
        }
    };
    let rest: Vec<(usize, u32)> = runs
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != year_at)
        .map(|(i, (_, v))| (i, *v))
        .collect();
    // 남은 두 자리 중 오늘의 '월'과 같은 쪽을 찾는다.
    let month_first = match (rest[0].1 == month, rest[1].1 == month) {
        (true, false) => true,
        (false, true) => false,
        // 월을 가릴 수 없으면 '일'로 가른다(둘 다 같으면 첫 자리를 월로 본다).
        _ => !(rest[0].1 == day && rest[1].1 != day),
    };
    match (year_at, month_first) {
        (0, _) => Some(DateOrder::YearMonthDay),
        (2, true) => Some(DateOrder::MonthDayYear),
        (2, false) => Some(DateOrder::DayMonthYear),
        _ => None,
    }
}

/// 문자열에서 숫자 덩어리(연속된 숫자)를 (자리수, 값) 으로 뽑는다.
#[cfg_attr(not(unix), allow(dead_code))]
fn split_number_runs(text: &str) -> Vec<(usize, u32)> {
    let mut out: Vec<(usize, u32)> = Vec::new();
    let mut digits = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if !digits.is_empty() {
            out.push((digits.len(), digits.parse().unwrap_or(0)));
            digits.clear();
        }
    }
    if !digits.is_empty() {
        out.push((digits.len(), digits.parse().unwrap_or(0)));
    }
    out
}

pub fn scan_dir(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut list = Vec::new();
    if let Some(parent) = dir.parent() {
        list.push(Entry {
            name: "..".to_string(),
            lower: "..".to_string(),
            path: parent.to_path_buf(),
            is_dir: true,
            is_symlink: false,
            is_parent: true,
            is_exec: false,
            readonly: false,
            size: 0,
            modified: None,
            ext: String::new(),
        });
    }
    for item in fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let name = item.file_name().to_string_lossy().to_string();
        if !show_hidden && is_hidden(&name) {
            continue;
        }
        let path = item.path();
        let Ok(link_md) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_symlink = link_md.file_type().is_symlink();
        let md = if is_symlink {
            fs::metadata(&path).unwrap_or(link_md)
        } else {
            link_md
        };
        let is_dir = md.is_dir();
        let ext = name_ext(&name);
        let is_exec = !is_dir && is_executable(&md, &ext);
        list.push(Entry {
            lower: name.to_lowercase(),
            name,
            ext,
            path,
            is_dir,
            is_symlink,
            is_parent: false,
            is_exec,
            readonly: md.permissions().readonly(),
            size: if is_dir { 0 } else { md.len() },
            modified: md.modified().ok(),
        });
    }
    Ok(list)
}

fn is_executable(md: &fs::Metadata, ext: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = ext;
        md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        matches!(ext, "exe" | "com" | "bat" | "cmd" | "ps1" | "msi")
    }
}

/// 목록 정렬에 쓰는 값 — 로컬 목록과 서버 목록이 같은 규칙으로 정렬되게 함께 쓴다. (26-12-30)
pub struct SortFields {
    pub is_dir: bool,
    pub name: String,
    pub lower: String,
    pub ext: String,
    /// 폴더는 0 으로 본다(폴더 자체의 크기는 서버마다 다르다).
    pub size: u64,
    /// 수정 시각(초) — 서버는 초 단위까지만 알려 준다.
    pub secs: Option<u64>,
}

impl SortFields {
    pub fn new(name: &str, is_dir: bool, size: u64, secs: Option<u64>) -> SortFields {
        SortFields {
            is_dir,
            name: name.to_string(),
            lower: name.to_lowercase(),
            ext: name_ext(name),
            size: if is_dir { 0 } else { size },
            secs,
        }
    }

    /// 두 항목의 순서. `None`(정렬 안 함)은 받은 순서를 지키고 폴더 먼저 설정만 따른다.
    pub fn order(&self, b: &Self, key: SortKey, dirs_first: bool, descending: bool) -> Ordering {
        if dirs_first && self.is_dir != b.is_dir {
            return b.is_dir.cmp(&self.is_dir);
        }
        let first = match key {
            SortKey::None => return Ordering::Equal,
            SortKey::Name => Ordering::Equal,
            SortKey::Ext => self.ext.cmp(&b.ext),
            SortKey::Size => b.size.cmp(&self.size),
            SortKey::Time => b.secs.cmp(&self.secs),
        };
        let ord = first
            .then_with(|| self.lower.cmp(&b.lower))
            .then_with(|| self.name.cmp(&b.name));
        if descending {
            ord.reverse()
        } else {
            ord
        }
    }
}

/// 이름의 확장자(소문자). `.zshrc` 처럼 점으로 시작하기만 하는 이름은 확장자가 없다. (26-12-30)
pub fn name_ext(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// 정렬은 부모(..) 항목을 항상 맨 앞에 두고 나머지만 대상으로 한다.
pub fn sort_entries(list: &mut [Entry], key: SortKey, dirs_first: bool, descending: bool) {
    let start = usize::from(list.first().is_some_and(|e| e.is_parent));
    let fields = |e: &Entry| {
        let secs = e
            .modified
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        SortFields::new(&e.name, e.is_dir, e.size, secs)
    };
    let mut keyed: Vec<(SortFields, Entry)> = list[start..]
        .iter()
        .map(|e| (fields(e), e.clone()))
        .collect();
    keyed.sort_by(|(a, _), (b, _)| a.order(b, key, dirs_first, descending));
    for (slot, (_, entry)) in list[start..].iter_mut().zip(keyed) {
        *slot = entry;
    }
}

fn wildcard_match(pat: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while t < text.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p].eq_ignore_ascii_case(&text[t])) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

/// 필터는 세미콜론으로 여러 패턴을 받고, 와일드카드가 없으면 부분 문자열로 본다.
pub fn matches_filter(lower_name: &str, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    if f.is_empty() {
        return true;
    }
    for part in f.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if part.contains('*') || part.contains('?') {
            let pat: Vec<char> = part.chars().collect();
            let text: Vec<char> = lower_name.chars().collect();
            if wildcard_match(&pat, &text) {
                return true;
            }
        } else if lower_name.contains(part) {
            return true;
        }
    }
    false
}

/// 1000 바이트 단위로 K/M/G/T 접미사를 붙인다.
/// 1000 byte 초과면 K, 100만 초과면 M, 10억 초과면 G, 1조 초과면 T를 붙인다.
pub fn size_with_unit(n: u64) -> String {
    const UNITS: [(u64, &str); 4] = [
        (1_000_000_000_000, "T"),
        (1_000_000_000, "G"),
        (1_000_000, "M"),
        (1_000, "K"),
    ];
    for (base, unit) in UNITS {
        if n >= base {
            let v = n as f64 / base as f64;
            if v >= 100.0 {
                return format!("{v:.0}{unit}");
            } else if v >= 10.0 {
                return format!("{v:.0}{unit}");
            }
            return format!("{v:.1}{unit}");
        }
    }
    n.to_string()
}

/// 1024 단위로 B/K/M/G/T 축약 표기. 상태줄의 디스크 용량에 쓴다.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n}{}", UNITS[0])
    } else if v >= 100.0 {
        format!("{v:.0}{}", UNITS[i])
    } else if v >= 10.0 {
        format!("{v:.1}{}", UNITS[i])
    } else {
        format!("{v:.2}{}", UNITS[i])
    }
}

pub fn percent(part: u64, total: u64) -> String {
    if total == 0 {
        return "0.0%".to_string();
    }
    format!("{:.1}%", part as f64 * 100.0 / total as f64)
}

pub fn drives() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        for c in b'A'..=b'Z' {
            let p = format!("{}:\\", c as char);
            if Path::new(&p).exists() {
                out.push(PathBuf::from(p));
            }
        }
    }
    #[cfg(unix)]
    {
        out.push(PathBuf::from("/"));
        if let Some(home) = dirs::home_dir() {
            out.push(home);
        }
        for base in ["/media", "/mnt", "/run/media", "/Volumes"] {
            let Ok(rd) = fs::read_dir(base) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if !p.is_dir() {
                    continue;
                }
                out.push(p.clone());
                // /media·/run/media 는 "마운트지점/볼륨라벨" 두 단계라 한 단계 더 들어간다.
                // /Volumes(macOS)·/mnt 는 그 자체가 볼륨이라 하위로 내려가지 않는다.
                if base == "/media" || base == "/run/media" {
                    if let Ok(inner) = fs::read_dir(&p) {
                        for e2 in inner.flatten() {
                            let p2 = e2.path();
                            if p2.is_dir() {
                                out.push(p2);
                            }
                        }
                    }
                }
            }
        }
        out.push(PathBuf::from("/tmp"));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(p.clone()));
    out
}

pub fn short_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if let Ok(rest) = path.strip_prefix(&home) {
            if rest.as_os_str().is_empty() {
                return "~".to_string();
            }
            // 홈 아래 경로는 OS 구분자로 표시한다(Windows `~\foo`, Unix `~/foo`).
            return format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display());
        }
    }
    path.display().to_string()
}

pub fn resolve_path(base: &Path, input: &str) -> PathBuf {
    let s = input.trim();
    if s.is_empty() {
        return base.to_path_buf();
    }
    let s = if let Some(rest) = s.strip_prefix('~') {
        match dirs::home_dir() {
            Some(home) => {
                let rest = rest.trim_start_matches(['/', '\\']);
                home.join(rest)
            }
            None => PathBuf::from(input),
        }
    } else {
        PathBuf::from(input)
    };
    if s.is_absolute() {
        s
    } else {
        base.join(s)
    }
}

/// 명령의 `%F`·`%f`·`%D`·`%d` 를 **한 번만** 훑어 바꾼다.
///
/// `replace` 를 이어 부르면 방금 넣은 파일 이름 속의 `%f` 까지 다시 바뀌어 인용이 깨진다.
/// `value` 는 변수 글자와 그 앞까지의 명령 원문을 받는다.
pub fn expand_vars<E>(
    cmd: &str,
    mut value: impl FnMut(char, &str) -> Result<String, E>,
) -> Result<String, E> {
    let mut out = String::with_capacity(cmd.len());
    let mut rest = cmd;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        match tail.chars().next() {
            Some(c @ ('F' | 'f' | 'D' | 'd')) => {
                let before = &cmd[..cmd.len() - rest.len() + i];
                out.push_str(&value(c, before)?);
                rest = &tail[1..];
            }
            _ => {
                out.push('%');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// 링크와 `..` 를 푼 실제 경로. 아직 없는 경로는 있는 상위 폴더까지만 풀고 나머지를 잇는다.
pub fn real_path(path: &Path) -> Option<PathBuf> {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if let Ok(mut real) = std::fs::canonicalize(&cur) {
            real.extend(rest.iter().rev());
            return Some(real);
        }
        rest.push(cur.file_name()?.to_os_string());
        cur = cur.parent()?.to_path_buf();
    }
}

/// `path` 가 실제로 `dir` 자신이거나 그 아래인지(링크·`..` 를 풀어서 견준다).
pub fn is_within(path: &Path, dir: &Path) -> bool {
    match (real_path(path), real_path(dir)) {
        (Some(p), Some(d)) => p.starts_with(d),
        _ => path.starts_with(dir),
    }
}

/// 심볼릭 링크 자체인지(대상은 보지 않는다).
pub fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// `target` 을 지우면 `cwd` 도 사라지는지. 링크를 지우는 것은 대상 폴더를 건드리지 않는다.
pub fn removes_cwd(target: &Path, cwd: &Path) -> bool {
    cwd.starts_with(target) || (!is_symlink(target) && is_within(cwd, target))
}

/// 두 경로가 같은 실제 파일·폴더인지(링크·하드 링크·다른 마운트 경로 포함).
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
    }
}

pub fn quote_arg(p: &Path) -> String {
    let s = p.display().to_string();
    #[cfg(windows)]
    {
        format!("\"{}\"", s.replace('"', "\\\""))
    }
    #[cfg(not(windows))]
    {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// 문서·미디어 확장자. 실행 비트가 붙어 있어도 프로그램이 아니므로
/// 셸로 실행하지 않고 OS 기본 앱(뷰어)으로 연다.
const VIEWER_EXTS: &[&str] = &[
    // 문서
    "pdf", "epub", "mobi", "djvu", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "hwp", "hwpx",
    "odt", "ods", "odp", "rtf", "pages", "numbers", "key", "ps", // 이미지
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "heic", "ico", "svg",
    // 미디어
    "mp3", "m4a", "flac", "ogg", "wav", "mp4", "m4v", "mkv", "avi", "mov", "webm", "wmv",
];

pub fn opens_with_viewer(ext: &str) -> bool {
    VIEWER_EXTS.contains(&ext)
}

/// 실행 비트가 있어도 항상 내용을 보여 주는 글 파일 확장자.
#[cfg(unix)]
const TEXT_EXTS: &[&str] = &[
    "txt", "text", "md", "markdown", "csv", "tsv", "json", "log", "xml", "yaml", "yml", "toml",
    "ini", "conf", "cfg", "html", "htm", "css",
];

/// Enter 로 실행해도 되는 파일인지(실행 비트가 있는 파일에만 묻는다). (2026-12-23)
///
/// USB·NTFS 드라이브에서는 모든 파일에 실행 비트가 있다. 셸은 머리말이 없는 파일을 스크립트로
/// 읽어 실행하므로, 셸 스크립트 확장자가 아니면 프로그램 머리말이 있을 때만 실행한다.
pub fn is_program(path: &Path, ext: &str) -> bool {
    #[cfg(unix)]
    {
        use std::io::Read;
        if TEXT_EXTS.contains(&ext) {
            return false;
        }
        if matches!(ext, "sh" | "bash" | "zsh" | "fish" | "ksh" | "command") {
            return true;
        }
        let mut head = Vec::new();
        let read = fs::File::open(path).and_then(|f| f.take(4).read_to_end(&mut head));
        // 읽을 수 없는 파일은 셸도 스크립트로 읽지 못한다(실행만 허용된 프로그램).
        read.is_err() || has_program_header(&head)
    }
    #[cfg(not(unix))]
    {
        // Windows 의 실행 여부는 이미 확장자로 정해진다.
        let _ = (path, ext);
        true
    }
}

/// 파일 앞부분이 프로그램인지 — `#!` 스크립트, ELF, macOS(Mach-O), Windows(MZ). (2026-12-23)
#[cfg(unix)]
fn has_program_header(head: &[u8]) -> bool {
    head.starts_with(b"#!")
        || head.starts_with(b"MZ")
        || head.starts_with(b"\x7fELF")
        || matches!(
            head,
            [0xfe, 0xed, 0xfa, 0xce | 0xcf]
                | [0xce | 0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe | 0xbf]
        )
}

pub fn open_command(p: &Path) -> String {
    #[cfg(target_os = "macos")]
    {
        // 지정된 뷰어가 없으면 기본 브라우저로, 그것도 없으면 Safari 로 연다.
        let path = quote_arg(p);
        let mut cmd = format!("open {path} 2>/dev/null");
        if let Some(id) = default_browser_bundle_id() {
            cmd.push_str(&format!(" || open -b '{id}' {path} 2>/dev/null"));
        }
        cmd.push_str(&format!(" || open -a Safari {path}"));
        cmd
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        format!("xdg-open {}", quote_arg(p))
    }
    #[cfg(windows)]
    {
        format!("start \"\" {}", quote_arg(p))
    }
}

/// 기본 브라우저의 번들 ID. LaunchServices 설정을 한 번만 읽어 캐시한다.
#[cfg(target_os = "macos")]
fn default_browser_bundle_id() -> Option<&'static String> {
    static CACHE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let out = Command::new("/usr/bin/defaults")
                .args([
                    "read",
                    "com.apple.LaunchServices/com.apple.launchservices.secure",
                    "LSHandlers",
                ])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            parse_http_handler_bundle_id(&String::from_utf8_lossy(&out.stdout))
        })
        .as_ref()
}

/// `defaults read ... LSHandlers` 출력에서 http 처리 앱의 번들 ID를 뽑는다.
#[cfg(target_os = "macos")]
fn parse_http_handler_bundle_id(plist_text: &str) -> Option<String> {
    let mut records: Vec<String> = Vec::new();
    let mut cur: Option<String> = None;
    for line in plist_text.lines() {
        let t = line.trim();
        // 항목 경계는 줄 전체가 "{" 이고, 닫는 줄은 "}," 이다.
        // 중첩 딕셔너리는 "key = {" / "};" 형태라 여기에 걸리지 않는다.
        if t == "{" {
            cur = Some(String::new());
            continue;
        }
        if t == "}," || t == "}" {
            if let Some(rec) = cur.take() {
                records.push(rec);
            }
            continue;
        }
        if let Some(rec) = cur.as_mut() {
            rec.push_str(t);
            rec.push('\n');
        }
    }
    let record = records
        .into_iter()
        .find(|r| r.lines().any(|l| l == "LSHandlerURLScheme = http;"))?;
    // 중첩된 LSHandlerRoleAll("-") 뒤에 실제 값이 오므로 마지막 값을 쓴다.
    let mut found: Option<String> = None;
    for line in record.lines() {
        for key in ["LSHandlerRoleAll", "LSHandlerRoleViewer"] {
            let Some(rest) = line.strip_prefix(key) else {
                continue;
            };
            let Some(rest) = rest.trim_start().strip_prefix('=') else {
                continue;
            };
            let value = rest.trim().trim_end_matches(';').trim().trim_matches('"');
            if value.is_empty() || value == "-" {
                continue;
            }
            if !value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            {
                continue;
            }
            found = Some(value.to_string());
        }
    }
    found
}

/// 명령줄의 첫 토큰(따옴표로 묶인 경로 지원).
fn command_word(cmd: &str) -> String {
    let s = cmd.trim_start();
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    }
    s.split_whitespace().next().unwrap_or("").to_string()
}

/// GUI 프로그램을 띄우는 런처인지 판별한다.
/// 이들은 터미널이 필요 없어 화면 전환 없이 실행하고 출력도 파일로 받는다.
pub fn is_gui_launcher(cmd: &str) -> bool {
    const LAUNCHERS: [&str; 24] = [
        "xdg-open", "gio", "open", "start", "explorer", "nautilus", "dolphin", "thunar", "nemo",
        "pcmanfm", "code", "subl", "gedit", "kate", "mousepad", "eog", "feh", "gimp", "evince",
        "okular", "mpv", "vlc", "firefox", "chromium",
    ];
    let word = command_word(cmd);
    let base = word
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".exe");
    LAUNCHERS.iter().any(|l| l.eq_ignore_ascii_case(base))
}

/// Windows: 첫 토큰이 가리키는 실행 파일 후보 경로들.
#[cfg(windows)]
fn exe_candidates(word: &str, cwd: &Path) -> Vec<PathBuf> {
    let word = word.trim_matches('"');
    if word.is_empty() {
        return Vec::new();
    }
    let lower = word.to_ascii_lowercase();
    if lower.ends_with(".bat") || lower.ends_with(".cmd") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let has_dir = word.contains('\\') || word.contains('/') || word.contains(':');
    if has_dir {
        let p = PathBuf::from(word);
        let p = if p.is_absolute() { p } else { cwd.join(p) };
        if lower.ends_with(".exe") {
            out.push(p);
        } else {
            out.push(PathBuf::from(format!("{}.exe", p.display())));
        }
    } else {
        let names = if lower.ends_with(".exe") {
            vec![word.to_string()]
        } else {
            vec![format!("{word}.exe")]
        };
        if let Ok(paths) = std::env::var("PATH") {
            for dir in std::env::split_paths(&paths) {
                for name in &names {
                    out.push(dir.join(name));
                }
            }
        }
        for name in &names {
            out.push(cwd.join(name));
        }
    }
    out
}

/// PE 헤더의 Subsystem 이 GUI(2)인지 읽는다. 콘솔(3)이거나 PE 가 아니면 false.
#[cfg(windows)]
fn exe_is_gui(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut dos = [0u8; 64];
    if f.read_exact(&mut dos).is_err() || &dos[0..2] != b"MZ" {
        return false;
    }
    let pe_off = u32::from_le_bytes([dos[0x3c], dos[0x3d], dos[0x3e], dos[0x3f]]) as u64;
    if f.seek(SeekFrom::Start(pe_off)).is_err() {
        return false;
    }
    let mut hdr = [0u8; 0x5e];
    if f.read_exact(&mut hdr).is_err() || &hdr[0..4] != b"PE\0\0" {
        return false;
    }
    // PE 서명(4) + COFF 헤더(20) 뒤 선택적 헤더의 Subsystem(0x44) 위치.
    let subsystem = u16::from_le_bytes([hdr[0x5c], hdr[0x5d]]);
    subsystem == 2
}

/// 명령이 GUI 프로그램(콘솔이 아닌 프로그램)을 띄우는지 판별한다.
/// notepad 처럼 GUI 하위 시스템인 실행 파일이면 화면을 넘기지 않고 바로 띄운다.
pub fn is_gui_command(cmd: &str, cwd: &Path) -> bool {
    if is_gui_launcher(cmd) {
        return true;
    }
    #[cfg(windows)]
    {
        let word = command_word(cmd);
        if word.is_empty() {
            return false;
        }
        for cand in exe_candidates(&word, cwd) {
            if cand.is_file() {
                return exe_is_gui(&cand);
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = cwd;
        false
    }
}

/// GUI 프로그램을 기다리지 않고 띄운다(터미널 화면은 그대로 유지).
pub fn spawn_gui_command(cmd: &str, cwd: &Path) -> RunOutcome {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // `start ""` 로 띄워야 cmd 가 GUI 프로그램 종료를 기다리지 않고 바로 돌아온다.
        let line = if command_word(cmd).eq_ignore_ascii_case("start") {
            cmd.to_string()
        } else {
            format!("start \"\" {cmd}")
        };
        let res = Command::new("cmd")
            .arg("/C")
            .raw_arg(&line)
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        return RunOutcome {
            cmd: cmd.to_string(),
            output: match res {
                Ok(_) => String::new(),
                Err(e) => format!("Run failed: {e}"),
            },
            code: None,
        };
    }
    #[cfg(not(windows))]
    {
        let res = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        RunOutcome {
            cmd: cmd.to_string(),
            output: match res {
                Ok(_) => String::new(),
                Err(e) => format!("Run failed: {e}"),
            },
            code: None,
        }
    }
}

pub struct RunOutcome {
    pub cmd: String,
    pub output: String,
    pub code: Option<i32>,
}

/// 대화형 명령을 실행한다.
/// detach=true(GUI 런처)면 표준입출력을 파일/null로 돌려 터미널을 건드리지 않고,
/// detach=false면 stdin/stdout은 터미널에 그대로 두고 stderr만 파일로 받는다.
pub fn run_shell_interactive(cmd: &str, cwd: &Path, detach: bool) -> RunOutcome {
    let log_path = std::env::temp_dir().join(format!(
        "ndir_run_{}_{}.log",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let file = match fs::File::create(&log_path) {
        Ok(f) => f,
        Err(e) => {
            return RunOutcome {
                cmd: cmd.to_string(),
                output: format!("Run failed: {e}"),
                code: None,
            }
        }
    };
    let err_file = match file.try_clone() {
        Ok(f) => f,
        Err(e) => {
            let _ = fs::remove_file(&log_path);
            return RunOutcome {
                cmd: cmd.to_string(),
                output: format!("Run failed: {e}"),
                code: None,
            };
        }
    };

    let mut command;
    #[cfg(windows)]
    {
        command = Command::new("cmd");
        command.arg("/C").raw_arg(cmd);
    }
    #[cfg(not(windows))]
    {
        command = Command::new("sh");
        command.arg("-c").arg(cmd);
    }
    command
        .current_dir(cwd)
        .stdout(if detach {
            std::process::Stdio::from(file)
        } else {
            std::process::Stdio::inherit()
        })
        .stderr(std::process::Stdio::from(err_file));
    if detach {
        command.stdin(std::process::Stdio::null());
    }

    let status = command.status();
    let text = fs::read(&log_path).unwrap_or_default();
    let _ = fs::remove_file(&log_path);
    let body = clamp_text(String::from_utf8_lossy(&text).to_string(), 40_000);
    RunOutcome {
        cmd: cmd.to_string(),
        output: body.trim().to_string(),
        code: status.ok().and_then(|s| s.code()),
    }
}

pub struct CmdResult {
    pub cmd: String,
    pub output: String,
    pub code: Option<i32>,
}

pub fn capture_shell(cmd: &str, cwd: &Path) -> CmdResult {
    match run_shell_output(cmd, cwd) {
        Ok(o) => {
            let mut text = String::new();
            text.push_str(&String::from_utf8_lossy(&o.stdout));
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str("--- stderr ---\n");
                text.push_str(&err);
            }
            if text.trim().is_empty() {
                text.push_str("(no output)");
            }
            CmdResult {
                cmd: cmd.to_string(),
                output: clamp_text(text, 400_000),
                code: o.status.code(),
            }
        }
        Err(e) => CmdResult {
            cmd: cmd.to_string(),
            output: format!("Run failed: {e}"),
            code: None,
        },
    }
}

fn run_shell_output(cmd: &str, cwd: &Path) -> io::Result<std::process::Output> {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .arg("/C")
            .raw_arg(cmd)
            .current_dir(cwd)
            .output()
    }
    #[cfg(not(windows))]
    {
        Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .current_dir(cwd)
            .output()
    }
}

fn clamp_text(mut s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let mut cut = max;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s.truncate(cut);
    s.push_str("\n...(output truncated)");
    s
}

pub fn looks_text(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 4096];
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    !buf[..n].contains(&0)
}

pub fn free_space(path: &Path) -> Option<u64> {
    fs2::available_space(path).ok()
}

pub fn total_space(path: &Path) -> Option<u64> {
    fs2::total_space(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 링크와 `..` 를 거친 경로도 실제 위치로 견준다.
    #[test]
    #[cfg(unix)]
    fn folder_checks_follow_links_and_dotdot() {
        let dir = std::env::temp_dir().join(format!("ndir_within_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::create_dir_all(dir.join("ab")).unwrap();
        std::os::unix::fs::symlink(dir.join("a/b"), dir.join("link")).unwrap();
        let (a, link) = (dir.join("a"), dir.join("link"));
        assert!(is_within(&link, &a));
        assert!(is_within(&dir.join("ab/../a/b/new"), &a));
        assert!(!is_within(&dir.join("ab"), &a));
        assert!(!is_within(&dir.join("a/../ab"), &a));

        assert!(removes_cwd(&a, &link), "링크로 들어온 폴더의 실제 상위");
        assert!(removes_cwd(&dir.join("ab/../a"), &a.join("b")));
        assert!(removes_cwd(&link, &link), "지금 서 있는 링크");
        assert!(!removes_cwd(&link, &a.join("b")), "링크만 지운다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn date_order_is_read_from_the_os_format() {
        // en_US 12/14/2026, ko_KR 2026. 12. 14., de_DE 14.12.2026
        assert_eq!(
            parse_date_order("12/14/2026", 12, 14),
            Some(DateOrder::MonthDayYear)
        );
        assert_eq!(
            parse_date_order("2026. 12. 14.", 12, 14),
            Some(DateOrder::YearMonthDay)
        );
        assert_eq!(
            parse_date_order("14.12.2026", 12, 14),
            Some(DateOrder::DayMonthYear)
        );
        // 두 자리 연도도 연도로 인식한다.
        assert_eq!(
            parse_date_order("26-12-14", 12, 14),
            Some(DateOrder::YearMonthDay)
        );
        // 형식이 아니면 판단하지 않는다(기본값으로 떨어진다).
        assert_eq!(parse_date_order("2026", 12, 14), None);
    }

    #[test]
    fn auto_date_format_falls_back_to_two_digit_year() {
        // 설정 값 해석: 빈 값/auto 는 감지 결과, 명시 값은 그대로.
        assert_eq!(resolve_date_format("%H:%M"), "%H:%M");
        let auto = resolve_date_format("");
        assert!(
            auto.contains("%y") || auto.contains("%Y"),
            "연도가 들어간다: {auto}"
        );
        assert!(auto.contains("%H:%M"), "시각도 보여 준다: {auto}");
        // 알 수 없는 형식이라도 그대로 쓴다(사용자가 직접 넣은 값).
        assert_eq!(resolve_date_format("%d.%m"), "%d.%m");
    }

    #[test]
    fn size_units_switch_at_thousand_steps() {
        assert_eq!(size_with_unit(0), "0");
        assert_eq!(size_with_unit(999), "999");
        assert_eq!(size_with_unit(1000), "1.0K");
        assert_eq!(size_with_unit(1500), "1.5K");
        assert_eq!(size_with_unit(12_000), "12K");
        assert_eq!(size_with_unit(999_999), "1000K");
        assert_eq!(size_with_unit(1_000_000), "1.0M");
        assert_eq!(size_with_unit(2_500_000), "2.5M");
        assert_eq!(size_with_unit(45_000_000), "45M");
        assert_eq!(size_with_unit(1_000_000_000), "1.0G");
        assert_eq!(size_with_unit(3_400_000_000), "3.4G");
    }

    #[test]
    fn categories_by_extension() {
        let mk = |ext: &str, dir: bool| Entry {
            name: format!("a.{ext}"),
            lower: format!("a.{ext}"),
            path: PathBuf::from(format!("a.{ext}")),
            is_dir: dir,
            is_symlink: false,
            is_parent: false,
            is_exec: false,
            readonly: false,
            size: 0,
            modified: None,
            ext: ext.to_string(),
        };
        assert_eq!(mk("exe", false).category(), Category::Exe);
        assert_eq!(mk("bat", false).category(), Category::Bat);
        assert_eq!(mk("zip", false).category(), Category::Archive);
        assert_eq!(mk("rs", false).category(), Category::Source);
        assert_eq!(mk("", true).category(), Category::Dir);
    }

    #[test]
    fn wildcard_and_substring_filter() {
        assert!(matches_filter("archive.zip", "*.zip"));
        assert!(matches_filter("archive.zip", "*.ZIP"));
        assert!(matches_filter("acorn.txt", "ac"));
        assert!(!matches_filter("ab.txt", "ac"));
        assert!(matches_filter("a1.log", "*.log;*.txt"));
        assert!(matches_filter("a1.log", "a?.log"));
        assert!(matches_filter("anything", ""));
    }

    #[test]
    fn drives_are_existing_dirs_without_duplicates() {
        let list = drives();
        assert!(!list.is_empty());
        let mut seen = std::collections::HashSet::new();
        for p in &list {
            assert!(p.is_dir(), "not a dir: {}", p.display());
            assert!(seen.insert(p.clone()), "duplicate drive: {}", p.display());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn volumes_are_not_descended_into() {
        // macOS 의 /Volumes 는 그 자체가 볼륨이라 하위 디렉터리를 목록에 넣지 않는다.
        for p in drives() {
            let depth = p.components().count();
            assert!(depth <= 3, "too deep for a drive entry: {}", p.display());
        }
    }

    #[test]
    fn sorting_keeps_parent_first() {
        let mut list = scan_dir(Path::new("."), true).unwrap();
        sort_entries(&mut list, SortKey::Name, true, false);
        if !list.is_empty() {
            assert_eq!(list[0].name, "..");
        }
    }

    #[test]
    fn descending_reverses_order() {
        let mut list = scan_dir(Path::new("."), true).unwrap();
        sort_entries(&mut list, SortKey::Name, false, false);
        let asc: Vec<String> = list.iter().skip(1).map(|e| e.lower.clone()).collect();
        sort_entries(&mut list, SortKey::Name, false, true);
        let desc: Vec<String> = list.iter().skip(1).map(|e| e.lower.clone()).collect();
        let mut expect = asc.clone();
        expect.reverse();
        assert_eq!(desc, expect);
    }

    #[test]
    fn gui_launchers_are_detected() {
        assert!(is_gui_launcher("xdg-open '/tmp/a.png'"));
        assert!(is_gui_launcher("/usr/bin/gedit note.txt"));
        assert!(is_gui_launcher("gio open x"));
        assert!(!is_gui_launcher("nano %F"));
        assert!(!is_gui_launcher("ls -l"));
        assert!(!is_gui_launcher(""));
    }

    #[test]
    fn windows_gui_exe_is_detected_by_subsystem() {
        let cwd = Path::new(".");
        // 콘솔 명령(cmd)과 없는 명령은 화면 전환이 필요한 콘솔 명령이다.
        assert!(!is_gui_command("cmd /C dir", cwd));
        assert!(!is_gui_command("nano %F", cwd));
        #[cfg(windows)]
        {
            let notepad = Path::new(r"C:\Windows\System32\notepad.exe");
            if notepad.is_file() {
                assert!(is_gui_command("notepad %F", cwd), "notepad 는 GUI 프로그램");
                assert!(is_gui_command(
                    &format!("\"{}\" x.txt", notepad.display()),
                    cwd
                ));
            }
        }
    }

    #[test]
    fn human_bytes_is_compact() {
        assert_eq!(human_bytes(1024), "1.00K");
        assert_eq!(human_bytes(1024 * 1024), "1.00M");
    }

    /// 머리말이 없는 파일은 실행 비트가 있어도 프로그램으로 보지 않는다.
    #[test]
    #[cfg(unix)]
    fn only_real_programs_run_on_enter() {
        let dir = std::env::temp_dir().join(format!("ndir_isprog_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let macho = [0xcf, 0xfa, 0xed, 0xfe, 7];
        let universal = [0xca, 0xfe, 0xba, 0xbe, 0];
        for (name, content, runs) in [
            ("notes.txt", &b"rm x"[..], false),
            ("a.md", b"#!/bin/sh\n", false),
            ("d.json", b"{}", false),
            ("noext", b"rm x", false),
            ("tool.py", b"import os", false),
            ("empty", b"", false),
            ("tool2.py", b"#!/usr/bin/env python3\n", true),
            ("run", b"#!/bin/sh\n", true),
            ("build.sh", b"echo hi", true),
            ("elf", b"\x7fELF\x02", true),
            ("macho", &macho, true),
            ("universal", &universal, true),
        ] {
            let path = dir.join(name);
            fs::write(&path, content).unwrap();
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            assert_eq!(is_program(&path, ext), runs, "{name}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn documents_open_with_viewer_not_shell() {
        assert!(opens_with_viewer("pdf"));
        assert!(opens_with_viewer("png"));
        assert!(opens_with_viewer("mp4"));
        assert!(!opens_with_viewer("sh"));
        assert!(!opens_with_viewer("rs"));
        assert!(!opens_with_viewer(""));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn open_command_falls_back_to_browser() {
        let cmd = open_command(Path::new("/tmp/a b.pdf"));
        assert!(cmd.starts_with("open '/tmp/a b.pdf'"));
        assert!(cmd.contains("|| open -a Safari '/tmp/a b.pdf'"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn launch_services_http_handler_is_parsed() {
        let text = "(\n        {\n        LSHandlerPreferredVersions =         {\n            LSHandlerRoleAll = \"-\";\n        };\n        LSHandlerRoleAll = \"com.apple.Preview\";\n        LSHandlerContentType = \"com.adobe.pdf\";\n    },\n        {\n        LSHandlerPreferredVersions =         {\n            LSHandlerRoleAll = \"-\";\n        };\n        LSHandlerRoleAll = \"com.google.chrome\";\n        LSHandlerURLScheme = http;\n    },\n        {\n        LSHandlerRoleAll = \"com.apple.Safari\";\n        LSHandlerURLScheme = https;\n    }\n)\n";
        assert_eq!(
            parse_http_handler_bundle_id(text).as_deref(),
            Some("com.google.chrome")
        );
        assert_eq!(parse_http_handler_bundle_id("(\n)\n"), None);
        // http 항목이 없으면 https 핸들러를 잘못 집어오지 않는다.
        let only_https = "(\n    {\n    LSHandlerRoleAll = \"com.apple.Safari\";\n    LSHandlerURLScheme = https;\n    }\n)\n";
        assert_eq!(parse_http_handler_bundle_id(only_https), None);
    }
}
