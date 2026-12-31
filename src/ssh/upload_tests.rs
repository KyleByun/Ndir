//! 업로드 엔진 통합 테스트 — 이어받기·안전한 교체·충돌·compare 를 실제 서버로 확인한다.
#![cfg(test)]

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use super::compare::{compare_trees, walk_local, UploadFile};
use super::connect::{Credentials, Target, DEFAULT_TIMEOUT_MS};
use super::test_sshd::TestSshd;
use super::transfer::{
    spawn_compare, spawn_download, spawn_upload, spawn_upload_selection, UploadAuth, UploadPlan,
};
use crate::task::{ConflictChoice, TaskHandle, TaskMsg};

const WAIT: Duration = Duration::from_secs(30);

/// 임시 폴더를 만든다(drop 때 정리하는 테스트 헬퍼).
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!(
            "ndir_up_{tag}_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn auth(sshd: &TestSshd) -> UploadAuth {
    let def = sshd.trusted_def();
    UploadAuth {
        target: Target::from_def(&def, sshd.port),
        cred: Credentials::default(),
        timeout_ms: DEFAULT_TIMEOUT_MS,
    }
}

/// 업로드가 끝날 때까지 메시지를 받아 요약과 정보 줄을 돌려준다.
/// 충돌이 오면 `answer` 로 응답한다.
fn wait_done(handle: &mut TaskHandle, answer: ConflictChoice) -> (String, Vec<String>) {
    let deadline = Instant::now() + WAIT;
    let mut infos = Vec::new();
    loop {
        match handle.rx.recv_timeout(Duration::from_millis(200)) {
            Ok(TaskMsg::Done { summary }) => return (summary, infos),
            Ok(TaskMsg::Info(s)) => infos.push(s),
            Ok(TaskMsg::Conflict { reply, .. }) => {
                let _ = reply.send(answer);
            }
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if Instant::now() > deadline {
                    panic!("upload did not finish in time");
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("upload worker ended without Done (infos: {infos:?})")
            }
        }
    }
}

fn file(rel: &str, size: u64, mtime: Option<u64>) -> UploadFile {
    UploadFile {
        rel: rel.to_string(),
        size,
        mtime,
        local: None,
    }
}

#[test]
fn upload_creates_folders_and_files_inside_the_target() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("all");
    std::fs::create_dir_all(local.path().join("sub/deep")).unwrap();
    std::fs::write(local.path().join("sub/deep/data.txt"), b"hello world").unwrap();
    std::fs::write(local.path().join("top.bin"), vec![7u8; 1000]).unwrap();
    let remote = sshd.remote_dir("dest");

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![
            file("sub/deep/data.txt", 11, None),
            file("top.bin", 1000, None),
        ],
        dirs: vec![
            "sub".to_string(),
            "sub/deep".to_string(),
            "emptydir".to_string(),
        ],
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("2 uploaded"), "요약: {summary}");
    assert_eq!(
        std::fs::read(remote.join("sub/deep/data.txt")).unwrap(),
        b"hello world"
    );
    assert_eq!(std::fs::read(remote.join("top.bin")).unwrap().len(), 1000);
    assert!(remote.join("emptydir").is_dir(), "빈 폴더도 만든다");
    // 임시 파일이 남지 않는다.
    let leftovers: Vec<String> = std::fs::read_dir(&remote)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".ndir-"))
        .collect();
    assert!(leftovers.is_empty(), "임시 파일 잔여: {leftovers:?}");
}

#[test]
fn upload_replaces_existing_file_and_keeps_no_partials() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("replace");
    std::fs::write(local.path().join("a.txt"), b"new contents").unwrap();
    let remote = sshd.remote_dir("dest");
    std::fs::write(remote.join("a.txt"), b"old").unwrap();

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("a.txt", 12, Some(1_700_000_000))],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert_eq!(
        std::fs::read(remote.join("a.txt")).unwrap(),
        b"new contents"
    );
    let names: Vec<String> = std::fs::read_dir(&remote)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(names, vec!["a.txt".to_string()], "임시 파일이 남지 않는다");
    // 원본 mtime 을 원격에도 맞춘다(compare 가 같다고 보도록).
    let md = std::fs::metadata(remote.join("a.txt")).unwrap();
    let mtime = md
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert_eq!(mtime, 1_700_000_000);
}

#[test]
fn upload_failure_keeps_the_existing_remote_file() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("fail");
    std::fs::write(local.path().join("keep.txt"), b"fresh data").unwrap();
    let remote = sshd.remote_dir("dest");
    std::fs::write(remote.join("keep.txt"), b"original").unwrap();
    // 쓰기 금지 폴더 — part 파일을 만들 수 없어 업로드가 실패한다.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&remote, std::fs::Permissions::from_mode(0o555)).unwrap();
    }

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("keep.txt", 10, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    // 루트 권한으로 돌면 쓰기가 막히지 않는다 — 그때는 성공이 정상이다.
    if summary.contains("failed") {
        assert_eq!(
            std::fs::read(remote.join("keep.txt")).unwrap(),
            b"original",
            "실패했으면 기존 파일이 그대로여야 한다"
        );
        assert!(
            infos.iter().any(|s| s.contains("keep.txt")),
            "원인: {infos:?}"
        );
    } else {
        assert_eq!(
            std::fs::read(remote.join("keep.txt")).unwrap(),
            b"fresh data"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&remote, std::fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn upload_resumes_from_an_existing_part_file() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("resume");
    std::fs::write(local.path().join("big.txt"), b"0123456789").unwrap();
    let remote = sshd.remote_dir("dest");
    // 이어받기 재료: 원본의 앞 4바이트가 이미 part 에 있는 상태.
    std::fs::write(remote.join(".big.txt.ndir-part"), b"0123").unwrap();
    std::fs::write(
        remote.join(".big.txt.ndir-part.meta"),
        br#"{"size":10,"mtime":null}"#,
    )
    .unwrap();

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("big.txt", 10, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert_eq!(
        std::fs::read(remote.join("big.txt")).unwrap(),
        b"0123456789",
        "앞 4바이트를 이어받아도 최종 파일은 원본과 같다"
    );
    assert!(!remote.join(".big.txt.ndir-part").exists());
    assert!(!remote.join(".big.txt.ndir-part.meta").exists());
}

#[test]
fn upload_restarts_when_the_meta_does_not_match() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("stale_meta");
    std::fs::write(local.path().join("big.txt"), b"0123456789").unwrap();
    let remote = sshd.remote_dir("dest");
    // 앞부분은 맞지만 meta(size)가 다르다 — 이어받지 않고 다시 쓴다.
    std::fs::write(remote.join(".big.txt.ndir-part"), b"0123").unwrap();
    std::fs::write(
        remote.join(".big.txt.ndir-part.meta"),
        br#"{"size":999,"mtime":null}"#,
    )
    .unwrap();

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("big.txt", 10, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert_eq!(
        std::fs::read(remote.join("big.txt")).unwrap(),
        b"0123456789",
        "meta 가 다르면 처음부터 다시 쓴다"
    );
}

#[test]
fn upload_cancel_keeps_the_counts_and_earlier_errors() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("cancel_counts");
    // 첫 파일은 로컬에 없다(실패), 두 번째는 큰 파일(취소 대상).
    std::fs::write(local.path().join("big.bin"), vec![9u8; 8 * 1024 * 1024]).unwrap();
    let remote = sshd.remote_dir("dest");
    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![
            file("missing.txt", 10, None),
            file("big.bin", 8 * 1024 * 1024, None),
        ],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let handle = spawn_upload(auth(&sshd), plan);
    let cancel = handle.cancel.clone();
    let deadline = Instant::now() + WAIT;
    let mut infos = Vec::new();
    let summary = loop {
        match handle.rx.recv_timeout(Duration::from_millis(200)) {
            Ok(TaskMsg::Progress { done, .. }) => {
                if done >= 1 {
                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Ok(TaskMsg::Info(s)) => infos.push(s),
            Ok(TaskMsg::Done { summary }) => break summary,
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if Instant::now() > deadline {
                    panic!("upload did not finish in time");
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("worker ended without Done (infos: {infos:?})")
            }
        }
    };
    assert!(
        summary.contains("cancelled"),
        "마지막 파일을 쓰다 취소해도 cancelled 로 보고한다: {summary}"
    );
    assert!(
        summary.contains("1 failed"),
        "앞 파일의 실패는 남는다: {summary}"
    );
    assert!(
        infos.iter().any(|s| s.contains("missing.txt")),
        "실패 원인도 남는다: {infos:?}"
    );
    assert!(
        !remote.join("big.bin").exists(),
        "취소된 파일은 확정되지 않는다"
    );
}

#[test]
fn upload_restarts_when_the_part_content_differs_from_the_source() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("stale_content");
    std::fs::write(local.path().join("big.txt"), b"0123456789").unwrap();
    let remote = sshd.remote_dir("dest");
    // meta(size·mtime)는 맞지만 part 내용이 다른 원본의 앞부분이다.
    std::fs::write(remote.join(".big.txt.ndir-part"), b"XXXX").unwrap();
    std::fs::write(
        remote.join(".big.txt.ndir-part.meta"),
        br#"{"size":10,"mtime":null}"#,
    )
    .unwrap();

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("big.txt", 10, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert_eq!(
        std::fs::read(remote.join("big.txt")).unwrap(),
        b"0123456789",
        "part 내용이 원본과 다르면 버리고 처음부터 — 섞인 파일이 되면 안 된다"
    );
}

#[test]
fn upload_restarts_for_a_different_source_with_the_same_size_and_mtime() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local_a = TempDir::new("src_a");
    let local_b = TempDir::new("src_b");
    // 크기·mtime 이 같고 앞부분이 다른 두 원본.
    std::fs::write(local_a.path().join("data.bin"), b"AAAAAAAAAA").unwrap();
    std::fs::write(local_b.path().join("data.bin"), b"BBBBBBBBBB").unwrap();
    let remote = sshd.remote_dir("dest");
    // A 를 절반까지 올려 둔 상태(part + meta).
    std::fs::write(remote.join(".data.bin.ndir-part"), b"AAAAA").unwrap();
    std::fs::write(
        remote.join(".data.bin.ndir-part.meta"),
        br#"{"size":10,"mtime":null}"#,
    )
    .unwrap();

    let plan = UploadPlan {
        local_root: local_b.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("data.bin", 10, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert_eq!(
        std::fs::read(remote.join("data.bin")).unwrap(),
        b"BBBBBBBBBB",
        "다른 원본이면 이어받지 않고 처음부터 — A+B 가 섞이면 안 된다"
    );
}

#[test]
fn upload_creates_an_empty_file() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("empty");
    std::fs::write(local.path().join("empty.txt"), b"").unwrap();
    let remote = sshd.remote_dir("dest");

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("empty.txt", 0, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(
        summary.contains("1 uploaded"),
        "요약: {summary} ({infos:?})"
    );
    assert!(remote.join("empty.txt").is_file(), "빈 파일이 만들어졌다");
    assert_eq!(
        std::fs::metadata(remote.join("empty.txt")).unwrap().len(),
        0
    );
    assert!(!remote.join(".empty.txt.ndir-part").exists());
}

#[test]
fn upload_overwrites_an_existing_file_with_an_empty_one() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("empty_over");
    std::fs::write(local.path().join("data.txt"), b"").unwrap();
    let remote = sshd.remote_dir("dest");
    std::fs::write(remote.join("data.txt"), b"old contents").unwrap();

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("data.txt", 0, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(
        summary.contains("1 uploaded"),
        "요약: {summary} ({infos:?})"
    );
    assert_eq!(std::fs::read(remote.join("data.txt")).unwrap(), b"");
}

#[test]
fn upload_cancelled_before_start_is_reported_as_cancelled() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("cancel");
    std::fs::write(local.path().join("a.txt"), b"aaa").unwrap();
    let remote = sshd.remote_dir("dest");

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("a.txt", 3, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    handle.request_cancel();
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("cancelled"), "요약: {summary}");
    assert!(
        summary.contains("0 failed"),
        "취소는 실패로 세지 않는다: {summary}"
    );
    assert!(!remote.join("a.txt").exists(), "아무것도 올라가지 않는다");
}

#[test]
fn upload_summary_reports_unreadable_compare_warnings() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("warn");
    std::fs::write(local.path().join("a.txt"), b"aaa").unwrap();
    let remote = sshd.remote_dir("dest");

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("a.txt", 3, None)],
        dirs: Vec::new(),
        warnings: vec!["local: secret: Permission denied (os error 13)".to_string()],
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert!(
        summary.contains("1 item(s) could not be read or followed"),
        "경고 수를 요약에 알린다: {summary}"
    );
    assert!(
        infos.iter().any(|s| s.contains("secret")),
        "경고 내용이 결과 창에 남는다: {infos:?}"
    );
}

/// 로컬에서 읽지 못한 선택 파일은 결과에 실패로 남는다(조용히 빼면 0 failed 로 보인다).
#[test]
fn upload_reports_missing_local_files_as_failures() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("missing");
    std::fs::write(local.path().join("ok.txt"), b"ok").unwrap();
    let remote = sshd.remote_dir("dest");

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("ok.txt", 2, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: vec!["gone.txt: No such file or directory (os error 2)".to_string()],
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(
        summary.contains("1 uploaded") && summary.contains("1 failed"),
        "누락을 실패로 센다: {summary}"
    );
    assert!(
        infos
            .iter()
            .any(|s| s.contains("gone.txt") && s.contains("No such file")),
        "실패한 이름과 이유가 결과 창에 남는다: {infos:?}"
    );
    assert_eq!(std::fs::read(remote.join("ok.txt")).unwrap(), b"ok");
}

/// 누락 파일이 6개 이상이어도 결과 창(Info)에 전부 실린다(앞 5개만 남기지 않는다).
#[test]
fn upload_reports_every_missing_file_not_just_five() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("manymissing");
    std::fs::write(local.path().join("ok.txt"), b"ok").unwrap();
    let remote = sshd.remote_dir("dest");
    let missing: Vec<String> = (1..=7)
        .map(|i| format!("gone{i}.txt: No such file or directory (os error 2)"))
        .collect();
    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("ok.txt", 2, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing,
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(
        summary.contains("1 uploaded") && summary.contains("7 failed"),
        "누락 건수를 모두 센다: {summary}"
    );
    let joined = infos.join("\n");
    for i in 1..=7 {
        assert!(
            joined.contains(&format!("gone{i}.txt")),
            "누락 {i}번이 결과 창에 있어야 한다: {joined}"
        );
    }
    assert!(joined.contains("Failed (7)"), "실패 머리줄: {joined}");
}

#[test]
fn upload_skips_when_the_conflict_answer_is_skip() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("skip");
    std::fs::write(local.path().join("same.txt"), b"local version").unwrap();
    let remote = sshd.remote_dir("dest");
    std::fs::write(remote.join("same.txt"), b"remote version").unwrap();

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("same.txt", 13, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Skip);
    assert!(summary.contains("0 uploaded"), "요약: {summary}");
    assert!(summary.contains("1 skipped"), "요약: {summary}");
    assert_eq!(
        std::fs::read(remote.join("same.txt")).unwrap(),
        b"remote version",
        "건너뛰면 원격이 그대로다"
    );
}

#[test]
fn compare_reports_local_and_remote_differences() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("cmp");
    std::fs::write(local.path().join("same.txt"), b"same").unwrap();
    std::fs::write(local.path().join("local.txt"), b"only local").unwrap();
    let remote = sshd.remote_dir("dest");
    std::fs::write(remote.join("same.txt"), b"same").unwrap();
    std::fs::write(remote.join("remote.txt"), b"only remote").unwrap();

    // 같은 내용·같은 시각으로 맞춘다(내용만 같고 시각이 크게 다르면 newer 로 본다).
    let local_same = local.path().join("same.txt");
    let remote_same = remote.join("same.txt");
    if let Ok(local_mtime) = std::fs::metadata(&local_same).and_then(|m| m.modified()) {
        let _ = filetime_set(&remote_same, local_mtime);
    }

    let job = spawn_compare(
        auth(&sshd),
        super::transfer::CompareRequest {
            local_root: local.path().to_path_buf(),
            remote_root: remote.to_string_lossy().to_string(),
            names: None,
            opts: Default::default(),
            index_root: super::content::index_root(),
        },
    );
    let result = job
        .rx
        .recv_timeout(WAIT)
        .expect("compare result")
        .expect("compare ok");
    let state = |rel: &str| result.rows.iter().find(|r| r.rel == rel).map(|r| r.state);
    assert_eq!(
        state("local.txt"),
        Some(super::compare::CompareState::LocalOnly)
    );
    assert_eq!(
        state("remote.txt"),
        Some(super::compare::CompareState::RemoteOnly)
    );
    assert_eq!(state("same.txt"), Some(super::compare::CompareState::Same));
    let (files, _dirs) = result.upload_plan(super::compare::UploadScope::Changed);
    let names: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
    assert_eq!(names, vec!["local.txt"]);
}

/// 원격의 읽을 수 없는 하위 폴더는 비교에서 조용히 빠지지 않고 경고로 남는다.
#[cfg(unix)]
#[test]
fn compare_reports_unreadable_remote_folders() {
    use std::os::unix::fs::PermissionsExt;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("cmpwarn");
    std::fs::create_dir_all(local.path().join("secret")).unwrap();
    std::fs::write(local.path().join("secret/file.txt"), b"x").unwrap();
    let remote = sshd.remote_dir("dest");
    std::fs::create_dir_all(remote.join("secret")).unwrap();
    std::fs::write(remote.join("secret/file.txt"), b"x").unwrap();
    std::fs::set_permissions(
        remote.join("secret"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    let unreadable = std::fs::read_dir(remote.join("secret")).is_err();

    let job = spawn_compare(
        auth(&sshd),
        super::transfer::CompareRequest {
            local_root: local.path().to_path_buf(),
            remote_root: remote.to_string_lossy().to_string(),
            names: None,
            opts: Default::default(),
            index_root: super::content::index_root(),
        },
    );
    let result = job
        .rx
        .recv_timeout(WAIT)
        .expect("compare result")
        .expect("compare ok");
    std::fs::set_permissions(
        remote.join("secret"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    if !unreadable {
        // root 권한으로 도는 환경에서는 이 시나리오를 만들 수 없다.
        return;
    }
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.side == super::compare::WalkSide::Remote && w.rel == "secret"),
        "읽지 못한 원격 폴더가 경고에 남는다: {:?}",
        result.warnings
    );
}

/// 선택 항목(`names`) 비교에서 고른 파일을 못 읽으면 서버에만 있는 것처럼 두지 않고 경고한다.
#[cfg(unix)]
#[test]
fn compare_keeps_base_folder_errors_for_a_selected_name() {
    use std::os::unix::fs::PermissionsExt;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("cmpbase");
    std::fs::write(local.path().join("a.txt"), b"aaa").unwrap();
    let remote = sshd.remote_dir("dest");
    // 기준 폴더를 읽지 못하게 막는다(선택한 파일은 a.txt).
    std::fs::set_permissions(local.path(), std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = std::fs::read_dir(local.path()).is_err();

    let job = spawn_compare(
        auth(&sshd),
        super::transfer::CompareRequest {
            local_root: local.path().to_path_buf(),
            remote_root: remote.to_string_lossy().to_string(),
            names: Some(vec!["a.txt".to_string()]),
            opts: Default::default(),
            index_root: super::content::index_root(),
        },
    );
    let result = job
        .rx
        .recv_timeout(WAIT)
        .expect("compare result")
        .expect("compare ok");
    std::fs::set_permissions(local.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    if !unreadable {
        // root 권한으로 도는 환경에서는 이 시나리오를 만들 수 없다.
        return;
    }
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.side == super::compare::WalkSide::Local && w.rel == "a.txt"),
        "읽지 못한 선택 항목이 경고에 남는다: {:?}",
        result.warnings
    );
}

/// 파일 수정 시각을 바꾼다(러스트 표준 라이브러리에는 없어서 명령을 쓴다).
fn filetime_set(path: &Path, _t: std::time::SystemTime) -> std::io::Result<()> {
    let out = std::process::Command::new("touch")
        .arg("-r")
        .arg(path)
        .arg(path)
        .status()?;
    if out.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("touch failed"))
    }
}

#[test]
fn walk_local_and_compare_trees_agree_with_the_upload_plan() {
    let dir = TempDir::new("plan");
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/x.txt"), b"x").unwrap();
    let (entries, warnings) = walk_local(dir.path(), &AtomicBool::new(false));
    assert!(warnings.is_empty(), "읽을 수 있는 트리: {warnings:?}");
    let res = compare_trees(&entries, &[]);
    assert_eq!(res.changed, 2, "sub 와 sub/x.txt");
    let (files, dirs) = res.upload_plan(super::compare::UploadScope::All);
    assert_eq!(files.len(), 1);
    assert!(dirs.contains(&"sub".to_string()));
}

/// 다운로드: 원격 파일을 로컬로 받고, 0바이트 파일도 만든다.
#[test]
fn download_writes_files_including_empty_ones() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::write(sshd.dir.join("a.txt"), b"hello").unwrap();
    std::fs::write(sshd.dir.join("empty.txt"), b"").unwrap();
    let local = TempDir::new("down");
    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["a.txt".to_string(), "empty.txt".to_string()]),
        local.path().to_path_buf(),
        false,
    );
    let (summary, _infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("Download done"), "요약: {summary}");
    assert!(summary.contains("2 downloaded"), "요약: {summary}");
    assert_eq!(std::fs::read(local.path().join("a.txt")).unwrap(), b"hello");
    assert_eq!(
        std::fs::read(local.path().join("empty.txt")).unwrap(),
        b"",
        "0바이트 파일도 만든다"
    );
}

/// 다운로드 충돌 — Skip 이면 로컬 파일을 그대로 두고, Overwrite 면 바꾼다.
#[test]
fn download_conflict_can_skip_or_overwrite() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::write(sshd.dir.join("a.txt"), b"remote").unwrap();
    let local = TempDir::new("downskip");
    std::fs::write(local.path().join("a.txt"), b"keep").unwrap();

    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["a.txt".to_string()]),
        local.path().to_path_buf(),
        false,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Skip);
    assert!(
        summary.contains("0 downloaded") && summary.contains("1 skipped"),
        "{summary}"
    );
    assert_eq!(std::fs::read(local.path().join("a.txt")).unwrap(), b"keep");

    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["a.txt".to_string()]),
        local.path().to_path_buf(),
        false,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 downloaded"), "{summary}");
    assert_eq!(
        std::fs::read(local.path().join("a.txt")).unwrap(),
        b"remote"
    );
    // 백업·part 파일이 남지 않는다.
    let left: Vec<String> = std::fs::read_dir(local.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".ndir-"))
        .collect();
    assert!(left.is_empty(), "임시 파일이 남으면 안 된다: {left:?}");
}

/// 원격에서 찾지 못한 이름은 실패로 보고한다(조용히 빠지지 않는다).
#[test]
fn download_reports_missing_remote_names() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("downmiss");
    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["nope.txt".to_string()]),
        local.path().to_path_buf(),
        false,
    );
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 failed"), "요약: {summary}");
    assert!(
        infos.iter().any(|s| s.contains("nope.txt")),
        "실패한 이름이 결과 창에 남는다: {infos:?}"
    );
}

/// 이동(move_source) — 올리기에 성공한 파일만 원본을 지운다.
/// 충돌에서 건너뛴 파일은 로컬에 그대로 남고, 옮긴 뒤 빈 원본 폴더도 정리된다.
#[test]
fn move_upload_deletes_only_the_sources_it_uploaded() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("moveup");
    std::fs::create_dir_all(local.path().join("dir")).unwrap();
    std::fs::write(local.path().join("dir/a.txt"), b"new").unwrap();
    std::fs::write(local.path().join("skip.txt"), b"local copy").unwrap();
    let remote = sshd.remote_dir("moveup");
    std::fs::write(remote.join("skip.txt"), b"remote old").unwrap();

    let plan = UploadPlan {
        move_source: true,
        move_top: vec![
            (local.path().join("dir"), "dir".to_string()),
            (local.path().join("skip.txt"), "skip.txt".to_string()),
        ],
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("dir/a.txt", 3, None), file("skip.txt", 10, None)],
        dirs: vec!["dir".to_string()],
        warnings: Vec::new(),
        missing: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Skip);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert!(summary.contains("1 skipped"), "요약: {summary}");
    assert_eq!(
        std::fs::read(remote.join("dir/a.txt")).unwrap(),
        b"new",
        "올라간 파일"
    );
    assert!(
        !local.path().join("dir/a.txt").exists(),
        "올라간 원본은 지워진다"
    );
    assert!(
        !local.path().join("dir").exists(),
        "옮긴 뒤 빈 원본 폴더는 정리된다"
    );
    assert!(
        local.path().join("skip.txt").exists(),
        "건너뛴 파일의 원본은 남는다"
    );
    assert_eq!(
        std::fs::read(remote.join("skip.txt")).unwrap(),
        b"remote old",
        "건너뛴 파일은 원격도 그대로"
    );
}

/// 이동 다운로드 — 내려받기에 성공한 원격 파일만 지운다.
#[test]
fn move_download_deletes_only_the_remote_sources_it_downloaded() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::write(sshd.dir.join("taken.txt"), b"take me").unwrap();
    std::fs::write(sshd.dir.join("kept.txt"), b"remote new").unwrap();
    let local = TempDir::new("movedown");
    std::fs::write(local.path().join("kept.txt"), b"local old").unwrap();

    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["taken.txt".to_string()]),
        local.path().to_path_buf(),
        true,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Skip);
    assert!(summary.contains("1 downloaded"), "요약: {summary}");
    assert_eq!(
        std::fs::read(local.path().join("taken.txt")).unwrap(),
        b"take me"
    );
    assert!(
        !sshd.dir.join("taken.txt").exists(),
        "내려받은 원격 원본은 지워진다"
    );
    assert!(
        sshd.dir.join("kept.txt").exists(),
        "고르지 않은 원격 파일은 그대로"
    );

    // 충돌에서 건너뛰면 원격 원본도 남는다.
    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["kept.txt".to_string()]),
        local.path().to_path_buf(),
        true,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Skip);
    assert!(summary.contains("1 skipped"), "요약: {summary}");
    assert!(
        sshd.dir.join("kept.txt").exists(),
        "건너뛴 원격 원본은 남는다"
    );
    assert_eq!(
        std::fs::read(local.path().join("kept.txt")).unwrap(),
        b"local old",
        "로컬 파일도 그대로"
    );
}

/// 이동에서 목적지가 원본과 같은 파일이면(같은 장비에서 양쪽에 같은 폴더를 연 경우)
/// 원본을 지우지 않는다 — 마지막 사본이 사라지지 않는다.
#[test]
fn move_upload_keeps_a_source_that_is_the_destination() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::write(sshd.dir.join("same.txt"), b"same content").unwrap();
    let plan = UploadPlan {
        move_source: true,
        move_top: vec![(sshd.dir.join("same.txt"), "same.txt".to_string())],
        local_root: sshd.dir.clone(),
        remote_root: sshd.dir.to_string_lossy().to_string(),
        files: vec![file("same.txt", 12, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert!(summary.contains("1 source(s) kept"), "요약: {summary}");
    assert_eq!(
        std::fs::read(sshd.dir.join("same.txt")).unwrap(),
        b"same content",
        "목적지가 같은 파일이면 원본을 지우지 않는다"
    );
}

/// 원격→로컬 이동에서도 로컬 목적지가 원격 원본과 같은 파일이면 원격 원본을 지우지 않는다.
#[test]
fn move_download_keeps_a_source_that_is_the_destination() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::write(sshd.dir.join("same.txt"), b"keep me").unwrap();
    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["same.txt".to_string()]),
        sshd.dir.clone(),
        true,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 downloaded"), "요약: {summary}");
    assert!(summary.contains("1 source(s) kept"), "요약: {summary}");
    assert_eq!(
        std::fs::read(sshd.dir.join("same.txt")).unwrap(),
        b"keep me",
        "같은 파일이면 원격 원본을 지우지 않는다"
    );
}

/// 목적지 폴더를 만들지 못하면(여기서는 목적지 자리에 파일이 있음) 빈 원본 폴더도 남긴다.
#[test]
fn move_upload_keeps_the_source_folder_when_the_destination_cannot_be_created() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("movefailup");
    std::fs::create_dir_all(local.path().join("empty")).unwrap();
    let blocker = sshd.dir.join("blocker");
    std::fs::write(&blocker, b"file").unwrap();
    let plan = UploadPlan {
        move_source: true,
        move_top: vec![(local.path().join("empty"), "empty".to_string())],
        local_root: local.path().to_path_buf(),
        remote_root: blocker.to_string_lossy().to_string(),
        files: Vec::new(),
        dirs: vec!["empty".to_string()],
        warnings: Vec::new(),
        missing: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("0 uploaded"), "요약: {summary}");
    assert!(
        local.path().join("empty").is_dir(),
        "목적지에 만들지 못한 폴더는 원본을 남긴다"
    );
}

/// 로컬 목적지 폴더를 만들지 못하면 빈 원격 폴더도 남긴다.
#[test]
fn move_download_keeps_the_remote_folder_when_the_local_destination_cannot_be_created() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::create_dir_all(sshd.dir.join("pack/sub")).unwrap();
    let local = TempDir::new("movefaildown");
    let blocker = local.path().join("blocker");
    std::fs::write(&blocker, b"file").unwrap();
    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["pack".to_string()]),
        blocker.clone(),
        true,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("0 downloaded"), "요약: {summary}");
    assert!(
        sshd.dir.join("pack/sub").is_dir(),
        "로컬에 만들지 못한 폴더는 원격 원본을 남긴다"
    );
}

/// 취소하면(충돌에서 취소) 아직 옮기지 못한 빈 폴더도 지우지 않는다 — 올리기.
#[test]
fn move_upload_cancel_keeps_the_source_folders() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("movecancelup");
    std::fs::create_dir_all(local.path().join("pack/sub")).unwrap();
    std::fs::write(local.path().join("pack/a.txt"), b"local new").unwrap();
    let remote = sshd.remote_dir("movecancelup");
    std::fs::create_dir_all(remote.join("pack")).unwrap();
    std::fs::write(remote.join("pack/a.txt"), b"remote old").unwrap();
    let mut handle = spawn_upload_selection(
        auth(&sshd),
        local.path().to_path_buf(),
        Some(vec!["pack".to_string()]),
        remote.to_string_lossy().to_string(),
        true,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Cancel);
    assert!(summary.contains("cancelled"), "요약: {summary}");
    assert!(
        local.path().join("pack/sub").is_dir(),
        "취소하면 빈 원본 폴더를 남긴다"
    );
    assert!(
        local.path().join("pack/a.txt").is_file(),
        "원본 파일도 남는다"
    );
}

/// 취소하면(충돌에서 취소) 아직 옮기지 못한 빈 폴더도 지우지 않는다 — 내려받기.
#[test]
fn move_download_cancel_keeps_the_remote_folders() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::create_dir_all(sshd.dir.join("pack/sub")).unwrap();
    std::fs::write(sshd.dir.join("pack/a.txt"), b"remote new").unwrap();
    let local = TempDir::new("movecanceldown");
    std::fs::create_dir_all(local.path().join("pack")).unwrap();
    std::fs::write(local.path().join("pack/a.txt"), b"local old").unwrap();
    let mut handle = spawn_download(
        auth(&sshd),
        sshd.dir.to_string_lossy().to_string(),
        Some(vec!["pack".to_string()]),
        local.path().to_path_buf(),
        true,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Cancel);
    assert!(summary.contains("cancelled"), "요약: {summary}");
    assert!(
        sshd.dir.join("pack/sub").is_dir(),
        "취소하면 빈 원격 폴더를 남긴다"
    );
    assert!(
        sshd.dir.join("pack/a.txt").is_file(),
        "원격 원본 파일도 남는다"
    );
}

/// 경로 별칭(디렉터리 심볼릭 링크)으로 같은 파일을 가리키는 경우에도 원본을 지우지 않는다.
#[cfg(unix)]
#[test]
fn move_upload_keeps_a_source_through_a_symlink_alias() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let real = sshd.remote_dir("real");
    std::fs::write(real.join("alias.txt"), b"alias content").unwrap();
    let alias = sshd.dir.join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let plan = UploadPlan {
        move_source: true,
        move_top: vec![(alias.join("alias.txt"), "alias.txt".to_string())],
        local_root: alias.clone(),
        remote_root: real.to_string_lossy().to_string(),
        files: vec![file("alias.txt", 13, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        overwrite_existing: false,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "요약: {summary}");
    assert!(summary.contains("1 source(s) kept"), "요약: {summary}");
    assert_eq!(
        std::fs::read(real.join("alias.txt")).unwrap(),
        b"alias content",
        "별칭으로 가리킨 같은 파일은 지우지 않는다"
    );
}

/// 심볼릭 링크 별칭으로 가리킨 원격 파일을 실제 로컬 폴더로 이동해도 원본을 지우지 않는다.
#[cfg(unix)]
#[test]
fn move_download_keeps_a_source_through_a_symlink_alias() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let real = sshd.remote_dir("dreal");
    std::fs::write(real.join("alias.txt"), b"alias content").unwrap();
    let alias = sshd.dir.join("dalias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let mut handle = spawn_download(
        auth(&sshd),
        alias.to_string_lossy().to_string(),
        Some(vec!["alias.txt".to_string()]),
        real.clone(),
        true,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 downloaded"), "요약: {summary}");
    assert!(summary.contains("1 source(s) kept"), "요약: {summary}");
    assert_eq!(
        std::fs::read(real.join("alias.txt")).unwrap(),
        b"alias content",
        "별칭으로 가리킨 같은 파일은 지우지 않는다"
    );
}

/// 덮어써도 원격 파일의 권한과 링크가 그대로 남는다.
#[test]
#[cfg(unix)]
fn upload_over_a_file_keeps_its_permissions_and_links() {
    use std::os::unix::fs::PermissionsExt;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("mode");
    let remote = sshd.remote_dir("dest");
    let real = sshd.remote_dir("real");
    let set = |p: &Path, mode: u32| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    for name in ["run.sh", "sec", "ro", "conf", "dead", "empty"] {
        std::fs::write(local.path().join(name), b"new").unwrap();
    }
    std::fs::write(local.path().join("empty"), b"").unwrap();
    for (name, m) in [
        ("run.sh", 0o755),
        ("sec", 0o600),
        ("ro", 0o400),
        ("empty", 0o640),
    ] {
        std::fs::write(remote.join(name), b"old").unwrap();
        set(&remote.join(name), m);
    }
    std::fs::write(real.join("tgt"), b"old").unwrap();
    set(&real.join("tgt"), 0o640);
    std::os::unix::fs::symlink("../real/tgt", remote.join("conf")).unwrap();
    std::os::unix::fs::symlink("nowhere", remote.join("dead")).unwrap();

    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: ["run.sh", "sec", "ro", "conf", "dead"]
            .iter()
            .map(|n| file(n, 3, None))
            .chain([file("empty", 0, None)])
            .collect(),
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: true,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("5 uploaded"), "{summary} {infos:?}");
    for (name, m) in [("run.sh", 0o755), ("sec", 0o600), ("ro", 0o400)] {
        assert_eq!(std::fs::read(remote.join(name)).unwrap(), b"new", "{name}");
        assert_eq!(mode(&remote.join(name)), m, "{name}");
    }
    assert_eq!(mode(&remote.join("empty")), 0o640);
    assert!(crate::fsutil::is_symlink(&remote.join("conf")), "링크 유지");
    assert_eq!(std::fs::read(real.join("tgt")).unwrap(), b"new");
    assert_eq!(mode(&real.join("tgt")), 0o640);
    assert!(
        crate::fsutil::is_symlink(&remote.join("dead")),
        "깨진 링크를 파일로 바꾸지 않는다"
    );
    assert!(infos.iter().any(|i| i.contains("dead")), "{infos:?}");
    let left: Vec<_> = [&remote, &real]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).unwrap().flatten())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".ndir-"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// 덮어쓸 원격 파일 `sec` 하나를 올리는 계획.
#[cfg(unix)]
fn overwrite_plan(local: &Path, remote: &Path, size: u64) -> UploadPlan {
    UploadPlan {
        local_root: local.to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![file("sec", size, None)],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: true,
    }
}

/// 서버가 권한 변경을 거부해도 비공개 파일의 내용이 다른 사용자에게 열린 파일로 남지 않는다.
#[test]
#[cfg(unix)]
fn upload_stays_private_when_the_server_denies_chmod() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let set = |p: &Path, mode: u32| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    // (서버 옵션, 기존 권한, 올라가는지). 664·400 은 그대로 만들 수 없어 멈춘다.
    for (options, old_mode, works) in [
        ("-u 022 -P setstat,fsetstat", 0o600, true),
        ("-u 022 -P setstat,fsetstat", 0o644, true),
        ("-u 022 -P setstat,fsetstat", 0o755, true),
        ("-u 022 -P setstat,fsetstat", 0o664, false),
        ("-u 022 -P setstat,fsetstat", 0o400, false),
    ] {
        let Some(sshd) = TestSshd::start_with(options) else {
            return;
        };
        let local = TempDir::new("denied");
        let remote = sshd.remote_dir("dest");
        std::fs::write(local.path().join("sec"), b"new").unwrap();
        std::fs::write(remote.join("sec"), b"old").unwrap();
        set(&remote.join("sec"), old_mode);
        // 예전에 남은, 모두에게 열린 빈 part 도 그대로 쓰지 않는다.
        let part = remote.join(crate::ssh::sftp::part_name("sec"));
        std::fs::write(&part, b"").unwrap();
        set(&part, 0o666);

        let mut handle = spawn_upload(auth(&sshd), overwrite_plan(local.path(), &remote, 3));
        let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
        let expected: &[u8] = if works { b"new" } else { b"old" };
        let now = std::fs::read(remote.join("sec")).unwrap();
        assert_eq!(now, expected, "{old_mode:o} {summary} {infos:?}");
        assert_eq!(mode(&remote.join("sec")), old_mode, "{infos:?}");
        let left = std::fs::read_dir(&remote).unwrap().count();
        assert_eq!(left, 1, "{old_mode:o}: 임시 파일이 남았다");
    }
}

/// 이미 넓게 열린 part 를 이어 써야 하는데 권한을 못 바꾸면, 쓰지 않고 그 part 를 지운다.
#[test]
#[cfg(unix)]
fn upload_removes_an_open_part_it_cannot_make_private() {
    use std::os::unix::fs::PermissionsExt;
    let Some(sshd) = TestSshd::start_with("-u 022 -P setstat,fsetstat") else {
        return;
    };
    let local = TempDir::new("openpart");
    let remote = sshd.remote_dir("dest");
    std::fs::write(local.path().join("sec"), b"newer").unwrap();
    std::fs::write(remote.join("sec"), b"old").unwrap();
    let set = |p: &Path, mode: u32| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    set(&remote.join("sec"), 0o600);
    let part = remote.join(crate::ssh::sftp::part_name("sec"));
    std::fs::write(&part, b"new").unwrap();
    set(&part, 0o644);
    let meta = remote.join(crate::ssh::sftp::part_meta_name("sec"));
    std::fs::write(&meta, br#"{"size":5,"mtime":null}"#).unwrap();

    let mut handle = spawn_upload(auth(&sshd), overwrite_plan(local.path(), &remote, 5));
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 failed"), "{summary}");
    assert!(
        infos
            .iter()
            .any(|i| i.contains("cannot keep the file permissions")),
        "{infos:?}"
    );
    assert_eq!(std::fs::read(remote.join("sec")).unwrap(), b"old");
    assert!(!part.exists() && !meta.exists(), "열린 part 가 남았다");
}

/// 원격 이름을 로컬에서 쓸 수 없어도(Windows 의 `?`) 다른 이름의 로컬 파일을 그 이름으로 올린다.
#[test]
fn upload_can_take_the_content_from_a_differently_named_file() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("othername");
    let remote = sshd.remote_dir("dest");
    std::fs::write(local.path().join("report_2026.txt"), b"new").unwrap();
    std::fs::write(remote.join("report?:*2026.txt"), b"old").unwrap();
    let mut upload = file("report?:*2026.txt", 3, None);
    upload.local = Some(local.path().join("report_2026.txt"));
    let plan = UploadPlan {
        local_root: local.path().to_path_buf(),
        remote_root: remote.to_string_lossy().to_string(),
        files: vec![upload],
        dirs: Vec::new(),
        warnings: Vec::new(),
        missing: Vec::new(),
        move_source: false,
        move_top: Vec::new(),
        overwrite_existing: true,
    };
    let mut handle = spawn_upload(auth(&sshd), plan);
    let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 uploaded"), "{summary} {infos:?}");
    let now = std::fs::read(remote.join("report?:*2026.txt")).unwrap();
    assert_eq!(now, b"new");
    assert_eq!(std::fs::read_dir(&remote).unwrap().count(), 1);
}

/// 비공개 파일을 덮어쓰다 취소하면 남는 part 도 본인만 읽을 수 있고 기존 파일은 그대로다.
#[test]
#[cfg(unix)]
fn cancelled_upload_over_a_private_file_leaves_a_private_part() {
    use std::os::unix::fs::PermissionsExt;
    const SIZE: usize = 32 * 1024 * 1024;
    let Some(sshd) = TestSshd::start_with("-u 022") else {
        return;
    };
    let local = TempDir::new("cancelmode");
    let remote = sshd.remote_dir("dest");
    std::fs::write(local.path().join("sec"), vec![7u8; SIZE]).unwrap();
    std::fs::write(remote.join("sec"), b"old").unwrap();
    let private = std::fs::Permissions::from_mode(0o600);
    std::fs::set_permissions(remote.join("sec"), private).unwrap();

    let plan = overwrite_plan(local.path(), &remote, SIZE as u64);
    let handle = spawn_upload(auth(&sshd), plan);
    let part = remote.join(crate::ssh::sftp::part_name("sec"));
    let deadline = Instant::now() + WAIT;
    // 내용이 part 에 쓰이기 시작한 뒤에 취소한다.
    while std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0) == 0 {
        assert!(Instant::now() < deadline, "part 가 생기지 않았다");
        std::thread::sleep(Duration::from_millis(1));
    }
    handle
        .cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let summary = loop {
        match handle.rx.recv_timeout(WAIT).expect("작업이 끝나지 않았다") {
            TaskMsg::Done { summary } => break summary,
            _ => continue,
        }
    };
    assert!(summary.contains("cancelled"), "{summary}");
    assert_eq!(std::fs::read(remote.join("sec")).unwrap(), b"old");
    let mode = std::fs::metadata(&part).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// 폴더 안의 이름 목록(정렬).
#[cfg(unix)]
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// 같은 이름의 폴더가 있으면 받지도 올리지도 않고 알린다. 폴더를 숨김 이름으로 바꾸지 않는다.
#[test]
#[cfg(unix)]
fn a_file_does_not_push_away_a_folder_with_the_same_name() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("folderway");
    let remote = sshd.remote_dir("dest");
    for download in [true, false] {
        let (from, to) = if download {
            (remote.as_path(), local.path())
        } else {
            (local.path(), remote.as_path())
        };
        for dir in [from, to] {
            let _ = std::fs::remove_dir_all(dir);
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(from.join("real.txt"), b"file").unwrap();
        std::fs::create_dir(to.join("real.txt")).unwrap();
        std::fs::write(to.join("real.txt/keep"), b"keep").unwrap();
        let names = Some(vec!["real.txt".to_string()]);
        let remote_root = remote.to_string_lossy().to_string();
        let local_root = local.path().to_path_buf();
        // 이동이어도 원본을 지우지 않는다.
        let mut handle = if download {
            spawn_download(auth(&sshd), remote_root, names, local_root, true)
        } else {
            spawn_upload_selection(auth(&sshd), local_root, names, remote_root, true)
        };
        let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
        assert!(summary.contains("1 failed"), "{summary}");
        assert!(infos[0].contains("a folder with that name"), "{infos:?}");
        assert_eq!(names_in(to), ["real.txt"], "download={download}");
        assert_eq!(std::fs::read(to.join("real.txt/keep")).unwrap(), b"keep");
        assert_eq!(std::fs::read(from.join("real.txt")).unwrap(), b"file");
    }
}

/// 링크가 든 폴더를 받거나 올리면 파일 링크는 내용이 가고, 따라가지 않은 링크는 결과에 적힌다.
#[test]
#[cfg(unix)]
fn links_are_copied_as_files_or_reported() {
    use std::os::unix::fs::symlink;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("links");
    let remote = sshd.remote_dir("dest");
    let outside = sshd.remote_dir("outside");
    std::fs::create_dir(outside.join("empty")).unwrap();
    let content = b"longer than the link text itself, so the sizes differ".to_vec();
    std::fs::write(outside.join("real"), &content).unwrap();
    for download in [true, false] {
        for by_name in [true, false] {
            let what = format!("download={download} by_name={by_name}");
            let (from, to) = if download {
                (remote.as_path(), local.path())
            } else {
                (local.path(), remote.as_path())
            };
            for dir in [from, to] {
                let _ = std::fs::remove_dir_all(dir);
                std::fs::create_dir_all(dir).unwrap();
            }
            std::fs::create_dir(from.join("d")).unwrap();
            for dir in [from.to_path_buf(), from.join("d")] {
                symlink(outside.join("real"), dir.join("file")).unwrap();
                symlink(&outside, dir.join("folder")).unwrap();
                symlink("nowhere", dir.join("dead")).unwrap();
                symlink("/dev/zero", dir.join("special")).unwrap();
            }
            let all = ["d", "dead", "file", "folder", "special"];
            let names = by_name.then(|| all.map(String::from).to_vec());
            let remote_root = remote.to_string_lossy().to_string();
            let local_root = local.path().to_path_buf();
            let mut handle = if download {
                spawn_download(auth(&sshd), remote_root, names, local_root, false)
            } else {
                spawn_upload_selection(auth(&sshd), local_root, names, remote_root, false)
            };
            let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
            assert!(summary.contains("done: 2 "), "{what}: {summary} {infos:?}");
            assert!(summary.contains("0 failed, 6 item(s)"), "{what}: {summary}");
            for (rel, why) in [("folder", "not followed"), ("dead", "broken link")] {
                for rel in [rel.to_string(), format!("d/{rel}")] {
                    let found = infos[0]
                        .lines()
                        .any(|l| l.contains(&format!(" {rel}:")) && l.contains(why));
                    assert!(found, "{what} {rel}: {infos:?}");
                }
            }
            assert_eq!(names_in(to), ["d", "file"], "{what}");
            assert_eq!(names_in(&to.join("d")), ["file"], "{what}");
            for file in [to.join("file"), to.join("d/file")] {
                assert_eq!(std::fs::read(file).unwrap(), content, "{what}");
            }
        }
    }
}

/// 이동에서 파일 링크는 링크만 지우고, 폴더 링크는 그 너머의 빈 폴더까지 그대로 둔다.
#[test]
#[cfg(unix)]
fn moving_links_keeps_what_they_point_to() {
    use std::os::unix::fs::symlink;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("movelinks");
    let remote = sshd.remote_dir("dest");
    let outside = sshd.remote_dir("outside");
    std::fs::create_dir(outside.join("empty")).unwrap();
    std::fs::write(outside.join("real"), b"content").unwrap();
    for download in [true, false] {
        let (from, to) = if download {
            (remote.as_path(), local.path())
        } else {
            (local.path(), remote.as_path())
        };
        for dir in [from, to] {
            let _ = std::fs::remove_dir_all(dir);
            std::fs::create_dir_all(dir).unwrap();
        }
        symlink(outside.join("real"), from.join("file")).unwrap();
        symlink(&outside, from.join("folder")).unwrap();
        // 목적지에 같은 폴더가 이미 있으면 정리 단계가 원본 쪽 빈 폴더를 지우려 한다.
        std::fs::create_dir_all(to.join("folder/empty")).unwrap();
        let names = Some(vec!["file".to_string(), "folder".to_string()]);
        let remote_root = remote.to_string_lossy().to_string();
        let local_root = local.path().to_path_buf();
        let mut handle = if download {
            spawn_download(auth(&sshd), remote_root, names, local_root, true)
        } else {
            spawn_upload_selection(auth(&sshd), local_root, names, remote_root, true)
        };
        let (summary, infos) = wait_done(&mut handle, ConflictChoice::Overwrite);
        assert!(summary.contains("done: 1 "), "{summary} {infos:?}");
        assert_eq!(std::fs::read(to.join("file")).unwrap(), b"content");
        assert_eq!(names_in(from), ["folder"], "download={download}");
        assert_eq!(names_in(&outside), ["empty", "real"], "download={download}");
    }
}

/// 열 수 없는 원격 파일은 실패로 알리고 임시 파일을 남기지 않는다.
#[test]
#[cfg(unix)]
fn a_download_that_cannot_start_leaves_nothing_behind() {
    use std::os::unix::fs::PermissionsExt;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = TempDir::new("noopen");
    let remote = sshd.remote_dir("dest");
    std::fs::write(remote.join("sec"), b"secret").unwrap();
    let locked = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(remote.join("sec"), locked).unwrap();
    if std::fs::read(remote.join("sec")).is_ok() {
        return; // root 는 막을 수 없다.
    }
    let mut handle = spawn_download(
        auth(&sshd),
        remote.to_string_lossy().to_string(),
        None,
        local.path().to_path_buf(),
        false,
    );
    let (summary, _) = wait_done(&mut handle, ConflictChoice::Overwrite);
    assert!(summary.contains("1 failed"), "{summary}");
    assert!(names_in(local.path()).is_empty());
}

/// 폴더 하나를 통째로 옮기라고 받아도 그 폴더가 링크면 시작하지 않는다(화면 검사를 지나친 경우).
#[cfg(unix)]
#[test]
fn a_linked_root_folder_is_refused_in_both_directions() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let base = TempDir::new("linkroot");
    let real = base.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("a.txt"), b"keep").unwrap();
    let link = base.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let to_remote = sshd.remote_dir("up");
    let to_local = base.path().join("down");
    let mut up = spawn_upload_selection(
        auth(&sshd),
        link.clone(),
        None,
        to_remote.to_string_lossy().to_string(),
        true,
    );
    let mut down = spawn_download(
        auth(&sshd),
        link.to_string_lossy().to_string(),
        None,
        to_local.clone(),
        true,
    );
    for handle in [&mut up, &mut down] {
        let (summary, _) = wait_done(handle, ConflictChoice::Overwrite);
        assert!(summary.contains("not followed"), "{summary}");
    }
    assert!(real.join("a.txt").is_file());
    assert!(!to_remote.join("a.txt").exists() && !to_local.join("a.txt").exists());
}
