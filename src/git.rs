//! 설치된 `git` 명령으로 마지막 커밋 이후 바뀐 파일을 찾는다(Find modified files 의 git 비교). (27-01-01)
//!
//! 읽기만 한다 — 색인을 고쳐 쓰지 않고, 저장소 설정에 적힌 fsmonitor 프로그램도 실행하지 않는다.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 마지막 커밋과 달라진 파일 하나.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// 찾기 시작한 폴더부터의 경로.
    pub path: PathBuf,
    /// `M` 고침, `A` 추가, `D` 지움, `R` 이름 바뀜, `?` git 에 아직 넣지 않은 새 파일.
    pub kind: char,
    /// 커밋에 있는 내용의 번호. 커밋에 없던 파일이면 None.
    pub blob: Option<String>,
    /// 다른 저장소를 가리키는 항목(submodule) — 파일로 비교할 수 없다.
    pub submodule: bool,
}

/// 비교한 커밋.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    /// 커밋한 시각(1970년부터의 초).
    pub time: i64,
    /// 커밋할 때 적은 내용의 첫 줄.
    pub subject: String,
}

/// `dir` 에서 실행할 git 명령. 바깥에서 물려받은 저장소 지정은 지운다. (27-01-01)
fn command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
        cmd.env_remove(var);
    }
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.fsmonitor=false"])
        .args(["-c", "diff.autoRefreshIndex=true"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// 명령을 끝까지 실행해 출력을 돌려준다. 취소되면 git 을 멈춘다. (27-01-01)
fn run(mut cmd: Command, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let out = child.stdout.take().map(read_all);
    let err = child.stderr.take().map(read_all);
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(2)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let take = |t: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>| match t {
        Some(t) => match t.join() {
            Ok(read) => read.map_err(|e| e.to_string()),
            Err(_) => Err("cannot read the git output".to_string()),
        },
        None => Ok(Vec::new()),
    };
    let (out, err) = (take(out)?, take(err)?);
    if status.success() {
        return Ok(out);
    }
    let text = String::from_utf8_lossy(&err);
    let first = text.lines().next().unwrap_or("git failed");
    Err(first.to_string())
}

/// 파이프를 따로 읽는다 — 한쪽이 가득 차서 git 이 멈추지 않게.
fn read_all(
    mut pipe: impl Read + Send + 'static,
) -> std::thread::JoinHandle<std::io::Result<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        pipe.read_to_end(&mut out).map(|_| out)
    })
}

/// 이 폴더들을 마지막 커밋과 비교할 수 있는지. 안 되면 화면에 보일 까닭을 준다. (27-01-01)
pub fn check(roots: &[PathBuf]) -> Result<(), &'static str> {
    let ask = |root: &Path, args: &[&str]| {
        let mut cmd = command(root);
        cmd.args(args).output()
    };
    for root in roots {
        let inside = match ask(root, &["rev-parse", "--is-inside-work-tree"]) {
            Ok(out) => out,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err("git is not installed")
            }
            Err(_) => return Err("git cannot be run"),
        };
        if !inside.status.success() || !inside.stdout.starts_with(b"true") {
            let text = String::from_utf8_lossy(&inside.stderr);
            return Err(if text.contains("dubious ownership") {
                "git does not trust this folder's owner"
            } else {
                "not a git repository"
            });
        }
        match ask(root, &["rev-parse", "--verify", "-q", "HEAD^{commit}"]) {
            Ok(out) if out.status.success() => {}
            _ => return Err("no commit yet"),
        }
    }
    Ok(())
}

/// 마지막 커밋의 번호·시각·적은 내용. (27-01-01)
pub fn last_commit(root: &Path, cancel: &AtomicBool) -> Result<Commit, String> {
    let mut cmd = command(root);
    cmd.args(["log", "-1", "--no-show-signature", "--no-color"])
        .args(["--encoding=UTF-8", "--format=%H%x00%ct%x00%s", "HEAD"]);
    let out = run(cmd, cancel)?;
    let text = String::from_utf8_lossy(&out);
    let odd = || "unexpected git output".to_string();
    let mut parts = text.trim_end_matches('\n').splitn(3, '\0');
    let mut next = || parts.next().ok_or_else(odd);
    let (id, time, subject) = (next()?, next()?, next()?);
    Ok(Commit {
        id: id.to_string(),
        time: time.parse().map_err(|_| odd())?,
        // 화면을 흐트러뜨릴 제어 문자는 공백으로 바꾼다.
        subject: subject.replace(char::is_control, " "),
    })
}

/// `root` 아래에서 `commit` 과 다른 파일들(`.gitignore` 에 적힌 새 파일은 뺀다). (27-01-01)
pub fn changes(root: &Path, commit: &str, cancel: &AtomicBool) -> Result<Vec<Change>, String> {
    let mut diff = command(root);
    diff.args(["diff", "--raw", "-z", "--no-abbrev", "--relative", "-M"])
        .args(["--no-ext-diff", "--no-textconv", "--no-color"])
        .args(["--ignore-submodules=dirty", commit, "--", "."]);
    let mut list = parse_raw(&run(diff, cancel)?)?;
    let mut others = command(root);
    others.args([
        "ls-files",
        "-z",
        "--others",
        "--exclude-standard",
        "--",
        ".",
    ]);
    for name in run(others, cancel)?.split(|b| *b == 0) {
        // `/` 로 끝나면 안에 든 다른 저장소다.
        if name.is_empty() || name.ends_with(b"/") {
            continue;
        }
        let path = path_of(name);
        // 색인에서만 뺀 파일은 지운 것이 아니라 그대로 있는 것이다.
        match list.iter_mut().find(|c| c.kind == 'D' && c.path == path) {
            Some(change) => change.kind = 'M',
            None => list.push(Change {
                path,
                kind: '?',
                blob: None,
                submodule: false,
            }),
        }
    }
    Ok(list)
}

/// 커밋에 있는 파일 내용. `limit` 바이트보다 크면 오류. (27-01-01)
pub fn blob(root: &Path, id: &str, limit: u64) -> Result<Vec<u8>, String> {
    let never = AtomicBool::new(false);
    let ask = |what: &str| {
        let mut cmd = command(root);
        cmd.args(["cat-file", what, id]);
        run(cmd, &never)
    };
    let size = String::from_utf8_lossy(&ask("-s")?).trim().to_string();
    match size.parse::<u64>() {
        Ok(n) if n <= limit => ask("blob"),
        _ => Err(format!("file too large ({size} bytes)")),
    }
}

/// `git diff --raw -z` 의 출력: `:옛모드 새모드 옛번호 새번호 상태\0경로\0`(이름 바뀜은 경로가 둘). (27-01-01)
fn parse_raw(out: &[u8]) -> Result<Vec<Change>, String> {
    let odd = || "unexpected git output".to_string();
    let mut list: Vec<Change> = Vec::new();
    let mut parts = out.split(|b| *b == 0);
    while let Some(head) = parts.next().filter(|h| !h.is_empty()) {
        let head = std::str::from_utf8(head).map_err(|_| odd())?;
        let fields: Vec<&str> = head.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old, _, state] = fields[..] else {
            return Err(odd());
        };
        let state = state.chars().next().ok_or_else(odd)?;
        let mut path = parts.next().ok_or_else(odd)?;
        if matches!(state, 'R' | 'C') {
            path = parts.next().ok_or_else(odd)?;
        }
        let path = path_of(path);
        let change = Change {
            kind: if matches!(state, 'A' | 'D' | 'R') {
                state
            } else {
                'M'
            },
            blob: old.bytes().any(|b| b != b'0').then(|| old.to_string()),
            submodule: [old_mode, new_mode].contains(&"160000"),
            path,
        };
        // 합치다 충돌한 파일은 두 번 나온다.
        match list.last_mut().filter(|c| c.path == change.path) {
            Some(last) if last.blob.is_none() => *last = change,
            Some(_) => {}
            None => list.push(change),
        }
    }
    Ok(list)
}

/// git 이 적은 경로(`/` 로 나뉜 바이트)를 이 OS 의 경로로 바꾼다. (27-01-01)
fn path_of(name: &[u8]) -> PathBuf {
    name.split(|b| *b == b'/').map(os_name).collect()
}

#[cfg(unix)]
fn os_name(name: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(name).to_os_string()
}

#[cfg(not(unix))]
fn os_name(name: &[u8]) -> OsString {
    OsStr::new(String::from_utf8_lossy(name).as_ref()).to_os_string()
}

/// 시험용 저장소에서 git 을 실행한다. git 이 없으면 false. (27-01-01)
#[cfg(test)]
pub fn test_git(dir: &Path, args: &[&str]) -> bool {
    let mut cmd = command(dir);
    cmd.args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args);
    match cmd.output() {
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).to_string();
            assert!(out.status.success(), "{args:?}: {err}");
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// 고침·추가·지움·이름 바뀜·새 파일을 가려내고, 그대로인 파일과 무시하는 파일은 뺀다.
    /// 저장소 아래 폴더에서 찾아도 경로는 그 폴더부터다. (27-01-01)
    #[test]
    fn lists_what_changed_since_the_last_commit() {
        let top = std::env::temp_dir().join(format!("ndir_git_{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let root = top.join("sub");
        fs::create_dir_all(root.join("deep")).unwrap();
        if !test_git(&top, &["init", "-q"]) {
            return;
        }
        assert_eq!(check(std::slice::from_ref(&root)), Err("no commit yet"));
        let write = |rel: &str, text: &str| fs::write(root.join(rel), text).unwrap();
        let long = "one\ntwo\nthree\nfour\nfive\n";
        for name in [
            "deep/edit.txt",
            "gone.txt",
            "old.txt",
            "same.txt",
            "staged.txt",
            "undo.txt",
            "untrack.txt",
        ] {
            write(name, &format!("{name}\n{long}"));
        }
        write(".gitignore", "*.log\n");
        fs::write(top.join("outside.txt"), "a").unwrap();
        test_git(&top, &["add", "-A"]);
        test_git(&top, &["commit", "-q", "-m", "first"]);
        let never = AtomicBool::new(false);
        assert_eq!(check(std::slice::from_ref(&root)), Ok(()));
        let commit = last_commit(&root, &never).unwrap();
        assert_eq!((commit.id.len(), commit.subject.as_str()), (40, "first"));
        let now = chrono::Utc::now().timestamp();
        assert!((now - 60..=now).contains(&commit.time));
        assert_eq!(changes(&root, &commit.id, &never), Ok(vec![]));

        write("deep/edit.txt", "changed\n");
        fs::remove_file(root.join("gone.txt")).unwrap();
        test_git(&root, &["mv", "old.txt", "renamed.txt"]);
        write("staged.txt", "staged\n");
        write("added.txt", "added\n");
        test_git(&root, &["add", "staged.txt", "added.txt"]);
        // 색인에 넣었다가 내용을 되돌린 파일, 시각만 바뀐 파일은 커밋과 같다.
        write("undo.txt", "x\n");
        test_git(&root, &["add", "undo.txt"]);
        write("undo.txt", &format!("undo.txt\n{long}"));
        write("same.txt", &format!("same.txt\n{long}"));
        test_git(&root, &["rm", "-q", "--cached", "untrack.txt"]);
        write("new file.txt", "new\n");
        write("skip.log", "log\n");
        fs::write(top.join("outside.txt"), "b").unwrap();
        let list = changes(&root, &commit.id, &never).unwrap();
        let mut got: Vec<(char, String)> = list
            .iter()
            .map(|c| (c.kind, c.path.display().to_string().replace('\\', "/")))
            .collect();
        got.sort();
        let want = [
            ('?', "new file.txt"),
            ('A', "added.txt"),
            ('D', "gone.txt"),
            ('M', "deep/edit.txt"),
            ('M', "staged.txt"),
            ('M', "untrack.txt"),
            ('R', "renamed.txt"),
        ];
        assert_eq!(got, want.map(|(k, p)| (k, p.to_string())));

        // 커밋의 내용 — 이름이 바뀐 파일은 옛 이름의 것. 너무 크면 읽지 않는다.
        let id = |name: &str| {
            let found = list.iter().find(|c| c.path == Path::new(name));
            found.unwrap().blob.clone()
        };
        let old = id("renamed.txt").unwrap();
        let text = blob(&root, &old, 1000).unwrap();
        assert_eq!(text, format!("old.txt\n{long}").as_bytes());
        assert!(blob(&root, &old, 3).unwrap_err().contains("too large"));
        assert_eq!((id("added.txt"), id("new file.txt")), (None, None));

        // 취소하면 결과 대신 오류로 끝난다.
        assert!(changes(&root, "HEAD", &AtomicBool::new(true)).is_err());
        let _ = fs::remove_dir_all(&top);
    }

    /// 저장소가 아닌 폴더가 하나라도 있으면 쓸 수 없다. (27-01-01)
    #[test]
    fn a_folder_outside_a_repository_cannot_be_compared() {
        let dir = std::env::temp_dir().join(format!("ndir_nogit_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert!(check(std::slice::from_ref(&dir)).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
