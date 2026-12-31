//! sshd 통합 테스트 — 연결/인증/호스트키/SFTP 조작을 실제 서버로 확인한다.
#![cfg(test)]

use super::test_sshd::TestSshd;
use super::{connect, sftp};
use crate::remote_ui::ProbeOutcome;
use crate::servers::{AuthKind, ServerDef};

fn probe(def: &ServerDef) -> ProbeOutcome {
    super::probe::probe_server(
        def,
        &connect::Credentials::default(),
        connect::DEFAULT_TIMEOUT_MS,
    )
}

#[test]
fn probe_reports_an_unknown_host_key_before_authenticating() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let def = sshd.server_def();
    let out = probe(&def);
    assert!(!out.ok, "처음 보는 호스트키는 바로 붙지 않는다");
    assert!(
        out.trust_needed,
        "사용자 신뢰 확인이 필요하다: {}",
        out.message
    );
    let fp = out.fingerprint.expect("확인할 지문을 돌려준다");
    assert!(fp.starts_with("SHA256:"), "지문 형식: {fp}");
    assert!(
        out.message.contains("unknown host key"),
        "이유가 미지의 호스트키여야 한다: {}",
        out.message
    );
    // 잘못된 키여도 호스트키 거부가 먼저다 — 인증 시도를 하지 않는다.
    let mut wrong = def.clone();
    wrong.key_file = Some(sshd.wrong_key.to_string_lossy().to_string());
    let out = probe(&wrong);
    assert!(out.trust_needed, "인증 전에 멈춘다: {}", out.message);
}

#[test]
fn probe_connects_with_key_auth_after_the_host_key_is_trusted() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let mut def = sshd.server_def();
    let first = probe(&def);
    assert!(first.trust_needed, "{}", first.message);
    def.host_key = first.fingerprint.clone();
    let out = probe(&def);
    assert!(out.ok, "신뢰한 지문으로 붙어야 한다: {}", out.message);
    assert!(out.message.contains("home"), "결과 문장: {}", out.message);
    assert_eq!(out.fingerprint, def.host_key, "지문이 그대로다");
}

#[test]
fn probe_rejects_a_changed_host_key() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let mut def = sshd.server_def();
    def.host_key = Some("SHA256:this-is-not-the-server-key".to_string());
    let out = probe(&def);
    assert!(!out.ok, "지문이 다르면 거부해야 한다");
    assert!(
        out.message.contains("host key changed"),
        "이유가 지문 불일치여야 한다: {}",
        out.message
    );
}

#[test]
fn probe_fails_with_a_key_the_server_does_not_know() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let mut def = sshd.trusted_def();
    def.key_file = Some(sshd.wrong_key.to_string_lossy().to_string());
    let out = probe(&def);
    assert!(!out.ok, "등록되지 않은 키는 거부된다");
    assert!(
        out.message.contains("authentication failed"),
        "이유: {}",
        out.message
    );
}

#[test]
fn probe_fails_when_password_auth_has_no_password() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let mut def = sshd.trusted_def();
    def.auth = AuthKind::Password;
    let out = probe(&def);
    assert!(!out.ok);
    assert!(
        out.message.contains("password required"),
        "이유: {}",
        out.message
    );
}

/// sshd 연결을 열고 SFTP 세션을 돌려준다(테스트 공용).
fn connect_sftp(sshd: &TestSshd) -> (connect::Connection, russh_sftp::client::SftpSession) {
    let target = connect::Target::from_def(&sshd.trusted_def(), sshd.port);
    let conn = connect::Connection::open(
        &target,
        &connect::Credentials::default(),
        connect::DEFAULT_TIMEOUT_MS,
    )
    .expect("연결");
    let session = conn.open_sftp().expect("SFTP 채널");
    (conn, session)
}

#[test]
fn sftp_lists_creates_renames_and_deletes() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::write(sshd.dir.join("hello.txt"), b"hello").unwrap();
    let (conn, sftp) = connect_sftp(&sshd);

    let root = sshd.dir.to_string_lossy().to_string();
    let entries = conn.block_on(sftp::list_dir(&sftp, &root, false)).unwrap();
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert!(names.contains(&"hello.txt"), "목록: {names:?}");

    // mkdir -p → rename → remove
    let new_dir = format!("{root}/made/deep");
    conn.block_on(sftp::mkdir_all(&sftp, &new_dir)).unwrap();
    assert!(sshd.dir.join("made/deep").is_dir(), "폴더가 만들어졌다");
    let renamed = format!("{root}/made/deep2");
    conn.block_on(sftp::rename(&sftp, &new_dir, &renamed))
        .unwrap();
    assert!(sshd.dir.join("made/deep2").is_dir(), "이름이 바뀌었다");
    conn.block_on(sftp::remove_dir(&sftp, &renamed)).unwrap();
    assert!(!sshd.dir.join("made/deep2").exists(), "빈 폴더가 지워졌다");

    // 메타데이터: 크기와 종류
    let meta = conn
        .block_on(sftp::metadata(&sftp, &format!("{root}/hello.txt")))
        .unwrap()
        .expect("파일 메타데이터");
    assert!(!meta.is_dir);
    assert_eq!(meta.size, 5);
    let none = conn
        .block_on(sftp::metadata(&sftp, &format!("{root}/nope.txt")))
        .unwrap();
    assert!(none.is_none(), "없는 경로는 None");

    conn.close();
}

#[test]
fn remote_helpers_join_and_normalize() {
    assert_eq!(super::normalize_remote("/a//b/"), "/a/b");
    assert_eq!(
        super::remote_join("/home/kyle", "x.txt"),
        "/home/kyle/x.txt"
    );
    assert_eq!(super::remote_parent("/home/kyle"), "/home");
}

/// 원격에서 고른 이름만 수집한다 — 고른 파일 옆의 다른 폴더는 읽지 않는다.
#[test]
fn walk_remote_names_collects_only_the_selected_items() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    std::fs::create_dir_all(sshd.dir.join("sub/deep")).unwrap();
    std::fs::create_dir_all(sshd.dir.join("other")).unwrap();
    std::fs::write(sshd.dir.join("a.txt"), b"aaa").unwrap();
    std::fs::write(sshd.dir.join("sub/inner.txt"), b"ii").unwrap();
    std::fs::write(sshd.dir.join("sub/deep/d.txt"), b"dd").unwrap();
    std::fs::write(sshd.dir.join("other/o.txt"), b"oo").unwrap();
    let (conn, session) = connect_sftp(&sshd);
    let root = sshd.dir.to_string_lossy().to_string();
    let cancel = std::sync::atomic::AtomicBool::new(false);

    // 파일 하나 — 그 파일만.
    let (entries, warnings, missing) = conn
        .block_on(super::compare::walk_remote_names(
            &session,
            &root,
            &["a.txt".to_string()],
            &super::compare::CompareOptions::default(),
            &cancel,
            &mut |_: u64| {},
        ))
        .unwrap();
    let rels: Vec<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
    assert_eq!(rels, vec!["a.txt"]);
    assert_eq!(entries[0].size, 3);
    assert!(warnings.is_empty() && missing.is_empty());

    // 폴더 하나 — 그 폴더 안만(other 는 읽지 않는다).
    let (entries, _, _) = conn
        .block_on(super::compare::walk_remote_names(
            &session,
            &root,
            &["sub".to_string()],
            &super::compare::CompareOptions::default(),
            &cancel,
            &mut |_: u64| {},
        ))
        .unwrap();
    let mut rels: Vec<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
    rels.sort();
    assert_eq!(
        rels,
        vec!["sub", "sub/deep", "sub/deep/d.txt", "sub/inner.txt"],
        "선택한 폴더 안만 훑는다"
    );

    // 없는 이름은 누락으로 보고한다.
    let (_, _, missing) = conn
        .block_on(super::compare::walk_remote_names(
            &session,
            &root,
            &["gone.txt".to_string()],
            &super::compare::CompareOptions::default(),
            &cancel,
            &mut |_: u64| {},
        ))
        .unwrap();
    assert_eq!(missing.len(), 1);
    assert!(missing[0].starts_with("gone.txt:"), "누락: {missing:?}");

    conn.close();
}

/// 이름 끝에 공백이 있는 폴더를 지워도 공백 없는 폴더는 그대로다.
#[test]
fn deleting_a_folder_with_a_trailing_space_leaves_its_neighbour() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let plain = sshd.remote_dir("foo");
    let spaced = sshd.remote_dir("foo ");
    std::fs::write(plain.join("x"), b"keep").unwrap();
    std::fs::write(spaced.join("x"), b"delete").unwrap();
    let (conn, sftp) = connect_sftp(&sshd);
    conn.block_on(super::session::delete_tree(
        &sftp,
        &spaced.to_string_lossy(),
    ))
    .expect("삭제");
    assert_eq!(std::fs::read(plain.join("x")).unwrap(), b"keep");
    assert!(!spaced.exists(), "고른 폴더만 지운다");
    conn.close();
}

/// 사용자의 이름 변경은 이미 있는 파일·폴더를 덮어쓰지 않는다.
#[test]
fn renaming_onto_an_existing_name_is_refused() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let dir = sshd.remote_dir("ren");
    let at = |n: &str| dir.join(n).to_string_lossy().to_string();
    for n in ["a", "b", "B"] {
        std::fs::write(dir.join(n), n).unwrap();
    }
    std::fs::create_dir(dir.join("empty")).unwrap();
    std::fs::create_dir(dir.join("folder")).unwrap();
    let (conn, sftp) = connect_sftp(&sshd);
    for (from, to) in [("a", "b"), ("b", "B"), ("folder", "empty")] {
        let err = conn
            .block_on(sftp::rename_new(&sftp, &at(from), &at(to)))
            .expect_err("거부해야 한다");
        assert!(err.to_string().contains("already exists"), "{err}");
    }
    for n in ["a", "b", "B"] {
        assert_eq!(std::fs::read_to_string(dir.join(n)).unwrap(), n);
    }
    conn.block_on(sftp::rename_new(&sftp, &at("a"), &at("c")))
        .expect("빈 이름으로는 바뀐다");
    assert_eq!(std::fs::read_to_string(dir.join("c")).unwrap(), "a");
    conn.close();
}
