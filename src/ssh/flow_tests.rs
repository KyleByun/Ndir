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
    panic!(
        "timeout waiting for {what} (modal={:?}, net={})",
        modal_name(&app.modal),
        if app.net.is_some() { net_status(&app) } else { "closed".to_string() }
    );
}

fn modal_name(m: &Modal) -> &'static str {
    match m {
        Modal::None => "None",
        Modal::ServerPick(_) => "ServerPick",
        Modal::ServerAuth(_) => "ServerAuth",
        Modal::Compare(_) => "Compare",
        Modal::Message(_) => "Message",
        _ => "other",
    }
}

/// 네트워크 창이 열려 있고 목록 응답을 기다리지 않는지.
fn net_ready(a: &App) -> bool {
    a.net.as_ref().is_some_and(|st| !st.busy)
}

/// 네트워크 창의 상태 줄.
fn net_status(a: &App) -> String {
    a.net.as_ref().map(|st| st.status.clone()).unwrap_or_default()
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
    app.open_net_window();
    assert!(matches!(app.modal, Modal::ServerPick(_)), "서버 선택 창");

    // 서버 선택 → 연결 → 원격 폴더 창
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 대상 폴더(dest)를 고른다 → compare → 업로드 (Ctrl-C 로 복사 시작).
    app.begin_net_copy();
    app.accept_remote_target(&dest.to_string_lossy());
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
    app.open_net_window();
    assert!(matches!(app.modal, Modal::ServerPick(_)));
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // Ctrl-C(네트워크 창으로 포커스가 간 상태) → 목적지 고르기 → dest 폴더에서 Enter.
    press(&mut app, crossterm::event::KeyCode::Char('c'), crossterm::event::KeyModifiers::CONTROL);
    assert!(app.net_pick_target, "Ctrl-C 가 목적지 고르기를 시작한다");
    select_remote(&mut app, "dest");
    press(&mut app, crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE);
    assert!(app.compare_job.is_none(), "파일만 있으면 compare 없이 바로 올렸다");
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");
    assert!(dest.join("one.txt").exists());
    assert!(dest.join("two.txt").exists());
    assert!(!dest.join("skip.txt").exists(), "마크하지 않은 파일은 안 간다");
    std::fs::remove_dir_all(&local).ok();
}

/// 키 하나를 누른다.
fn press(
    app: &mut App,
    code: crossterm::event::KeyCode,
    mods: crossterm::event::KeyModifiers,
) {
    app.handle_key(crossterm::event::KeyEvent::new(code, mods));
}

/// 네트워크 창 트리에서 이름이 `name` 인 행을 고른다.
fn select_remote(app: &mut App, name: &str) {
    let idx = app
        .net
        .as_ref()
        .expect("network window")
        .tree
        .visible_rows()
        .iter()
        .position(|r| app.net.as_ref().unwrap().tree.nodes[r.id].name == name)
        .unwrap_or_else(|| panic!("{name} not in remote tree"));
    app.net.as_mut().unwrap().tree.sel = idx;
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
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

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
    wait_for(&mut app, net_ready, "mkdir refresh");

    // 목록에서 newdir 을 고르고 F8 → y
    wait_for(
        &mut app,
        |a| {
            a.net.as_ref().is_some_and(|st| {
                st.tree.nodes.iter().any(|n| n.name == "newdir")
            })
        },
        "newdir in tree",
    );
    let idx = app
        .net
        .as_ref()
        .unwrap()
        .tree
        .visible_rows()
        .iter()
        .position(|r| app.net.as_ref().unwrap().tree.nodes[r.id].name == "newdir")
        .expect("newdir visible");
    if let Some(st) = app.net.as_mut() {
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
    app.open_net_window();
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
    app.open_net_window();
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
    // 확인 전에는 아직 네트워크 창이 열리지 않는다.
    assert!(app.net.is_none(), "신뢰 전에는 연결하지 않는다");

    // Yes → 지문을 저장하고 다시 연결해 원격 폴더 창이 열린다.
    app.confirm_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window after trust");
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
    app.open_net_window();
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

#[test]
fn compare_w_opens_the_full_warning_list_without_uploading() {
    use crate::remote_ui::CompareState;
    use crate::ssh::compare::{CompareResult, WalkSide, WalkWarning};
    let dir = std::env::temp_dir().join(format!("ndir_cmpkeys_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    app.screen = (80, 24);
    // 전송할 항목은 없고 경고만 있는 비교(가장 흔히 확인이 막히는 경우).
    let mut result = CompareResult::default();
    result.warnings = vec![
        WalkWarning {
            side: WalkSide::Local,
            rel: "secret".to_string(),
            message: "Permission denied (os error 13)".to_string(),
        },
        WalkWarning {
            side: WalkSide::Remote,
            rel: "nested/denied".to_string(),
            message: "Permission denied".to_string(),
        },
    ];
    app.modal = Modal::Compare(CompareState {
        result,
        sel: 0,
        choose_scope: true,
        title: "Compare".to_string(),
    });
    // Alt-N 흐름 정보(서버가 있어야 업로드 시작 경로를 지난다).
    let mut def = servers::ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.user = "kyle".to_string();
    app.flow = Some(crate::remote_ui::TransferFlow {
        local_root: dir.clone(),
        names: None,
        folder_name: None,
        has_folder: true,
        armed: true,
        server: Some(def),
        password: String::new(),
        remote_target: "/dest".to_string(),
        remote_root: "/dest".to_string(),
    });

    // 전송 대상이 없어 "nothing to upload" 상태가 돼도 경고 상세를 열 수 있다.
    app.compare_start_upload(crate::ssh::compare::UploadScope::Changed);
    let choose_scope = match &app.modal {
        Modal::Compare(st) => st.choose_scope,
        _ => panic!("compare 창이 유지돼야 한다"),
    };
    assert!(!choose_scope, "전송 대상이 없으면 선택 단계가 닫힌다");

    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('w'),
        crossterm::event::KeyModifiers::NONE,
    ));
    let lines = match &app.modal {
        Modal::Message(st) => st.lines.join("\n"),
        _ => panic!("w 키가 경고 상세 창을 연다: {}", modal_name(&app.modal)),
    };
    for needle in ["secret", "nested/denied", "Permission denied", "could not be read"] {
        assert!(lines.contains(needle), "경고 상세에 {needle} 가 있다: {lines}");
    }
    // Esc 로 비교 창으로 돌아간다.
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    ));
    assert!(
        matches!(app.modal, Modal::Compare(_)),
        "Esc 로 비교 창에 돌아온다: {}",
        modal_name(&app.modal)
    );
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn trust_y_needs_the_whole_fingerprint_on_screen() {
    use crate::remote_ui::ServerEditState;
    let dir = std::env::temp_dir().join(format!("ndir_trustkey_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    let fp = "SHA256:ldyiXa1JQakitNU5tErauu8DvWQ1dZ7aXu+rm7KQuog";
    let mut def = servers::ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.port = 1;
    def.user = "kyle".to_string();
    let mut st = ServerEditState::new(def, String::new(), false);
    st.pending_trust = Some(fp.to_string());
    app.modal = Modal::ServerEdit(st);

    // 화면이 너무 낮으면 지문이 보이지 않으므로 y 를 거부한다.
    app.screen = (80, 6);
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    ));
    if let Modal::ServerEdit(st) = &app.modal {
        assert_eq!(st.pending_trust.as_deref(), Some(fp), "거부되어 아직 신뢰 전");
        assert!(
            st.status.contains("too small"),
            "이유를 알려 준다: {}",
            st.status
        );
        assert!(st.def.host_key.is_none(), "지문을 저장하지 않는다");
    } else {
        panic!("편집 창이 유지돼야 한다");
    }

    // 지문 전체가 들어가는 크기에서는 y 로 신뢰한다.
    app.screen = (80, 20);
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    ));
    match &app.modal {
        Modal::ServerEdit(st) => {
            assert!(st.pending_trust.is_none(), "신뢰 후 지문 확인이 끝난다");
            assert_eq!(st.def.host_key.as_deref(), Some(fp), "지문을 저장한다");
        }
        other => panic!("편집 창이어야 한다: {}", modal_name(other)),
    }
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// Alt-N 의 호스트키 확인창은 지문 전체가 보일 때만 Enter/Y 를 승인한다.
#[test]
fn alt_n_host_key_confirm_refuses_y_when_the_fingerprint_does_not_fit() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_flow_fit_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"a").unwrap();
    let mut def = sshd.server_def();
    def.remote_dir = Some(sshd.dir.to_string_lossy().to_string());
    servers::save(&[def]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.refresh();
    select(&mut app, "a.txt");
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| matches!(a.modal, Modal::Confirm(_)), "host key confirm");

    // 낮은 화면: 지문이 다 안 들어가므로 Enter/Y 모두 거부된다(문장 3줄 + 여백 5줄 = 8줄 필요).
    app.screen = (80, 6);
    for key in [
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyCode::Enter,
    ] {
        app.handle_key(crossterm::event::KeyEvent::new(
            key,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(
            matches!(app.modal, Modal::Confirm(_)),
            "작은 화면에서는 승인되지 않는다: {}",
            modal_name(&app.modal)
        );
    }
    let saved = servers::load();
    assert!(
        saved.iter().all(|s| s.host_key.is_none()),
        "거부했으면 지문을 저장하지 않는다: {saved:?}"
    );
    assert!(app.remote.is_none(), "재연결도 하지 않는다");

    // 넓은 화면: 이제 Enter 로 승인한다.
    app.screen = (100, 24);
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    ));
    wait_for(&mut app, |a| a.net.is_some(), "network window after trust");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// Key file 칸에서 Enter 를 누르면 ~/.ssh 목록 선택기가 열리고 고를 수 있다.
#[test]
fn server_edit_key_field_opens_the_key_picker() {
    use crate::remote_ui::{KeyChoice, ServerEditState, ServerField};
    use crate::servers::AuthKind;
    let dir = std::env::temp_dir().join(format!("ndir_keypick_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    app.screen = (100, 30);
    let mut def = servers::ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.user = "kyle".to_string();
    def.auth = AuthKind::Key;
    app.modal = Modal::ServerEdit(ServerEditState::new(def, String::new(), false));

    let key = |code: crossterm::event::KeyCode| {
        crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    };
    // KeyFile 칸까지 내려간다(Name, Host, Port, User, Auth, KeyFile).
    for _ in 0..5 {
        app.handle_key(key(crossterm::event::KeyCode::Down));
    }
    match &app.modal {
        Modal::ServerEdit(st) => assert_eq!(st.field(), ServerField::KeyFile),
        _ => panic!("편집 창이어야 한다"),
    }
    // Enter → 선택기
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    let choices = match &app.modal {
        Modal::ServerEdit(st) => st
            .key_picker
            .as_ref()
            .map(|p| p.choices.clone())
            .expect("선택기가 열려야 한다"),
        _ => panic!("편집 창이어야 한다"),
    };
    assert_eq!(choices.first(), Some(&KeyChoice::Auto), "첫 항목은 자동");
    assert_eq!(choices.last(), Some(&KeyChoice::Manual), "마지막은 직접 입력");
    for c in &choices[1..choices.len() - 1] {
        assert!(
            matches!(c, KeyChoice::File(_)),
            "가운데는 ~/.ssh 개인키 파일이어야 한다: {c:?}"
        );
    }
    // 직접 입력: Up 으로 마지막(Manual)으로 돌아가 Enter
    app.handle_key(key(crossterm::event::KeyCode::Up));
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    match &app.modal {
        Modal::ServerEdit(st) => {
            assert!(st.key_picker.is_none());
            assert!(st.editing, "직접 입력은 글자 입력 모드로");
        }
        _ => panic!("편집 창이어야 한다"),
    }
    // 글자 입력 후 Enter → key_file 반영
    for ch in "/tmp/k".chars() {
        app.handle_key(key(crossterm::event::KeyCode::Char(ch)));
    }
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    match &app.modal {
        Modal::ServerEdit(st) => {
            assert!(!st.editing);
            assert_eq!(st.def.key_file.as_deref(), Some("/tmp/k"));
        }
        _ => panic!("편집 창이어야 한다"),
    }
    // 다시 열면 지금 값(/tmp/k)이 목록 밖이어도 그 항목이 선택돼 있다 — 그냥 Enter 를
    // 눌러도 기존 경로가 지워지지 않는다.
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    match &app.modal {
        Modal::ServerEdit(st) => {
            let picker = st.key_picker.as_ref().expect("선택기");
            assert_eq!(
                picker.selected(),
                Some(&KeyChoice::File("/tmp/k".to_string())),
                "현재 경로가 선택되어 있어야 한다"
            );
        }
        _ => panic!("편집 창이어야 한다"),
    }
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    match &app.modal {
        Modal::ServerEdit(st) => {
            assert!(st.key_picker.is_none());
            assert_eq!(
                st.def.key_file.as_deref(),
                Some("/tmp/k"),
                "그냥 Enter 는 기존 경로를 유지한다"
            );
        }
        _ => panic!("편집 창이어야 한다"),
    }
    // 다시 열고 Up 으로 (auto) 를 골라 비운다.
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    app.handle_key(key(crossterm::event::KeyCode::Up));
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    match &app.modal {
        Modal::ServerEdit(st) => {
            assert!(st.key_picker.is_none());
            assert_eq!(st.def.key_file, None, "auto 는 키 파일을 비운다");
        }
        _ => panic!("편집 창이어야 한다"),
    }
    // Esc 로 선택기 닫기
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    app.handle_key(key(crossterm::event::KeyCode::Esc));
    match &app.modal {
        Modal::ServerEdit(st) => assert!(st.key_picker.is_none(), "Esc 로 선택기만 닫힌다"),
        _ => panic!("편집 창이어야 한다"),
    }
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// Settings > Network 에서 Add server 로 들어갔다가 Esc 하면 Network 탭으로 돌아온다.
#[test]
fn network_add_server_esc_returns_to_the_network_tab() {
    let dir = std::env::temp_dir().join(format!("ndir_netesc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    app.screen = (100, 30);
    app.open_settings_tab(crate::settings::SettingsTab::Network);
    let key = |code: crossterm::event::KeyCode| {
        crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    };
    // 0번 줄(Add server)에서 Enter
    app.handle_key(key(crossterm::event::KeyCode::Enter));
    assert!(
        matches!(app.modal, Modal::ServerEdit(_)),
        "Add Server 창이 열려야 한다: {}",
        modal_name(&app.modal)
    );
    app.handle_key(key(crossterm::event::KeyCode::Esc));
    match &app.modal {
        Modal::Settings(st) => assert_eq!(
            st.current_tab(),
            crate::settings::SettingsTab::Network,
            "Esc 는 Network 탭으로 돌아온다"
        ),
        other => panic!(
            "Network 탭으로 돌아와야 한다: {}",
            modal_name(other)
        ),
    }
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// s 로 저장하면 파일 목록으로 나가지 않고 Network 서버 목록으로 돌아온다.
#[test]
fn saving_a_server_returns_to_the_network_list() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("ndir_netsave_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    app.screen = (100, 30);
    app.open_settings_tab(crate::settings::SettingsTab::Network);
    let key = |code: crossterm::event::KeyCode| {
        crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    };
    app.handle_key(key(crossterm::event::KeyCode::Enter)); // Add server
    assert!(matches!(app.modal, Modal::ServerEdit(_)));
    // 필드를 채우는 대신 테스트 서버 정의(지문 신뢰 완료)를 넣는다.
    let def = sshd.trusted_def();
    if let Modal::ServerEdit(st) = &mut app.modal {
        st.def = def.clone();
    }
    app.handle_key(key(crossterm::event::KeyCode::Char('s')));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    while std::time::Instant::now() < deadline {
        app.poll_probe();
        if matches!(app.modal, Modal::Settings(_)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    match &app.modal {
        Modal::Settings(st) => {
            assert_eq!(st.current_tab(), crate::settings::SettingsTab::Network);
            assert!(
                st.status.contains("Saved"),
                "저장 결과 안내: {}",
                st.status
            );
            assert!(
                st.servers.iter().any(|s| s.name == def.name),
                "서버 목록에 추가된다: {:?}",
                st.servers
            );
        }
        other => panic!(
            "저장 후에는 Network 서버 목록으로 돌아와야 한다: {}",
            modal_name(other)
        ),
    }
    assert!(
        servers::load().iter().any(|s| s.name == def.name),
        "servers.json 에 저장된다"
    );
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// 파일만 골랐으면 compare 없이 바로 업로드한다(원격에 같은 이름이 있으면 충돌 창).
#[test]
fn alt_n_file_selection_uploads_without_compare() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_fileonly_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("ds.js"), b"console.log(1)").unwrap();
    let dest = sshd.remote_dir("dest");

    let mut app = setup(&sshd, &local);
    select(&mut app, "ds.js");
    app.open_net_window();
    assert!(matches!(app.modal, Modal::ServerPick(_)));
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // Ctrl-C → 원격 폴더를 목표로 확정 — compare 창이 뜨지 않고 업로드가 시작된다.
    app.begin_net_copy();
    app.accept_remote_target(&dest.to_string_lossy());
    assert!(
        app.compare_job.is_none(),
        "파일 복사는 compare 를 하지 않는다"
    );
    assert!(app.task.is_some(), "바로 업로드가 시작된다");
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");
    assert_eq!(
        std::fs::read(dest.join("ds.js")).unwrap(),
        b"console.log(1)",
        "선택한 파일이 원격 목표 폴더에 복사된다"
    );
    std::fs::remove_dir_all(&local).ok();
}

/// compare 가 도는 중 Esc 를 누르면 취소되고 창이 다시 입력을 받는다(멈춘 것처럼 보이지 않게).
#[test]
fn esc_cancels_a_running_compare() {
    use crate::remote_ui::{RemotePickState, RemoteTree};
    use crate::ssh::transfer::CompareJob;
    let dir = std::env::temp_dir().join(format!("ndir_cmpesc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    app.screen = (100, 30);
    let mut st = RemotePickState::new("nas", "/home/kyle", "/home/kyle", &["/".to_string()]);
    st.busy = true;
    st.status = "Comparing with /home/kyle…".to_string();
    app.net = Some(st);
    app.net_focus = true;
    let (_tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.compare_job = Some(CompareJob {
        rx,
        cancel: cancel.clone(),
    });
    app.handle_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    ));
    assert!(
        cancel.load(std::sync::atomic::Ordering::Relaxed),
        "Esc 로 비교 작업에 취소를 표시한다"
    );
    assert!(app.compare_job.is_none());
    match &app.net {
        Some(st) => {
            assert!(!st.busy, "Esc 뒤에는 다시 키를 받는다");
            assert!(st.status.contains("cancelled"), "상태: {}", st.status);
        }
        None => panic!("네트워크 창이 유지돼야 한다"),
    }
    let _ = std::sync::atomic::AtomicBool::new(false);
    let _ = RemoteTree::new(&["/".to_string()], "/");
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// 여러 파일 중 일부가 사라져도 누락을 실패로 알린다(조용히 성공으로 끝나지 않는다).
#[test]
fn alt_n_file_selection_reports_a_file_that_disappeared() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_disappear_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("keep.txt"), b"keep").unwrap();
    std::fs::write(local.join("gone.txt"), b"gone").unwrap();
    let dest = sshd.remote_dir("dest");

    let mut app = setup(&sshd, &local);
    select(&mut app, "keep.txt");
    app.toggle_mark();
    select(&mut app, "gone.txt");
    app.toggle_mark();
    app.open_net_window();
    assert!(matches!(app.modal, Modal::ServerPick(_)));
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 목적지를 고르는 동안 선택한 파일 하나가 사라졌다.
    app.begin_net_copy();
    std::fs::remove_file(local.join("gone.txt")).unwrap();
    app.accept_remote_target(&dest.to_string_lossy());
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");

    assert!(
        app.status.contains("1 uploaded") && app.status.contains("1 failed"),
        "누락을 실패로 보고한다: {}",
        app.status
    );
    let text = match &app.modal {
        Modal::Message(st) => st.lines.join("\n"),
        other => panic!("실패 목록 창이 떠야 한다: {}", modal_name(other)),
    };
    assert!(
        text.contains("gone.txt") && text.contains("No such file"),
        "실패한 이름과 이유가 보인다: {text}"
    );
    assert_eq!(
        std::fs::read(dest.join("keep.txt")).unwrap(),
        b"keep",
        "남은 파일은 올라간다"
    );
    assert!(!dest.join("gone.txt").exists());
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 선택한 파일을 모두 읽지 못하면 상세 창에 전부 보여 주고 업로드는 하지 않는다.
#[test]
fn alt_n_all_missing_files_open_the_detail_window() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_allmiss_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    for i in 1..=6 {
        std::fs::write(local.join(format!("f{i}.txt")), b"x").unwrap();
    }
    let dest = sshd.remote_dir("dest");

    let mut app = setup(&sshd, &local);
    for i in 1..=6 {
        select(&mut app, &format!("f{i}.txt"));
        app.toggle_mark();
    }
    app.open_net_window();
    assert!(matches!(app.modal, Modal::ServerPick(_)));
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    app.begin_net_copy();
    for i in 1..=6 {
        std::fs::remove_file(local.join(format!("f{i}.txt"))).unwrap();
    }
    app.accept_remote_target(&dest.to_string_lossy());
    assert!(app.task.is_none(), "올릴 파일이 없으면 업로드를 시작하지 않는다");
    let text = match &app.modal {
        Modal::Message(st) => st.lines.join("\n"),
        other => panic!("상세 창이 떠야 한다: {}", modal_name(other)),
    };
    for i in 1..=6 {
        assert!(
            text.contains(&format!("f{i}.txt")),
            "전부 상세 창에 있어야 한다: {text}"
        );
    }
    assert!(text.contains("could not be read"), "안내 문장: {text}");
    // Esc 로 닫으면 네트워크 창은 그대로 열려 있고 다시 입력을 받는다.
    press(&mut app, crossterm::event::KeyCode::Esc, crossterm::event::KeyModifiers::NONE);
    assert!(matches!(app.modal, Modal::None), "{}", modal_name(&app.modal));
    assert!(net_ready(&app), "네트워크 창은 열려 있고 다시 쓸 수 있다");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// Alt-N → 연결되면 로컬 목록을 그대로 둔 채 네트워크 창이 열린다(모달이 아니다).
#[test]
fn alt_n_opens_a_docked_network_window_with_the_local_list_usable() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_dock_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"a").unwrap();
    std::fs::write(local.join("b.txt"), b"b").unwrap();

    let mut app = setup(&sshd, &local);
    select(&mut app, "a.txt");
    app.open_net_window();
    assert!(matches!(app.modal, Modal::ServerPick(_)), "서버 선택은 모달로 한다");
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    assert!(matches!(app.modal, Modal::None), "네트워크 창은 모달이 아니다");
    assert!(app.net_focus, "키 포커스는 네트워크 창으로 간다");
    assert!(!app.net_pick_target);
    assert!(
        app.view.iter().any(|&i| app.all[i].name == "a.txt"),
        "로컬 목록은 그대로 보인다"
    );

    // Tab 으로 로컬 목록과 네트워크 창을 오간다.
    press(&mut app, crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
    assert!(!app.net_focus, "Tab 은 로컬 목록으로");
    press(&mut app, crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
    assert!(app.net_focus, "Tab 은 네트워크 창으로");

    // 로컬 목록에 포커스가 있을 때 이동 키가 로컬 선택을 움직인다(네트워크 창은 안 움직임).
    press(&mut app, crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
    let before = app.sel;
    press(&mut app, crossterm::event::KeyCode::Down, crossterm::event::KeyModifiers::NONE);
    assert_ne!(app.sel, before, "로컬 선택이 움직인다");

    // Esc(네트워크 창)는 창을 닫고 세션·흐름을 정리한다.
    press(&mut app, crossterm::event::KeyCode::Tab, crossterm::event::KeyModifiers::NONE);
    press(&mut app, crossterm::event::KeyCode::Esc, crossterm::event::KeyModifiers::NONE);
    assert!(app.net.is_none(), "Esc 는 네트워크 창을 닫는다");
    assert!(app.remote.is_none());
    assert!(app.flow.is_none());
    assert!(!app.net_focus);
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// Ctrl-C: 네트워크 창이 없으면 로컬 복사, 열려 있으면 서버로 복사(목적지 고르기).
#[test]
fn ctrl_c_is_local_copy_without_the_window_and_network_copy_with_it() {
    use crate::remote_ui::RemotePickState;
    let dir = std::env::temp_dir().join(format!("ndir_ctrlc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"a").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    select(&mut app, "a.txt");

    // 창이 없으면 평소대로 로컬 복사 창이 열린다.
    press(&mut app, crossterm::event::KeyCode::Char('c'), crossterm::event::KeyModifiers::CONTROL);
    assert!(
        matches!(app.modal, Modal::ChooseDir(_)),
        "평소 Ctrl-C 는 로컬 복사: {}",
        modal_name(&app.modal)
    );

    // 네트워크 창이 열려 있으면 목적지 폴더 고르기를 시작한다.
    app.modal = Modal::None;
    app.return_modal = None;
    app.flow = Some(crate::remote_ui::TransferFlow::empty());
    app.net = Some(RemotePickState::new("nas", "/home/kyle", "/home/kyle", &["/".to_string()]));
    app.net_focus = false; // 로컬 목록에 포커스가 있어도 Ctrl-C 로 창으로 간다.
    press(&mut app, crossterm::event::KeyCode::Char('c'), crossterm::event::KeyModifiers::CONTROL);
    assert!(app.net_pick_target, "Ctrl-C 가 목적지 고르기를 시작한다");
    assert!(app.net_focus, "포커스가 네트워크 창으로 간다");
    assert!(
        matches!(app.modal, Modal::None),
        "로컬 복사 창이 뜨지 않는다: {}",
        modal_name(&app.modal)
    );
    let flow = app.flow.as_ref().expect("흐름");
    assert!(flow.armed, "로컬 선택을 담았다");
    assert_eq!(flow.names, Some(vec!["a.txt".to_string()]));
    assert!(!flow.has_folder);

    // Esc → 목적지 고르기만 취소되고 창은 남는다.
    press(&mut app, crossterm::event::KeyCode::Esc, crossterm::event::KeyModifiers::NONE);
    assert!(!app.net_pick_target, "Esc 는 목적지 고르기를 취소한다");
    assert!(app.net.is_some(), "네트워크 창은 남는다");
    // Esc 한 번 더 → 창을 닫는다.
    press(&mut app, crossterm::event::KeyCode::Esc, crossterm::event::KeyModifiers::NONE);
    assert!(app.net.is_none(), "Esc 는 네트워크 창을 닫는다");
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// Ctrl-C 없이(armed 전) 목적지를 확정해도 아무것도 올리지 않는다.
#[test]
fn accept_target_without_ctrl_c_does_not_upload() {
    use crate::remote_ui::RemotePickState;
    let dir = std::env::temp_dir().join(format!("ndir_unarmed_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"a").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    select(&mut app, "a.txt");
    app.flow = Some(crate::remote_ui::TransferFlow::empty());
    app.net = Some(RemotePickState::new("nas", "/home/kyle", "/home/kyle", &["/".to_string()]));
    app.net_focus = true;
    app.accept_remote_target("/dest");
    assert!(app.task.is_none(), "업로드를 시작하지 않는다");
    assert!(app.compare_job.is_none(), "비교도 하지 않는다");
    assert!(
        net_status(&app).contains("Ctrl-C"),
        "Ctrl-C 로 복사를 시작하라고 알려 준다: {}",
        net_status(&app)
    );
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}
