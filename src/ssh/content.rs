//! 폴더 비교의 **내용 비교**와, 다음 비교를 빠르게 하는 서버별 인덱스. (26-12-31)
//!
//! 파일마다 내용의 SHA-256 을 구해 견준다. 텍스트는 파일 비교(`diff`)와 같은 규칙으로 줄 끝의
//! CR 을 뺀 해시도 함께 구해, CRLF 와 LF 만 다른 파일을 같은 것으로 본다.
//!
//! 서버 파일의 해시는 내려받아야만 알 수 있으므로, 한 번 구한 해시를 크기·수정 시각과 함께
//! 로컬의 숨김 폴더(`<설정 폴더>/.compare/<서버>/<폴더>/`)에 적어 둔다. 다음에 크기와 시각이
//! 그대로면 그 파일은 다시 읽지 않는다. 서버와 비교하는 폴더 안에는 아무것도 만들지 않는다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt;

use super::compare::{
    CompareProgress, CompareResult, CompareRow, CompareState, WalkSide, WalkWarning,
};
use super::connect::Connection;
use super::{remote_join, sftp, SshError};

/// 한 번에 읽는 크기.
const CHUNK: usize = 256 * 1024;
/// 서버 파일을 동시에 읽는 수 — 작은 파일이 많을 때 왕복 시간을 줄인다.
const PARALLEL: usize = 4;
/// 읽기 요청의 제한 시간(초). 여러 파일을 함께 읽으면 느린 회선에서 응답이 늦어진다.
const READ_TIMEOUT_SECS: u64 = 60;
/// 읽는 동안 인덱스를 저장하는 간격 — 중간에 꺼져도 읽은 만큼은 남는다.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// 인덱스 형식 번호. 해시 규칙을 바꾸면 올린다(옛 인덱스는 버린다).
const INDEX_VERSION: u32 = 1;

/// 파일 내용의 해시.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Digest {
    /// 바이트 그대로의 해시.
    raw: String,
    /// 줄 끝의 CR 을 뺀 해시. NUL 이 든(텍스트가 아닌) 파일은 None.
    text: Option<String>,
    /// CR 을 뺀 뒤의 길이 — 상대가 이보다 작으면 읽지 않아도 다르다.
    text_len: u64,
}

impl Digest {
    /// 같은 내용인지(텍스트면 줄 끝 CR 차이는 무시). (26-12-31)
    pub fn same(&self, other: &Digest) -> bool {
        self.raw == other.raw || (self.text.is_some() && self.text == other.text)
    }

    /// 상대를 읽어 봐야 하는지 — 크기만으로 이미 다르면 false. (26-12-31)
    fn may_match(&self, size: u64, other_size: u64) -> bool {
        size == other_size || (self.text.is_some() && other_size >= self.text_len)
    }
}

/// 내용을 조각으로 받아 두 해시를 함께 구한다. 규칙은 `diff::line_key` 와 같다.
pub struct ContentHasher {
    raw: Sha256,
    text: Option<Sha256>,
    text_len: u64,
    /// 아직 줄 끝인지 모르는 CR 의 수.
    pending: u64,
    /// 지금까지의 텍스트가 줄의 처음에 있는지.
    line_start: bool,
}

impl ContentHasher {
    /// 빈 내용에서 시작한다. (26-12-31)
    pub fn new() -> ContentHasher {
        ContentHasher {
            raw: Sha256::new(),
            text: Some(Sha256::new()),
            text_len: 0,
            pending: 0,
            line_start: true,
        }
    }

    /// 다음 조각을 더한다. CR·LF 가 조각 경계에서 나뉘어도 된다. (26-12-31)
    pub fn update(&mut self, chunk: &[u8]) {
        self.raw.update(chunk);
        if self.text.is_some() && chunk.contains(&0) {
            self.text = None;
        }
        if self.text.is_none() {
            return;
        }
        let mut rest = chunk;
        while let Some(&first) = rest.first() {
            if first == b'\r' {
                self.pending += 1;
                rest = &rest[1..];
                continue;
            }
            if first == b'\n' {
                self.pending = 0;
            }
            // 줄 가운데의 CR 은 내용이다.
            while self.pending > 0 {
                self.emit(b"\r");
                self.pending -= 1;
            }
            let end = rest.iter().position(|&b| b == b'\r').unwrap_or(rest.len());
            self.emit(&rest[..end]);
            rest = &rest[end..];
        }
    }

    /// CR 을 거른 텍스트를 해시에 넣는다. (26-12-31)
    fn emit(&mut self, part: &[u8]) {
        if let (Some(text), Some(last)) = (self.text.as_mut(), part.last()) {
            text.update(part);
            self.text_len += part.len() as u64;
            self.line_start = *last == b'\n';
        }
    }

    /// 해시를 마무리한다. (26-12-31)
    pub fn finish(mut self) -> Digest {
        // 파일 끝의 CR 은 빼지만, CR 만 있는 마지막 줄은 줄이 하나 더 있는 것이다.
        if self.pending > 0 && self.line_start {
            self.emit(b"\r");
        }
        Digest {
            raw: hex(&self.raw.finalize()),
            text: self.text.map(|t| hex(&t.finalize())),
            text_len: self.text_len,
        }
    }
}

/// 바이트를 16진 글자로 바꾼다. (26-12-31)
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 인덱스의 파일 하나 — 크기와 `stamp`(수정 시각 등)가 그대로면 `digest` 를 다시 쓴다.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct IndexEntry {
    size: u64,
    stamp: String,
    digest: Digest,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct IndexData {
    version: u32,
    /// 어느 서버·폴더의 것인지 — 다르면 쓰지 않는다.
    owner: String,
    /// 하위 폴더(상대 경로) → 파일 이름 → 해시.
    folders: BTreeMap<String, BTreeMap<String, IndexEntry>>,
}

/// 한쪽 폴더의 해시 인덱스 파일.
struct FileIndex {
    path: PathBuf,
    data: IndexData,
    dirty: bool,
}

/// 상대 경로를 (폴더, 이름)으로 나눈다. (26-12-31)
fn split_rel(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

impl FileIndex {
    /// 인덱스를 읽는다. 없거나 깨졌거나 다른 폴더의 것이면 빈 인덱스로 시작한다. (26-12-31)
    fn open(path: PathBuf, owner: String) -> FileIndex {
        let data = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<IndexData>(&b).ok())
            .filter(|d| d.version == INDEX_VERSION && d.owner == owner)
            .unwrap_or_else(|| IndexData {
                version: INDEX_VERSION,
                owner,
                folders: BTreeMap::new(),
            });
        FileIndex {
            path,
            data,
            dirty: false,
        }
    }

    /// 크기와 `stamp` 가 그대로인 파일의 해시. (26-12-31)
    fn get(&self, rel: &str, size: u64, stamp: &str) -> Option<Digest> {
        let (folder, name) = split_rel(rel);
        let entry = self.data.folders.get(folder)?.get(name)?;
        (entry.size == size && entry.stamp == stamp).then(|| entry.digest.clone())
    }

    /// 파일의 해시를 적는다. (26-12-31)
    fn put(&mut self, rel: &str, size: u64, stamp: String, digest: Digest) {
        let (folder, name) = split_rel(rel);
        let files = self.data.folders.entry(folder.to_string()).or_default();
        let entry = IndexEntry {
            size,
            stamp,
            digest,
        };
        files.insert(name.to_string(), entry);
        self.dirty = true;
    }

    /// `keep` 이 아닌(이제 없는) 파일을 뺀다. (26-12-31)
    fn prune(&mut self, keep: &dyn Fn(&str) -> bool) {
        let mut removed = false;
        for (folder, files) in &mut self.data.folders {
            files.retain(|name, _| {
                let stay = if folder.is_empty() {
                    keep(name)
                } else {
                    keep(&format!("{folder}/{name}"))
                };
                removed |= !stay;
                stay
            });
        }
        self.data.folders.retain(|_, files| !files.is_empty());
        self.dirty |= removed;
    }

    /// 바뀐 것이 있으면 저장한다. 실패해도 다음에 다시 읽을 뿐이므로 비교는 계속한다. (26-12-31)
    fn save(&mut self) {
        if !self.dirty {
            return;
        }
        if let Ok(text) = serde_json::to_string(&self.data) {
            if crate::servers::write_private(&self.path, &text).is_ok() {
                self.dirty = false;
            }
        }
    }
}

/// 서버 폴더와 로컬 폴더 한 쌍의 인덱스.
pub struct CompareIndex {
    remote: FileIndex,
    local: FileIndex,
}

/// 인덱스를 모아 두는 숨김 폴더(설정 폴더 안). (26-12-31)
pub fn index_root() -> PathBuf {
    crate::config::Config::dir().join(".compare")
}

/// 폴더 이름으로 쓸 수 있게 바꾼다(모르는 글자는 `_`, 길면 자른다). (26-12-31)
fn safe_name(text: &str) -> String {
    text.chars()
        .take(60)
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '@') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// 이름이 겹치지 않게 붙이는 짧은 해시. (26-12-31)
fn short_hash(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))[..12].to_string()
}

impl CompareIndex {
    /// `<root>/<사용자@서버_포트>/<서버 폴더>-<해시>/` 아래의 숨김 파일 두 개를 연다. (26-12-31)
    pub fn open(
        root: &Path,
        target: &super::connect::Target,
        remote_root: &str,
        local_root: &Path,
    ) -> CompareIndex {
        let server = &format!("{}@{}:{}", target.user, target.host, target.port);
        let owner = format!("{server}|{remote_root}");
        let folder = format!("{}-{}", safe_name(remote_root), short_hash(&owner));
        let dir = root.join(safe_name(server)).join(folder);
        let local_root = local_root.to_string_lossy();
        let local_file = format!(".local-{}.json", short_hash(&local_root));
        CompareIndex {
            remote: FileIndex::open(dir.join(".remote.json"), owner),
            local: FileIndex::open(dir.join(local_file), local_root.to_string()),
        }
    }

    /// 두 폴더를 끝까지 훑었을 때, 이제 없는 파일을 인덱스에서 뺀다. (26-12-31)
    pub fn prune(&mut self, result: &CompareResult, skipped: &dyn Fn(&str) -> bool) {
        let files = |remote: bool| -> std::collections::HashSet<&str> {
            let side = |r: &super::compare::CompareRow| {
                let entry = if remote { &r.remote } else { &r.local };
                entry.as_ref().is_some_and(|e| !e.is_dir)
            };
            let rows = result.rows.iter().filter(|r| side(r));
            rows.map(|r| r.rel.as_str()).collect()
        };
        let (remote, local) = (files(true), files(false));
        self.remote
            .prune(&|rel| remote.contains(rel) || skipped(rel));
        self.local.prune(&|rel| local.contains(rel) || skipped(rel));
        self.save();
    }

    /// 복사로 바뀔 항목(폴더면 그 아래 전체)의 해시를 버린다. 복사는 수정 시각을 옮기므로 크기까지
    /// 같으면 바뀐 것을 알 수 없다. 복사를 시작하기 전에 부른다. (26-12-31)
    pub fn forget(&mut self, rels: &std::collections::HashSet<&str>) {
        let keep = |rel: &str| {
            let above = rel.match_indices('/').map(|(i, _)| &rel[..i]);
            !rels.contains(rel) && !above.into_iter().any(|dir| rels.contains(dir))
        };
        self.remote.prune(&keep);
        self.local.prune(&keep);
        self.save();
    }

    /// 두 인덱스를 저장한다. (26-12-31)
    fn save(&mut self) {
        self.remote.save();
        self.local.save();
    }
}

/// 워커와 화면이 함께 보는 진행 상황.
pub type SharedProgress = Arc<Mutex<CompareProgress>>;

/// 진행 표시를 새 단계로 바꾼다. (26-12-31)
fn begin_phase(progress: &SharedProgress, phase: &'static str, files: u64, bytes: u64) {
    if let Ok(mut p) = progress.lock() {
        p.phase = phase;
        (p.done, p.total) = (0, files);
        p.bytes = (0, bytes);
    }
}

/// 끝낸 파일 수와 읽은 바이트를 더한다. (26-12-31)
fn advance(progress: &SharedProgress, files: u64, bytes: u64) {
    if let Ok(mut p) = progress.lock() {
        p.done += files;
        p.bytes.0 += bytes;
    }
}

/// 방금 바뀐 파일은 같은 초 안에 또 바뀌어도 시각이 같으므로 인덱스에 적지 않는다. (26-12-31)
fn settled(mtime: u64) -> bool {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .is_ok_and(|now| mtime + super::compare::MTIME_TOLERANCE_SECS < now.as_secs())
}

/// 로컬 파일의 (크기, 바뀌었는지 보는 값, 수정 초). 일반 파일이 아니면 오류 — 파이프를 열면 멈춘다. (26-12-31)
fn local_stamp(path: &Path) -> Result<(u64, String, u64), String> {
    let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !md.is_file() {
        return Err("special file, contents not compared".to_string());
    }
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .unwrap_or_default();
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt;
        format!("{}.{}", md.ctime(), md.ctime_nsec())
    };
    #[cfg(not(unix))]
    let changed = String::new();
    let stamp = format!("{}/{changed}", mtime.as_nanos());
    Ok((md.len(), stamp, mtime.as_secs()))
}

/// 로컬 파일의 해시. 취소되면 `Ok(None)`. 인덱스가 있으면 바뀌지 않은 파일은 읽지 않는다. (26-12-31)
fn local_digest(
    path: &Path,
    rel: &str,
    index: Option<&mut FileIndex>,
    cancel: &AtomicBool,
    progress: &SharedProgress,
) -> Result<Option<Digest>, String> {
    use std::io::Read;
    let (size, stamp, mtime) = local_stamp(path)?;
    if let Some(found) = index.as_ref().and_then(|i| i.get(rel, size, &stamp)) {
        advance(progress, 0, size);
        return Ok(Some(found));
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = ContentHasher::new();
    let mut buf = vec![0u8; CHUNK];
    let mut read = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        hasher.update(&buf[..n]);
        read += n as u64;
        advance(progress, 0, n as u64);
    }
    let digest = hasher.finish();
    if let Some(index) = index {
        if read == size && settled(mtime) {
            index.put(rel, size, stamp, digest.clone());
        }
    }
    Ok(Some(digest))
}

/// 양쪽에 파일로 있는 줄 — 내용을 견줄 대상.
#[derive(Clone, Debug)]
struct Pair {
    row: usize,
    rel: String,
    left_size: u64,
    right_size: u64,
    right_mtime: Option<u64>,
}

/// 비교 결과에서 내용을 견줄 줄(`wanted`)을 뽑는다. (26-12-31)
fn pairs_of(result: &CompareResult, wanted: &dyn Fn(&CompareRow) -> bool) -> Vec<Pair> {
    let rows = result.rows.iter().enumerate();
    let rows = rows.filter(|(_, r)| wanted(r));
    rows.filter_map(|(row, r)| match (&r.local, &r.remote) {
        (Some(l), Some(m)) if !l.is_dir && !m.is_dir => Some(Pair {
            row,
            rel: r.rel.clone(),
            left_size: l.size,
            right_size: m.size,
            right_mtime: m.mtime,
        }),
        _ => None,
    })
    .collect()
}

/// 내용을 견준 결과를 줄에 적는다. 내용이 같으면 크기(CR)·시각이 달라도 같은 파일이다. (26-12-31)
fn set_same(result: &mut CompareResult, row: usize, same: bool) {
    result.rows[row].state = if same {
        CompareState::Same
    } else {
        CompareState::Differs
    };
}

/// 읽지 못한 파일 — 같다고 할 수 없으므로 다름으로 두고 이유를 경고로 남긴다. (26-12-31)
fn set_unread(result: &mut CompareResult, row: usize, side: WalkSide, message: String) {
    let rel = result.rows[row].rel.clone();
    set_same(result, row, false);
    result.warnings.push(WalkWarning { side, rel, message });
}

/// 로컬 폴더 두 개의 파일 내용을 견준다. 취소되면 중간에 돌아온다. (26-12-31)
pub fn compare_local(
    left: &Path,
    right: &Path,
    result: &mut CompareResult,
    cancel: &AtomicBool,
    progress: &SharedProgress,
) {
    let pairs = pairs_of(result, &|_| true);
    let bytes = pairs.iter().map(|p| p.left_size + p.right_size).sum();
    begin_phase(progress, "Comparing contents", pairs.len() as u64, bytes);
    for p in &pairs {
        let read = |root: &Path| {
            let path = super::transfer::local_path_of(root, &p.rel);
            local_digest(&path, &p.rel, None, cancel, progress)
        };
        match read(left) {
            Ok(None) => return,
            Err(e) => set_unread(result, p.row, WalkSide::Local, e),
            Ok(Some(l)) if !l.may_match(p.left_size, p.right_size) => {
                advance(progress, 0, p.right_size);
                set_same(result, p.row, false);
            }
            Ok(Some(l)) => match read(right) {
                Ok(None) => return,
                Err(e) => set_unread(result, p.row, WalkSide::Local, e),
                Ok(Some(r)) => set_same(result, p.row, l.same(&r)),
            },
        }
        advance(progress, 1, 0);
    }
}

/// 로컬 폴더와 서버 폴더의 파일 내용을 견준다. 인덱스에 있는(바뀌지 않은) 파일은 읽지 않고,
/// 로컬을 먼저 읽어 크기만으로 다른 것이 확실하면 서버 파일은 내려받지 않는다. 파일 하나를
/// 못 읽으면 경고로 남기고 계속하며, 연결이 끊겼으면 오류로 끝낸다. `wanted` 인 파일만
/// 견준다. (26-12-31)
#[allow(clippy::too_many_arguments)]
pub fn compare_remote(
    conn: &Connection,
    session: &Arc<SftpSession>,
    local_root: &Path,
    remote_root: &str,
    wanted: &dyn Fn(&CompareRow) -> bool,
    result: &mut CompareResult,
    index: &mut CompareIndex,
    cancel: &Arc<AtomicBool>,
    progress: &SharedProgress,
) -> Result<(), SshError> {
    let pairs = pairs_of(result, wanted);
    let bytes = pairs.iter().map(|p| p.left_size).sum();
    begin_phase(progress, "Reading local", pairs.len() as u64, bytes);
    // 읽는 동안에도 연결이 살아 있게(응답을 처리하게) 다른 스레드에서 읽는다.
    let local_index = std::mem::replace(
        &mut index.local,
        FileIndex::open(PathBuf::new(), String::new()),
    );
    let (job_root, job_cancel) = (local_root.to_path_buf(), Arc::clone(cancel));
    let job_progress = Arc::clone(progress);
    let job = move || {
        let mut index = local_index;
        let mut saved = Instant::now();
        let mut out = Vec::new();
        for p in pairs {
            let path = super::transfer::local_path_of(&job_root, &p.rel);
            let digest = local_digest(&path, &p.rel, Some(&mut index), &job_cancel, &job_progress);
            let cancelled = matches!(digest, Ok(None));
            out.push((p, digest));
            if cancelled {
                break;
            }
            advance(&job_progress, 1, 0);
            if saved.elapsed() > SAVE_EVERY {
                index.save();
                saved = Instant::now();
            }
        }
        index.save();
        (out, index)
    };
    let (locals, local_index) = conn
        .block_on(async { tokio::task::spawn_blocking(job).await })
        .map_err(|e| SshError::Io(e.to_string()))?;
    index.local = local_index;

    let mut todo: Vec<(Pair, Digest)> = Vec::new();
    for (p, digest) in locals {
        match digest {
            Ok(None) => return Ok(()),
            Err(e) => set_unread(result, p.row, WalkSide::Local, e),
            Ok(Some(l)) if !l.may_match(p.left_size, p.right_size) => {
                set_same(result, p.row, false)
            }
            Ok(Some(l)) => {
                let stamp = p.right_mtime.map(|m| m.to_string());
                let known = stamp.and_then(|s| index.remote.get(&p.rel, p.right_size, &s));
                match known {
                    Some(r) => set_same(result, p.row, l.same(&r)),
                    None => todo.push((p, l)),
                }
            }
        }
    }
    let bytes = todo.iter().map(|(p, _)| p.right_size).sum();
    begin_phase(progress, "Reading remote", todo.len() as u64, bytes);
    session.set_timeout(READ_TIMEOUT_SECS);
    let read = conn.block_on(read_remote_files(
        session,
        remote_root,
        todo,
        result,
        &mut index.remote,
        cancel,
        progress,
    ));
    index.save();
    read
}

/// 서버 파일들을 몇 개씩 함께 읽어 로컬 해시와 견준다. (26-12-31)
async fn read_remote_files(
    session: &Arc<SftpSession>,
    remote_root: &str,
    todo: Vec<(Pair, Digest)>,
    result: &mut CompareResult,
    index: &mut FileIndex,
    cancel: &AtomicBool,
    progress: &SharedProgress,
) -> Result<(), SshError> {
    let mut todo = todo.into_iter();
    let mut running = tokio::task::JoinSet::new();
    let mut saved = Instant::now();
    loop {
        while running.len() < PARALLEL {
            let Some((p, local)) = todo.next() else {
                break;
            };
            let session = Arc::clone(session);
            let path = remote_join(remote_root, &p.rel);
            let progress = Arc::clone(progress);
            running.spawn(async move {
                let digest = remote_digest(&session, &path, &p, &progress).await;
                (p, local, digest)
            });
        }
        if running.is_empty() || cancel.load(Ordering::Relaxed) {
            // 돌고 있던 읽기는 JoinSet 이 사라지며 함께 멈춘다.
            return Ok(());
        }
        // 읽기가 막혀 있어도 취소를 바로 알아채도록 짧게 끊어 기다린다.
        let done = match tokio::time::timeout(Duration::from_millis(100), running.join_next()).await
        {
            Err(_) => continue,
            Ok(None) => return Ok(()),
            Ok(Some(done)) => done,
        };
        let (p, local, digest) = done.map_err(|e| SshError::Io(e.to_string()))?;
        advance(progress, 1, 0);
        match digest {
            Ok((remote, stable)) => {
                set_same(result, p.row, local.same(&remote));
                if let (true, Some(mtime)) = (stable, p.right_mtime) {
                    if settled(mtime) {
                        index.put(&p.rel, p.right_size, mtime.to_string(), remote);
                    }
                }
            }
            Err(e) => {
                // 연결이 끊긴 것이면 나머지도 모두 실패하므로 여기서 끝낸다.
                sftp::metadata(session, remote_root).await?;
                set_unread(result, p.row, WalkSide::Remote, e);
            }
        }
        if saved.elapsed() > SAVE_EVERY {
            index.save();
            saved = Instant::now();
        }
    }
}

/// 서버 파일 하나의 해시와, 목록에서 본 크기·시각 그대로였는지. (26-12-31)
async fn remote_digest(
    session: &SftpSession,
    path: &str,
    p: &Pair,
    progress: &SharedProgress,
) -> Result<(Digest, bool), String> {
    let md = session.metadata(path).await.map_err(|e| e.to_string())?;
    if md.permissions.is_some() && !md.file_type().is_file() {
        return Err("special file, contents not compared".to_string());
    }
    let mut file = session.open(path).await.map_err(|e| e.to_string())?;
    let mut hasher = ContentHasher::new();
    let mut buf = vec![0u8; CHUNK];
    let mut read = 0u64;
    loop {
        let n = file.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        read += n as u64;
        advance(progress, 0, n as u64);
    }
    let _ = file.close().await;
    let stable = read == p.right_size
        && md.size == Some(p.right_size)
        && md.mtime.map(u64::from) == p.right_mtime;
    Ok((hasher.finish(), stable))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(bytes: &[u8], step: usize) -> Digest {
        let mut h = ContentHasher::new();
        for part in bytes.chunks(step) {
            h.update(part);
        }
        h.finish()
    }

    /// 내용 비교의 같음 판정은 파일 비교 화면(줄 단위 차이)과 언제나 같다 — 조각 경계와 무관.
    #[test]
    fn same_contents_means_no_difference_in_the_file_compare() {
        // CR·LF·글자로 만들 수 있는 길이 5 이하의 모든 내용.
        let mut all: Vec<Vec<u8>> = vec![Vec::new()];
        let mut from = 0;
        for _ in 0..5 {
            let to = all.len();
            for i in from..to {
                for b in *b"a\r\n" {
                    let mut next = all[i].clone();
                    next.push(b);
                    all.push(next);
                }
            }
            from = to;
        }
        let digests: Vec<Digest> = all.iter().map(|b| digest(b, 64)).collect();
        for (i, a) in all.iter().enumerate() {
            for step in [1, 2, 3] {
                assert_eq!(digest(a, step), digests[i], "조각 {step}: {a:?}");
            }
            for (j, b) in all.iter().enumerate() {
                let shown = crate::diff::FileDiff::build_bytes(a, b);
                let same = digests[i].same(&digests[j]);
                assert_eq!(same, shown.hunks.is_empty(), "{a:?} / {b:?}");
                if same {
                    let (la, lb) = (a.len() as u64, b.len() as u64);
                    assert!(
                        digests[i].may_match(la, lb),
                        "읽어 봐야 한다: {a:?} / {b:?}"
                    );
                }
            }
        }
        // NUL 이 든 파일은 바이트 그대로 견준다.
        assert!(!digest(b"\0a\r\n", 2).same(&digest(b"\0a\n", 2)));
        assert!(!digest(b"\0a\r\n", 2).may_match(4, 3));
    }

    /// 인덱스는 크기와 시각이 모두 같을 때만 쓰고, 다른 폴더의 것이거나 깨졌으면 버린다.
    #[test]
    fn the_index_is_used_only_for_an_unchanged_file() {
        let dir = std::env::temp_dir().join(format!("ndir_cmpindex_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = super::super::connect::Target {
            host: "h".to_string(),
            port: 22,
            user: "u".to_string(),
            auth: crate::servers::AuthKind::Key,
            key_file: None,
            known_host_key: None,
        };
        let open = |remote: &str| CompareIndex::open(&dir, &target, remote, Path::new("/l"));
        let d = digest(b"x", 1);
        let mut index = open("/srv/a b");
        index.remote.put("sub/f", 1, "100".to_string(), d.clone());
        index.remote.put("gone", 1, "100".to_string(), d.clone());
        index.save();
        let path = index.remote.path.clone();
        assert!(path.starts_with(dir.join("u@h_22")), "{}", path.display());
        assert!(path.ends_with(".remote.json"), "{}", path.display());

        let mut index = open("/srv/a b");
        assert_eq!(index.remote.get("sub/f", 1, "100"), Some(d));
        assert_eq!(index.remote.get("sub/f", 2, "100"), None);
        assert_eq!(index.remote.get("sub/f", 1, "101"), None);
        index.remote.prune(&|rel| rel == "sub/f");
        assert_eq!(index.remote.get("gone", 1, "100"), None);
        assert!(index.remote.get("sub/f", 1, "100").is_some());
        // 폴더를 복사하면 그 아래 것만 잊는다.
        index
            .remote
            .put("subway", 1, "100".to_string(), digest(b"x", 1));
        index.forget(&["sub"].into());
        assert!(index.remote.get("sub/f", 1, "100").is_none());
        assert!(index.remote.get("subway", 1, "100").is_some());
        assert!(open("/srv/a_b").remote.get("subway", 1, "100").is_none());
        std::fs::write(&path, "{broken").unwrap();
        assert!(open("/srv/a b").remote.get("subway", 1, "100").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
