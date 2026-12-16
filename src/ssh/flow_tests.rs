//! Alt-N 흐름 통합 테스트 — 서버 선택 → 원격 폴더 창 → compare → 업로드를 실제 sshd 로 돌린다.
#![cfg(test)]

use std::path::Path;
use std::time::{Duration, Instant};

use super::test_sshd::TestSshd;
use crate::app::{App, Modal};
use crate::config::Config;
use crate::servers::{self, AuthKind, ServerDef};

/// 조건이 참이 될 때까지 백그라운드 결과를 폴링한다.
fn wait_for(app: &mut App, mut pred: impl FnMut(&App) -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        app.poll_remote();
        app.poll_compare();
        app.poll_task();
        if pred(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timeout waiting for {what} (modal={:?})", modal_name(&app.modal));
}

fn modal_name(m: &Modal) -> &'static str {
    match m {
        Modal::None => "None",
        Modal::ServerPick(_) => "ServerPick",
        Modal::ServerAuth(_) => "ServerAuth",
        Modal::RemotePick(_) => "RemotePick",
        Modal::Compare(_) => "Compare",
        Modal::Message(_) => "Message",
        _ => "other",
    }
}

/// sshd 를 띄우고 서버를 등록한 App 을 만든다. `local` 폴더에서 시작한다.
/// 호스트키는 `trusted_def()` 로 미리 신뢰해 둔다(신뢰 확인 흐름은 따로 테스트한다).
fn setup(sshd: &TestSshd, local: &Path) -> App {
    let mut def = sshd.trusted_def();
    def.remote_dir = Some(sshd.dir.to_string_lossy().to_string());
    servers::save(&[def]).unwrap();
    let mut app = App::new(Config::load(), Some(local.to_path_buf()));
    app.refresh();
    app
}

/// 이름이 `name` 인 항목을 고른다.
fn select(app: &mut App, name: &str) {
    let pos = app
        .view
        .iter()
        .position(|&i| app.all[i].name == name)
        .unwrap_or_else(|| panic!("{name} not in view"));
    app.sel = pos;
}

#[test]
fn alt_n_folder_flow_compares_then_uploads_changed_files() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_flow_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("proj/sub")).unwrap();
    std::fs::write(local.join("proj/a.txt"), b"aaa").unwrap();
    std::fs::write(local.join("proj/sub/b.txt"), b"bbb").unwrap();
    let dest = sshd.remote_dir("dest");

    let mut app = setup(&sshd, &local);
    select(&mut app, "proj");
    app.start_remote_upload();
    assert!(matches!(app.modal, Modal::ServerPick(_)), "서버 선택 창");

    // 서버 선택 → 연결 → 원격 폴더 창
    app.server_pick_accept();
    wait_for(&mut app, |a| matches!(a.modal, Modal::RemotePick(_)), "remote picker");
    wait_for(
        &mut app,
        |a| matches!(&a.modal, Modal::RemotePick(st) if !st.tree.nodes[0].children.is_empty()),
        "root listing",
    );

    // 대상 폴더(dest)를 고른다 → compare → 업로드
    app.begin_compare(&dest.to_string_lossy());
    wait_for(&mut app, |a| matches!(a.modal, Modal::Compare(_)), "compare");
    let (changed, rows) = match &app.modal {
        Modal::Compare(st) => (
            st.result.changed,
            st.result.rows.iter().map(|r| r.rel.clone()).collect::<Vec<_>>(),
        ),
        _ => unreachable!(),
    };
    assert_eq!(changed, 3, "sub, a.txt, sub/b.txt: {rows:?}");
    app.compare_start_upload(super::compare::UploadScope::Changed);
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");

    // 원격 dest/proj 아래로 복사됐다(폴더 이름 유지).
    assert_eq!(std::fs::read(dest.join("proj/a.txt")).unwrap(), b"aaa");
    assert_eq!(std::fs::read(dest.join("proj/sub/b.txt")).unwrap(), b"bbb");
    std::fs::remove_dir_all(&local).ok();
}

#[test]
fn alt_n_two_named_files_flow_uploads_only_the_selection() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_flow2_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("one.txt"), b"1").unwrap();
    std::fs::write(local.join("two.txt"), b"2").unwrap();
    std::fs::write(local.join("skip.txt"), b"3").unwrap();
    let dest = sshd.remote_dir("dest");

    let mut app = setup(&sshd, &local);
    select(&mut app, "one.txt");
    app.toggle_mark();
    select(&mut app, "two.txt");
    app.toggle_mark();
    app.start_remote_upload();
    assert!(matches!(app.modal, Modal::ServerPick(_)));
    app.server_pick_accept();
    wait_for(&mut app, |a| matches!(a.modal, Modal::RemotePick(_)), "remote picker");
    app.begin_compare(&dest.to_string_lossy());
    wait_for(&mut app, |a| matches!(a.modal, Modal::Compare(_)), "compare");
    let changed = match &app.modal {
        Modal::Compare(st) => st.result.changed,
        _ => unreachable!(),
    };
    assert_eq!(changed, 2, "고른 두 파일만 비교한다");
    app.compare_start_upload(super::compare::UploadScope::Changed);
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");
    assert!(dest.join("one.txt").exists());
    assert!(dest.join("two.txt").exists());
    assert!(!dest.join("skip.txt").exists(), "마크하지 않은 파일은 안 간다");
    std::fs::remove_dir_all(&local).ok();
}

#[test]
fn remote_picker_creates_and_deletes_a_folder_with_keys() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_flow3_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"a").unwrap();

    let mut app = setup(&sshd, &local);
    select(&mut app, "a.txt");
    app.start_remote_upload();
    app.server_pick_accept();
    wait_for(&mut app, |a| matches!(a.modal, Modal::RemotePick(_)), "remote picker");
    wait_for(
        &mut app,
        |a| matches!(&a.modal, Modal::RemotePick(st) if st.tree.nodes[0].loaded),
        "root listing",
    );

    // F7 → 이름 입력 → Enter
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::F(7),
        crossterm::event::KeyModifiers::NONE,
    ));
    for ch in "newdir".chars() {
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char(ch),
            crossterm::event::KeyModifiers::NONE,
        ));
    }
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    ));
    wait_for(
        &mut app,
        |_| sshd.dir.join("newdir").is_dir(),
        "mkdir result",
    );
    wait_for(
        &mut app,
        |a| matches!(&a.modal, Modal::RemotePick(st) if !st.busy),
        "mkdir refresh",
    );

    // 목록에서 newdir 을 고르고 F8 → y
    wait_for(
        &mut app,
        |a| matches!(&a.modal, Modal::RemotePick(st) if st.tree.nodes.iter().any(|n| n.name == "newdir")),
        "newdir in tree",
    );
    let idx = match &app.modal {
        Modal::RemotePick(st) => st
            .tree
            .visible_rows()
            .iter()
            .position(|r| st.tree.nodes[r.id].name == "newdir")
            .expect("newdir visible"),
        _ => unreachable!(),
    };
    if let Modal::RemotePick(st) = &mut app.modal {
        st.tree.sel = idx;
    }
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::F(8),
        crossterm::event::KeyModifiers::NONE,
    ));
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    ));
    wait_for(
        &mut app,
        |_| !sshd.dir.join("newdir").exists(),
        "delete result",
    );
    std::fs::remove_dir_all(&local).ok();
}

#[test]
fn password_server_asks_for_login_before_connecting() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_flow4_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"a").unwrap();
    let mut def: ServerDef = sshd.server_def();
    def.auth = AuthKind::Password;
    def.key_file = None;
    def.remote_dir = Some(sshd.dir.to_string_lossy().to_string());
    servers::save(&[def]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.refresh();
    select(&mut app, "a.txt");
    app.start_remote_upload();
    app.server_pick_accept();
    assert!(
        matches!(app.modal, Modal::ServerAuth(_)),
        "비밀번호 인증이면 로그인 창이 먼저다"
    );
    // 빈 비밀번호는 거부된다
    if let Modal::ServerAuth(st) = &app.modal {
        let st = crate::remote_ui::ServerAuthState {
            def: st.def.clone(),
            user: st.user.clone(),
            password: String::new(),
            field: 1,
            status: String::new(),
            busy: false,
        };
        app.server_auth_accept(st);
        assert!(matches!(app.modal, Modal::ServerAuth(_)));
    }
    std::fs::remove_dir_all(&local).ok();
}

#[test]
fn alt_n_key_opens_the_server_picker() {
    let dir = std::env::temp_dir().join(format!("ndir_altkey_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"a").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    select(&mut app, "a.txt");
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('n'),
        crossterm::event::KeyModifiers::ALT,
    ));
    println!("modal after Alt-N: {}", modal_name(&app.modal));
    assert!(matches!(app.modal, Modal::ServerPick(_)), "Alt-N 이 서버 선택 창을 연다");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn alt_n_asks_to_trust_an_unknown_host_key_before_connecting() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_flow_trust_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"a").unwrap();
    // 호스트키를 모르는 서버(지문 없음)로 등록한다.
    let mut def = sshd.server_def();
    def.remote_dir = Some(sshd.dir.to_string_lossy().to_string());
    servers::save(&[def]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.refresh();
    select(&mut app, "a.txt");
    app.start_remote_upload();
    app.server_pick_accept();

    // 인증 전에 신뢰 확인 창이 뜬다.
    wait_for(&mut app, |a| matches!(a.modal, Modal::Confirm(_)), "host key confirm");
    let message = match &app.modal {
        Modal::Confirm(st) => st.message.clone(),
        _ => unreachable!(),
    };
    assert!(
        message.contains("Unknown host key") && message.contains("SHA256:"),
        "지문을 보여 준다: {message}"
    );
    // 확인 전에는 아직 원격 폴더 창이 열리지 않는다.
    assert!(
        !matches!(app.modal, Modal::RemotePick(_)),
        "신뢰 전에는 연결하지 않는다"
    );

    // Yes → 지문을 저장하고 다시 연결해 원격 폴더 창이 열린다.
    app.confirm_accept();
    wait_for(&mut app, |a| matches!(a.modal, Modal::RemotePick(_)), "remote picker after trust");
    let saved = servers::load();
    assert!(
        saved
            .iter()
            .any(|s| s.name == "test-sshd" && s.host_key.as_deref().is_some_and(|k| k.starts_with("SHA256:"))),
        "신뢰한 지문이 servers.json 에 저장된다: {saved:?}"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

#[test]
fn alt_n_host_key_rejection_returns_to_the_server_list() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_flow_nottrust_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"a").unwrap();
    let mut def = sshd.server_def();
    def.remote_dir = Some(sshd.dir.to_string_lossy().to_string());
    servers::save(&[def]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.refresh();
    select(&mut app, "a.txt");
    app.start_remote_upload();
    app.server_pick_accept();
    wait_for(&mut app, |a| matches!(a.modal, Modal::Confirm(_)), "host key confirm");
    // No(Esc) → 서버 선택으로 돌아가고 지문은 저장되지 않는다.
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    ));
    assert!(
        matches!(app.modal, Modal::ServerPick(_)),
        "거부하면 서버 선택으로 돌아간다: {}",
        modal_name(&app.modal)
    );
    let saved = servers::load();
    assert!(
        saved.iter().all(|s| s.host_key.is_none()),
        "거부한 지문은 저장하지 않는다: {saved:?}"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}
