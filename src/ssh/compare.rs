//! 로컬 폴더와 원격 폴더의 비교(compare).
//!
//! 양쪽 트리를 상대 경로 기준으로 합쳐 상태를 분류한다. 비교는 상태만 계산하고,
//! 실제 전송은 `transfer` 가 한다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use russh_sftp::client::SftpSession;
use unicode_width::UnicodeWidthStr;

use super::sftp;
use super::SshError;

/// 두 시각이 이 이상 차이 나야 "더 새롭다" 로 본다(1~2초 오차 허용).
pub const MTIME_TOLERANCE_SECS: u64 = 2;

/// 폴더 비교(로컬 ↔ 원격)의 진행 상황 — 원격이 느릴 때 진행 바(몇 개 중 몇 개)를 보여 준다.
#[derive(Clone, Debug, Default)]
pub struct CompareProgress {
    /// 지금 단계: "Scanning local", "Connecting", "Scanning remote", "Comparing",
    /// 내용 비교면 "Comparing contents", "Reading local", "Reading remote".
    pub phase: &'static str,
    /// 지금까지 확인한 원격 파일 수.
    pub done: u64,
    /// 전체 파일 수 추정(로컬 파일 수 기준). 0 이면 아직 모름 — 진행 바가 흐른다.
    pub total: u64,
    /// 내용 비교에서 읽은 바이트와 읽을 바이트.
    pub bytes: (u64, u64),
    /// 진행 바가 흐르는(전체를 모를 때) 애니메이션 기준 시각.
    pub started: Option<std::time::Instant>,
}

impl CompareProgress {
    /// 진행률(0.0~1.0). 전체를 모르거나 추정치(로컬 파일 수)를 넘어선 뒤에는 None —
    /// 원격 전체를 확정할 수 없으니 100% 로 단정하지 않고 불확정 표시(흐르는 막대)를 쓴다.
    pub fn ratio(&self) -> Option<f64> {
        if self.reads_contents() {
            let (done, total) = match self.bytes {
                (_, 0) => (self.done, self.total),
                bytes => bytes,
            };
            return (total > 0).then(|| (done as f64 / total as f64).clamp(0.0, 1.0));
        }
        if self.total == 0 || self.done >= self.total {
            return None;
        }
        Some((self.done as f64 / self.total as f64).clamp(0.0, 1.0))
    }

    /// 파일 내용을 읽는 단계인지 — 이때는 전체 파일 수가 추정이 아니라 확정이다. (26-12-31)
    fn reads_contents(&self) -> bool {
        self.phase.starts_with("Reading") || self.phase == "Comparing contents"
    }

    /// 화면에 보여 줄 파일 수 문구. `total` 은 로컬 파일 수 기준 추정치임을 명시한다.
    pub fn count_label(&self) -> String {
        if self.reads_contents() {
            let side = match self.phase {
                "Reading local" => "local ",
                "Reading remote" => "remote ",
                _ => "",
            };
            return format!("{side}{}/{} files", self.done, self.total);
        }
        if self.phase == "Comparing" || self.total == 0 {
            format!("{} files", self.done)
        } else if self.done < self.total {
            format!("{}/{} files (est.)", self.done, self.total)
        } else {
            format!("{}+ files (est. {})", self.done, self.total)
        }
    }
}

/// 비교 결과 상태.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareState {
    Same,
    LocalOnly,
    RemoteOnly,
    LocalNewer,
    RemoteNewer,
    /// 크기가 다르거나, 내용까지 비교했을 때 내용이 다르다.
    Differs,
    TypeDiffers,
}

impl CompareState {
    /// 화면의 복사 화살표·`≠` 표시 대상 — 실제로 다른 항목(한쪽에만 있거나 크기·종류가 다름).
    ///
    /// 수정 시각만 다른 Newer 상태(같은 크기)는 붉은색으로 보여 줄 뿐 "다른 파일"로 치지
    /// 않는다 — 내용이 같은데 시각만 다른 파일에까지 화살표가 뜨지 않게.
    pub fn is_different(self) -> bool {
        matches!(
            self,
            CompareState::LocalOnly
                | CompareState::RemoteOnly
                | CompareState::Differs
                | CompareState::TypeDiffers
        )
    }

    /// 업로드해야 할 변경인지(로컬이 있거나 내용이 다른 상태).
    pub fn is_change(self) -> bool {
        matches!(
            self,
            CompareState::LocalOnly
                | CompareState::LocalNewer
                | CompareState::Differs
                | CompareState::TypeDiffers
        )
    }
}

/// `BUILD_DIRS` 의 언어 수.
const LANGS: usize = 9;

/// 언어별로 빌드·실행·패키지 설치 때 생기는 폴더. (27-01-01)
pub struct BuildDirs {
    pub lang: &'static str,
    pub dirs: &'static [&'static str],
    /// 옵션 창에서 처음부터 켜 두는지.
    preset: bool,
}

/// `build`·`bin` 처럼 직접 만든 폴더와 이름이 겹치기 쉬운 줄은 꺼 둔다.
pub static BUILD_DIRS: [BuildDirs; LANGS] = [
    BuildDirs {
        lang: "Node",
        dirs: &[
            "node_modules",
            ".next",
            ".nuxt",
            ".svelte-kit",
            ".turbo",
            ".parcel-cache",
        ],
        preset: true,
    },
    BuildDirs {
        lang: "Rust",
        dirs: &["target"],
        preset: true,
    },
    BuildDirs {
        lang: "Python",
        dirs: &[
            "__pycache__",
            ".venv",
            "venv",
            "site-packages",
            ".tox",
            ".nox",
            ".pytest_cache",
            ".mypy_cache",
            ".ruff_cache",
        ],
        preset: true,
    },
    BuildDirs {
        lang: "Node/Python output",
        dirs: &["dist", "build"],
        preset: false,
    },
    BuildDirs {
        lang: "Java/Kotlin",
        dirs: &["build", "target", "out", ".gradle"],
        preset: false,
    },
    BuildDirs {
        lang: "C/C++",
        dirs: &[
            "build",
            "cmake-build-debug",
            "cmake-build-release",
            "CMakeFiles",
        ],
        preset: false,
    },
    BuildDirs {
        lang: "C#",
        dirs: &["bin", "obj"],
        preset: false,
    },
    BuildDirs {
        lang: "Dart/Flutter",
        dirs: &["build", ".dart_tool"],
        preset: false,
    },
    BuildDirs {
        lang: "Godot",
        dirs: &[".godot", ".import"],
        preset: false,
    },
];

/// 처음부터 켜 두는 언어의 빌드·캐시 폴더 이름인지(대소문자 무시). (27-01-01)
pub fn is_generated_dir(name: &str) -> bool {
    let mut dirs = BUILD_DIRS.iter().filter(|b| b.preset).flat_map(|b| b.dirs);
    dirs.any(|d| d.eq_ignore_ascii_case(name))
}

/// 폴더 비교에서 뺄 것과 비교 방법. 기본값은 아무것도 빼지 않고 크기·시각만 본다. (26-12-31)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompareOptions {
    /// 이름이 `log`·`logs` 인 폴더를 통째로 뺀다.
    pub skip_log_dirs: bool,
    /// 이름이 `tmp`·`temp` 인 폴더를 통째로 뺀다.
    pub skip_temp_dirs: bool,
    /// `*.log` 파일을 뺀다.
    pub skip_log_files: bool,
    /// `*.txt` 파일을 뺀다.
    pub skip_txt_files: bool,
    /// `BUILD_DIRS` 의 언어마다 그 폴더를 통째로 빼는지.
    pub skip_build: [bool; LANGS],
    /// 크기·시각 대신 파일 내용을 비교한다.
    pub contents: bool,
    /// 크기·시각으로 비교한 뒤, 다르게 나온 파일만 내용을 비교한다(비교 창의 `c`).
    pub changed_contents: bool,
}

impl CompareOptions {
    /// 서버와 비교하기 전에 묻는 창의 처음 값. (26-12-31)
    pub fn preset() -> CompareOptions {
        CompareOptions {
            skip_log_dirs: true,
            skip_temp_dirs: true,
            skip_log_files: true,
            skip_txt_files: true,
            skip_build: std::array::from_fn(|i| BUILD_DIRS[i].preset),
            contents: false,
            changed_contents: false,
        }
    }

    /// 파일 내용을 읽는 비교인지 — 옵션만 본다. (26-12-31)
    pub fn reads_contents(&self) -> bool {
        self.contents || self.changed_contents
    }

    /// 이 이름의 항목을 비교에서 빼는지(대소문자 무시). (26-12-31)
    pub fn skips(&self, name: &str, is_dir: bool) -> bool {
        if is_dir {
            let is = |names: &[&str]| names.iter().any(|n| name.eq_ignore_ascii_case(n));
            return (self.skip_log_dirs && is(&["log", "logs"]))
                || (self.skip_temp_dirs && is(&["tmp", "temp"]))
                || self.build_dirs().any(|b| is(b.dirs));
        }
        let ext = name.rsplit_once('.').map(|(_, ext)| ext);
        ext.is_some_and(|ext| {
            (self.skip_log_files && ext.eq_ignore_ascii_case("log"))
                || (self.skip_txt_files && ext.eq_ignore_ascii_case("txt"))
        })
    }

    /// 빌드 폴더를 빼기로 한 언어들. (27-01-01)
    fn build_dirs(&self) -> impl Iterator<Item = &'static BuildDirs> + '_ {
        let on = BUILD_DIRS.iter().zip(self.skip_build);
        on.filter(|(_, on)| *on).map(|(b, _)| b)
    }

    /// 상대 경로의 파일이 빠지는지 — 위 폴더가 빠지는 경우도 포함한다. (26-12-31)
    pub fn skips_file(&self, rel: &str) -> bool {
        let mut parts: Vec<&str> = rel.split('/').collect();
        let name = parts.pop().unwrap_or_default();
        self.skips(name, false) || parts.iter().any(|dir| self.skips(dir, true))
    }

    /// 읽지 못한 항목의 경고도 빼는지 — 빼기로 한 폴더를 가리키는 링크 등. (26-12-31)
    fn skips_warning(&self, name: &str, message: &str) -> bool {
        self.skips(name, message == FOLDER_LINK)
    }

    /// 빼는 것의 목록(`log/, logs/, *.log`). 없으면 빈 문자열. (26-12-31)
    pub fn skipped_label(&self) -> String {
        let all = [
            (self.skip_log_dirs, "log/, logs/"),
            (self.skip_temp_dirs, "tmp/, temp/"),
            (self.skip_log_files, "*.log"),
            (self.skip_txt_files, "*.txt"),
        ];
        let on = all.iter().filter(|(on, _)| *on).map(|(_, s)| s.to_string());
        let mut on: Vec<String> = on.collect();
        let langs: Vec<&str> = self.build_dirs().map(|b| b.lang).collect();
        if !langs.is_empty() {
            on.push(format!("build folders ({})", langs.join(", ")));
        }
        on.join(", ")
    }
}

/// 로컬/원격 트리의 한 항목(상대 경로, `/` 구분).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub rel: String,
    pub size: u64,
    pub mtime: Option<u64>,
    pub is_dir: bool,
}

/// 비교 결과 한 줄.
#[derive(Clone, Debug)]
pub struct CompareRow {
    pub rel: String,
    pub state: CompareState,
    pub local: Option<TreeEntry>,
    pub remote: Option<TreeEntry>,
}

impl CompareRow {
    /// 양쪽에 모두 파일로 있는지. (26-12-31)
    pub fn on_both_as_files(&self) -> bool {
        let is_file = |e: &Option<TreeEntry>| e.as_ref().is_some_and(|e| !e.is_dir);
        is_file(&self.local) && is_file(&self.remote)
    }
}

/// 어느 쪽 트리를 읽다 실패했는지.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkSide {
    Local,
    Remote,
}

impl WalkSide {
    pub fn label(self) -> &'static str {
        match self {
            WalkSide::Local => "local",
            WalkSide::Remote => "remote",
        }
    }
}

/// 읽지 못한 폴더·항목 하나. `rel` 은 기준 폴더 기준 상대 경로(빈 문자열 = 기준 폴더 자체).
///
/// 구조화해 두어야 선택 범위(`names`)로 잘라낼지 판단할 수 있다 — 기준 폴더 오류는
/// 모든 선택 항목에 영향을 주므로 절대 버리지 않는다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkWarning {
    pub side: WalkSide,
    /// 기준 폴더 기준 상대 경로. 빈 문자열이면 기준 폴더 자체의 오류.
    pub rel: String,
    pub message: String,
}

impl WalkWarning {
    /// 화면·요약에 쓰는 한 줄 표시.
    pub fn display_line(&self) -> String {
        let shown = if self.rel.is_empty() { "." } else { &self.rel };
        format!("{}: {}: {}", self.side.label(), shown, self.message)
    }
}

impl std::fmt::Display for WalkWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.display_line())
    }
}

/// 비교 전체 결과.
#[derive(Clone, Debug, Default)]
pub struct CompareResult {
    pub rows: Vec<CompareRow>,
    /// 변경(업로드 대상 후보) 수.
    pub changed: usize,
    pub same: usize,
    pub remote_only: usize,
    /// 읽지 못해 비교에서 빠진 폴더(경로와 이유). 비어 있지 않으면 이 비교는 불완전하다.
    pub warnings: Vec<WalkWarning>,
}

/// 전송할 파일 하나.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadFile {
    pub rel: String,
    pub size: u64,
    pub mtime: Option<u64>,
    /// 올릴 로컬 파일이 `rel` 과 다른 이름으로 있을 때의 경로(원격 이름을 로컬에서 쓸 수 없는 경우).
    pub local: Option<std::path::PathBuf>,
}

impl CompareResult {
    /// 줄의 상태를 바꾼 뒤 요약 수를 다시 센다. (26-12-31)
    pub fn recount(&mut self) {
        (self.changed, self.same, self.remote_only) = (0, 0, 0);
        for row in &self.rows {
            match row.state {
                CompareState::Same => self.same += 1,
                CompareState::RemoteOnly => self.remote_only += 1,
                s if s.is_change() => self.changed += 1,
                _ => {}
            }
        }
    }

    /// 이 비교 결과의 모든 로컬 파일을 올릴 전송 목록과 만들 폴더 목록을 뽑는다.
    pub fn upload_plan(&self) -> (Vec<UploadFile>, Vec<String>) {
        let mut files: Vec<UploadFile> = Vec::new();
        let mut dirs: Vec<String> = Vec::new();
        for row in &self.rows {
            let Some(local) = &row.local else { continue };
            if local.is_dir {
                dirs.push(row.rel.clone());
                continue;
            }
            files.push(UploadFile {
                rel: row.rel.clone(),
                size: local.size,
                mtime: local.mtime,
                local: None,
            });
        }
        dirs.sort();
        dirs.dedup();
        (files, dirs)
    }
}

/// `a/b/c.txt` → `["a", "a/b"]`.
pub fn parent_dirs(rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let parts: Vec<&str> = rel.split('/').collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        if !cur.is_empty() {
            cur.push('/');
        }
        cur.push_str(part);
        out.push(cur.clone());
    }
    out
}

/// 로컬 트리(상대 경로 목록)와 읽지 못한 경로 목록.
///
/// 폴더 심볼릭 링크는 순환을 막기 위해 건너뛴다. 건너뛴 링크와 읽을 수 없는 항목은
/// 조용히 빼지 않고 경고로 돌려준다(비교가 불완전함을 사용자에게 알리기 위해).
pub fn walk_local(root: &Path, cancel: &AtomicBool) -> (Vec<TreeEntry>, Vec<WalkWarning>) {
    walk_local_with(root, &CompareOptions::default(), cancel)
}

/// `walk_local` 과 같되 `opts` 가 빼는 항목은 읽지 않는다. (26-12-31)
pub fn walk_local_with(
    root: &Path,
    opts: &CompareOptions,
    cancel: &AtomicBool,
) -> (Vec<TreeEntry>, Vec<WalkWarning>) {
    let mut out = Vec::new();
    let mut warnings: Vec<WalkWarning> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![PathBuf::new()];
    walk_local_dirs(root, &mut stack, opts, cancel, &mut out, &mut warnings);
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    (out, warnings)
}

/// 로컬에서 **고른 최상위 이름들만** 수집한다(선택 항목만 복사할 때의 계획용).
///
/// 고른 파일은 메타데이터만 보고 끝낸다 — 같은 폴더의 다른 항목은 읽지 않는다. 고른 폴더는
/// 그 폴더 안만 훑는다. 돌려주는 것은 `(항목, 읽지 못한 폴더 경고, 찾지 못한 이름)`.
/// `opts` 는 고른 폴더의 안에만 적용한다 — 직접 고른 항목은 빼지 않는다.
pub fn walk_local_names(
    root: &Path,
    names: &[String],
    opts: &CompareOptions,
    cancel: &AtomicBool,
) -> (Vec<TreeEntry>, Vec<WalkWarning>, Vec<String>) {
    let mut out = Vec::new();
    let mut warnings: Vec<WalkWarning> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut stack: Vec<PathBuf> = Vec::new();
    for name in names {
        let abs = root.join(name);
        let link_md = match std::fs::symlink_metadata(&abs) {
            Ok(md) => md,
            Err(e) => {
                missing.push(format!("{name}: {e}"));
                continue;
            }
        };
        match local_entry(&abs, link_md, name.clone()) {
            Ok(entry) => {
                if entry.is_dir {
                    stack.push(PathBuf::from(name));
                }
                out.push(entry);
            }
            Err(message) => warnings.push(WalkWarning {
                side: WalkSide::Local,
                rel: name.clone(),
                message,
            }),
        }
    }
    walk_local_dirs(root, &mut stack, opts, cancel, &mut out, &mut warnings);
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    (out, warnings, missing)
}

/// 스택에 담긴 상대 경로 폴더들을 하나씩 읽어 항목과 경고를 모은다(로컬).
fn walk_local_dirs(
    root: &Path,
    stack: &mut Vec<PathBuf>,
    opts: &CompareOptions,
    cancel: &AtomicBool,
    out: &mut Vec<TreeEntry>,
    warnings: &mut Vec<WalkWarning>,
) {
    while let Some(rel) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let abs = if rel.as_os_str().is_empty() {
            root.to_path_buf()
        } else {
            root.join(&rel)
        };
        let rel_posix = rel.to_string_lossy().replace('\\', "/");
        let rd = match std::fs::read_dir(&abs) {
            Ok(rd) => rd,
            Err(e) => {
                warnings.push(WalkWarning {
                    side: WalkSide::Local,
                    rel: rel_posix,
                    message: e.to_string(),
                });
                continue;
            }
        };
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    warnings.push(WalkWarning {
                        side: WalkSide::Local,
                        rel: rel_posix.clone(),
                        message: e.to_string(),
                    });
                    continue;
                }
            };
            let name = entry.file_name().to_string_lossy().to_string();
            let child_rel = if rel.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel.join(&name)
            };
            let child_posix = child_rel.to_string_lossy().replace('\\', "/");
            let link_md = match std::fs::symlink_metadata(entry.path()) {
                Ok(md) => md,
                Err(e) => {
                    warnings.push(WalkWarning {
                        side: WalkSide::Local,
                        rel: child_posix,
                        message: e.to_string(),
                    });
                    continue;
                }
            };
            match local_entry(&entry.path(), link_md, child_posix.clone()) {
                Ok(item) if opts.skips(&name, item.is_dir) => {}
                Err(message) if opts.skips_warning(&name, &message) => {}
                Ok(item) => {
                    if item.is_dir {
                        stack.push(child_rel);
                    }
                    out.push(item);
                }
                Err(message) => warnings.push(WalkWarning {
                    side: WalkSide::Local,
                    rel: child_posix,
                    message,
                }),
            }
        }
    }
}

/// 폴더 링크는 순환을 막기 위해 따라가지 않는다. 결과에 적는 이유.
pub const FOLDER_LINK: &str = "link to a folder, not followed";

/// 로컬 항목 하나의 정보. 링크면 가리키는 파일의 크기와 시각을 쓴다. (2026-12-23)
///
/// 폴더 링크·깨진 링크·특수 파일 링크는 다루지 않고 이유를 돌려준다.
fn local_entry(path: &Path, link_md: std::fs::Metadata, rel: String) -> Result<TreeEntry, String> {
    let md = if link_md.file_type().is_symlink() {
        let md = std::fs::metadata(path).map_err(|e| format!("broken link ({e})"))?;
        if md.is_dir() {
            return Err(FOLDER_LINK.to_string());
        }
        if !md.is_file() {
            return Err("link to a special file".to_string());
        }
        md
    } else {
        link_md
    };
    Ok(TreeEntry {
        rel,
        size: if md.is_dir() { 0 } else { md.len() },
        mtime: mtime_secs(&md),
        is_dir: md.is_dir(),
    })
}

/// 파일의 수정 시각(유닉스 초).
fn mtime_secs(md: &std::fs::Metadata) -> Option<u64> {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// 원격 트리(상대 경로 목록)와 읽지 못한 폴더 목록. 숨김 파일과 전송 임시 파일은 뺀다.
///
/// 기준 폴더(root)를 못 읽는 것은 치명적 오류로 돌려주고, 하위 폴더를 못 읽은 것은
/// 경고로 모아 돌려준다(비교가 불완전함을 알리기 위해).
pub async fn walk_remote(
    sftp: &SftpSession,
    root: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<TreeEntry>, Vec<WalkWarning>), SshError> {
    walk_remote_with_progress(
        sftp,
        root,
        &CompareOptions::default(),
        cancel,
        &mut |_: u64| {},
    )
    .await
}

/// `walk_remote` 와 같되, 폴더를 하나 읽을 때마다 지금까지 찾은 파일 수를 `on_files` 로 알리고
/// `opts` 가 빼는 항목은 읽지 않는다.
pub async fn walk_remote_with_progress(
    sftp: &SftpSession,
    root: &str,
    opts: &CompareOptions,
    cancel: &AtomicBool,
    on_files: &mut dyn FnMut(u64),
) -> Result<(Vec<TreeEntry>, Vec<WalkWarning>), SshError> {
    let mut out = Vec::new();
    let mut warnings: Vec<WalkWarning> = Vec::new();
    // 기준 폴더가 아직 없으면 빈 트리로 본다(처음 올리는 경우).
    match sftp::metadata(sftp, root).await {
        Ok(None) => return Ok((Vec::new(), warnings)),
        Ok(Some(_)) => {}
        Err(e) => return Err(e),
    }
    let entries = sftp::list_dir(sftp, root, true).await?;
    let mut stack: Vec<String> = Vec::new();
    collect_remote(
        sftp,
        root,
        entries,
        "",
        opts,
        cancel,
        &mut out,
        &mut stack,
        &mut warnings,
    )
    .await;
    let mut files = file_count(&out);
    on_files(files);
    walk_remote_dirs(
        sftp,
        root,
        &mut stack,
        opts,
        cancel,
        &mut out,
        &mut warnings,
        &mut files,
        on_files,
    )
    .await;
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((out, warnings))
}

/// 항목 목록에서 파일(폴더가 아닌 것) 수.
fn file_count(entries: &[TreeEntry]) -> u64 {
    entries.iter().filter(|e| !e.is_dir).count() as u64
}

/// 비교용 로컬 수집 — 고른 이름만. 한쪽에 없는 이름은 정상이고, 다른 이유로 못 읽은 이름은
/// 경고로 남긴다(반대쪽에만 있는 것으로 보이지 않게). (26-12-30)
pub fn compare_local_names(
    root: &Path,
    names: &[String],
    opts: &CompareOptions,
    cancel: &AtomicBool,
) -> (Vec<TreeEntry>, Vec<WalkWarning>) {
    use std::path::Component;
    // 서버에서 온 이름이 로컬에서 경로로 풀리면(Windows 의 `C:\x` 등) 로컬에는 없는 것으로 본다.
    let names: Vec<String> = names
        .iter()
        .filter(|n| {
            let mut parts = Path::new(n).components();
            matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
        })
        .cloned()
        .collect();
    let (entries, mut warnings, missing) = walk_local_names(root, &names, opts, cancel);
    if !missing.is_empty() {
        for name in &names {
            match std::fs::symlink_metadata(root.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => warnings.push(WalkWarning {
                    side: WalkSide::Local,
                    rel: name.clone(),
                    message: e.to_string(),
                }),
                _ => {}
            }
        }
    }
    (entries, warnings)
}

/// 비교용 원격 수집 — 고른 이름만. 규칙은 `compare_local_names` 와 같고, 기준 폴더를
/// 확인하지 못하면 오류로 끝낸다. (26-12-30)
pub async fn compare_remote_names(
    sftp: &SftpSession,
    root: &str,
    names: &[String],
    opts: &CompareOptions,
    cancel: &AtomicBool,
    on_files: &mut dyn FnMut(u64),
) -> Result<(Vec<TreeEntry>, Vec<WalkWarning>), SshError> {
    if sftp::metadata(sftp, root).await?.is_none() {
        return Ok((Vec::new(), Vec::new()));
    }
    let (entries, mut warnings, missing) =
        walk_remote_names(sftp, root, names, opts, cancel, on_files).await?;
    if !missing.is_empty() {
        for name in names {
            if let Err(e) = sftp::metadata(sftp, &super::remote_join(root, name)).await {
                warnings.push(WalkWarning {
                    side: WalkSide::Remote,
                    rel: name.clone(),
                    message: e.to_string(),
                });
            }
        }
    }
    Ok((entries, warnings))
}

/// 원격에서 **고른 최상위 이름들만** 수집한다(선택 항목만 내려받을 때의 계획용).
///
/// 고른 파일은 메타데이터만 보고 끝낸다 — 같은 폴더의 다른 폴더는 읽지 않는다. 고른 폴더는
/// 그 폴더 안만 훑는다. 돌려주는 것은 `(항목, 읽지 못한 폴더 경고, 찾지 못한 이름)`.
pub async fn walk_remote_names(
    sftp: &SftpSession,
    root: &str,
    names: &[String],
    opts: &CompareOptions,
    cancel: &AtomicBool,
    on_files: &mut dyn FnMut(u64),
) -> Result<(Vec<TreeEntry>, Vec<WalkWarning>, Vec<String>), SshError> {
    let mut out = Vec::new();
    let mut warnings: Vec<WalkWarning> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    for name in names {
        let path = super::remote_join(root, name);
        match sftp::metadata(sftp, &path).await {
            Ok(Some(m)) if m.is_dir && !m.is_symlink => {
                out.push(TreeEntry {
                    rel: name.clone(),
                    size: 0,
                    mtime: m.mtime,
                    is_dir: true,
                });
                stack.push(name.clone());
            }
            Ok(Some(m)) if m.is_symlink => match linked_file(sftp, &path, name.clone()).await {
                Ok(entry) => out.push(entry),
                Err(message) => warnings.push(WalkWarning {
                    side: WalkSide::Remote,
                    rel: name.clone(),
                    message,
                }),
            },
            Ok(Some(m)) => {
                out.push(TreeEntry {
                    rel: name.clone(),
                    size: m.size,
                    mtime: m.mtime,
                    is_dir: false,
                });
            }
            Ok(None) => missing.push(format!("{name}: no such file or directory")),
            Err(e) => missing.push(format!("{name}: {e}")),
        }
    }
    let mut files = file_count(&out);
    on_files(files);
    walk_remote_dirs(
        sftp,
        root,
        &mut stack,
        opts,
        cancel,
        &mut out,
        &mut warnings,
        &mut files,
        on_files,
    )
    .await;
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((out, warnings, missing))
}

/// 원격 링크가 가리키는 파일의 정보. 폴더 링크 등 따라가지 않는 것은 이유를 돌려준다.
/// (2026-12-23)
async fn linked_file(sftp: &SftpSession, path: &str, rel: String) -> Result<TreeEntry, String> {
    let target = sftp::follow_link(sftp, path).await?;
    if target.is_dir {
        return Err(FOLDER_LINK.to_string());
    }
    Ok(TreeEntry {
        rel,
        size: target.size,
        mtime: target.mtime,
        is_dir: false,
    })
}

/// 폴더 목록 응답에서 항목을 모으고 하위 폴더를 스택에 넣는다(임시 파일 제외).
///
/// 목록에는 링크 자체의 크기가 오므로, 링크는 가리키는 파일의 정보를 다시 읽는다.
#[allow(clippy::too_many_arguments)]
async fn collect_remote(
    sftp: &SftpSession,
    root: &str,
    entries: Vec<sftp::RemoteEntry>,
    rel: &str,
    opts: &CompareOptions,
    cancel: &AtomicBool,
    out: &mut Vec<TreeEntry>,
    stack: &mut Vec<String>,
    warnings: &mut Vec<WalkWarning>,
) {
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if sftp::is_temp_name(&entry.name)
            || (!entry.is_symlink && opts.skips(&entry.name, entry.is_dir))
        {
            continue;
        }
        let child_rel = if rel.is_empty() {
            entry.name.clone()
        } else {
            format!("{rel}/{}", entry.name)
        };
        if entry.is_symlink {
            let path = super::remote_join(root, &child_rel);
            match linked_file(sftp, &path, child_rel.clone()).await {
                Ok(_) if opts.skips(&entry.name, false) => {}
                Err(message) if opts.skips_warning(&entry.name, &message) => {}
                Ok(item) => out.push(item),
                Err(message) => warnings.push(WalkWarning {
                    side: WalkSide::Remote,
                    rel: child_rel,
                    message,
                }),
            }
            continue;
        }
        out.push(TreeEntry {
            rel: child_rel.clone(),
            size: if entry.is_dir { 0 } else { entry.size },
            mtime: entry.mtime,
            is_dir: entry.is_dir,
        });
        if entry.is_dir {
            stack.push(child_rel);
        }
    }
}

/// 스택에 담긴 상대 경로 폴더들을 하나씩 읽어 항목과 경고를 모은다(원격).
#[allow(clippy::too_many_arguments)]
async fn walk_remote_dirs(
    sftp: &SftpSession,
    root: &str,
    stack: &mut Vec<String>,
    opts: &CompareOptions,
    cancel: &AtomicBool,
    out: &mut Vec<TreeEntry>,
    warnings: &mut Vec<WalkWarning>,
    files: &mut u64,
    on_files: &mut dyn FnMut(u64),
) {
    while let Some(rel) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let dir = super::remote_join(root, &rel);
        let entries = match sftp::list_dir(sftp, &dir, true).await {
            Ok(e) => e,
            Err(e) => {
                warnings.push(WalkWarning {
                    side: WalkSide::Remote,
                    rel: rel.clone(),
                    message: e.to_string(),
                });
                continue;
            }
        };
        let before = out.len();
        collect_remote(
            sftp, root, entries, &rel, opts, cancel, out, stack, warnings,
        )
        .await;
        *files += file_count(&out[before..]);
        on_files(*files);
    }
}

/// 긴 문장을 폭에 맞춰 줄바꿈한다(공백에서 자르고, 폭보다 긴 단어는 글자 단위로 자른다).
///
/// **공백 문자는 하나도 잃지 않는다** — `backup  2026` 같은 실제 경로의 연속 공백이
/// 그대로 남아야 사용자가 경로를 찾을 수 있다.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut out: Vec<String> = Vec::new();
    for para in text.split('\n') {
        wrap_paragraph(para, width, &mut out);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// 한 문단을 줄로 나눈다. 공백 덩어리와 단어를 번갈아 넣어 공백을 모두 보존한다.
fn wrap_paragraph(para: &str, width: usize, out: &mut Vec<String>) {
    if para.is_empty() {
        out.push(String::new());
        return;
    }
    let mut line = String::new();
    let mut line_w = 0usize;
    for token in space_tokens(para) {
        let tw = token.width();
        if line_w + tw <= width {
            line.push_str(&token);
            line_w += tw;
        } else if tw > width {
            // 폭보다 긴 토큰 — 줄을 비우고 글자 단위로 채운다.
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
                line_w = 0;
            }
            push_chars(out, &mut line, &mut line_w, &token, width);
        } else {
            out.push(std::mem::take(&mut line));
            line.push_str(&token);
            line_w = tw;
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
}

/// 공백 덩어리와 나머지 글자 덩어리로 나눈다(공백은 빼지 않는다).
fn space_tokens(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_space: Option<bool> = None;
    for ch in text.chars() {
        let is_space = ch.is_whitespace();
        if let Some(prev) = cur_space {
            if prev != is_space {
                tokens.push(std::mem::take(&mut cur));
            }
        }
        cur_space = Some(is_space);
        cur.push(ch);
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// 토큰을 글자 단위로 현재 줄에 채운다(폭을 넘으면 줄을 바꾼다).
fn push_chars(
    out: &mut Vec<String>,
    line: &mut String,
    line_w: &mut usize,
    token: &str,
    width: usize,
) {
    for ch in token.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if *line_w + cw > width && *line_w > 0 {
            out.push(std::mem::take(line));
            *line_w = 0;
        }
        line.push(ch);
        *line_w += cw;
    }
}

/// 비교 경고를 상세 창의 논리 줄 목록으로 만든다(줄바꿈 전 — 표시 시점에 실제 폭으로 접는다).
pub fn warnings_lines(warnings: &[WalkWarning]) -> Vec<String> {
    let mut lines: Vec<String> = vec![
        format!(
            "{} item(s) could not be read or followed — this compare is incomplete.",
            warnings.len()
        ),
        String::new(),
    ];
    for (i, w) in warnings.iter().enumerate() {
        let shown = if w.rel.is_empty() { "." } else { &w.rel };
        lines.push(format!("{}. {}: {}", i + 1, w.side.label(), shown));
        lines.push(format!("   {}", w.message));
    }
    lines
}

/// 경고 논리 줄을 지정한 폭으로 접는다(창을 좁혀도 다시 접을 수 있게 분리해 둔다).
pub fn wrap_warning_lines(lines: &[String], width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        out.extend(wrap_text(line, width));
    }
    out
}

/// 두 트리를 합쳐 상태를 분류한다(경로 순 정렬).
pub fn compare_trees(local: &[TreeEntry], remote: &[TreeEntry]) -> CompareResult {
    let mut map: BTreeMap<String, (Option<&TreeEntry>, Option<&TreeEntry>)> = BTreeMap::new();
    for l in local {
        map.entry(l.rel.clone()).or_default().0 = Some(l);
    }
    for r in remote {
        map.entry(r.rel.clone()).or_default().1 = Some(r);
    }
    let mut result = CompareResult::default();
    for (rel, (l, r)) in map {
        let state = classify(l, r);
        result.rows.push(CompareRow {
            rel,
            state,
            local: l.cloned(),
            remote: r.cloned(),
        });
    }
    result.recount();
    result
}

/// 한 항목의 상태 판정.
fn classify(local: Option<&TreeEntry>, remote: Option<&TreeEntry>) -> CompareState {
    match (local, remote) {
        (Some(_), None) => CompareState::LocalOnly,
        (None, Some(_)) => CompareState::RemoteOnly,
        (Some(l), Some(r)) => {
            if l.is_dir != r.is_dir {
                return CompareState::TypeDiffers;
            }
            if l.is_dir {
                return CompareState::Same;
            }
            if l.size != r.size {
                return CompareState::Differs;
            }
            match (l.mtime, r.mtime) {
                (Some(lt), Some(rt)) if lt > rt.saturating_add(MTIME_TOLERANCE_SECS) => {
                    CompareState::LocalNewer
                }
                (Some(lt), Some(rt)) if rt > lt.saturating_add(MTIME_TOLERANCE_SECS) => {
                    CompareState::RemoteNewer
                }
                _ => CompareState::Same,
            }
        }
        (None, None) => CompareState::Same,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rel: &str, size: u64, mtime: u64) -> TreeEntry {
        TreeEntry {
            rel: rel.to_string(),
            size,
            mtime: Some(mtime),
            is_dir: false,
        }
    }

    fn dir(rel: &str) -> TreeEntry {
        TreeEntry {
            rel: rel.to_string(),
            size: 0,
            mtime: None,
            is_dir: true,
        }
    }

    #[test]
    fn classifies_each_state() {
        let local = vec![
            file("same.txt", 10, 100),
            file("newer.txt", 10, 200),
            file("older.txt", 10, 100),
            file("size.txt", 11, 100),
            file("only_local.txt", 1, 100),
            dir("adir"),
        ];
        let remote = vec![
            file("same.txt", 10, 101), // 1초 차이는 같은 것으로 본다
            file("newer.txt", 10, 100),
            file("older.txt", 10, 200),
            file("size.txt", 10, 100),
            file("only_remote.txt", 2, 100),
            dir("adir"),
        ];
        let res = compare_trees(&local, &remote);
        let get = |rel: &str| {
            res.rows
                .iter()
                .find(|r| r.rel == rel)
                .map(|r| r.state)
                .unwrap()
        };
        assert_eq!(get("same.txt"), CompareState::Same);
        assert_eq!(get("newer.txt"), CompareState::LocalNewer);
        assert_eq!(get("older.txt"), CompareState::RemoteNewer);
        assert_eq!(get("size.txt"), CompareState::Differs);
        assert_eq!(get("only_local.txt"), CompareState::LocalOnly);
        assert_eq!(get("only_remote.txt"), CompareState::RemoteOnly);
        assert_eq!(get("adir"), CompareState::Same);
        assert_eq!(res.changed, 3, "newer/size/only_local");
        assert_eq!(res.remote_only, 1);
        assert_eq!(res.same, 2, "same.txt 와 adir");
    }

    #[test]
    fn type_mismatch_is_reported() {
        let local = vec![file("x", 5, 100)];
        let remote = vec![dir("x")];
        let res = compare_trees(&local, &remote);
        assert_eq!(res.rows[0].state, CompareState::TypeDiffers);
    }

    #[test]
    fn upload_plan_picks_every_local_file_and_folder() {
        let local = vec![
            dir("sub"),
            file("sub/changed.txt", 5, 300),
            file("sub/same.txt", 5, 100),
            file("top.txt", 5, 100),
        ];
        let remote = vec![
            dir("sub"),
            file("sub/changed.txt", 5, 100),
            file("sub/same.txt", 5, 100),
            file("top.txt", 5, 100),
        ];
        let res = compare_trees(&local, &remote);
        let (all_files, all_dirs) = res.upload_plan();
        assert_eq!(all_files.len(), 3, "모두 보낼 때는 모든 로컬 파일");
        assert!(all_dirs.contains(&"sub".to_string()));
        assert!(!all_dirs.contains(&"top.txt".to_string()));
    }

    #[test]
    fn walk_local_lists_relative_paths() {
        let root = std::env::temp_dir().join(format!("ndir_cmpwalk_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/c.txt"), b"xyz").unwrap();
        std::fs::write(root.join("top.txt"), b"12345").unwrap();
        let (entries, warnings) = walk_local(&root, &AtomicBool::new(false));
        assert!(warnings.is_empty(), "읽을 수 있는 트리: {warnings:?}");
        let rels: Vec<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
        assert_eq!(rels, vec!["a", "a/b", "a/b/c.txt", "top.txt"]);
        let top = entries.iter().find(|e| e.rel == "top.txt").unwrap();
        assert_eq!(top.size, 5);
        assert!(top.mtime.is_some());
        let b = entries.iter().find(|e| e.rel == "a/b").unwrap();
        assert!(b.is_dir);
        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn walk_local_reports_unreadable_subfolders() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("ndir_cmpwarn_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("secret")).unwrap();
        std::fs::write(root.join("secret/hidden.txt"), b"x").unwrap();
        std::fs::write(root.join("vis.txt"), b"v").unwrap();
        // root 권한으로 도는 환경(컨테이너)에서는 0o000 도 읽히므로 그때는 건너뛴다.
        std::fs::set_permissions(root.join("secret"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let readable = std::fs::read_dir(root.join("secret")).is_ok();
        let (entries, warnings) = walk_local(&root, &AtomicBool::new(false));
        std::fs::set_permissions(root.join("secret"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        if readable {
            std::fs::remove_dir_all(&root).ok();
            return;
        }
        assert!(
            warnings
                .iter()
                .any(|w| w.side == WalkSide::Local && w.rel == "secret"),
            "읽지 못한 폴더가 구조화된 경로로 남는다: {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .all(|w| w.display_line().contains("local: secret")),
            "표시 문장도 경로를 담는다: {warnings:?}"
        );
        let rels: Vec<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
        assert!(
            rels.contains(&"vis.txt"),
            "읽을 수 있는 항목은 그대로: {rels:?}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn warnings_report_lists_every_path_and_reason_without_truncation() {
        let warnings = vec![
            WalkWarning {
                side: WalkSide::Local,
                rel: "very/deep/folder/name/that/is/long".to_string(),
                message: "Permission denied (os error 13)".to_string(),
            },
            WalkWarning {
                side: WalkSide::Remote,
                rel: String::new(),
                message: "connection closed".to_string(),
            },
        ];
        let width = 30;
        let report = wrap_warning_lines(&warnings_lines(&warnings), width).join("\n");
        for line in report.lines() {
            assert!(
                line.width() <= width,
                "줄이 폭을 넘지 않는다: {line:?} ({})",
                line.width()
            );
        }
        let flat: String = report
            .lines()
            .collect::<Vec<_>>()
            .join("")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(flat.contains("very/deep/folder/name/that/is/long"));
        assert!(flat.contains("Permissiondenied(oserror13)"));
        assert!(flat.contains("remote:.connectionclosed"), "{flat}");
        assert!(
            flat.contains("2item(s)couldnotberead"),
            "개수 머리말: {flat}"
        );
    }

    /// 연속 공백이 있는 실제 경로가 줄바꿈 뒤에도 그대로 남아야 한다(경로를 찾을 수 있게).
    #[test]
    fn wrap_text_preserves_consecutive_spaces() {
        let text = "1. local: dir/backup  2026/report  final.txt";
        assert_eq!(wrap_text(text, 80), vec![text.to_string()]);
        // 좁은 폭에서 접어도 공백 개수는 그대로 — 합치면 원래 문장이 된다.
        for width in [10usize, 14, 20, 30] {
            let lines = wrap_text(text, width);
            for line in &lines {
                assert!(line.width() <= width, "폭 초과: {line:?}");
            }
            assert_eq!(lines.concat(), text, "폭 {width} 에서 글자 손실/변형 없음");
        }
        // 경고 보고서에서도 경로의 연속 공백이 보존된다.
        let warnings = vec![WalkWarning {
            side: WalkSide::Local,
            rel: "dir/backup  2026".to_string(),
            message: "Permission denied".to_string(),
        }];
        let lines = warnings_lines(&warnings);
        assert!(
            lines.iter().any(|l| l.contains("dir/backup  2026")),
            "경고 줄에 연속 공백: {lines:?}"
        );
        let report = wrap_warning_lines(&warnings_lines(&warnings), 60).join("\n");
        assert!(
            report.contains("dir/backup  2026"),
            "보고서에 연속 공백 경로: {report}"
        );
    }

    #[test]
    fn warning_lines_name_the_side_and_the_path() {
        let line = |rel: &str| {
            WalkWarning {
                side: WalkSide::Local,
                rel: rel.to_string(),
                message: "Permission denied".to_string(),
            }
            .display_line()
        };
        assert_eq!(line(""), "local: .: Permission denied");
        assert_eq!(line("chosen/sub"), "local: chosen/sub: Permission denied");
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    /// 고른 이름만 수집한다 — 고른 파일 옆의 다른 폴더는 읽지 않는다(경고도 섞이지 않는다).
    #[test]
    fn walk_local_names_collects_only_the_selected_items() {
        let base = std::env::temp_dir().join(format!(
            "ndir_scope_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub/deep")).unwrap();
        std::fs::create_dir_all(base.join("other")).unwrap();
        std::fs::write(base.join("a.txt"), b"aaa").unwrap();
        std::fs::write(base.join("sub/inner.txt"), b"ii").unwrap();
        std::fs::write(base.join("sub/deep/d.txt"), b"dd").unwrap();
        std::fs::write(base.join("other/o.txt"), b"oo").unwrap();
        let cancel = AtomicBool::new(false);

        // 파일 하나 — 그 파일만.
        let (entries, warnings, missing) = walk_local_names(
            &base,
            &["a.txt".to_string()],
            &CompareOptions::default(),
            &cancel,
        );
        let rels: Vec<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
        assert_eq!(rels, vec!["a.txt"]);
        assert_eq!(entries[0].size, 3);
        assert!(warnings.is_empty() && missing.is_empty());

        // 폴더 하나 — 그 폴더와 그 안만(other 는 읽지 않는다).
        let (entries, warnings, _) = walk_local_names(
            &base,
            &["sub".to_string()],
            &CompareOptions::default(),
            &cancel,
        );
        let mut rels: Vec<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
        rels.sort();
        assert_eq!(
            rels,
            vec!["sub", "sub/deep", "sub/deep/d.txt", "sub/inner.txt"],
            "선택한 폴더 안만 훑는다"
        );
        assert!(warnings.is_empty());

        // 없는 이름은 누락으로 보고한다.
        let (_, _, missing) = walk_local_names(
            &base,
            &["gone.txt".to_string()],
            &CompareOptions::default(),
            &cancel,
        );
        assert_eq!(missing.len(), 1);
        assert!(missing[0].starts_with("gone.txt:"), "누락: {missing:?}");

        // 둘 다 고르면 둘 다.
        let (entries, _, _) = walk_local_names(
            &base,
            &["a.txt".to_string(), "sub".to_string()],
            &CompareOptions::default(),
            &cancel,
        );
        assert!(entries.iter().any(|e| e.rel == "a.txt"));
        assert!(entries.iter().any(|e| e.rel == "sub/inner.txt"));
        assert!(!entries.iter().any(|e| e.rel.starts_with("other")));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn compare_progress_ratio_is_none_until_total_is_known() {
        let mut p = CompareProgress::default();
        assert_eq!(p.ratio(), None, "전체를 모르면 진행률 없음(흐르는 막대)");
        assert_eq!(p.count_label(), "0 files");
        p.phase = "Scanning remote";
        p.total = 350;
        assert_eq!(p.ratio(), Some(0.0));
        p.done = 35;
        assert_eq!(p.ratio(), Some(0.1));
        assert_eq!(p.count_label(), "35/350 files (est.)");
        // 원격이 로컬(추정치)보다 많아지면 100% 로 단정하지 않고 불확정 막대 + `N+ files`.
        p.done = 350;
        assert_eq!(p.ratio(), None, "추정치에 도달하면 불확정");
        assert_eq!(p.count_label(), "350+ files (est. 350)");
        p.done = 700;
        assert_eq!(p.ratio(), None, "추정치를 넘어도 불확정");
        assert_eq!(p.count_label(), "700+ files (est. 350)");
        // 분류 단계 — 실제로 찾은 원격 파일 수만 보여 주고 전체 추정은 쓰지 않는다.
        p.phase = "Comparing";
        p.total = 0;
        assert_eq!(p.ratio(), None);
        assert_eq!(p.count_label(), "700 files");
        // 빈 로컬(추정 0) — 원격 파일 수만 보여 준다.
        let mut empty = CompareProgress {
            phase: "Scanning remote",
            done: 5,
            total: 0,
            ..Default::default()
        };
        assert_eq!(empty.ratio(), None);
        assert_eq!(empty.count_label(), "5 files");
        empty.done = 0;
        assert_eq!(empty.count_label(), "0 files");
    }
}
