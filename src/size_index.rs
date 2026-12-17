//! NCD 폴더 크기 인덱스 (2026-12-14).
//!
//! F9 로 잰 폴더 크기를 설정 파일이 있는 폴더의 `ncd_sizes.json` 에 저장한다.
//! 키는 폴더 경로, 값은 (바이트, 기록 시각) — NCD 를 열 때 바로 보여 주고,
//! 다시 F9 를 누르면 새로 재서 덮어쓴다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// 인덱스 파일 이름(설정 파일과 같은 폴더).
const SIZE_FILE: &str = "ncd_sizes.json";

type Entry = (u64, u64);

/// 메모리 캐시 — NCD 를 열거나 폴더를 펼칠 때마다 파일을 다시 읽지 않는다.
/// 값은 불변 맵이라 `Arc` 만 복사한다(O(1)).
static CACHE: OnceLock<Mutex<Option<Arc<BTreeMap<PathBuf, Entry>>>>> = OnceLock::new();

fn cache() -> &'static Mutex<Option<Arc<BTreeMap<PathBuf, Entry>>>> {
    CACHE.get_or_init(|| Mutex::new(None))
}

/// 인덱스 파일 경로 — `config.json` 이 있는 폴더에 둔다.
pub fn index_path() -> PathBuf {
    // 테스트는 NDIR_SIZE_INDEX 로 임시 파일을 쓴다(실제 설정 폴더를 건드리지 않는다).
    if let Ok(path) = std::env::var("NDIR_SIZE_INDEX") {
        if !path.is_empty() {
            return PathBuf::from(path);
        }
    }
    crate::config::Config::path()
        .parent()
        .map(|d| d.join(SIZE_FILE))
        .unwrap_or_else(|| PathBuf::from(SIZE_FILE))
}

/// 인덱스를 읽어 캐시에 넣고 돌려준다. 두 번째부터는 파일을 읽지 않는다.
fn snapshot() -> Arc<BTreeMap<PathBuf, Entry>> {
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = guard.as_ref() {
        return Arc::clone(map);
    }
    let map = std::fs::read(index_path())
        .map(|data| parse_index(&data))
        .unwrap_or_default();
    let arc = Arc::new(map);
    *guard = Some(Arc::clone(&arc));
    arc
}

/// 캐시를 미리 채운다(시작할 때 백그라운드에서 한 번). 파일이 없으면 아무 일도 하지 않는다.
pub fn prewarm() {
    if index_path().is_file() {
        let _ = snapshot();
    }
}

/// 저장된 크기(바이트) 전부 — 캐시된 불변 맵(O(1) 복사).
pub fn load() -> Arc<BTreeMap<PathBuf, Entry>> {
    snapshot()
}

/// 크기 하나를 기록한다(다른 항목은 보존). 테스트에서 단일 항목을 넣을 때 쓴다.
#[cfg(test)]
pub fn store(dir: &Path, bytes: u64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // 잠금을 잡기 전에 현재 맵을 확보한다(같은 잠금을 다시 잡으면 교착).
    let base = snapshot();
    let mut map = (*base).clone();
    map.insert(dir.to_path_buf(), (bytes, now));
    {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(Arc::new(map.clone()));
    }
    write_file(&map);
}

/// 여러 크기를 한 번에 기록한다 — 맵 복제와 파일 쓰기를 한 번만 한다.
pub fn store_many(items: &[(PathBuf, u64)]) {
    if items.is_empty() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base = snapshot();
    let mut map = (*base).clone();
    for (dir, bytes) in items {
        map.insert(dir.to_path_buf(), (*bytes, now));
    }
    {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(Arc::new(map.clone()));
    }
    write_file(&map);
}

/// 진행 상황 — 폴더 수와, 진행률을 계산할 최상위 하위 폴더 단위.
#[derive(Clone, Copy)]
pub struct MeasureProgress {
    /// 다 잰 폴더 수.
    pub done: usize,
    /// 지금까지 찾은 폴더 수(다 잰 것 포함).
    pub found: usize,
    /// 다 잰 최상위 하위 폴더 수.
    pub units_done: usize,
    /// 최상위 하위 폴더 수(0~3 이면 진행률을 못 낸다).
    pub units_total: usize,
}

/// 측정이 끝난 결과.
pub struct MeasureDone {
    /// 믿을 수 있게 잰 폴더들(경로, 하위 포함 바이트).
    pub items: Vec<(PathBuf, u64)>,
    /// 읽지 못한 폴더 때문에 값을 믿을 수 없어 **저장하지 않은** 폴더 수.
    pub unreadable: usize,
}

/// 크기 측정 진행 소식.
pub enum MeasureMsg {
    /// 진행 상황.
    Progress(MeasureProgress),
    /// 다 쟀다.
    Done(MeasureDone),
    /// 취소됐다.
    Cancelled,
}

/// 폴더 트리 크기를 백그라운드에서 잰다 — 큰 트리에서도 화면이 멈추지 않는다.
pub fn spawn_measure(
    root: PathBuf,
) -> (
    std::sync::mpsc::Receiver<MeasureMsg>,
    Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    std::thread::spawn(move || {
        enum Step {
            Enter(PathBuf),
            Leave(usize),
        }
        // 진행률은 최상위 하위 폴더 단위로 센다 — 폴더 수 비율은 DFS 라 늘 99% 에 붙는다.
        let units_total = std::fs::read_dir(&root)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| {
                        e.file_type()
                            .map(|t| t.is_dir() && !t.is_symlink())
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0);
        let mut units_done = 0usize;
        let mut totals: Vec<(PathBuf, u64, bool)> = vec![(root.clone(), 0, false)];
        let mut index_of: std::collections::HashMap<PathBuf, usize> =
            std::collections::HashMap::new();
        index_of.insert(root.clone(), 0);
        let mut steps = vec![Step::Enter(root.clone())];
        // 진행률 = 다 잰 폴더 / (다 잰 + 아직 남은) 폴더. 0%에서 시작해 100%로 끝난다.
        let mut done = 0usize;
        let mut since_report = 0usize;
        while let Some(step) = steps.pop() {
            if cancel_worker.load(Ordering::Relaxed) {
                let _ = tx.send(MeasureMsg::Cancelled);
                return;
            }
            match step {
                Step::Enter(dir) => {
                    let Some(&me) = index_of.get(&dir) else {
                        continue;
                    };
                    steps.push(Step::Leave(me));
                    let Ok(rd) = std::fs::read_dir(&dir) else {
                        // 읽지 못한 폴더는 0바이트로 속이지 않는다 — 값 전체를 못 믿음으로 표시.
                        totals[me].2 = true;
                        continue;
                    };
                    for entry in rd {
                        let Ok(entry) = entry else {
                            // 디렉터리 항목을 읽다 실패한 경우도 합계를 믿을 수 없다.
                            totals[me].2 = true;
                            continue;
                        };
                        let Ok(ft) = entry.file_type() else {
                            totals[me].2 = true;
                            continue;
                        };
                        if ft.is_symlink() {
                            continue;
                        }
                        if ft.is_dir() {
                            let path = entry.path();
                            let idx = totals.len();
                            totals.push((path.clone(), 0, false));
                            index_of.insert(path.clone(), idx);
                            steps.push(Step::Enter(path));
                            since_report += 1;
                        } else if let Ok(md) = entry.metadata() {
                            totals[me].1 = totals[me].1.saturating_add(md.len());
                        } else {
                            // 크기를 모르는 파일이 있으면 이 폴더의 합계도 못 믿는다.
                            totals[me].2 = true;
                        }
                    }
                }
                Step::Leave(me) => {
                    let Some(parent) = totals[me].0.parent().map(Path::to_path_buf) else {
                        continue;
                    };
                    let Some(&pidx) = index_of.get(&parent) else {
                        continue;
                    };
                    if pidx != me {
                        let child = totals[me].1;
                        totals[pidx].1 = totals[pidx].1.saturating_add(child);
                        // 못 읽은 폴더가 있으면 그 위 조상 합계도 못 믿는다.
                        if totals[me].2 {
                            totals[pidx].2 = true;
                        }
                    }
                    done += 1;
                    since_report += 1;
                    // 최상위 하위 폴더 하나가 끝났다.
                    if totals[me].0.parent() == Some(root.as_path()) {
                        units_done += 1;
                    }
                }
            }
            // 64번마다 한 번만 알린다(채널·화면 갱신 비용을 줄인다).
            if since_report >= 64 {
                since_report = 0;
                let _ = tx.send(MeasureMsg::Progress(MeasureProgress {
                    done,
                    found: totals.len(),
                    units_done,
                    units_total,
                }));
            }
        }
        if cancel_worker.load(Ordering::Relaxed) {
            let _ = tx.send(MeasureMsg::Cancelled);
            return;
        }
        // 믿을 수 없는 값으로 기존 인덱스를 덮어쓰지 않는다 — 읽힌 부분만 저장한다.
        let unreadable = totals.iter().filter(|(_, _, bad)| *bad).count();
        let items = totals
            .into_iter()
            .filter(|(_, _, bad)| !*bad)
            .map(|(path, bytes, _)| (path, bytes))
            .collect();
        let _ = tx.send(MeasureMsg::Done(MeasureDone { items, unreadable }));
    });
    (rx, cancel)
}

/// 한 항목을 지운다(테스트 정리용). 캐시와 파일을 함께 갱신한다.
#[cfg(test)]
pub fn forget(dir: &Path) {
    let base = snapshot();
    let key = dir.to_path_buf();
    if !base.contains_key(&key) {
        return;
    }
    let mut map = (*base).clone();
    map.remove(&key);
    {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(Arc::new(map.clone()));
    }
    write_file(&map);
}

/// 파일 쓰기 — 임시 파일에 쓴 뒤 rename(부분 기록으로 깨지지 않는다).
fn write_file(map: &BTreeMap<PathBuf, Entry>) {
    let path = index_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let bytes = format_index(map);
    // 캐시와 같은 폴더에 두고 rename 으로 갈아 끼운다(중간에 깨진 파일이 남지 않게).
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// 경로를 손실 없이 바이트로 바꾼다(Unix 는 원래 바이트, 그 외는 UTF-8 표현).
fn path_to_bytes(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().as_bytes().to_vec()
    }
}

/// `path_to_bytes` 의 반대.
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// 인덱스를 읽는다.
///
/// 기본 형식은 `경로길이:경로바이트<TAB>바이트<TAB>시각\n` 이 반복되는 형태다 — 경로를
/// 길이로 먼저 알려 주므로 탭·줄바꿈·비UTF-8 이름도 그대로 왕복한다. 예전에 만든 JSON
/// (`{"경로":[바이트,시각]}`)과 길이 없는 옛 줄 형식도 계속 읽는다.
fn parse_index(data: &[u8]) -> BTreeMap<PathBuf, Entry> {
    let text = data.trim_ascii();
    if text.starts_with(b"{") {
        let text = String::from_utf8_lossy(text);
        let old: BTreeMap<String, Entry> = serde_json::from_str(&text).unwrap_or_default();
        return old
            .into_iter()
            .map(|(k, v)| (PathBuf::from(k), v))
            .collect();
    }
    let mut map = BTreeMap::new();
    let mut at = 0usize;
    let mut consumed_all = true;
    while at < data.len() {
        match parse_record(data, at) {
            Some((path, entry, next)) => {
                map.insert(path, entry);
                at = next;
            }
            // 새 형식으로 못 읽는 자리(예: 직전 버전의 `경로<TAB>바이트<TAB>시각`).
            None => {
                consumed_all = false;
                break;
            }
        }
    }
    if !consumed_all {
        // 직전 버전의 줄 형식을 이어서 읽는다 — 업그레이드 때 기존 인덱스를 잃지 않게.
        map.extend(parse_legacy_lines(&data[at..]));
    }
    map
}

/// C1 의 `경로<TAB>바이트<TAB>시각` 줄 형식을 읽는다(길이 접두가 없던 버전).
fn parse_legacy_lines(data: &[u8]) -> BTreeMap<PathBuf, Entry> {
    let mut map = BTreeMap::new();
    for line in data.split(|b| *b == b'\n') {
        let mut fields = line.splitn(3, |b| *b == b'\t');
        let (Some(path), Some(bytes), Some(at)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        let (Ok(bytes), Ok(at)) = (
            std::str::from_utf8(bytes)
                .map(str::trim)
                .unwrap_or_default()
                .parse::<u64>(),
            std::str::from_utf8(at)
                .map(str::trim)
                .unwrap_or_default()
                .parse::<u64>(),
        ) else {
            continue;
        };
        map.insert(path_from_bytes(path), (bytes, at));
    }
    map
}

/// `start` 위치의 레코드 하나를 (경로, 값, 다음 위치) 로 푼다.
fn parse_record(data: &[u8], start: usize) -> Option<(PathBuf, Entry, usize)> {
    let colon = data[start..].iter().position(|b| *b == b':')? + start;
    let len: usize = std::str::from_utf8(&data[start..colon])
        .ok()?
        .parse()
        .ok()?;
    let path_start = colon + 1;
    let path_end = path_start.checked_add(len)?;
    if path_end > data.len() {
        return None;
    }
    if data.get(path_end) != Some(&b'\t') {
        return None;
    }
    let value_start = path_end + 1;
    let value_end =
        value_start.checked_add(data[value_start..].iter().position(|b| *b == b'\n')?)?;
    let mut fields = data[value_start..value_end].splitn(2, |b| *b == b'\t');
    let bytes: u64 = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
    let at: u64 = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
    let path = path_from_bytes(&data[path_start..path_end]);
    Some((path, (bytes, at), (value_end + 1).min(data.len())))
}

/// 인덱스를 줄 형식으로 만든다 — JSON 보다 작고 파싱이 훨씬 빠르다.
fn format_index(map: &BTreeMap<PathBuf, Entry>) -> Vec<u8> {
    let mut out = Vec::with_capacity(map.len() * 48);
    for (path, (bytes, at)) in map {
        let raw = path_to_bytes(path);
        out.extend_from_slice(raw.len().to_string().as_bytes());
        out.push(b':');
        out.extend_from_slice(&raw);
        out.push(b'\t');
        out.extend_from_slice(bytes.to_string().as_bytes());
        out.push(b'\t');
        out.extend_from_slice(at.to_string().as_bytes());
        out.push(b'\n');
    }
    out
}

/// 폴더와 그 아래 모든 폴더의 크기를 **한 번의 순회**로 모두 잰다.
/// 돌려주는 값은 (폴더 경로, 그 폴더의 하위 포함 바이트) 목록 — 큰 폴더를 펼쳐도
/// 각 하위 폴더 크기가 바로 보이도록 인덱스에 함께 저장한다.
#[cfg(test)]
pub fn measure_tree(root: &Path) -> Vec<(PathBuf, u64)> {
    enum Step {
        Enter(PathBuf),
        Leave(usize),
    }
    let mut totals: Vec<(PathBuf, u64)> = vec![(root.to_path_buf(), 0)];
    let mut index_of: std::collections::HashMap<PathBuf, usize> = std::collections::HashMap::new();
    index_of.insert(root.to_path_buf(), 0);
    let mut steps: Vec<Step> = vec![Step::Enter(root.to_path_buf())];
    // 후위 순회: 자식 폴더의 합이 끝난 뒤 부모에 더한다.
    while let Some(step) = steps.pop() {
        match step {
            Step::Enter(dir) => {
                let Some(&me) = index_of.get(&dir) else {
                    continue;
                };
                steps.push(Step::Leave(me));
                let Ok(rd) = std::fs::read_dir(&dir) else {
                    continue;
                };
                for entry in rd.flatten() {
                    let Ok(ft) = entry.file_type() else { continue };
                    if ft.is_symlink() {
                        continue;
                    }
                    if ft.is_dir() {
                        let path = entry.path();
                        let idx = totals.len();
                        totals.push((path.clone(), 0));
                        index_of.insert(path.clone(), idx);
                        steps.push(Step::Enter(path));
                    } else if let Ok(md) = entry.metadata() {
                        totals[me].1 = totals[me].1.saturating_add(md.len());
                    }
                }
            }
            Step::Leave(me) => {
                let Some(parent) = totals[me].0.parent().map(Path::to_path_buf) else {
                    continue;
                };
                let Some(&pidx) = index_of.get(&parent) else {
                    continue;
                };
                if pidx != me {
                    let child = totals[me].1;
                    totals[pidx].1 = totals[pidx].1.saturating_add(child);
                }
            }
        }
    }
    totals
}

/// 폴더의 하위 포함 크기를 잰다(테스트·단일 조회용). 큰 트리에서도 빠르도록:
/// - 심볼릭 링크는 건너뛴다(따라가면 느리고 순환이 생긴다)
/// - 디렉터리 판별은 `file_type()`(리눅스는 d_type, 추가 stat 없음)
/// - 크기는 파일에만 `metadata()`(lstat) 로 묻는다
#[cfg(test)]
pub fn dir_size(dir: &Path) -> u64 {
    measure_tree(dir)
        .into_iter()
        .find(|(p, _)| p == dir)
        .map(|(_, bytes)| bytes)
        .unwrap_or(0)
}

/// 테스트용 — 인덱스 파일과 캐시를 공유하는 시험을 전역으로 하나씩, 임시 파일로 돌린다.
#[cfg(test)]
pub fn isolated_index_test(f: impl FnOnce()) {
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = std::env::temp_dir().join(format!("ndir_idx_{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&path);
    std::env::set_var("NDIR_SIZE_INDEX", &path);
    clear_cache();
    f();
    clear_cache();
    let _ = std::fs::remove_file(&path);
    std::env::remove_var("NDIR_SIZE_INDEX");
}

/// 테스트가 캐시를 비울 때 쓴다.
#[cfg(test)]
pub fn clear_cache() {
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_size_is_fast_on_a_big_tree() {
        // 2만 파일(약 80MB) 트리를 재는 시간을 잰다 — 캐시·빠른 순회 확인용.
        let base = std::env::temp_dir().join(format!("ndir_fast_{}", std::process::id()));
        if !base.join("dir199").exists() {
            for d in 0..200 {
                let p = base.join(format!("dir{d:03}"));
                std::fs::create_dir_all(&p).unwrap();
                for f in 0..100 {
                    std::fs::write(p.join(format!("f{f:03}.txt")), vec![0u8; 500]).unwrap();
                }
            }
        }
        let start = std::time::Instant::now();
        let bytes = dir_size(&base);
        let took = start.elapsed();
        assert_eq!(bytes, 200 * 100 * 500);
        eprintln!("dir_size 20k files: {took:?}");
        assert!(
            took < std::time::Duration::from_secs(5),
            "너무 느리다: {took:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn index_round_trips_and_still_reads_old_json() {
        isolated_index_test(|| {
            let mut map = BTreeMap::new();
            map.insert(PathBuf::from("/tmp/a"), (123u64, 456u64));
            map.insert(PathBuf::from("/tmp/한글 경로"), (7u64, 8u64));
            // 탭·줄바꿈·비UTF-8 이름도 그대로 돌아와야 한다.
            map.insert(PathBuf::from("/tmp/with\ttab"), (1u64, 2u64));
            map.insert(PathBuf::from("/tmp/with\nnewline"), (3u64, 4u64));
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                let raw = std::ffi::OsStr::from_bytes(b"/tmp/bad-\xff-name");
                map.insert(PathBuf::from(raw), (5u64, 6u64));
            }
            let data = format_index(&map);
            assert!(!data.starts_with(b"{"), "줄 형식으로 쓴다: {data:?}");
            assert_eq!(parse_index(&data), map, "줄 형식 왕복");
            // 예전 JSON 파일도 읽는다.
            let json = br#"{"/tmp/a":[1,2]}"#;
            let old = parse_index(json);
            assert_eq!(old.get(Path::new("/tmp/a")), Some(&(1u64, 2u64)));
        });
    }

    /// 읽지 못한 폴더는 0바이트로 저장하지 않고, 그 사실을 알린다.
    #[test]
    #[cfg(unix)]
    fn unreadable_folder_is_not_stored_as_zero() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        isolated_index_test(|| {
            let base = std::env::temp_dir().join(format!("ndir_perm_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            fs::create_dir_all(base.join("ok")).unwrap();
            fs::create_dir_all(base.join("locked")).unwrap();
            fs::write(base.join("ok/f.bin"), vec![0u8; 100]).unwrap();
            fs::write(base.join("locked/f.bin"), vec![0u8; 500]).unwrap();
            let locked = base.join("locked");
            let mut perms = fs::metadata(&locked).unwrap().permissions();
            perms.set_mode(0o000);
            fs::set_permissions(&locked, perms).unwrap();

            let (rx, _cancel) = spawn_measure(base.clone());
            let mut done = None;
            for msg in rx.iter() {
                if let MeasureMsg::Done(d) = msg {
                    done = Some(d);
                    break;
                }
            }
            // 권한을 되돌려 정리를 가능하게 한다.
            let mut perms = fs::metadata(&locked).unwrap().permissions();
            perms.set_mode(0o755);
            let _ = fs::set_permissions(&locked, perms);

            let done = done.expect("측정이 끝나야 한다");
            assert!(done.unreadable > 0, "못 읽은 폴더를 알린다");
            assert!(
                !done.items.iter().any(|(p, _)| p == &base),
                "루트 합계는 못 믿으므로 저장하지 않는다"
            );
            assert!(
                done.items.iter().any(|(p, _)| p == &base.join("ok")),
                "읽힌 하위 폴더는 저장한다"
            );
            let _ = fs::remove_dir_all(&base);
        });
    }

    /// 직전 버전(C1)의 `경로<TAB>바이트<TAB>시각` 인덱스도 읽는다.
    #[test]
    fn previous_line_format_is_still_read() {
        isolated_index_test(|| {
            let legacy = b"/tmp/old\t1234\t99\n/tmp/old/sub\t10\t99\n";
            let map = parse_index(legacy);
            assert_eq!(
                map.get(Path::new("/tmp/old")).map(|e| e.0),
                Some(1234),
                "직전 줄 형식을 읽는다"
            );
            assert_eq!(map.len(), 2);
            // 다시 저장하면 새 형식이 되고, 값은 그대로다.
            write_file(&map);
            let fresh = std::fs::read(index_path()).unwrap();
            assert!(fresh.starts_with(b"8:"), "새 형식으로 쓴다: {fresh:?}");
            assert_eq!(parse_index(&fresh), map, "새 형식으로도 값이 유지된다");
        });
    }

    #[test]
    fn dir_size_counts_nested_files() {
        let base = std::env::temp_dir().join(format!("ndir_size_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a/b")).unwrap();
        std::fs::write(base.join("x.txt"), vec![0u8; 100]).unwrap();
        std::fs::write(base.join("a/y.txt"), vec![0u8; 200]).unwrap();
        std::fs::write(base.join("a/b/z.txt"), vec![0u8; 300]).unwrap();
        assert_eq!(dir_size(&base), 600, "하위 폴더까지 모두 더한다");
        assert_eq!(dir_size(&base.join("a")), 500);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn measure_tree_reports_every_folder() {
        isolated_index_test(|| {
            let base = std::env::temp_dir().join(format!("ndir_tree_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("a/deep")).unwrap();
            std::fs::create_dir_all(base.join("b")).unwrap();
            std::fs::write(base.join("f0.bin"), vec![0u8; 1000]).unwrap();
            std::fs::write(base.join("a/f1.bin"), vec![0u8; 2000]).unwrap();
            std::fs::write(base.join("a/deep/f2.bin"), vec![0u8; 3000]).unwrap();
            std::fs::write(base.join("b/f3.bin"), vec![0u8; 4000]).unwrap();
            let got: std::collections::HashMap<PathBuf, u64> =
                measure_tree(&base).into_iter().collect();
            assert_eq!(got.get(&base), Some(&10000), "루트는 전체 합");
            assert_eq!(
                got.get(&base.join("a")),
                Some(&5000),
                "a = 자기 파일 + deep"
            );
            assert_eq!(got.get(&base.join("a/deep")), Some(&3000));
            assert_eq!(got.get(&base.join("b")), Some(&4000));
            // 인덱스에 한 번에 저장되고 캐시에도 즉시 반영된다.
            let items: Vec<(PathBuf, u64)> = got.iter().map(|(p, b)| (p.clone(), *b)).collect();
            store_many(&items);
            assert_eq!(load().get(&base.join("a")).map(|e| e.0), Some(5000));
            for p in got.keys() {
                forget(p);
            }
            let _ = std::fs::remove_dir_all(&base);
        });
    }

    #[test]
    fn index_is_read_once_and_store_updates_the_cache() {
        isolated_index_test(|| {
            clear_cache();
            // 첫 호출은 파일을 읽고, 두 번째는 같은 맵(Arc)을 그대로 돌려준다.
            let first = load();
            let second = load();
            assert!(
                std::sync::Arc::ptr_eq(&first, &second),
                "인덱스는 한 번만 읽고 이후에는 캐시를 쓴다"
            );
            let dir = std::env::temp_dir().join(format!("ndir_idx_{}", std::process::id()));
            store(&dir, 4242);
            assert_eq!(
                load().get(&dir).map(|e| e.0),
                Some(4242),
                "저장하면 캐시에도 즉시 반영"
            );
            // 테스트가 실제 설정 폴더를 더럽히지 않도록 지운다.
            forget(&dir);
            assert!(load().get(&dir).is_none());
        });
    }
}
