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
        approve_net_upload(app);
        if pred(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "timeout waiting for {what} (modal={:?}, net={})",
        modal_name(&app.modal),
        if app.net.is_some() {
            net_status(&app)
        } else {
            "closed".to_string()
        }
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
    a.net
        .as_ref()
        .map(|st| st.status.clone())
        .unwrap_or_default()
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
fn alt_n_folder_selection_uploads_to_the_remote_pane_folder() {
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
    app.open_net_window();
    assert!(matches!(app.modal, Modal::ServerPick(_)), "서버 선택 창");
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 원격 창에서 dest 폴더로 들어간다(Enter).
    enter_remote_dir(&mut app, "dest");
    assert_eq!(app.net.as_ref().unwrap().path, dest.to_string_lossy());

    // Tab 으로 로컬 목록으로 돌아가 proj 를 고르고 Ctrl-C → dest/proj 로 올라간다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(!app.net_focus, "Tab 은 로컬 목록으로");
    select(&mut app, "proj");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        app.compare_job.is_none(),
        "복사(Ctrl-C)는 compare 없이 바로 올린다"
    );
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
    enter_remote_dir(&mut app, "dest");

    // 로컬 목록으로 돌아가 Ctrl-C → dest 로 표시한 두 파일만 올라간다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");
    assert!(dest.join("one.txt").exists());
    assert!(dest.join("two.txt").exists());
    assert!(
        !dest.join("skip.txt").exists(),
        "마크하지 않은 파일은 안 간다"
    );
    std::fs::remove_dir_all(&local).ok();
}

/// 키 하나를 누른다.
fn press(app: &mut App, code: crossterm::event::KeyCode, mods: crossterm::event::KeyModifiers) {
    app.handle_key(crossterm::event::KeyEvent::new(code, mods));
}

/// 업로드 전 확인창(Yes/No)이 떠 있으면 Enter(yes)로 답한다(테스트 편의).
fn approve_net_upload(app: &mut App) {
    let pending = matches!(
        &app.modal,
        Modal::Confirm(st) if matches!(st.action, crate::app::ConfirmAction::NetUpload)
    );
    if pending {
        press(
            app,
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        );
    }
}

/// 네트워크 창 목록에서 이름이 `name` 인 항목을 고른다.
fn select_remote(app: &mut App, name: &str) {
    let st = app.net.as_mut().expect("network window");
    let off = usize::from(st.has_parent());
    let pos = st
        .visible()
        .iter()
        .position(|e| e.name == name)
        .unwrap_or_else(|| panic!("{name} not in remote list of {}", st.path));
    st.sel = off + pos;
}

/// 작업이 끝날 때까지 폴링하며, 충돌 창이 뜨면 '덮어쓰기'(Enter)로 답한다.
fn wait_task(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        app.poll_remote();
        app.poll_compare();
        app.poll_task();
        approve_net_upload(app);
        if matches!(app.modal, Modal::Conflict(_)) {
            press(
                app,
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE,
            );
        }
        if app.task.is_none() && app.compare_job.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timeout waiting for task (status={})", app.status);
}

/// 원격 목록에서 `name` 폴더로 들어간다(Enter → 목록 응답 대기).
fn enter_remote_dir(app: &mut App, name: &str) {
    select_remote(app, name);
    press(
        app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(app, net_ready, "dir listing");
}

#[test]
fn net_pane_creates_and_deletes_a_folder_with_keys() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_flow3_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"a").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // Ctrl-N (원격 새 폴더 — 기능키는 이제 설정된 hotkey 슬롯) → 이름 입력 → Enter
    press(
        &mut app,
        crossterm::event::KeyCode::Char('n'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    for ch in "newdir".chars() {
        press(
            &mut app,
            crossterm::event::KeyCode::Char(ch),
            crossterm::event::KeyModifiers::NONE,
        );
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |_| sshd.dir.join("newdir").is_dir(),
        "mkdir result",
    );
    wait_for(&mut app, net_ready, "mkdir refresh");

    // 목록에서 newdir 을 고르고 Ctrl-D → y
    wait_for(
        &mut app,
        |a| {
            a.net
                .as_ref()
                .is_some_and(|st| st.entries.iter().any(|e| e.name == "newdir"))
        },
        "newdir in list",
    );
    select_remote(&mut app, "newdir");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |_| !sshd.dir.join("newdir").exists(),
        "delete result",
    );
    wait_for(&mut app, net_ready, "delete refresh");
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
    assert!(
        matches!(app.modal, Modal::ServerPick(_)),
        "Alt-N 이 서버 선택 창을 연다"
    );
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
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Confirm(_)),
        "host key confirm",
    );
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
        saved.iter().any(|s| s.name == "test-sshd"
            && s.host_key
                .as_deref()
                .is_some_and(|k| k.starts_with("SHA256:"))),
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
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Confirm(_)),
        "host key confirm",
    );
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
    let mut st = CompareState::new(result, "Compare");
    st.choose_scope = true;
    st.left_root = Some(dir.clone());
    st.upload = Some(crate::remote_ui::CompareUpload {
        names: None,
        opts: Default::default(),
        local_root: dir.clone(),
        remote_root: "/dest".to_string(),
    });
    app.modal = Modal::Compare(st);
    // 서버 연결 정보(업로드 시작 경로를 지나려면 서버가 있어야 한다).
    let mut def = servers::ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.user = "kyle".to_string();
    app.net_conn = Some(crate::remote_ui::NetConn {
        server: def,
        password: String::new(),
    });

    // 전송 대상이 없어 "nothing to upload" 상태가 돼도 경고 상세를 열 수 있다.
    app.compare_start_upload();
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
    for needle in [
        "secret",
        "nested/denied",
        "Permission denied",
        "could not be read",
    ] {
        assert!(
            lines.contains(needle),
            "경고 상세에 {needle} 가 있다: {lines}"
        );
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
        assert_eq!(
            st.pending_trust.as_deref(),
            Some(fp),
            "거부되어 아직 신뢰 전"
        );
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
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Confirm(_)),
        "host key confirm",
    );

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
    assert_eq!(
        choices.last(),
        Some(&KeyChoice::Manual),
        "마지막은 직접 입력"
    );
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
        other => panic!("Network 탭으로 돌아와야 한다: {}", modal_name(other)),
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
            assert!(st.status.contains("Saved"), "저장 결과 안내: {}", st.status);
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

/// 파일만 골랐으면 Ctrl-C 로 compare 없이 바로 업로드한다.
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
    enter_remote_dir(&mut app, "dest");

    // 로컬 목록으로 돌아가 Ctrl-C — compare 없이 바로 업로드가 시작된다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        app.compare_job.is_none(),
        "파일 복사는 compare 를 하지 않는다"
    );
    // 이제는 무엇을 올릴지 확인창이 먼저 뜬다 — Enter(yes) 전에는 시작하지 않는다.
    match &app.modal {
        Modal::Confirm(st) => {
            assert!(matches!(st.action, crate::app::ConfirmAction::NetUpload));
            assert!(
                st.message.contains("ds.js"),
                "올릴 파일 목록: {}",
                st.message
            );
            assert!(st.message.contains("dest"), "대상 폴더: {}", st.message);
        }
        other => panic!("업로드 확인창이어야 한다: {}", modal_name(other)),
    }
    assert!(app.task.is_none(), "확인 전에는 시작하지 않는다");
    approve_net_upload(&mut app);
    assert!(app.task.is_some(), "확인하면 업로드가 시작된다");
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
    use crate::remote_ui::RemotePaneState;
    use crate::ssh::transfer::CompareJob;
    let dir = std::env::temp_dir().join(format!("ndir_cmpesc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    app.screen = (100, 30);
    let mut st = RemotePaneState::new("nas", "/home/kyle", "/home/kyle", &["/".to_string()]);
    st.busy = true;
    st.status = "Comparing…".to_string();
    app.net = Some(st);
    app.net_focus = true;
    let (_tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.compare_job = Some(CompareJob {
        rx,
        cancel: cancel.clone(),
        progress: Default::default(),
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
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    enter_remote_dir(&mut app, "dest");
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );

    // 복사 직전에 선택한 파일 하나가 사라졌다.
    std::fs::remove_file(local.join("gone.txt")).unwrap();
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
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

/// 선택한 파일을 모두 읽지 못하면 업로드는 시작하지 않거나 0 uploaded 로 끝나고 상세 창에 전부 보여 준다.
#[test]
fn alt_n_all_missing_files_are_reported_in_detail() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_allmiss_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    for i in 1..=6 {
        std::fs::write(local.join(format!("f{i}.txt")), b"x").unwrap();
    }
    sshd.remote_dir("dest");

    let mut app = setup(&sshd, &local);
    for i in 1..=6 {
        select(&mut app, &format!("f{i}.txt"));
        app.toggle_mark();
    }
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    enter_remote_dir(&mut app, "dest");
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );

    for i in 1..=6 {
        std::fs::remove_file(local.join(format!("f{i}.txt"))).unwrap();
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    wait_for(
        &mut app,
        |a| a.task.is_none() && matches!(a.modal, Modal::Message(_)),
        "detail window",
    );
    assert!(
        app.status.contains("0 uploaded") && app.status.contains("6 failed"),
        "전부 실패로 보고한다: {}",
        app.status
    );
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
    assert!(
        matches!(app.modal, Modal::ServerPick(_)),
        "서버 선택은 모달로 한다"
    );
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    assert!(
        matches!(app.modal, Modal::None),
        "네트워크 창은 모달이 아니다"
    );
    assert!(app.net_focus, "키 포커스는 네트워크 창으로 간다");
    assert!(
        app.view.iter().any(|&i| app.all[i].name == "a.txt"),
        "로컬 목록은 그대로 보인다"
    );

    // Tab 으로 로컬 목록과 네트워크 창을 오간다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(!app.net_focus, "Tab 은 로컬 목록으로");
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.net_focus, "Tab 은 네트워크 창으로");

    // 로컬 목록에 포커스가 있을 때 이동 키가 로컬 선택을 움직인다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    let before = app.sel;
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_ne!(app.sel, before, "로컬 선택이 움직인다");

    // Esc(네트워크 창)는 창을 닫고 세션·연결을 정리한다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.net.is_none(), "Esc 는 네트워크 창을 닫는다");
    assert!(app.remote.is_none());
    assert!(app.net_conn.is_none());
    assert!(!app.net_focus);
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// Ctrl-C: 네트워크 창이 없으면 로컬 복사, 있으면 포커스 쪽에 따라 업로드/다운로드.
#[test]
fn ctrl_c_copies_between_the_panes() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_ctrlc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("up.txt"), b"up").unwrap();
    std::fs::write(sshd.dir.join("down.txt"), b"down").unwrap();

    let mut app = setup(&sshd, &local);
    app.refresh();
    select(&mut app, "up.txt");

    // 창이 없으면 평소대로 로컬 복사 창이 열린다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        matches!(app.modal, Modal::ChooseDir(_)),
        "평소 Ctrl-C 는 로컬 복사: {}",
        modal_name(&app.modal)
    );
    app.modal = Modal::None;

    // 네트워크 창을 열고 — 로컬 포커스에서 Ctrl-C → 업로드.
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(!app.net_focus);
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");
    assert_eq!(
        std::fs::read(sshd.dir.join("up.txt")).unwrap(),
        b"up",
        "로컬 포커스 Ctrl-C 는 원격 창의 현재 폴더로 올린다"
    );

    // 원격 포커스에서 Ctrl-C → 로컬 cwd 로 다운로드.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.net_focus);
    select_remote(&mut app, "down.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        matches!(app.modal, Modal::None),
        "다운로드는 창을 띄우지 않는다: {}",
        modal_name(&app.modal)
    );
    wait_for(&mut app, |a| a.task.is_none(), "download finish");
    assert!(
        app.status.contains("1 downloaded"),
        "다운로드 요약: {}",
        app.status
    );
    assert_eq!(std::fs::read(local.join("down.txt")).unwrap(), b"down");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 원격 폴더를 통째로 내려받으면 같은 이름의 로컬 폴더가 생긴다.
#[test]
fn remote_folder_selection_downloads_the_whole_folder() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_downfold_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(sshd.dir.join("proj/sub")).unwrap();
    std::fs::write(sshd.dir.join("proj/a.txt"), b"aaa").unwrap();
    std::fs::write(sshd.dir.join("proj/sub/b.txt"), b"bbb").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    select_remote(&mut app, "proj");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    wait_for(&mut app, |a| a.task.is_none(), "download finish");
    assert!(app.status.contains("2 downloaded"), "요약: {}", app.status);
    assert_eq!(std::fs::read(local.join("proj/a.txt")).unwrap(), b"aaa");
    assert_eq!(std::fs::read(local.join("proj/sub/b.txt")).unwrap(), b"bbb");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// Alt-P: 파일을 고르고 누르면 반대쪽에서 파일을 고르게 하고, 두 파일을 차이 화면으로 비교한다.
#[test]
fn ctrl_p_compares_two_files_after_picking_the_other_side() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_ctrlp_file_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.rs"), b"let a").unwrap();
    std::fs::write(sshd.dir.join("b.md"), b"# T").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 로컬 목록(Tab)에서 a.rs 를 고르고 Alt-P → 원격 창이 고르기 모드로 바뀐다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    select(&mut app, "a.rs");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    let pick = app.compare_pick.clone().expect("고르기 모드");
    assert!(pick.from_local && !pick.want_dir);
    assert!(app.net_focus, "고르는 쪽(원격 창)으로 포커스가 간다");
    assert!(
        net_status(&app).contains("Select the file"),
        "안내: {}",
        net_status(&app)
    );

    // 폴더(somedir)를 고르면 파일이 아니라고 거부하고 고르기 모드를 유지한다.
    std::fs::create_dir_all(sshd.dir.join("somedir")).unwrap();
    app.remote_list(&sshd.dir.to_string_lossy());
    wait_for(&mut app, net_ready, "refresh");
    select_remote(&mut app, "somedir");
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.compare_pick.is_some(), "종류가 다르면 계속 고르게 한다");
    assert!(
        net_status(&app).contains("Select a file"),
        "안내: {}",
        net_status(&app)
    );

    // b.md 를 고르고 Enter → 두 파일을 좌우 분할 차이 화면으로 비교한다.
    select_remote(&mut app, "b.md");
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.compare_pick.is_none());
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::FileDiff(_)),
        "file diff",
    );
    let (left, right, hunks, rows) = match &app.modal {
        Modal::FileDiff(st) => (
            st.left_title.clone(),
            st.right_title.clone(),
            st.diff.hunks.len(),
            st.diff.rows.len(),
        ),
        _ => unreachable!(),
    };
    assert_eq!((left.as_str(), right.as_str()), ("a.rs", "b.md"));
    // 로컬 코드와 원격 마크다운 모두 뷰어와 같은 색을 입힌다. (26-12-31)
    if let Modal::FileDiff(st) = &mut app.modal {
        st.prepare_colors(0, 10);
        assert_eq!(st.line_runs(true, 0)[0].0, 3, "키워드 let");
        assert!(!st.line_runs(false, 0).is_empty(), "원격 쪽 색");
    }
    assert_eq!(hunks, 1, "한 줄이 다르다");
    assert_eq!(rows, 1, "한 줄짜리 파일 두 개");
    // Esc 로 닫고 다시 Enter — 고르기 모드가 아니라 창이 유지된다(복사가 다시 시작되지 않는다).
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    assert!(
        app.compare_pick.is_some(),
        "Alt-P 는 다시 고르기 모드로 들어간다"
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.compare_pick.is_none(), "Esc 는 고르기 모드를 취소한다");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// Alt-P: 폴더에서 누르면 반대쪽에서도 폴더를 고르게 하고, 두 폴더를 비교한다(올리기 선택 포함).
#[test]
fn ctrl_p_compares_two_folders_after_picking_the_other_side() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_ctrlp_dir_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("proj")).unwrap();
    std::fs::write(local.join("proj/a.txt"), b"new-content").unwrap();
    std::fs::write(local.join("proj/only_local.txt"), b"x").unwrap();
    let remote_proj = sshd.remote_dir("rproj");
    std::fs::write(remote_proj.join("a.txt"), b"old").unwrap();
    std::fs::write(remote_proj.join("only_remote.txt"), b"y").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 원격 창에서 rproj 를 고르고 Alt-P → 로컬 목록에서 폴더를 고르게 한다.
    select_remote(&mut app, "rproj");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    let pick = app.compare_pick.clone().expect("고르기 모드");
    assert!(!pick.from_local && pick.want_dir);
    assert!(!app.net_focus, "고르는 쪽(로컬 목록)으로 포커스가 간다");
    assert!(
        app.status.contains("Select the folder"),
        "안내: {}",
        app.status
    );

    // 파일을 고르면 거부하고, 폴더(proj)를 고르면 비교가 시작된다.
    select(&mut app, "proj");
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.compare_pick.is_none());
    // 옵션 창에서 *.txt 빼기를 끄고 시작한다.
    match &mut app.modal {
        Modal::CompareAsk(st) => st.opts.skip_txt_files = false,
        other => panic!("옵션 창이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Compare(_)),
        "compare",
    );
    let (changed, choose_scope, has_upload, title) = match &app.modal {
        Modal::Compare(st) => (
            st.result.changed,
            st.choose_scope,
            st.upload.is_some(),
            st.title.clone(),
        ),
        _ => unreachable!(),
    };
    assert_eq!(
        changed, 2,
        "a.txt(크기 다름), only_local.txt(로컬만) — only_remote 는 올릴 대상이 아니다"
    );
    assert!(choose_scope, "a 로 올리기 선택");
    assert!(has_upload, "업로드 스냅샷이 고정돼 있다");
    assert!(
        title.contains("proj") && title.contains("rproj"),
        "제목: {title}"
    );

    // a 로 모두 올린다 — 비교할 때의 원본·목적지 스냅샷 그대로(충돌은 덮어쓰기).
    press(
        &mut app,
        crossterm::event::KeyCode::Char('a'),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_task(&mut app);
    assert_eq!(
        std::fs::read(remote_proj.join("a.txt")).unwrap(),
        b"new-content"
    );
    assert!(remote_proj.join("only_local.txt").exists());
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 비교가 도는 중 로컬 선택을 바꾸고 Ctrl-C 를 눌러도 이전 비교 결과로 다른 원본이 올라가지 않는다.
#[test]
fn starting_a_copy_cancels_the_running_compare() {
    use crate::remote_ui::RemotePaneState;
    use crate::ssh::transfer::CompareJob;
    let dir = std::env::temp_dir().join(format!("ndir_cmpsrc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("A")).unwrap();
    std::fs::create_dir_all(dir.join("B")).unwrap();
    std::fs::write(dir.join("A/same.txt"), b"AAAA").unwrap();
    std::fs::write(dir.join("B/same.txt"), b"BBBB").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    let mut def = servers::ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.user = "kyle".to_string();
    app.net_conn = Some(crate::remote_ui::NetConn {
        server: def,
        password: String::new(),
    });
    let mut st = RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
    st.entries = vec![crate::ssh::sftp::RemoteEntry {
        name: "dest".into(),
        is_dir: true,
        is_symlink: false,
        size: 0,
        mtime: None,
    }];
    app.net = Some(st);
    app.net_focus = false;
    let (_tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.compare_job = Some(CompareJob {
        rx,
        cancel: cancel.clone(),
        progress: Default::default(),
    });
    app.compare_ctx = Some(crate::remote_ui::CompareCtx {
        opts: Default::default(),
        right_local: None,
        names: None,
        local_root: dir.join("A"),
        remote_root: "/data/dest".to_string(),
        title: "Compare".to_string(),
        refresh: None,
        checked: None,
    });

    // 비교 중 로컬 선택을 B 로 바꾸고 Ctrl-C.
    app.refresh();
    select(&mut app, "B");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        cancel.load(std::sync::atomic::Ordering::Relaxed),
        "새 복사는 진행 중인 비교를 취소한다"
    );
    assert!(app.compare_job.is_none(), "비교 결과를 버린다");
    assert!(app.compare_ctx.is_none());
    // 확인창에 새 선택(B)이 보이고, Enter(yes) 뒤 업로드 작업이 시작된다.
    match &app.modal {
        Modal::Confirm(st) => {
            assert!(matches!(st.action, crate::app::ConfirmAction::NetUpload));
            assert!(st.message.contains("B/"), "{}", st.message);
        }
        other => panic!("업로드 확인창이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.task.is_some(), "B 를 올리는 작업이 시작된다");
    let h = app.task.as_ref().unwrap();
    assert_eq!(h.title, "Upload");
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// 업로드가 끝나면 원격 목록을 다시 읽어 새 파일이 원격 창에 나타난다.
#[test]
fn upload_refreshes_the_remote_list() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_refresh_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("up.txt"), b"up").unwrap();

    let mut app = setup(&sshd, &local);
    select(&mut app, "up.txt");
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    assert!(
        !app.net
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.name == "up.txt"),
        "올리기 전에는 원격 목록에 없다"
    );

    // 로컬 목록으로 돌아가 Ctrl-C → 업로드 → 완료 뒤 원격 목록 자동 갱신.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    wait_for(
        &mut app,
        |a| a.task.is_none() && net_ready(a),
        "upload finish + remote refresh",
    );
    assert!(
        app.net
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.name == "up.txt"),
        "올린 파일이 원격 창에 보인다: {:?}",
        app.net.as_ref().unwrap().entries
    );

    // 같은 이름을 바꿔 다시 올리면 크기가 갱신된다.
    std::fs::write(local.join("up.txt"), b"updated-content").unwrap();
    app.refresh();
    select(&mut app, "up.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    wait_task(&mut app);
    wait_for(&mut app, net_ready, "remote refresh after overwrite");
    let size = app
        .net
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .find(|e| e.name == "up.txt")
        .map(|e| e.size);
    assert_eq!(size, Some(15), "덮어쓴 뒤 크기: {size:?}");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 폴더 비교가 도는 중 새 파일 비교(Alt-P)를 시작하면 이전 비교가 취소되고,
/// 늦게 도착한 결과가 새 비교 창을 덮지 않는다.
#[test]
fn new_file_compare_cancels_a_running_folder_compare() {
    use crate::remote_ui::{CompareCtx, NetConn, RemotePaneState};
    use crate::ssh::sftp::RemoteEntry;
    use crate::ssh::transfer::CompareJob;
    let dir = std::env::temp_dir().join(format!("ndir_cmpfile_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"aaa").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    let mut def = servers::ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.user = "kyle".to_string();
    app.net_conn = Some(NetConn {
        server: def,
        password: String::new(),
    });
    let mut st = RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
    st.pending = Some((1, "/data".to_string()));
    st.apply_list(
        1,
        "/data",
        Ok(vec![RemoteEntry {
            name: "a.txt".into(),
            is_dir: false,
            is_symlink: false,
            size: 3,
            mtime: Some(1_700_000_000),
        }]),
    );
    app.net = Some(st);
    app.net_focus = true;

    // 이전 폴더 비교가 아직 돌고 있다.
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.compare_job = Some(CompareJob {
        rx,
        cancel: cancel.clone(),
        progress: Default::default(),
    });
    app.compare_ctx = Some(CompareCtx {
        names: None,
        opts: Default::default(),
        right_local: None,
        local_root: dir.clone(),
        remote_root: "/data".to_string(),
        title: "Compare folder".to_string(),
        refresh: None,
        checked: None,
    });

    // 원격 창에서 a.txt 를 고르고 Alt-P → 로컬에서 a.txt 를 고르고 Enter.
    select_remote(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    assert!(app.compare_pick.is_some(), "고르기 모드");
    assert!(!app.net_focus, "고르는 쪽(로컬)으로 포커스");
    select(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );

    assert!(app.compare_pick.is_none());
    assert!(
        cancel.load(std::sync::atomic::Ordering::Relaxed),
        "새 파일 비교는 진행 중인 폴더 비교를 취소한다"
    );
    assert!(app.compare_job.is_none(), "이전 비교 작업을 버린다");
    assert!(app.compare_ctx.is_none());
    // 이 시험에는 원격 세션이 없으므로 차이 화면을 열지 않고 안내만 한다.
    assert!(
        matches!(app.modal, Modal::None),
        "세션이 없으면 창을 열지 않는다: {}",
        modal_name(&app.modal)
    );
    assert!(app.status.contains("Not connected"), "{}", app.status);

    // 이전 폴더 비교 결과가 늦게 도착해도 창이 열리지 않는다.
    let stale = crate::ssh::compare::CompareResult {
        changed: 5,
        ..Default::default()
    };
    let _ = tx.send(Ok(stale));
    assert!(!app.poll_compare(), "버린 작업의 결과는 무시한다");
    assert!(
        matches!(app.modal, Modal::None),
        "폴더 비교 결과로 창이 열리지 않는다: {}",
        modal_name(&app.modal)
    );
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// Alt-P 로 짝을 고르기 시작하는 순간 이전 폴더 비교를 취소한다 —
/// 반대쪽 항목을 아직 고르는 중에 이전 결과가 와도 비교 창이 열리지 않는다.
#[test]
fn ctrl_p_pick_cancels_the_running_compare_immediately() {
    use crate::remote_ui::{CompareCtx, NetConn, RemotePaneState};
    use crate::ssh::sftp::RemoteEntry;
    use crate::ssh::transfer::CompareJob;
    let dir = std::env::temp_dir().join(format!("ndir_pickcmp_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"aaa").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    let mut def = servers::ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.user = "kyle".to_string();
    app.net_conn = Some(NetConn {
        server: def,
        password: String::new(),
    });
    let mut st = RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
    st.pending = Some((1, "/data".to_string()));
    st.apply_list(
        1,
        "/data",
        Ok(vec![RemoteEntry {
            name: "a.txt".into(),
            is_dir: false,
            is_symlink: false,
            size: 3,
            mtime: Some(1_700_000_000),
        }]),
    );
    app.net = Some(st);
    app.net_focus = false; // 로컬 목록에 포커스.

    // 이전 폴더 비교가 아직 돌고 있다.
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.compare_job = Some(CompareJob {
        rx,
        cancel: cancel.clone(),
        progress: Default::default(),
    });
    app.compare_ctx = Some(CompareCtx {
        names: None,
        opts: Default::default(),
        right_local: None,
        local_root: dir.clone(),
        remote_root: "/data".to_string(),
        title: "Compare folder".to_string(),
        refresh: None,
        checked: None,
    });
    if let Some(p) = app.net.as_mut() {
        p.busy = true;
        p.status = "Comparing…".to_string();
    }

    // 로컬 a.txt 에서 Alt-P — 고르기 시작과 동시에 이전 비교가 취소된다.
    select(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    assert!(app.compare_pick.is_some(), "고르기 모드");
    assert!(
        cancel.load(std::sync::atomic::Ordering::Relaxed),
        "고르기 시작과 동시에 이전 비교를 취소한다"
    );
    assert!(app.compare_job.is_none());
    assert!(app.compare_ctx.is_none());
    assert!(
        net_ready(&app),
        "원격 창이 다시 입력을 받는다: {}",
        net_status(&app)
    );

    // 이전 비교 결과가 늦게 도착해도 비교 창이 열리지 않고 고르기 모드가 남는다.
    let stale = crate::ssh::compare::CompareResult {
        changed: 4,
        ..Default::default()
    };
    let _ = tx.send(Ok(stale));
    assert!(!app.poll_compare(), "버린 작업은 무시된다");
    assert!(matches!(app.modal, Modal::None), "비교 창이 열리지 않는다");
    let pick = app.compare_pick.clone().expect("고르기 모드 유지");
    assert!(pick.from_local && !pick.want_dir);

    // 그대로 반대쪽(원격)에서 a.txt 를 고르고 Enter — 세션이 없으면 안내만 하고 창은
    // 열지 않는다(실제 차이 화면은 sshd 시험에서 확인한다).
    select_remote(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.compare_pick.is_none());
    assert!(
        matches!(app.modal, Modal::None),
        "세션이 없으면 창을 열지 않는다: {}",
        modal_name(&app.modal)
    );
    assert!(app.status.contains("Not connected"), "{}", app.status);
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// 원격 창의 폴더 작업(F7 등)이 응답을 기다리는 동안 Alt-P 와 고르기 취소(Esc)를 해도
/// 그 작업의 잠금(busy)은 그대로 유지된다 — 비교 취소는 비교가 소유한 잠금만 푼다.
#[test]
fn ctrl_p_during_a_pending_remote_op_keeps_its_busy_lock() {
    use crate::remote_ui::{NetConn, RemotePaneState};
    let dir = std::env::temp_dir().join(format!("ndir_busyop_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"aaa").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    let mut def = servers::ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.user = "kyle".to_string();
    app.net_conn = Some(NetConn {
        server: def,
        password: String::new(),
    });
    let mut st = RemotePaneState::new("nas", "/data", "/data", &["/".to_string()]);
    st.pending = Some((1, "/data".to_string()));
    st.apply_list(
        1,
        "/data",
        Ok(vec![crate::ssh::sftp::RemoteEntry {
            name: "a.txt".into(),
            is_dir: false,
            is_symlink: false,
            size: 3,
            mtime: Some(1_700_000_000),
        }]),
    );
    // F7 로 새 폴더를 만드는 중 — 응답을 기다리며 busy + refresh_path 가 걸려 있다.
    st.busy = true;
    st.refresh_path = Some("/data".to_string());
    app.net = Some(st);
    app.net_focus = true;

    // 원격 창에서 Alt-P — 고르기 시작이 이전 비교를 취소하지만 이 작업 잠금은 유지.
    select_remote(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    assert!(app.compare_pick.is_some(), "고르기 모드로 들어간다");
    assert!(
        app.net.as_ref().unwrap().busy,
        "대기 중인 원격 작업의 잠금은 유지된다"
    );

    // 짝 고르기를 Esc 로 취소하고 돌아와도 잠금은 그대로다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.compare_pick.is_none(), "Esc 는 고르기 모드를 취소한다");
    assert!(
        app.net.as_ref().unwrap().busy,
        "고르기 취소 뒤에도 작업 잠금 유지"
    );
    // 잠금 중에는 다른 원격 조작 키(Enter 등)가 먹히지 않는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(app.net.as_ref().unwrap().path, "/data", "목록 이동 없음");
    drop(app);
    std::fs::remove_dir_all(&dir).ok();
}

/// 원격 창에서도 Ctrl-R 이름 변경·Ctrl-D 삭제가 로컬 목록과 같은 뜻으로 동작한다.
#[test]
fn remote_pane_renames_and_deletes_with_ctrl_keys() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_netctrld_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(sshd.dir.join("a.txt"), b"aaa").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // Ctrl-R → 이름 입력창(기존 이름이 채워진다) → 지우고 새 이름 → Enter.
    select_remote(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('r'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        matches!(
            app.net.as_ref().unwrap().prompt,
            Some(crate::remote_ui::RemotePrompt::Rename { .. })
        ),
        "Ctrl-R 은 이름 변경 입력창을 연다"
    );
    for _ in 0.."a.txt".len() {
        press(
            &mut app,
            crossterm::event::KeyCode::Backspace,
            crossterm::event::KeyModifiers::NONE,
        );
    }
    for ch in "b.txt".chars() {
        press(
            &mut app,
            crossterm::event::KeyCode::Char(ch),
            crossterm::event::KeyModifiers::NONE,
        );
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |_| sshd.dir.join("b.txt").is_file(), "rename");
    wait_for(&mut app, net_ready, "rename refresh");

    // Ctrl-D → 삭제 확인 팝업(Modal::Confirm) → y.
    select_remote(&mut app, "b.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    match &app.modal {
        Modal::Confirm(st) => {
            assert!(
                matches!(st.action, crate::app::ConfirmAction::RemoteDelete { .. }),
                "Ctrl-D 는 같은 모양의 삭제 확인 팝업을 띄운다"
            );
            assert!(
                st.message.contains("b.txt"),
                "대상이 보인다: {}",
                st.message
            );
        }
        other => panic!("삭제 확인 팝업이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |_| !sshd.dir.join("b.txt").exists(), "delete");
    wait_for(&mut app, net_ready, "delete refresh");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 원격 창 Ctrl-N/Ctrl-K 새 폴더, Ctrl-T 새 파일.
#[test]
fn remote_pane_creates_folder_and_file_with_ctrl_keys() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_netctrln_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // Ctrl-K → 새 폴더 이름 → Enter.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('k'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(matches!(
        app.net.as_ref().unwrap().prompt,
        Some(crate::remote_ui::RemotePrompt::Mkdir { .. })
    ));
    for ch in "made".chars() {
        press(
            &mut app,
            crossterm::event::KeyCode::Char(ch),
            crossterm::event::KeyModifiers::NONE,
        );
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |_| sshd.dir.join("made").is_dir(), "mkdir");
    wait_for(&mut app, net_ready, "mkdir refresh");

    // Ctrl-T → 새 파일 이름 → Enter.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('t'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(matches!(
        app.net.as_ref().unwrap().prompt,
        Some(crate::remote_ui::RemotePrompt::NewFile { .. })
    ));
    for ch in "new.txt".chars() {
        press(
            &mut app,
            crossterm::event::KeyCode::Char(ch),
            crossterm::event::KeyModifiers::NONE,
        );
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |_| sshd.dir.join("new.txt").is_file(), "new file");
    wait_for(&mut app, net_ready, "new file refresh");
    assert_eq!(
        std::fs::metadata(sshd.dir.join("new.txt")).unwrap().len(),
        0
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 원격 창 F2/Ctrl-V 보기 — 원격 파일을 읽어 내부 뷰어로 보여 준다.
#[test]
fn remote_pane_views_a_file_with_f2() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_netview_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(sshd.dir.join("note.txt"), b"hello remote\nsecond line\n").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    select_remote(&mut app, "note.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(2),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |a| a.net.as_ref().is_some_and(|st| st.view.is_some()),
        "remote file view in the server pane",
    );
    assert!(
        matches!(app.modal, Modal::None),
        "서버 창 영역 뷰어다(전체 화면 모달이 아니다)"
    );
    match app.net.as_ref().and_then(|st| st.view.as_ref()) {
        Some(v) => {
            assert_eq!(v.lines[0], "hello remote", "첫 줄: {:?}", v.lines);
            assert_eq!(v.lines[1], "second line");
            assert!(v.title.contains("note.txt"), "제목: {}", v.title);
        }
        None => panic!("서버 창 뷰어가 있어야 한다"),
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 원격 창 Ctrl-S 정렬 순환과 Left/Right 열 이동·PageUp/Down.
#[test]
fn remote_pane_sorts_and_moves_by_column() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_netsort_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(sshd.dir.join("a.z"), b"1").unwrap();
    std::fs::write(sshd.dir.join("z.a"), b"2").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    let order = |a: &App| -> Vec<String> {
        a.net
            .as_ref()
            .unwrap()
            .visible()
            .iter()
            .map(|e| e.name.clone())
            .filter(|n| n == "a.z" || n == "z.a")
            .collect()
    };
    assert_eq!(order(&app), vec!["a.z", "z.a"], "기본은 이름 순");

    // Ctrl-S: Name → Ext — 확장자 순이면 z.a 가 먼저다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('s'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert_eq!(order(&app), vec!["z.a", "a.z"], "확장자 정렬");
    assert!(
        app.net.as_ref().unwrap().status.contains("Sort:Ext"),
        "상태줄: {}",
        app.net.as_ref().unwrap().status
    );

    // Right 는 한 열(행 수)만큼 아래로 — 행 수를 2 로 두면 2칸 내려간다.
    app.hits.net_rows = 2;
    app.net.as_mut().unwrap().sel = 0;
    press(
        &mut app,
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(app.net.as_ref().unwrap().sel, 2, "Right 는 한 열 아래로");
    press(
        &mut app,
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(app.net.as_ref().unwrap().sel, 0, "Left 는 한 열 위로");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 원격 창에서 서버가 못 하는 명령(압축·풀기·찾기·셸 핫키)은 상태줄로 안내한다.
#[test]
fn remote_pane_unsupported_keys_show_a_local_only_notice() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_netunsup_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    for (code, mods, what) in [
        (
            crossterm::event::KeyCode::Char('z'),
            crossterm::event::KeyModifiers::CONTROL,
            "Compress",
        ),
        (
            crossterm::event::KeyCode::Char('e'),
            crossterm::event::KeyModifiers::CONTROL,
            "Extract",
        ),
        (
            crossterm::event::KeyCode::Char('f'),
            crossterm::event::KeyModifiers::CONTROL,
            "Find",
        ),
    ] {
        press(&mut app, code, mods);
        let status = net_status(&app);
        assert!(
            status.contains(what) && status.contains("local list only"),
            "{what} 안내: {status}"
        );
        assert!(app.task.is_none(), "작업을 시작하지 않는다");
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 복사/이동은 창 사이에서 주고받는다 — Ctrl-M 은 올린/내린 뒤 원본을 지운다.
#[test]
fn ctrl_m_moves_files_between_the_panes() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_netmove_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("mv.txt"), b"move me").unwrap();
    std::fs::write(sshd.dir.join("rm.txt"), b"take me").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 로컬 포커스에서 Ctrl-M → 원격으로 이동(올린 뒤 로컬 원본 삭제).
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(!app.net_focus);
    select(&mut app, "mv.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('m'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    wait_task(&mut app);
    wait_for(&mut app, net_ready, "move upload refresh");
    assert_eq!(std::fs::read(sshd.dir.join("mv.txt")).unwrap(), b"move me");
    assert!(!local.join("mv.txt").exists(), "올라간 원본은 지워진다");

    // 원격 포커스에서 Ctrl-M → 로컬로 이동(내린 뒤 원격 원본 삭제).
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.net_focus);
    select_remote(&mut app, "rm.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('m'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    wait_task(&mut app);
    wait_for(&mut app, net_ready, "move download refresh");
    assert_eq!(std::fs::read(local.join("rm.txt")).unwrap(), b"take me");
    assert!(
        !sshd.dir.join("rm.txt").exists(),
        "내려받은 원격 원본은 지워진다"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 같은 장비(테스트 sshd 는 127.0.0.1)에 접속하려 하면 연결하지 않고 같은 곳이라고 알린다.
#[test]
fn local_server_is_refused_without_connecting() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_samehost_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();

    let mut app = setup(&sshd, &local);
    app.allow_local_connect = false;
    app.open_net_window();
    assert!(matches!(app.modal, Modal::ServerPick(_)), "서버 선택 창");
    app.server_pick_accept();
    assert!(app.remote.is_none(), "연결하지 않는다");
    assert!(app.net.is_none(), "네트워크 창을 열지 않는다");
    match &app.modal {
        Modal::ServerPick(st) => {
            assert!(st.status.contains("Same machine"), "안내: {}", st.status);
            assert!(!st.busy, "연결하는 중으로 바뀌지 않는다");
        }
        other => panic!("서버 선택 창이 유지돼야 한다: {}", modal_name(other)),
    }

    // 이름이 localhost 여도 같다.
    let mut def = sshd.trusted_def();
    def.host = "localhost".to_string();
    servers::save(&[def]).unwrap();
    if let Modal::ServerPick(st) = &mut app.modal {
        st.reload();
    }
    app.server_pick_accept();
    assert!(app.remote.is_none(), "localhost 도 연결하지 않는다");
    assert!(
        matches!(&app.modal, Modal::ServerPick(st) if st.status.contains("Same machine")),
        "같은 곳 안내"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 원격 삭제도 표시한 항목이 대상이다 — 커서 항목이 아니다.
#[test]
fn remote_pane_deletes_marked_items_not_the_cursor_item() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_netdelmark_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(sshd.dir.join(name), b"x").unwrap();
    }

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // a.txt, b.txt 를 표시하고 커서는 c.txt 에 둔다.
    for name in ["a.txt", "b.txt"] {
        select_remote(&mut app, name);
        press(
            &mut app,
            crossterm::event::KeyCode::Char(' '),
            crossterm::event::KeyModifiers::NONE,
        );
    }
    select_remote(&mut app, "c.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    let confirm = match &app.modal {
        Modal::Confirm(st) => match &st.action {
            crate::app::ConfirmAction::RemoteDelete { paths } => paths.clone(),
            _ => panic!("삭제 확인 팝업이어야 한다"),
        },
        other => panic!("삭제 확인 팝업이어야 한다: {}", modal_name(other)),
    };
    assert_eq!(confirm.len(), 2, "표시한 두 항목만 대상: {confirm:?}");
    assert!(confirm.iter().all(|p| !p.ends_with("/c.txt")));

    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |_| !sshd.dir.join("a.txt").exists() && !sshd.dir.join("b.txt").exists(),
        "marked delete",
    );
    wait_for(&mut app, net_ready, "delete refresh");
    assert!(
        sshd.dir.join("c.txt").is_file(),
        "커서 항목(표시하지 않은 것)은 지워지지 않는다"
    );
    wait_for(
        &mut app,
        |a| {
            a.net.as_ref().is_some_and(|st| {
                st.entries.iter().any(|e| e.name == "c.txt")
                    && !st.entries.iter().any(|e| e.name == "a.txt")
            })
        },
        "refreshed remote list",
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 여러 항목 삭제가 도는 동안 새로고침(Alt-R)이나 다른 명령(Ctrl-C 등)은 막힌다 —
/// 목록 요청도 보내지 않고 잠금(deleting)도 유지된다.
#[test]
fn multi_delete_blocks_refresh_and_other_remote_commands() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_dellock_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(sshd.dir.join(name), b"x").unwrap();
    }

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 세 항목을 표시하고 Ctrl-D → y (삭제 큐가 서버 응답을 기다리는 중).
    for name in ["a.txt", "b.txt", "c.txt"] {
        select_remote(&mut app, name);
        press(
            &mut app,
            crossterm::event::KeyCode::Char(' '),
            crossterm::event::KeyModifiers::NONE,
        );
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    {
        let st = app.net.as_ref().unwrap();
        assert!(st.deleting, "삭제 큐가 돌고 있다");
        assert!(st.busy, "삭제 중 잠금");
    }

    // 삭제 중 Alt-R — 목록 요청을 보내지 않는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('r'),
        crossterm::event::KeyModifiers::ALT,
    );
    {
        let st = app.net.as_ref().unwrap();
        assert!(
            st.pending.is_none(),
            "삭제 중에는 새로 고침 요청을 보내지 않는다"
        );
        assert!(st.busy && st.deleting, "잠금 유지");
    }
    // 삭제 중 Ctrl-C — 내려받기를 시작하지 않는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        app.task.is_none(),
        "삭제 중에는 다른 작업을 시작하지 않는다"
    );
    assert!(app.net.as_ref().unwrap().deleting);

    // 삭제 중 목록 응답이 와도 잠금은 유지된다(apply_list 는 deleting 을 본다).
    {
        let st = app.net.as_mut().unwrap();
        st.pending = Some((99, st.path.clone()));
        let path = st.path.clone();
        st.apply_list(99, &path, Ok(Vec::new()));
        assert!(st.deleting, "삭제는 계속 진행 중");
        assert!(st.busy, "목록 응답이 와도 삭제가 끝날 때까지 잠금 유지");
    }

    // 큐가 끝나면 잠금이 풀리고 목록이 갱신된다.
    wait_for(&mut app, net_ready, "delete done");
    assert!(!app.net.as_ref().unwrap().deleting);
    wait_for(
        &mut app,
        |a| {
            a.net
                .as_ref()
                .is_some_and(|st| st.entries.iter().all(|e| !e.name.ends_with(".txt")))
        },
        "refreshed remote list",
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 삭제 실패는 항목별 경로와 이유를 보존하고, 목록을 다시 읽은 뒤에도 창으로 보여 준다.
#[cfg(unix)]
#[test]
fn multi_delete_failures_are_reported_after_the_list_refreshes() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_delfail_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    // 읽기 전용 폴더 안의 파일은 지울 수 없다 — 그 폴더 권한 때문에 remove 가 실패한다.
    let ro = sshd.dir.join("ro");
    std::fs::create_dir_all(&ro).unwrap();
    std::fs::write(ro.join("locked.txt"), b"x").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    }

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // ro 폴더로 들어가 locked.txt 를 지운다(권한 때문에 실패한다).
    enter_remote_dir(&mut app, "ro");
    select_remote(&mut app, "locked.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    // 목록을 다시 읽은 뒤 실패 목록이 창으로 뜬다.
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Message(_)),
        "delete failed report",
    );
    match &app.modal {
        Modal::Message(st) => {
            let body = st.lines.join("\n");
            assert!(
                body.contains("locked.txt"),
                "실패한 항목 경로가 보인다: {body}"
            );
            assert!(body.contains(": "), "실패 이유가 함께 보인다: {body}");
        }
        _ => unreachable!(),
    }
    assert!(
        app.net
            .as_ref()
            .is_some_and(|st| st.status.contains("could not be deleted")),
        "상태줄 요약: {}",
        net_status(&app)
    );
    assert!(
        sshd.dir.join("ro/locked.txt").is_file(),
        "지우지 못한 파일은 그대로"
    );

    // 창을 닫으면 목록으로 돌아온다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 원격 다중 삭제가 도는 동안은 양쪽 창의 입력이 모두 막힌다 —
/// 로컬 창으로 전환(Tab)할 수 없고, 로컬 입력창(이름 변경 등)도 열리지 않으며,
/// 로컬에서의 원격 복사·이동(공통 진입점)도 시작되지 않는다.
#[test]
fn multi_delete_blocks_all_input_including_the_local_pane() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_delall_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("b.txt"), b"local b").unwrap();
    std::fs::write(sshd.dir.join("a.txt"), b"a").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 원격 a.txt 를 표시하고 Ctrl-D → y (삭제 큐가 서버 응답을 기다리는 중).
    select_remote(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char(' '),
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.net.as_ref().unwrap().deleting, "삭제가 도는 중");

    // Tab — 로컬 창으로 전환되지 않는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.net_focus, "삭제 중에는 Tab 도 막힌다");
    assert!(matches!(app.modal, Modal::None));
    assert!(app.net.as_ref().unwrap().deleting);

    // 원격 창에서의 이름 변경(Ctrl-R)도 입력창을 열지 않는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('r'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(matches!(app.modal, Modal::None), "입력창이 열리지 않는다");
    assert!(app.net.as_ref().unwrap().prompt.is_none());

    // 로컬 창에 포커스가 있다고 해도(포커스가 옮겨진 상태를 가정) 로컬 키는 모두 막힌다.
    app.net_focus = false;
    for (code, mods) in [
        (
            crossterm::event::KeyCode::Char('r'),
            crossterm::event::KeyModifiers::CONTROL,
        ),
        (
            crossterm::event::KeyCode::Char('n'),
            crossterm::event::KeyModifiers::CONTROL,
        ),
        (
            crossterm::event::KeyCode::F(7),
            crossterm::event::KeyModifiers::NONE,
        ),
        (
            crossterm::event::KeyCode::F(6),
            crossterm::event::KeyModifiers::NONE,
        ),
    ] {
        press(&mut app, code, mods);
        assert!(
            matches!(app.modal, Modal::None),
            "삭제 중에는 로컬 입력창이 열리지 않는다"
        );
    }
    // 로컬에서의 원격 이동/복사 — 키로도, 공통 진입점으로도 시작되지 않는다.
    select(&mut app, "b.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('w'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        app.task.is_none(),
        "삭제 중에는 원격 이동을 시작하지 않는다"
    );
    app.begin_net_copy(false);
    assert!(app.task.is_none(), "공통 진입점도 막힌다");
    app.begin_net_copy(true);
    assert!(app.task.is_none());
    assert!(
        app.status.contains("Remote delete in progress"),
        "안내: {}",
        app.status
    );

    // 삭제가 끝나면 다시 입력을 받는다.
    wait_for(&mut app, net_ready, "delete done");
    assert!(!app.net.as_ref().unwrap().deleting);
    assert!(!sshd.dir.join("a.txt").exists());
    app.net_focus = true;
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(!app.net_focus, "삭제가 끝나면 Tab 으로 로컬로 갈 수 있다");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 삭제 실패 보고가 도착했을 때 다른 입력 창이 떠 있으면 그 창을 덮지 않고
/// 위에 겹쳐 띄우며, 닫으면 입력하던 화면으로 돌아간다.
#[cfg(unix)]
#[test]
fn delete_failed_report_preserves_an_open_local_input() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_delkeep_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    let ro = sshd.dir.join("ro");
    std::fs::create_dir_all(&ro).unwrap();
    std::fs::write(ro.join("locked.txt"), b"x").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    }

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    enter_remote_dir(&mut app, "ro");

    select_remote(&mut app, "locked.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    // 삭제가 도는 동안 로컬에서 이름 변경 입력창을 연 상태를 가정한다(입력은 막혀 있지만
    // 실패 보고가 화면을 덮지 않는지 확인한다).
    app.modal = Modal::Input(crate::app::InputState::new(
        crate::app::InputKind::Rename {
            path: local.join("x.txt"),
            mcd: false,
        },
        "Rename to",
        "typing...",
    ));

    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Message(_)),
        "delete failed report",
    );
    assert!(
        app.return_modal.is_some(),
        "입력하던 화면이 복귀 대상으로 남는다"
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::Input(st) => assert_eq!(st.text, "typing...", "입력 내용이 보존된다"),
        other => panic!("입력 창으로 돌아와야 한다: {}", modal_name(other)),
    }
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 원격 다중 삭제가 도는 동안은 마우스 명령 표시줄 클릭·휠·오른쪽 클릭도 모두 무시되고,
/// 전역 종료 키(Ctrl-X, handle_quit_key)도 종료하지 않는다.
#[test]
fn multi_delete_blocks_mouse_and_the_global_quit_key() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_delmouse_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"a").unwrap();
    std::fs::write(local.join("b.txt"), b"b").unwrap();
    std::fs::write(sshd.dir.join("x.txt"), b"x").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    select_remote(&mut app, "x.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char(' '),
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.net.as_ref().unwrap().deleting, "삭제가 도는 중");

    // 화면을 그리지 않아 클릭 영역이 없다 — 명령 표시줄 칸을 직접 심어 확인한다.
    app.hits.actions = vec![(
        ratatui::layout::Rect::new(0, 10, 12, 1),
        crate::app::ActionHit::Rename,
    )];
    app.hits.fkeys = vec![(
        ratatui::layout::Rect::new(20, 0, 6, 1),
        crate::app::KeyHit::Plain(7),
    )];
    let before_sel = app.sel;
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 2,
        row: 10,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert!(
        matches!(app.modal, Modal::None),
        "삭제 중에는 표시줄 클릭으로 이름 변경 입력창이 열리지 않는다"
    );
    assert!(app.run_request.is_none(), "핫키도 실행되지 않는다");
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: 2,
        row: 10,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert!(matches!(app.modal, Modal::None), "오른쪽 클릭도 무시");
    assert!(app.net.is_some(), "네트워크 창은 그대로");
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 2,
        row: 10,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert_eq!(app.sel, before_sel, "휠 스크롤도 막힌다");

    // 전역 종료 키(Ctrl-X) — 삭제 중에는 바로 종료하지 않고 종료 확인창을 띄운다
    // (진행 중 작업 이름을 보여 주고 확인을 받는다). 확인창이 떠 있으면 삭제 응답 처리도
    // 미뤄진다 — 확인창을 닫아야(취소) 삭제가 이어서 끝난다.
    let ctrl_x = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('x'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        !app.handle_quit_key(ctrl_x),
        "삭제 중에는 Ctrl-X 로 바로 종료하지 않는다"
    );
    assert!(
        app.quit_confirm_open(),
        "진행 중 작업이 있으면 종료 확인창이 뜬다"
    );
    assert!(!app.should_quit, "확인 전에는 종료 표시가 서지 않는다");
    // 확인창을 Esc 로 취소하면 삭제가 이어서 끝난다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(!app.quit_confirm_open(), "Esc 는 종료 확인창을 닫는다");
    assert!(!app.should_quit, "취소하면 종료하지 않는다");

    // 삭제가 끝나면 마우스·종료 키가 다시 동작한다.
    wait_for(&mut app, net_ready, "delete done");
    assert!(!app.net.as_ref().unwrap().deleting);
    assert!(
        app.handle_quit_key(ctrl_x),
        "삭제가 끝나면 Ctrl-X 가 종료 키로 동작한다"
    );
    app.hits.actions = vec![(
        ratatui::layout::Rect::new(0, 10, 12, 1),
        crate::app::ActionHit::Rename,
    )];
    select(&mut app, "a.txt");
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 2,
        row: 10,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert!(
        matches!(app.modal, Modal::Input(_)),
        "삭제가 끝나면 표시줄 클릭이 동작한다: {}",
        modal_name(&app.modal)
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 삭제 실패 창을 마우스 오른쪽 버튼으로 닫아도 Esc 와 같이 아래 입력창이 복원된다.
#[cfg(unix)]
#[test]
fn right_click_on_delete_failed_restores_the_open_input() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_delrclick_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    let ro = sshd.dir.join("ro");
    std::fs::create_dir_all(&ro).unwrap();
    std::fs::write(ro.join("locked.txt"), b"x").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    }

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    enter_remote_dir(&mut app, "ro");

    select_remote(&mut app, "locked.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    app.modal = Modal::Input(crate::app::InputState::new(
        crate::app::InputKind::Rename {
            path: local.join("x.txt"),
            mcd: false,
        },
        "Rename to",
        "kept text",
    ));
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Message(_)),
        "delete failed report",
    );
    // 마우스 오른쪽 버튼으로 닫는다 — Esc 와 같이 입력 창이 돌아와야 한다.
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: 5,
        row: 5,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    match &app.modal {
        Modal::Input(st) => assert_eq!(st.text, "kept text", "입력 내용이 보존된다"),
        other => panic!("입력 창으로 돌아와야 한다: {}", modal_name(other)),
    }
    assert!(
        app.return_modal.is_none(),
        "복귀 대상을 비운다(뒤처리 누수 없음)"
    );
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 서버 창 Shift-D — 서버 드라이브/볼륨 목록을 열고 Enter 로 그 드라이브로 이동한다.
#[test]
fn shift_d_opens_the_server_drive_list() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_netdrive_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(sshd.dir.join("dest/sub")).unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    press(
        &mut app,
        crossterm::event::KeyCode::Char('D'),
        crossterm::event::KeyModifiers::SHIFT,
    );
    match &app.modal {
        Modal::RemoteDrives(st) => assert!(
            !st.items.is_empty(),
            "서버 드라이브 목록이 있어야 한다: {:?}",
            st.items
        ),
        other => panic!("서버 드라이브 목록 창이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None), "Esc 로 닫는다");

    // 다시 열어 Enter — 서버의 기준 드라이브(/)로 이동한다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('D'),
        crossterm::event::KeyModifiers::SHIFT,
    );
    let target = match &app.modal {
        Modal::RemoteDrives(st) => st.items[st.sel].clone(),
        other => panic!("드라이브 목록: {}", modal_name(other)),
    };
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, net_ready, "drive listing");
    assert_eq!(
        app.net.as_ref().unwrap().path,
        crate::ssh::normalize_remote(&target),
        "고른 드라이브로 이동"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 서버 창 Shift-F — 서버 폴더 트리 고르기: 폴더로 내려가 Enter 로 그 폴더로 이동한다.
#[test]
fn shift_f_opens_the_server_folder_tree_picker() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_nettree_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(sshd.dir.join("dest/deep")).unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    press(
        &mut app,
        crossterm::event::KeyCode::Char('F'),
        crossterm::event::KeyModifiers::SHIFT,
    );
    assert!(
        matches!(app.modal, Modal::RemoteTreePick(_)),
        "서버 폴더 트리 창이 열린다: {}",
        modal_name(&app.modal)
    );
    // 기준 폴더 목록 응답을 기다린다.
    wait_for(
        &mut app,
        |a| matches!(&a.modal, Modal::RemoteTreePick(st) if !st.busy()),
        "tree root listing",
    );
    // 기준 폴더(서버 remote_dir)가 선택돼 있고 자식 dest 가 있다 → Down 으로 고르고 Enter.
    let (root_path, child_visible) = match &app.modal {
        Modal::RemoteTreePick(st) => (
            st.tree.selected_path().unwrap_or_default(),
            st.tree
                .visible_rows()
                .iter()
                .any(|r| st.tree.nodes[r.id].name == "dest"),
        ),
        _ => unreachable!(),
    };
    assert_eq!(
        root_path,
        crate::ssh::normalize_remote(&sshd.dir.to_string_lossy()),
        "기준 폴더가 선택돼 있다"
    );
    assert!(child_visible, "dest 폴더가 트리에 보인다");
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None), "고르면 창이 닫힌다");
    wait_for(&mut app, net_ready, "moved listing");
    assert_eq!(
        app.net.as_ref().unwrap().path,
        crate::ssh::normalize_remote(&sshd.dir.join("dest").to_string_lossy()),
        "고른 폴더로 원격 창이 이동한다"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// F2 뷰어는 그 창 영역에만 열린다 — 로컬/서버 각각 따로 열고 Tab 으로 오가며,
/// Esc 는 그 창 뷰어만 닫는다(다른 창은 그대로).
#[test]
fn f2_opens_a_viewer_in_its_own_pane_and_tab_switches() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_paneview_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("local.txt"), b"local content\n").unwrap();
    std::fs::write(sshd.dir.join("remote.txt"), b"remote content\n").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 로컬 창에서 F2 → 로컬 창 영역 뷰어(모달 아님).
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(!app.net_focus, "로컬 창으로");
    select(&mut app, "local.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(2),
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None), "전체 화면 모달이 아니다");
    assert!(app.local_view.is_some(), "로컬 창 뷰어가 열린다");
    assert_eq!(app.local_view.as_ref().unwrap().lines[0], "local content");

    // Tab → 서버 창으로 포커스만 옮기고 로컬 뷰어는 그대로 남는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.net_focus, "서버 창으로");
    assert!(app.local_view.is_some(), "로컬 뷰어는 남는다");

    // 서버 창에서 F2 → 서버 파일이 서버 창 뷰어로 열린다(로컬 뷰어와 따로).
    select_remote(&mut app, "remote.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(2),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |a| a.net.as_ref().is_some_and(|st| st.view.is_some()),
        "server pane viewer",
    );
    assert_eq!(
        app.net.as_ref().unwrap().view.as_ref().unwrap().lines[0],
        "remote content"
    );
    assert!(app.local_view.is_some(), "두 창에 각각 뷰어가 열려 있다");

    // Esc → 지금 포커스(서버) 창의 뷰어만 닫힌다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        app.net.as_ref().unwrap().view.is_none(),
        "서버 창 뷰어만 닫힌다"
    );
    assert!(app.local_view.is_some(), "로컬 창 뷰어는 남는다");
    assert!(app.net.is_some(), "네트워크 창은 그대로");

    // Tab → 로컬로 돌아가 Esc → 로컬 뷰어가 닫히고 목록으로.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(!app.net_focus);
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.local_view.is_none(), "로컬 창 뷰어가 닫힌다");
    assert!(app.net.is_some(), "네트워크 창은 그대로");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 서버 창의 기능키는 설정된 hotkey 를 실행한다 — F3(nano 같은 편집 명령)이면 원격 파일을
/// 임시로 받아 명령을 돌리고, 내용이 바뀌면 서버로 되올린다.
#[test]
fn server_pane_hotkey_edits_a_remote_file_and_uploads_the_change() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_nethotkey_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(sshd.dir.join("note.txt"), b"original").unwrap();

    let mut app = setup(&sshd, &local);
    // F3 슬롯에 편집 명령 — 임시 파일(%f)에 쓴다.
    app.cfg.hotkeys[2] = "printf edited > %f".to_string();
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    select_remote(&mut app, "note.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(3),
        crossterm::event::KeyModifiers::NONE,
    );
    // 원격 파일을 읽어 임시 파일로 만든 뒤 명령을 실행하도록 요청이 선다.
    wait_for(
        &mut app,
        |a| a.run_request.is_some(),
        "remote edit command request",
    );
    let req = app.run_request.take().expect("명령 요청");
    assert!(
        req.cmd.contains("ndir-edit-") && req.cmd.contains("note.txt"),
        "임시 파일 경로로 확장돼야 한다: {}",
        req.cmd
    );
    // 실제 명령을 실행하고(메인 루프의 run_pending 과 같은 일) 되올리기 단계로 간다.
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(&req.cmd)
        .status()
        .expect("명령 실행");
    assert!(status.success(), "편집 명령: {}", req.cmd);
    app.finish_remote_edit();
    assert!(app.task.is_some(), "되올리기 작업이 시작된다");
    wait_task(&mut app);
    wait_for(&mut app, net_ready, "upload refresh");
    assert_eq!(
        std::fs::read(sshd.dir.join("note.txt")).unwrap(),
        b"edited",
        "바뀐 내용이 서버로 되올라간다(덮어쓰기 확인 없이)"
    );

    // 바뀌지 않으면 되올리지 않는다.
    app.cfg.hotkeys[2] = "true %f".to_string();
    select_remote(&mut app, "note.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(3),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |a| a.run_request.is_some(),
        "remote edit command request (no change)",
    );
    let req = app.run_request.take().expect("명령 요청");
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(&req.cmd)
        .status()
        .expect("명령 실행");
    assert!(status.success());
    app.finish_remote_edit();
    assert!(app.task.is_none(), "바뀌지 않았으면 업로드하지 않는다");
    assert!(app.status.contains("No changes"), "안내: {}", app.status);
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 빈 hotkey 슬롯의 기능키를 서버 창에서 누르면 (로컬처럼) 명령 입력창을 연다.
#[test]
fn server_pane_empty_hotkey_prompts_for_a_command() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_nethkempty_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();

    let mut app = setup(&sshd, &local);
    app.cfg.hotkeys[4] = String::new();
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    press(
        &mut app,
        crossterm::event::KeyCode::F(5),
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::Input(st) => assert!(
            matches!(st.kind, crate::app::InputKind::Hotkey(_)),
            "hotkey 입력창이어야 한다"
        ),
        other => panic!("명령 입력창이 열려야 한다: {}", modal_name(other)),
    }
    assert!(app.status.contains("F5 has no command"), "{}", app.status);
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// GUI 편집기(완료를 확인할 수 없는 명령)로 편집하면 수정본을 보존하고 자동 업로드를
/// 하지 않는다고 알린다 — 예전에는 명령이 바로 끝나 임시 파일을 지워 버렸다.
#[test]
fn remote_edit_keeps_the_copy_for_a_gui_editor() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_editgui_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(sshd.dir.join("note.txt"), b"original").unwrap();

    let mut app = setup(&sshd, &local);
    app.cfg.hotkeys[2] = "xdg-open %f".to_string();
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    select_remote(&mut app, "note.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(3),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |a| a.run_request.is_some(), "edit request");
    let _req = app.run_request.take().expect("명령 요청");
    let temp_file = app
        .edit_after
        .as_ref()
        .expect("편집 대기 상태")
        .temp_file
        .clone();
    assert!(temp_file.is_file(), "임시 파일이 만들어진다");
    // GUI 명령은 편집기가 창을 열어 둔 채 명령만 먼저 끝난다 — 변경이 없다고 임시 파일을
    // 지우면 안 된다.
    app.finish_remote_edit();
    assert!(
        temp_file.is_file(),
        "GUI 편집기에서는 수정본을 보존한다: {}",
        temp_file.display()
    );
    assert!(
        app.status.contains("GUI editor") && app.status.contains("kept at"),
        "안내: {}",
        app.status
    );
    assert!(app.task.is_none(), "자동 업로드를 시작하지 않는다");
    let _ = std::fs::remove_dir_all(temp_file.parent().unwrap());
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 되올리기에 실패하면 수정본을 보존하고 경로를 알린다 — 다음 편집은 자기만의 임시 폴더를
/// 쓰고, 다른 파일을 변경 없이 닫아도 보존한 수정본이 지워지지 않는다.
#[cfg(unix)]
#[test]
fn remote_edit_failure_keeps_the_copy_and_later_edits_use_their_own_folder() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_editfail_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(sshd.dir.join("a.txt"), b"a original").unwrap();
    std::fs::write(sshd.dir.join("b.txt"), b"b original").unwrap();
    // 원격 폴더를 읽기 전용으로 만들어 되올리기가 실패하게 한다.
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sshd.dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    }

    let mut app = setup(&sshd, &local);
    app.cfg.hotkeys[2] = "printf edited > %f".to_string();
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 1) a.txt 편집 → 되올리기 실패 → 수정본 보존 + 경로 안내.
    select_remote(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(3),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |a| a.run_request.is_some(), "edit request a");
    let req = app.run_request.take().expect("명령 요청 a");
    assert!(std::process::Command::new("sh")
        .arg("-c")
        .arg(&req.cmd)
        .status()
        .unwrap()
        .success());
    let first_temp = app.edit_after.as_ref().unwrap().temp_file.clone();
    app.finish_remote_edit();
    assert!(app.task.is_some(), "되올리기를 시작한다");
    wait_task(&mut app);
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Message(_)),
        "upload failed report",
    );
    assert!(
        app.status.contains("kept at") && app.status.contains(&first_temp.display().to_string()),
        "실패 안내: {}",
        app.status
    );
    assert_eq!(
        std::fs::read(&first_temp).unwrap(),
        b"edited",
        "실패한 수정본이 보존된다"
    );

    // 2) 같은 이름 a.txt 를 다시 편집해도 첫 수정본이 덮이지 않는다(편집마다 다른 폴더).
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, net_ready, "refresh after failed upload");
    app.cfg.hotkeys[2] = "true %f".to_string();
    select_remote(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(3),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |a| a.run_request.is_some(), "edit request a2");
    let req = app.run_request.take().expect("명령 요청 a2");
    assert!(std::process::Command::new("sh")
        .arg("-c")
        .arg(&req.cmd)
        .status()
        .unwrap()
        .success());
    let second_temp = app.edit_after.as_ref().unwrap().temp_file.clone();
    assert_ne!(first_temp, second_temp, "편집마다 독립된 임시 위치");
    assert_eq!(
        std::fs::read(&first_temp).unwrap(),
        b"edited",
        "같은 이름을 다시 열어도 첫 수정본이 덮이지 않는다"
    );
    // 바꾸지 않고 닫는다 → 이 편집의 임시 파일만 지워진다.
    app.finish_remote_edit();
    assert!(app.status.contains("No changes"), "{}", app.status);
    assert!(!second_temp.exists(), "그 편집의 임시 파일은 정리된다");
    assert!(
        first_temp.is_file(),
        "보존한 실패 수정본은 다른 편집의 정리로 지워지지 않는다"
    );

    // 3) 다른 파일 b.txt 를 변경 없이 닫아도 보존한 수정본은 그대로다.
    select_remote(&mut app, "b.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::F(3),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |a| a.run_request.is_some(), "edit request b");
    let req = app.run_request.take().expect("명령 요청 b");
    assert!(std::process::Command::new("sh")
        .arg("-c")
        .arg(&req.cmd)
        .status()
        .unwrap()
        .success());
    let third_temp = app.edit_after.as_ref().unwrap().temp_file.clone();
    app.finish_remote_edit();
    assert!(app.status.contains("No changes"), "{}", app.status);
    assert!(!third_temp.exists(), "b.txt 편집의 임시 파일만 정리");
    assert!(
        first_temp.is_file(),
        "다른 파일을 닫아도 보존한 수정본은 남는다"
    );
    let _ = std::fs::remove_dir_all(first_temp.parent().unwrap());
    let _ = std::fs::remove_dir_all(third_temp.parent().unwrap());
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sshd.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 목록 요청 번호는 세션 전체가 함께 쓴다 — 트리 창을 닫은 뒤의 일반 목록 갱신이 트리
/// 요청과 같은 번호를 쓰지 않아, 늦게 온 트리 응답이 일반 목록에 섞이지 않는다.
#[test]
fn tree_pick_and_pane_list_share_one_request_number_sequence() {
    use crate::ssh::session::RemoteEvent;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_reqid_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(sshd.dir.join("realdir")).unwrap();
    std::fs::write(sshd.dir.join("real.txt"), b"x").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // Shift-F — 트리 창이 목록을 요청한다(아직 응답 전).
    press(
        &mut app,
        crossterm::event::KeyCode::Char('F'),
        crossterm::event::KeyModifiers::SHIFT,
    );
    let tree_id = match &app.modal {
        Modal::RemoteTreePick(st) => st.pending.as_ref().expect("트리 목록 요청").0,
        other => panic!("트리 창이어야 한다: {}", modal_name(other)),
    };
    // 응답이 오기 전에 Esc 로 닫고, 곧바로 일반 목록을 다시 요청한다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None), "트리를 닫았다");
    let path = app.net.as_ref().unwrap().path.clone();
    app.remote_list(&path);
    let pane_id = app
        .net
        .as_ref()
        .unwrap()
        .pending
        .as_ref()
        .expect("일반 목록 요청")
        .0;
    assert_ne!(
        pane_id, tree_id,
        "트리 요청과 일반 목록 요청이 같은 번호를 쓰면 응답이 섞인다"
    );

    // 세션 이벤트를 직접 주입한다(늦게 온 트리 응답 → 무시, 일반 응답 → 반영).
    let (tx, rx) = std::sync::mpsc::channel();
    app.remote.as_mut().unwrap().rx = rx;
    let _ = tx.send(RemoteEvent::Listed {
        id: tree_id,
        result: Ok(vec![crate::ssh::sftp::RemoteEntry {
            name: "tree_only_dir".into(),
            is_dir: true,
            is_symlink: false,
            size: 0,
            mtime: None,
        }]),
    });
    app.poll_remote();
    {
        let st = app.net.as_ref().unwrap();
        assert!(
            !st.entries.iter().any(|e| e.name == "tree_only_dir"),
            "늦게 온 트리 응답은 일반 목록에 반영되지 않는다: {:?}",
            st.entries
        );
        assert!(
            st.pending.is_some(),
            "일반 목록 요청은 아직 응답을 기다린다"
        );
        assert!(st.busy, "잠금 유지");
    }
    let _ = tx.send(RemoteEvent::Listed {
        id: pane_id,
        result: Ok(vec![crate::ssh::sftp::RemoteEntry {
            name: "real.txt".into(),
            is_dir: false,
            is_symlink: false,
            size: 1,
            mtime: None,
        }]),
    });
    app.poll_remote();
    {
        let st = app.net.as_ref().unwrap();
        assert!(
            st.entries.iter().any(|e| e.name == "real.txt"),
            "일반 목록 응답이 반영된다: {:?}",
            st.entries
        );
        assert!(!st.busy, "응답 뒤 잠금 해제");
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 파일 비교(차이 화면): F3 다음 차이, F4 이전 차이로 옮겨 다니고 Esc 로 닫는다.
#[test]
fn file_diff_navigates_between_hunks_with_f3_f4() {
    let local = std::env::temp_dir().join(format!("ndir_diffnav_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"1\n2\n3\n4\n5\n").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.refresh();
    app.modal = Modal::FileDiff(crate::diff::DiffState::new(
        "a.txt",
        "b.txt",
        b"alpha\nbeta\ngamma\ndelta\nepsilon\n",
        b"alpha\nBETA\ngamma\ndelta\nEPSILON\n",
    ));
    app.hits.diff_h = 10;
    assert!(
        matches!(app.modal, Modal::FileDiff(_)),
        "차이 화면이 열려 있다"
    );
    // 처음엔 첫 묶음(0). F3 → 다음 묶음.
    press(
        &mut app,
        crossterm::event::KeyCode::F(3),
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::FileDiff(st) => assert_eq!(st.cur_hunk, 1, "F3 는 다음 차이로"),
        other => panic!("차이 화면이어야 한다: {}", modal_name(other)),
    }
    // F4 → 이전 묶음.
    press(
        &mut app,
        crossterm::event::KeyCode::F(4),
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::FileDiff(st) => assert_eq!(st.cur_hunk, 0, "F4 는 이전 차이로"),
        other => panic!("차이 화면이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(app.modal, Modal::None),
        "Esc 는 차이 화면을 닫는다"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 네트워크 창이 닫혀 있을 때 Alt-P — 파일/폴더 모두 NCD(폴더 고르기)가 먼저 열린다.
/// 파일이면 고른 폴더의 파일 목록에서 파일을 골라 비교하고, 폴더면 고른 폴더와 바로 비교한다.
#[test]
fn alt_p_without_the_network_window_compares_local_files_and_folders() {
    let local = std::env::temp_dir().join(format!("ndir_altplocal_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("dirA")).unwrap();
    std::fs::create_dir_all(local.join("dirB")).unwrap();
    std::fs::write(local.join("a.txt"), b"a1\na2\n").unwrap();
    std::fs::write(local.join("b.txt"), b"b1\nb2\n").unwrap();
    std::fs::write(local.join("dirA/x.txt"), b"x").unwrap();
    std::fs::write(local.join("dirB/x.txt"), b"xx").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.refresh();

    // 파일 a.txt 에서 Alt-P → NCD(폴더 고르기, ComparePickFile 모드)가 열린다.
    select(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    match &app.modal {
        Modal::ChooseDir(st) => assert!(
            matches!(st.mode, crate::app::ChooseDirMode::ComparePickFile { .. }),
            "파일 비교용 폴더 고르기 창이어야 한다"
        ),
        other => panic!("폴더 고르기 창이어야 한다: {}", modal_name(other)),
    }
    // 현재 폴더(lo)를 Enter 로 고르면 그 폴더의 파일 목록에서 대상 파일을 고른다.
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::LocalFilePick(st) => {
            assert_eq!(st.source_name, "a.txt");
            assert_eq!(st.folder, local, "고른 폴더");
            assert!(
                st.items.iter().all(|(n, _, _)| n != "a.txt"),
                "자기 자신은 목록에 없다: {:?}",
                st.items
            );
            assert!(st.items.iter().any(|(n, _, _)| n == "b.txt"));
        }
        other => panic!("파일 고르기 창이어야 한다: {}", modal_name(other)),
    }
    // b.txt 를 골라 Enter → 차이 화면.
    let pos = match &app.modal {
        Modal::LocalFilePick(st) => st.items.iter().position(|(n, _, _)| n == "b.txt").unwrap(),
        _ => unreachable!(),
    };
    if let Modal::LocalFilePick(st) = &mut app.modal {
        st.sel = pos;
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::FileDiff(st) => {
            assert_eq!(st.left_title, "a.txt");
            assert_eq!(st.right_title, "b.txt");
            assert_eq!(st.diff.hunks.len(), 1, "두 줄 모두 다르다(한 묶음)");
            assert_eq!(st.diff.rows.len(), 2);
        }
        other => panic!("차이 화면이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));

    // 폴더 dirA 에서 Alt-P → NCD(폴더 고르기, CompareFolder) → dirB 를 고르면 두 폴더 비교.
    select(&mut app, "dirA");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    match &app.modal {
        Modal::ChooseDir(st) => assert!(
            matches!(st.mode, crate::app::ChooseDirMode::CompareFolder { .. }),
            "폴더 비교 고르기 창"
        ),
        other => panic!("폴더 고르기 창이어야 한다: {}", modal_name(other)),
    }
    // 트리에서 dirB 를 골라 Enter(현재 폴더가 펼쳐져 있어 dirB 가 보인다).
    if let Modal::ChooseDir(st) = &mut app.modal {
        let rows = st.tree.visible();
        if let Some(pos) = rows.iter().position(|r| r.path.ends_with("dirB")) {
            st.tree.sel = pos;
        }
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Compare(_)),
        "compare",
    );
    match &app.modal {
        Modal::Compare(st) => {
            assert!(!st.choose_scope, "로컬끼리 비교는 업로드 선택이 없다");
            assert!(st.upload.is_none(), "업로드 스냅샷 없음");
            assert!(st.result.changed >= 1, "x.txt 크기가 다르다");
            assert!(
                st.title.contains("dirA") && st.title.contains("dirB"),
                "{}",
                st.title
            );
        }
        other => panic!("폴더 비교 창이어야 한다: {}", modal_name(other)),
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// Alt-P 원격 파일 비교 — 마지막 개행 유무와 잘못된 UTF-8 바이트 차이도 실제로 드러난다.
#[test]
fn alt_p_remote_diff_keeps_line_endings_and_invalid_utf8() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_diffedge_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    // 마지막 개행만 다른 파일, NUL 없이 잘못된 UTF-8 바이트만 다른 파일.
    std::fs::write(local.join("note.txt"), b"hello\n").unwrap();
    std::fs::write(sshd.dir.join("note.txt"), b"hello").unwrap();
    std::fs::write(local.join("bad.dat"), b"x\x80y\n").unwrap();
    std::fs::write(sshd.dir.join("bad.dat"), b"x\x81y\n").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");

    // 1) note.txt — 개행 유무 차이.
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    select(&mut app, "note.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    assert!(app.compare_pick.is_some(), "고르기 모드");
    select_remote(&mut app, "note.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::FileDiff(_)),
        "diff for trailing newline",
    );
    match &app.modal {
        Modal::FileDiff(st) => {
            assert_eq!(st.diff.hunks.len(), 1, "개행 차이는 차이다");
            let row = &st.diff.rows[0];
            assert_eq!(row.left.as_ref().unwrap().1, "hello");
            assert_eq!(row.right.as_ref().unwrap().1, "hello∎", "개행 없음 표시");
        }
        _ => unreachable!(),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));

    // 2) bad.dat — 0x80 과 0x81 은 다른 바이트다(손실 없이 표시).
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );
    select(&mut app, "bad.dat");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    select_remote(&mut app, "bad.dat");
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::FileDiff(_)),
        "diff for invalid utf8",
    );
    match &app.modal {
        Modal::FileDiff(st) => {
            assert_eq!(st.diff.hunks.len(), 1, "0x80 과 0x81 은 다른 줄이다");
            let row = &st.diff.rows[0];
            assert_eq!(row.left.as_ref().unwrap().1, "x\\x80y");
            assert_eq!(row.right.as_ref().unwrap().1, "x\\x81y");
        }
        _ => unreachable!(),
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// Alt-P 파일 비교 — NCD 에서 **다른 폴더**를 열면 그 폴더의 파일 목록이 나오고,
/// 그 파일을 골라 Enter 하면 원래 파일과 그 파일을 비교한다.
#[test]
fn alt_p_file_compare_can_pick_a_file_in_another_folder() {
    let local = std::env::temp_dir().join(format!("ndir_altpother_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("sub")).unwrap();
    std::fs::write(local.join("a.txt"), b"one\ntwo\n").unwrap();
    std::fs::write(local.join("sub/other.txt"), b"one\nTWO\n").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.refresh();

    select(&mut app, "a.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    assert!(
        matches!(&app.modal, Modal::ChooseDir(st) if matches!(st.mode, crate::app::ChooseDirMode::ComparePickFile { .. })),
        "NCD(폴더 고르기)가 열려야 한다: {}",
        modal_name(&app.modal)
    );
    // 트리에서 sub 폴더를 골라 Enter → 그 폴더의 파일 목록.
    if let Modal::ChooseDir(st) = &mut app.modal {
        let rows = st.tree.visible();
        if let Some(pos) = rows.iter().position(|r| r.path.ends_with("sub")) {
            st.tree.sel = pos;
        }
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::LocalFilePick(st) => {
            assert_eq!(st.folder, local.join("sub"), "고른 폴더의 파일 목록");
            assert_eq!(st.items.len(), 1, "그 폴더의 파일 하나: {:?}", st.items);
            assert_eq!(st.items[0].0, "other.txt");
        }
        other => panic!("파일 고르기 창이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::FileDiff(st) => {
            assert_eq!(st.left_title, "a.txt");
            assert_eq!(st.right_title, "other.txt");
            assert_eq!(st.diff.hunks.len(), 1);
            assert_eq!(st.diff.rows[1].left.as_ref().unwrap().1, "two");
            assert_eq!(st.diff.rows[1].right.as_ref().unwrap().1, "TWO");
        }
        other => panic!("차이 화면이어야 한다: {}", modal_name(other)),
    }
    // Esc 로 닫으면 목록으로 돌아온다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 파일 고르기 창 — 이름(알파벳) 순으로 정렬되고, 첫 글자를 누르면 그 글자로 점프하며
/// 같은 글자를 또 누르면 다음 파일로 넘어간다. `.` 로 숨김 파일을 보이거나 숨긴다.
#[test]
fn file_pick_lists_in_name_order_and_jumps_by_letter() {
    let local = std::env::temp_dir().join(format!("ndir_picksort_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("sub")).unwrap();
    std::fs::write(local.join("zebra.txt"), b"z").unwrap();
    std::fs::write(local.join("Apple.txt"), b"a").unwrap();
    std::fs::write(local.join("middle.txt"), b"m").unwrap();
    std::fs::write(local.join("alpha.txt"), b"a2").unwrap();
    std::fs::write(local.join(".env"), b"e").unwrap();
    std::fs::write(local.join("source.txt"), b"s").unwrap();
    std::fs::write(local.join("sub/inner.txt"), b"i").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.refresh();
    // 숨김 표시를 켠 상태(메인 목록과 같은 설정을 따른다).
    app.cfg.show_hidden = true;

    select(&mut app, "source.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    // NCD 에서 현재 폴더를 Enter 로 고른다.
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    let names = |app: &App| -> Vec<String> {
        match &app.modal {
            Modal::LocalFilePick(st) => st.visible().iter().map(|(n, _, _)| n.clone()).collect(),
            other => panic!("파일 고르기 창이어야 한다: {}", modal_name(other)),
        }
    };
    assert_eq!(
        names(&app),
        vec![".env", "alpha.txt", "Apple.txt", "middle.txt", "zebra.txt"],
        "이름 순(대소문자 무시: alpha < Apple) — 자기 자신(source.txt)·폴더는 빠진다"
    );

    // 첫 글자 `m` → middle.txt 로 점프.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('m'),
        crossterm::event::KeyModifiers::NONE,
    );
    let sel_name = |app: &App| -> String {
        match &app.modal {
            Modal::LocalFilePick(st) => st.visible()[st.sel].0.clone(),
            _ => unreachable!(),
        }
    };
    assert_eq!(sel_name(&app), "middle.txt", "m 으로 점프");
    // `a` → alpha.txt (정렬 순 첫 a).
    press(
        &mut app,
        crossterm::event::KeyCode::Char('a'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(sel_name(&app), "alpha.txt", "a 로 점프");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('a'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        sel_name(&app),
        "Apple.txt",
        "같은 글자를 또 누르면 다음 파일"
    );
    // `A`(대문자)도 같은 글자로 본다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('A'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(sel_name(&app), "alpha.txt", "대문자도 같은 글자로 점프");

    // 커서를 방향키로 옮기면 연속 점프가 끊긴다 — 가운데 파일에서 `a` 를 누르면
    // 이전 점프 위치(alpha)의 다음이 아니라 지금 위치부터 찾아 alpha 로 간다.
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(sel_name(&app), "middle.txt", "방향키로 이동");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('a'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        sel_name(&app),
        "alpha.txt",
        "이동 뒤 첫 `a` 는 지금 위치에서 찾는다(예전 점프 다음이 아니라)"
    );

    // `.` — 숨김 파일 숨기기/보이기.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('.'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        names(&app),
        vec!["alpha.txt", "Apple.txt", "middle.txt", "zebra.txt"],
        "숨김 파일 숨김"
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('.'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(names(&app).contains(&".env".to_string()), "다시 보임");

    // 숨김 표시를 끈 상태로 열면 처음부터 숨김 파일이 빠진다.
    app.cfg.show_hidden = false;
    app.modal = Modal::None;
    select(&mut app, "source.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        names(&app),
        vec!["alpha.txt", "Apple.txt", "middle.txt", "zebra.txt"],
        "숨김 표시 꺼짐 → 숨김 파일은 처음부터 빠진다"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 숨김 파일만 있는 폴더에서도 `.` 로 숨김 파일을 보이게 해 고를 수 있다.
#[test]
fn file_pick_can_show_hidden_files_in_a_hidden_only_folder() {
    // app::tests::folder_picker_toggles_hidden... 와 같은 폴더 이름을 쓰면 병렬 실행에서 섞인다.
    let local =
        std::env::temp_dir().join(format!("ndir_pickhidden_filepick_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("hid")).unwrap();
    std::fs::write(local.join("source.txt"), b"s").unwrap();
    std::fs::write(local.join("hid/.env"), b"env").unwrap();
    std::fs::write(local.join("hid/.secret"), b"sec").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.cfg.show_hidden = false;
    app.refresh();
    select(&mut app, "source.txt");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::ALT,
    );
    // NCD 트리에서 hid 폴더를 골라 Enter.
    if let Modal::ChooseDir(st) = &mut app.modal {
        let rows = st.tree.visible();
        if let Some(pos) = rows.iter().position(|r| r.path.ends_with("hid")) {
            st.tree.sel = pos;
        }
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::LocalFilePick(st) => {
            assert!(st.visible().is_empty(), "처음엔 숨김 파일이 안 보인다");
            assert!(st.items.len() == 2, "숨김 파일은 목록에 있다");
        }
        other => panic!("파일 고르기 창: {}", modal_name(other)),
    }
    // `.` 로 보이게 하면 고를 수 있다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('.'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        match &app.modal {
            Modal::LocalFilePick(st) => st.visible().len(),
            _ => 0,
        },
        2,
        "숨김 파일 둘이 보인다"
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::FileDiff(st) => {
            assert_eq!(st.left_title, "source.txt");
            assert_eq!(st.right_title, ".env");
        }
        other => panic!("차이 화면: {}", modal_name(other)),
    }
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

#[test]
fn closing_the_net_window_cancels_the_remote_transfer_and_clears_pending_work() {
    use crate::remote_flow::{PendingDiff, PendingEdit};
    use crate::task::TaskHandle;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let dir = std::env::temp_dir().join(format!("ndir_netclose_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();

    let (_tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    app.task = Some(TaskHandle {
        title: "Upload".to_string(),
        rx,
        cancel: Arc::clone(&cancel),
        done: 0,
        total: 10,
        done_bytes: 0,
        total_bytes: 10,
        current: String::new(),
        file_bytes: (0, 0),
    });
    app.pending_diff = Some(PendingDiff {
        local_name: "a.txt".to_string(),
        local_path: dir.join("a.txt"),
        remote_name: "a.txt".to_string(),
        remote_path: "/tmp/a.txt".to_string(),
    });
    app.pending_edit = Some(PendingEdit {
        template: "nano %F".to_string(),
        remote_dir: "/tmp".to_string(),
        name: "a.txt".to_string(),
    });

    app.close_net_window();

    assert!(
        cancel.load(Ordering::Relaxed),
        "닫으면 진행 중인 원격 전송을 취소한다"
    );
    assert!(app.pending_diff.is_none(), "대기 중인 비교 요청을 버린다");
    assert!(app.pending_edit.is_none(), "대기 중인 편집 요청을 버린다");
    assert!(app.remote.is_none() && app.net.is_none() && app.net_conn.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ctrl-C 업로드는 먼저 무엇을 어디로 올릴지 Yes/No 확인창을 띄우고, Enter(yes) 전에는 시작하지 않는다.
#[test]
fn net_upload_asks_yes_no_before_starting_and_can_be_cancelled() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_upconfirm_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("up.txt"), b"up").unwrap();
    let dest = sshd.remote_dir("dest");

    let mut app = setup(&sshd, &local);
    select(&mut app, "up.txt");
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    enter_remote_dir(&mut app, "dest");
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );

    // Ctrl-C → 확인창만 뜨고 작업은 아직 시작하지 않는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(app.task.is_none(), "확인 전에는 업로드를 시작하지 않는다");
    match &app.modal {
        Modal::Confirm(st) => {
            assert!(matches!(st.action, crate::app::ConfirmAction::NetUpload));
            assert!(st.message.contains("Upload 1 item"), "{}", st.message);
            assert!(st.message.contains("up.txt"), "올릴 파일: {}", st.message);
            assert!(
                st.message.contains(&dest.to_string_lossy().to_string()),
                "대상: {}",
                st.message
            );
        }
        other => panic!("업로드 확인창이어야 한다: {}", modal_name(other)),
    }

    // Esc(no) → 취소. 아무것도 올라가지 않는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));
    assert!(app.task.is_none());
    assert!(!dest.join("up.txt").exists(), "취소하면 올리지 않는다");

    // 다시 Ctrl-C → Enter(yes) → 그때 업로드가 시작된다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(app.task.is_none(), "아직 확인 대기");
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.task.is_some(), "Enter(yes) 후 업로드 시작");
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");
    assert_eq!(std::fs::read(dest.join("up.txt")).unwrap(), b"up");
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 서버에 같은 이름이 있으면 확인창에 미리 알리고, 업로드 중 덮어쓸지(Conflict) 묻는다.
#[test]
fn net_upload_prompts_before_overwriting_a_same_name_file() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_upover_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("same.txt"), b"new-content").unwrap();
    let dest = sshd.remote_dir("dest");
    std::fs::write(dest.join("same.txt"), b"old").unwrap();

    let mut app = setup(&sshd, &local);
    select(&mut app, "same.txt");
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    enter_remote_dir(&mut app, "dest");
    wait_for(&mut app, net_ready, "dest listing");
    press(
        &mut app,
        crossterm::event::KeyCode::Tab,
        crossterm::event::KeyModifiers::NONE,
    );

    press(
        &mut app,
        crossterm::event::KeyCode::Char('c'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    match &app.modal {
        Modal::Confirm(st) => {
            assert!(
                st.message
                    .contains("Same name already exists on the server"),
                "겹치는 이름을 미리 알린다: {}",
                st.message
            );
            assert!(st.message.contains("same.txt"), "{}", st.message);
        }
        other => panic!("업로드 확인창이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );

    // 워커가 원격의 같은 이름을 보고 덮어쓸지 묻는다.
    let deadline = Instant::now() + Duration::from_secs(25);
    while !matches!(app.modal, Modal::Conflict(_)) && Instant::now() < deadline {
        app.poll_remote();
        app.poll_task();
        std::thread::sleep(Duration::from_millis(20));
    }
    match &app.modal {
        Modal::Conflict(st) => {
            assert!(st.dst.ends_with("same.txt"), "대상: {}", st.dst.display());
            assert!(st.src.ends_with("same.txt"), "원본: {}", st.src.display());
        }
        other => panic!("덮어쓰기 확인창이어야 한다: {}", modal_name(other)),
    }
    assert_eq!(
        std::fs::read(dest.join("same.txt")).unwrap(),
        b"old",
        "확인 전에는 기존 파일을 덮어쓰지 않는다"
    );
    // Enter = 첫 항목(Overwrite).
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    wait_for(&mut app, |a| a.task.is_none(), "upload finish");
    assert_eq!(
        std::fs::read(dest.join("same.txt")).unwrap(),
        b"new-content",
        "확인 후 덮어쓴다"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// sshd 없이도 확인창 문구·취소·진행을 검증한다(원격은 닫힌 포트로 연결 실패).
#[test]
fn net_upload_confirm_ui_without_a_server() {
    use crate::remote_ui::{NetConn, RemotePaneState};
    use crate::ssh::sftp::RemoteEntry;

    let dir = std::env::temp_dir().join(format!("ndir_upui_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("up.txt"), b"up").unwrap();
    std::fs::write(dir.join("same.txt"), b"new").unwrap();

    // 확실히 닫힌 로컬 포트(연결 거부).
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut app = App::new(Config::default(), Some(dir.clone()));
    app.refresh();
    let mut def = ServerDef::blank();
    def.name = "test".to_string();
    def.host = "127.0.0.1".to_string();
    def.port = port;
    def.user = "user".to_string();
    def.auth = AuthKind::Key;
    app.net_conn = Some(NetConn {
        server: def,
        password: String::new(),
    });
    let mut pane = RemotePaneState::new("test", "/home/user", "/dest", &[]);
    pane.busy = false;
    pane.entries.push(RemoteEntry {
        name: "same.txt".to_string(),
        is_dir: false,
        is_symlink: false,
        size: 3,
        mtime: None,
    });
    app.net = Some(pane);

    // 같은 이름이 있는 파일을 고르면 확인창에 목록과 겹침 안내가 나온다.
    select(&mut app, "same.txt");
    app.begin_net_copy(false);
    match &app.modal {
        Modal::Confirm(st) => {
            assert!(matches!(st.action, crate::app::ConfirmAction::NetUpload));
            assert!(st.message.contains("Upload 1 item"), "{}", st.message);
            assert!(st.message.contains("same.txt"), "{}", st.message);
            assert!(st.message.contains("/dest"), "{}", st.message);
            assert!(
                st.message
                    .contains("Same name already exists on the server"),
                "겹침 안내: {}",
                st.message
            );
        }
        other => panic!("업로드 확인창이어야 한다: {}", modal_name(other)),
    }
    assert!(app.task.is_none(), "확인 전에는 시작하지 않는다");

    // Esc → 취소, 아무 작업도 시작하지 않는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));
    assert!(app.task.is_none());
    assert!(app.pending_net_upload.is_none(), "보관한 요청도 지운다");
    assert_eq!(app.status, "Upload cancelled");

    // Enter(yes) → 작업이 만들어진다(연결은 실패하지만 확인 절차는 통과).
    select(&mut app, "up.txt");
    app.begin_net_copy(false);
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(app.task.is_some(), "Enter(yes) 후 업로드 작업이 시작된다");
    wait_for(&mut app, |a| a.task.is_none(), "failed upload finish");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 원격 삭제 확인은 하단 붉은 글씨가 아니라 다른 확인창과 같은 팝업 박스(Modal::Confirm)로 뜬다.
#[test]
fn remote_delete_confirmation_uses_the_shared_confirm_popup() {
    use crate::remote_ui::RemotePaneState;
    let dir = std::env::temp_dir().join(format!("ndir_rmconfirm_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Config::default(), Some(dir.clone()));
    app.refresh();
    let mut pane = RemotePaneState::new("nas", "/home/u", "/home/u", &[]);
    pane.busy = false;
    for name in ["a.txt", "b.txt"] {
        pane.entries.push(crate::ssh::sftp::RemoteEntry {
            name: name.to_string(),
            is_dir: false,
            is_symlink: false,
            size: 1,
            mtime: None,
        });
    }
    app.net = Some(pane);
    app.net_focus = true;
    select_remote(&mut app, "a.txt");
    // 표시한 항목이 있으면 그것들을 대상으로 한다(b.txt 표시).
    if let Some(pane) = app.net.as_mut() {
        pane.marked.insert("b.txt".to_string());
    }

    press(
        &mut app,
        crossterm::event::KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    match &app.modal {
        Modal::Confirm(st) => {
            assert!(matches!(
                st.action,
                crate::app::ConfirmAction::RemoteDelete { .. }
            ));
            assert!(st.title.contains("Confirm delete"), "{}", st.title);
            assert!(
                st.message.contains("/home/u/b.txt"),
                "지울 항목이 보인다: {}",
                st.message
            );
        }
        other => panic!("삭제 확인 팝업이어야 한다: {}", modal_name(other)),
    }
    // Esc = 취소 — 삭제를 시작하지 않고 창만 닫는다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));
    assert!(!app.net.as_ref().unwrap().deleting);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 맥 기본 터미널처럼 Option 을 Alt 로 보내지 못하는 환경을 위한 대체 키:
/// Ctrl-L = Alt-N(서버 선택 창), Ctrl-P = Alt-P(비교 고르기), Ctrl-Shift-P/L 도 같다.
#[test]
fn ctrl_l_and_ctrl_p_replace_alt_n_and_alt_p_on_the_local_list() {
    let dir = std::env::temp_dir().join(format!("ndir_ctrll_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"a").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    select(&mut app, "a.txt");

    // Ctrl-L → 서버 선택 창(= Alt-N)
    press(
        &mut app,
        crossterm::event::KeyCode::Char('l'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        matches!(app.modal, Modal::ServerPick(_)),
        "Ctrl-L 이 Alt-N 처럼 서버 선택 창을 연다: {}",
        modal_name(&app.modal)
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );

    // Ctrl-P → 비교할 상대를 고르는 폴더 선택(= Alt-P, 네트워크 창이 닫혀 있을 때)
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        matches!(app.modal, Modal::ChooseDir(_)),
        "Ctrl-P 가 Alt-P 처럼 비교 상대 고르기를 연다: {}",
        modal_name(&app.modal)
    );

    // Ctrl-Shift-P(대문자 P + Ctrl) 도 같다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('P'),
        crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::SHIFT,
    );
    assert!(
        matches!(app.modal, Modal::ChooseDir(_)),
        "Ctrl-Shift-P 도 비교 상대 고르기를 연다: {}",
        modal_name(&app.modal)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 원격 창의 대체 키: Ctrl-P = Alt-P(짝 고르기), Ctrl-L = Alt-N(로컬 목록으로),
/// Ctrl-Shift-R / Shift-R = Alt-R(원격 폴더 다시 읽기).
#[test]
fn remote_pane_ctrl_keys_replace_the_alt_combinations() {
    let dir = std::env::temp_dir().join(format!("ndir_netctrl_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), b"a").unwrap();
    let mut app = App::new(Config::default(), Some(dir.clone()));
    app.refresh();
    let mut st = crate::remote_ui::RemotePaneState::new(
        "nas",
        "/home/kyle",
        "/home/kyle",
        &["/".to_string()],
    );
    st.pending = Some((0, "/home/kyle".to_string()));
    st.apply_list(
        0,
        "/home/kyle",
        Ok(vec![crate::ssh::sftp::RemoteEntry {
            name: "report.txt".into(),
            is_dir: false,
            is_symlink: false,
            size: 10,
            mtime: None,
        }]),
    );
    st.status.clear();
    app.net = Some(st);
    app.net_focus = true;

    // Ctrl-Shift-R — 원격 폴더를 다시 읽는다(요청 번호가 붙는다 = 목록 요청을 보냈다).
    press(
        &mut app,
        crossterm::event::KeyCode::Char('R'),
        crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::SHIFT,
    );
    assert!(
        app.net.as_ref().unwrap().busy && app.net.as_ref().unwrap().pending.is_some(),
        "Ctrl-Shift-R 이 원격 목록을 다시 요청한다"
    );
    // 다음 검사를 위해 응답을 반영해 busy 를 푼다(같은 항목이 남는다).
    let row = || {
        vec![crate::ssh::sftp::RemoteEntry {
            name: "report.txt".into(),
            is_dir: false,
            is_symlink: false,
            size: 10,
            mtime: None,
        }]
    };
    let (id, path) = app.net.as_ref().unwrap().pending.clone().unwrap();
    app.net.as_mut().unwrap().apply_list(id, &path, Ok(row()));
    app.net.as_mut().unwrap().status.clear();

    // Shift-R — 같은 일을 한다(로컬 Shift-R 과 같은 규칙).
    press(
        &mut app,
        crossterm::event::KeyCode::Char('R'),
        crossterm::event::KeyModifiers::SHIFT,
    );
    assert!(
        app.net.as_ref().unwrap().busy,
        "Shift-R 도 원격 목록을 다시 요청한다"
    );
    let (id, path) = app.net.as_ref().unwrap().pending.clone().unwrap();
    app.net.as_mut().unwrap().apply_list(id, &path, Ok(row()));
    app.net.as_mut().unwrap().status.clear();

    // Ctrl-P — Alt-P 와 같이 반대쪽(로컬)에서 비교 짝을 고르게 한다.
    // 먼저 `..` 행 다음의 report.txt 로 커서를 옮긴다(맨 앞은 부모 행).
    app.net.as_mut().unwrap().sel = 1;
    press(
        &mut app,
        crossterm::event::KeyCode::Char('p'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(
        app.compare_pick.is_some() && !app.net_focus,
        "Ctrl-P 가 비교 짝 고르기를 시작한다(pick={:?}, net_focus={})",
        app.compare_pick.is_some(),
        app.net_focus
    );
    app.cancel_compare_pick(true);

    // Ctrl-L — Alt-N 처럼 로컬 목록으로 포커스를 옮긴다.
    app.net_focus = true;
    press(
        &mut app,
        crossterm::event::KeyCode::Char('l'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    assert!(!app.net_focus, "Ctrl-L 이 로컬 목록으로 포커스를 옮긴다");
    let _ = std::fs::remove_dir_all(&dir);
}

/// F12 > Tools > Network servers — 설정 탭이 아니라 네트워크 창(서버 선택)을 연다.
/// 메뉴 표시는 플랫폼 키(Alt-N / 맥 Ctrl-L)를 따른다.
#[test]
fn network_servers_menu_opens_the_network_window_not_settings() {
    let dir = std::env::temp_dir().join(format!("ndir_netmenu_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    let label = crate::app::MENU
        .iter()
        .flat_map(|(_, items)| items.iter())
        .find(|(a, _)| matches!(a, crate::app::MenuAction::NetworkServers))
        .map(|(_, l)| *l)
        .expect("Tools > Network servers 항목");
    #[cfg(target_os = "macos")]
    assert_eq!(label, "Network servers (Ctrl-L)", "맥 메뉴 표시");
    #[cfg(not(target_os = "macos"))]
    assert_eq!(label, "Network servers (Alt-N)", "리눅스/윈도우 메뉴 표시");
    app.open_menu();
    app.execute_menu_action(crate::app::MenuAction::NetworkServers);
    assert!(
        matches!(app.modal, Modal::ServerPick(_)),
        "Network servers 는 설정이 아니라 서버 선택(네트워크 창)을 연다: {}",
        modal_name(&app.modal)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// F12 > File > Find history — 최근 찾기 기록 창을 연다. 메뉴 표시는 플랫폼 키
/// (Alt-F / 맥 Ctrl-H)를 따르고, Tools 메뉴에는 중복으로 두지 않는다.
#[test]
fn find_history_is_in_the_file_menu_with_the_platform_hotkey() {
    let dir = std::env::temp_dir().join(format!("ndir_findmenu_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Config::default(), Some(dir.clone()));
    // 기록이 하나 있어야 열린다(없으면 상태줄 안내만 띄운다).
    app.cfg.push_find(crate::config::FindHistoryEntry {
        pattern: "*.log".to_string(),
        text: String::new(),
        root: dir.clone(),
        at: 1_700_000_000,
        hits: 2,
    });
    app.refresh();

    let file = crate::app::MENU
        .iter()
        .find(|(name, _)| *name == "File")
        .expect("File 메뉴");
    let (_, label) = file
        .1
        .iter()
        .find(|(a, _)| matches!(a, crate::app::MenuAction::FindHistory))
        .expect("File > Find history 항목");
    #[cfg(target_os = "macos")]
    assert_eq!(*label, "Find history (Ctrl-H)", "맥 메뉴 표시");
    #[cfg(not(target_os = "macos"))]
    assert_eq!(*label, "Find history (Alt-F)", "리눅스/윈도우 메뉴 표시");

    let tools = crate::app::MENU
        .iter()
        .find(|(name, _)| *name == "Tools")
        .expect("Tools 메뉴");
    assert!(
        !tools
            .1
            .iter()
            .any(|(a, _)| matches!(a, crate::app::MenuAction::FindHistory)),
        "Tools 메뉴에는 Find history 가 없다(File 로 되돌렸다)"
    );

    app.open_menu();
    app.execute_menu_action(crate::app::MenuAction::FindHistory);
    assert!(
        matches!(app.modal, Modal::FindHistory(_)),
        "Find history 메뉴가 기록 창을 연다: {}",
        modal_name(&app.modal)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 맥에서만 Ctrl-H 가 찾기 기록 창을 연다(Linux/Windows 는 이전처럼 Alt-F).
#[test]
fn ctrl_h_opens_find_history_only_on_macos() {
    let dir = std::env::temp_dir().join(format!("ndir_ctrlh_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Config::default(), Some(dir.clone()));
    app.cfg.push_find(crate::config::FindHistoryEntry {
        pattern: "*.log".to_string(),
        text: String::new(),
        root: dir.clone(),
        at: 1_700_000_000,
        hits: 2,
    });
    app.refresh();
    press(
        &mut app,
        crossterm::event::KeyCode::Char('h'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    #[cfg(target_os = "macos")]
    assert!(
        matches!(app.modal, Modal::FindHistory(_)),
        "맥 Ctrl-H 가 찾기 기록 창을 연다: {}",
        modal_name(&app.modal)
    );
    #[cfg(not(target_os = "macos"))]
    assert!(
        matches!(app.modal, Modal::None),
        "Linux/Windows 에서 Ctrl-H 는 아무 일도 하지 않는다: {}",
        modal_name(&app.modal)
    );
    // Alt-F 는 모든 플랫폼에서 그대로 동작한다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('f'),
        crossterm::event::KeyModifiers::ALT,
    );
    assert!(
        matches!(app.modal, Modal::FindHistory(_)),
        "Alt-F 는 그대로 찾기 기록 창을 연다: {}",
        modal_name(&app.modal)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 폴더 비교: 숨김은 기본 감춤(`.` 로 토글), 폴더는 기본 접힘(▸)이고 Enter 로 펼치며,
/// 파일에서 Enter 를 누르면 뷰어로 열리고 Esc 로 비교 화면에 돌아온다.
#[test]
fn folder_compare_toggles_hidden_folds_folders_and_views_a_file() {
    let base = std::env::temp_dir().join(format!("ndir_cmptree_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (left, right) = (base.join("left"), base.join("right"));
    std::fs::create_dir_all(left.join("sub")).unwrap();
    std::fs::create_dir_all(right.join("sub")).unwrap();
    std::fs::write(left.join("sub/x.txt"), b"same").unwrap();
    std::fs::write(right.join("sub/x.txt"), b"same").unwrap();
    std::fs::write(left.join("changed.txt"), b"LOCAL body\n").unwrap();
    std::fs::write(right.join("changed.txt"), b"REMOTE\n").unwrap();
    std::fs::write(left.join(".env"), b"a=1\n").unwrap();
    std::fs::write(right.join(".env"), b"a=1\n").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(left.clone()));
    app.refresh();
    app.local_compare_now(left.clone(), right.clone());

    let visible = |app: &App| -> Vec<String> {
        match &app.modal {
            Modal::Compare(st) => st
                .visible_rows()
                .iter()
                .map(|v| st.result.rows[v.row].rel.clone())
                .collect(),
            other => panic!("비교 창이어야 한다: {}", modal_name(other)),
        }
    };
    // 기본: 숨김 감춤, 폴더 접힘 — 최상위 폴더(sub)와 파일(changed.txt)만.
    assert_eq!(visible(&app), vec!["sub", "changed.txt"]);

    // `.` — 숨김 항목(.env)을 보인다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('.'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(visible(&app), vec!["sub", ".env", "changed.txt"]);
    press(
        &mut app,
        crossterm::event::KeyCode::Char('.'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(visible(&app), vec!["sub", "changed.txt"], "다시 감춤");

    // 첫 줄(sub)에서 Enter → 폴더 펼침(x.txt 보임), 다시 Enter → 접힘.
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(visible(&app), vec!["sub", "sub/x.txt", "changed.txt"]);
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(visible(&app), vec!["sub", "changed.txt"]);

    // Right 로 펴고, 파일(changed.txt)을 골라 Enter → **파일 비교**(차이 화면).
    press(
        &mut app,
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(visible(&app), vec!["sub", "sub/x.txt", "changed.txt"]);
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::FileDiff(d) => {
            assert_eq!(d.left_title, "changed.txt", "왼쪽 이름");
            assert_eq!(d.right_title, "changed.txt", "오른쪽 이름");
            let changed = d
                .diff
                .rows
                .iter()
                .find(|r| r.kind == crate::diff::RowKind::Changed)
                .expect("바뀐 줄");
            assert_eq!(
                changed.left.as_ref().map(|(_, t)| t.as_str()),
                Some("LOCAL body"),
                "왼쪽 로컬 파일 내용"
            );
            assert_eq!(
                changed.right.as_ref().map(|(_, t)| t.as_str()),
                Some("REMOTE"),
                "오른쪽 로컬 파일 내용"
            );
        }
        other => panic!("파일 비교가 열려야 한다: {}", modal_name(other)),
    }
    // Esc → 파일 비교를 닫고 폴더 비교로 돌아온다(펼침 상태 유지).
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(app.modal, Modal::Compare(_)),
        "폴더 비교로 돌아와야 한다: {}",
        modal_name(&app.modal)
    );
    assert_eq!(visible(&app), vec!["sub", "sub/x.txt", "changed.txt"]);
    // Esc 한 번 더 → 비교 창 닫힘.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::None));
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
}

/// 폴더 비교의 화살표 복사(로컬끼리): → 는 왼쪽에서 오른쪽으로, ← 는 오른쪽에서 왼쪽으로.
/// 바로 복사하지 않고 Yes/No 확인창을 띄우고, y 면 그때 복사해 비교 결과를 새로 보여 준다.
#[test]
fn folder_compare_arrow_copies_a_file_both_directions_after_confirm() {
    let base = std::env::temp_dir().join(format!("ndir_cmpcopy_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (left, right) = (base.join("left"), base.join("right"));
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::write(left.join("a.txt"), b"from left\n").unwrap();
    std::fs::write(right.join("b.txt"), b"from right\n").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(left.clone()));
    app.refresh();
    app.local_compare_now(left.clone(), right.clone());

    let visible = |app: &App| -> Vec<(String, crate::ssh::compare::CompareState)> {
        match &app.modal {
            Modal::Compare(st) => st
                .visible_rows()
                .iter()
                .map(|v| {
                    let r = &st.result.rows[v.row];
                    (r.rel.clone(), r.state)
                })
                .collect(),
            other => panic!("비교 창이어야 한다: {}", modal_name(other)),
        }
    };
    let sel_of = |app: &App| -> usize {
        match &app.modal {
            Modal::Compare(st) => st.sel,
            _ => panic!("비교 창"),
        }
    };
    // 첫 줄 a.txt(왼쪽만) — → 를 누르면 확인창이 뜬다(아직 복사 안 됨).
    press(
        &mut app,
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::Confirm(st) => {
            assert_eq!(st.title, "Copy");
            assert!(
                st.message.contains("a.txt"),
                "무엇을 복사하는지: {}",
                st.message
            );
            assert!(
                st.message.contains("→"),
                "오른쪽으로 복사 표시: {}",
                st.message
            );
            assert!(
                st.message.contains(&right.display().to_string()),
                "→ 목적지는 오른쪽 폴더: {}",
                st.message
            );
        }
        other => panic!("복사 확인창이어야 한다: {}", modal_name(other)),
    }
    assert!(!right.join("a.txt").exists(), "확인 전에는 복사하지 않는다");
    // n — 취소하면 비교 화면 그대로, 파일도 그대로.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('n'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::Compare(_)), "취소하면 비교 창");
    assert!(!right.join("a.txt").exists(), "취소하면 복사하지 않는다");
    // 다시 → → y — 오른쪽 폴더에 복사되고, 새 비교 결과에서는 같음이 된다.
    press(
        &mut app,
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_task(&mut app);
    assert_eq!(
        std::fs::read(right.join("a.txt")).unwrap(),
        b"from left\n",
        "왼쪽 파일이 오른쪽으로 복사됐다"
    );
    match &app.modal {
        Modal::Compare(_) => {}
        other => panic!("복사 뒤 비교 창이어야 한다: {}", modal_name(other)),
    }
    assert!(
        visible(&app)
            .iter()
            .any(|(n, s)| n == "a.txt" && *s == crate::ssh::compare::CompareState::Same),
        "복사 뒤 a.txt 는 같음: {:?}",
        visible(&app)
    );
    // 두 번째 줄 b.txt(오른쪽만) 로 가서 ← → y — 왼쪽 폴더로 복사된다.
    while visible(&app)[sel_of(&app)].0 != "b.txt" {
        press(
            &mut app,
            crossterm::event::KeyCode::Down,
            crossterm::event::KeyModifiers::NONE,
        );
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::Confirm(st) => {
            assert!(
                st.message.contains("←"),
                "왼쪽으로 복사 표시: {}",
                st.message
            );
            // 목적지는 왼쪽 폴더여야 한다 — 확인 문구와 실제 복사 대상이 같은 곳.
            assert!(
                st.message.contains(&left.display().to_string()),
                "← 목적지는 왼쪽 폴더: {}",
                st.message
            );
            assert!(
                !st.message.contains(&right.display().to_string()),
                "← 확인창에 오른쪽 폴더가 나오면 안 된다: {}",
                st.message
            );
        }
        other => panic!("복사 확인창이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_task(&mut app);
    assert_eq!(
        std::fs::read(left.join("b.txt")).unwrap(),
        b"from right\n",
        "오른쪽 파일이 왼쪽으로 복사됐다"
    );
    assert!(
        visible(&app)
            .iter()
            .all(|(_, s)| *s == crate::ssh::compare::CompareState::Same),
        "이제 모두 같음: {:?}",
        visible(&app)
    );
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
}

/// 파일 비교에서 줄 복사(→/←)는 그때 저장하지 않고, Esc 로 닫을 때 저장할지 묻는다.
/// 양쪽 모두 고쳤으면 왼쪽 → 오른쪽 순서로 따로 묻는다.
#[test]
fn file_compare_copies_lines_and_asks_to_save_on_esc() {
    let base = std::env::temp_dir().join(format!("ndir_diffsave_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (left, right) = (base.join("left"), base.join("right"));
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::write(left.join("a.txt"), b"one\ntwo\nthree\n").unwrap();
    std::fs::write(right.join("a.txt"), b"one\nTWO\nthree\n").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(left.clone()));
    app.refresh();
    app.local_compare_now(left.clone(), right.clone());
    // 파일 줄(a.txt)에서 Enter → 파일 비교(저장 대상이 붙어 있다).
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    let pos = |app: &App| -> (usize, bool, bool) {
        match &app.modal {
            Modal::FileDiff(st) => (st.sel, st.left_changed(), st.right_changed()),
            other => panic!("파일 비교 창이어야 한다: {}", modal_name(other)),
        }
    };
    if !matches!(app.modal, Modal::FileDiff(_)) {
        panic!("파일 비교가 열려야 한다: {}", modal_name(&app.modal));
    }
    // 커서를 바뀐 줄(two/TWO)로 옮긴다.
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        pos(&app),
        (1, false, false),
        "바뀐 줄에 커서, 아직 고친 것 없음"
    );
    // → — 왼쪽 "two\n" 이 오른쪽 줄로 복사된다(아직 파일에는 쓰지 않는다).
    press(
        &mut app,
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(pos(&app), (1, false, true), "오른쪽만 바뀜");
    assert_eq!(
        std::fs::read(right.join("a.txt")).unwrap(),
        b"one\nTWO\nthree\n",
        "Esc 전에는 파일에 쓰지 않는다"
    );
    // Esc → "Save changes to a.txt?" 확인창(오른쪽만 바뀐 경우 한 번).
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::Confirm(st) => {
            assert_eq!(st.title, "Save");
            assert!(
                st.message.contains("a.txt"),
                "무엇을 저장할지 묻는다: {}",
                st.message
            );
        }
        other => panic!("저장 확인창이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        std::fs::read(right.join("a.txt")).unwrap(),
        b"one\ntwo\nthree\n",
        "y 를 누르면 고친 쪽이 저장된다"
    );
    assert!(
        matches!(app.modal, Modal::Compare(_)),
        "저장 뒤 폴더 비교로 돌아온다: {}",
        modal_name(&app.modal)
    );
    assert_eq!(
        std::fs::read(left.join("a.txt")).unwrap(),
        b"one\ntwo\nthree\n",
        "왼쪽 파일은 그대로"
    );
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
}

/// 파일 비교에서 양쪽을 모두 고쳤으면 Esc 로 닫을 때 왼쪽 → 오른쪽 순서로 따로 묻는다.
/// 아니오라고 한 쪽은 저장하지 않는다(저장하지 않은 쪽은 연 뒤 그대로 돌려놓고 닫는다).
#[test]
fn file_compare_asks_both_sides_in_order_when_both_changed() {
    let base = std::env::temp_dir().join(format!("ndir_diffboth_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (left, right) = (base.join("left"), base.join("right"));
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::write(left.join("a.txt"), b"l1\nl2\nl3\n").unwrap();
    std::fs::write(right.join("a.txt"), b"r1\nr2\nr3\n").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(left.clone()));
    app.refresh();
    app.local_compare_now(left.clone(), right.clone());
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(app.modal, Modal::FileDiff(_)),
        "파일 비교가 열려야 한다: {}",
        modal_name(&app.modal)
    );
    // 첫 줄에서 → (오른쪽 고침), 다음 줄로 가서 ← (왼쪽 고침).
    press(
        &mut app,
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::NONE,
    );
    match &app.modal {
        Modal::FileDiff(st) => {
            assert!(st.left_changed() && st.right_changed(), "양쪽 다 고쳤다");
        }
        other => panic!("파일 비교 창이어야 한다: {}", modal_name(other)),
    }
    // Esc → 첫 번째 확인(왼쪽 저장) → y → 두 번째 확인(오른쪽 저장) → n.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(&app.modal, Modal::Confirm(st) if st.title == "Save"),
        "첫 번째 저장 확인창: {}",
        modal_name(&app.modal)
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(&app.modal, Modal::Confirm(st) if st.title == "Save"),
        "두 번째 저장 확인창이 이어서 뜬다: {}",
        modal_name(&app.modal)
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Char('n'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(app.modal, Modal::Compare(_)),
        "묻기가 끝나면 비교 창으로 돌아간다: {}",
        modal_name(&app.modal)
    );
    // 첫 질문(y)이 왼쪽이었으므로 — 왼쪽은 저장(두 번째 줄이 오른쪽 "r2" 로), 오른쪽은 그대로.
    assert_eq!(
        std::fs::read(left.join("a.txt")).unwrap(),
        b"l1\nr2\nl3\n",
        "왼쪽이 저장됐다(← 로 복사한 줄)"
    );
    assert_eq!(
        std::fs::read(right.join("a.txt")).unwrap(),
        b"r1\nr2\nr3\n",
        "오른쪽은 아니오라 저장하지 않았다"
    );
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
}

/// 상위 폴더로 나올 때 방금 있던 하위 폴더에 커서가 있어야 한다(맨 위로 튀지 않는다).
#[test]
fn going_back_to_the_parent_puts_the_cursor_on_the_folder_we_left() {
    let base = std::env::temp_dir().join(format!("ndir_curback_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let sub = base.join("sub");
    let inner = sub.join("deep");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(base.join("aaa.txt"), b"a").unwrap();
    std::fs::write(base.join("zzz.txt"), b"z").unwrap();
    std::fs::write(sub.join("inner.txt"), b"i").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(base.clone()));
    app.refresh();
    // sub 폴더로 들어간다(커서는 맨 위).
    app.chdir(sub.clone());
    assert_eq!(app.sel, 0, "들어간 폴더에서는 처음에서 시작");
    // 상위로 나오면(sub 로 들어왔던 자리) 커서가 sub 에 있어야 한다.
    app.go_parent();
    assert_eq!(app.cwd, base);
    let cur = app
        .current_entry()
        .map(|e| e.name.clone())
        .unwrap_or_default();
    assert_eq!(cur, "sub", "나온 폴더(sub)에 커서");
    // deep 폴더로 들어갔다가 Ctrl-Backspace(상위) 로 나와도 deep 에 커서.
    app.chdir(inner.clone());
    app.go_parent();
    assert_eq!(app.cwd, sub);
    let cur = app
        .current_entry()
        .map(|e| e.name.clone())
        .unwrap_or_default();
    assert_eq!(cur, "deep", "나온 폴더(deep)에 커서");
    // go_prev(직전 폴더) 로 돌아올 때도 그 폴더가 하위 폴더면 그 자리에 커서.
    app.chdir(inner.clone());
    app.go_prev();
    assert_eq!(app.cwd, sub);
    let cur = app
        .current_entry()
        .map(|e| e.name.clone())
        .unwrap_or_default();
    assert_eq!(cur, "deep", "직전 폴더에서 나온 하위 폴더(deep) 자리");
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
}

/// 파일 비교 저장 확인창을 마우스 오른쪽 버튼으로 닫아도 키보드 n 과 같이 "저장하지 않음"
/// 으로 답한다 — 수정하던 비교 화면을 잃지 않는다(양쪽 고친 경우 다음 쪽을 이어서 묻는다).
#[test]
fn right_click_on_save_confirm_answers_no_and_keeps_the_edited_diff_flow() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let base = std::env::temp_dir().join(format!("ndir_diffrclick_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (left, right) = (base.join("left"), base.join("right"));
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::write(left.join("a.txt"), b"l1\nl2\n").unwrap();
    std::fs::write(right.join("a.txt"), b"r1\nr2\n").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(left.clone()));
    app.refresh();
    app.local_compare_now(left.clone(), right.clone());
    press(
        &mut app,
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(app.modal, Modal::FileDiff(_)),
        "파일 비교 창: {}",
        modal_name(&app.modal)
    );
    // 왼쪽(→) · 오른쪽(←) 둘 다 고친다.
    press(
        &mut app,
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    press(
        &mut app,
        crossterm::event::KeyCode::Left,
        crossterm::event::KeyModifiers::NONE,
    );
    // Esc → 첫 번째 저장 확인(왼쪽). 오른쪽 버튼으로 닫으면 "아니오" 로 답한다.
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(&app.modal, Modal::Confirm(st) if st.title == "Save"),
        "첫 저장 확인: {}",
        modal_name(&app.modal)
    );
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: 1,
        row: 1,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    // 다음 쪽(오른쪽)을 이어서 묻는다 — 수정된 비교 상태가 살아 있다.
    assert!(
        matches!(&app.modal, Modal::Confirm(st) if st.title == "Save"),
        "오른쪽 저장 확인이 이어서: {}",
        modal_name(&app.modal)
    );
    assert!(
        app.pending_diff_save.is_some(),
        "수정하던 비교 상태가 남아 있다"
    );
    // 이번엔 키보드 n — 다 물었으니 저장하지 않고 폴더 비교로 돌아간다.
    press(
        &mut app,
        crossterm::event::KeyCode::Char('n'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        matches!(app.modal, Modal::Compare(_)),
        "묻기가 끝나면 비교 화면: {}",
        modal_name(&app.modal)
    );
    assert!(app.pending_diff_save.is_none(), "흐름 상태 정리");
    assert_eq!(
        std::fs::read(left.join("a.txt")).unwrap(),
        b"l1\nl2\n",
        "왼쪽은 저장하지 않는다(아니오)"
    );
    assert_eq!(
        std::fs::read(right.join("a.txt")).unwrap(),
        b"r1\nr2\n",
        "오른쪽도 저장하지 않는다(아니오)"
    );
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
}

/// 폴더 비교가 도는 동안 상태줄에 확인한 파일 수/전체 파일 수가 보이고 진행에 따라 갱신된다.
#[test]
fn compare_status_shows_file_progress() {
    use crate::ssh::compare::CompareProgress;
    use crate::ssh::transfer::CompareJob;
    let dir = std::env::temp_dir().join(format!("ndir_cmpstat_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    let progress = std::sync::Arc::new(std::sync::Mutex::new(CompareProgress {
        phase: "Scanning remote",
        done: 12,
        total: 40,
        bytes: (0, 0),
        started: None,
    }));
    let (_tx, rx) = std::sync::mpsc::channel();
    app.compare_job = Some(CompareJob {
        rx,
        cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        progress: progress.clone(),
    });
    app.compare_ctx = Some(crate::remote_ui::CompareCtx {
        names: None,
        opts: Default::default(),
        right_local: None,
        local_root: dir.clone(),
        remote_root: "/data".to_string(),
        title: "Compare".to_string(),
        refresh: None,
        checked: None,
    });
    assert!(!app.poll_compare());
    assert!(
        app.status.contains("12/40 files"),
        "상태줄에 진행(확인/전체): {}",
        app.status
    );
    if let Some(job) = app.compare_job.as_ref() {
        job.progress.lock().unwrap().done = 33;
    }
    assert!(!app.poll_compare());
    assert!(
        app.status.contains("33/40 files"),
        "진행이 늘면 상태줄도 갱신: {}",
        app.status
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 비교가 도는 중 Esc — 어느 창에 포커스가 있든(로컬/원격) 비교만 취소하고
/// 네트워크 창과 상태는 유지하며 입력 잠금을 푼다. 실제 시작 경로(begin_compare_folders)로 확인.
#[test]
fn esc_cancels_running_compare_from_either_pane() {
    use crate::remote_ui::{NetConn, RemotePaneState};
    for net_focus in [false, true] {
        let dir =
            std::env::temp_dir().join(format!("ndir_cmpesc2_{}_{}", std::process::id(), net_focus));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 아무도 듣지 않는 로컬 포트 — 연결은 곧 실패하지만 비교 작업은 시작 상태로 남는다.
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut app = App::new(Config::load(), Some(dir.clone()));
        app.refresh();
        let mut def = ServerDef::blank();
        def.name = "nas".to_string();
        def.host = "127.0.0.1".to_string();
        def.port = port;
        def.user = "u".to_string();
        app.net_conn = Some(NetConn {
            server: def,
            password: String::new(),
        });
        let mut pane = RemotePaneState::new("nas", "/home/u", "/home/u", &["/".to_string()]);
        pane.busy = false;
        app.net = Some(pane);
        app.net_focus = net_focus;

        app.begin_compare_folders(dir.clone(), "/home/u".to_string());
        assert!(
            app.compare_job.is_some(),
            "실제 비교 시작 경로(net_focus={net_focus})"
        );
        assert!(
            app.net.as_ref().unwrap().busy,
            "비교 시작 시 원격 창이 입력을 잠근다"
        );
        let cancel = app.compare_job.as_ref().unwrap().cancel.clone();
        press(
            &mut app,
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        );
        assert!(
            cancel.load(std::sync::atomic::Ordering::Relaxed),
            "Esc 로 비교 작업 취소(net_focus={net_focus})"
        );
        assert!(app.compare_job.is_none());
        let st = app
            .net
            .as_ref()
            .unwrap_or_else(|| panic!("네트워크 창이 유지돼야 한다(net_focus={net_focus})"));
        assert!(!st.busy, "취소 뒤 입력 잠금 해제");
        assert!(
            st.status.contains("cancelled"),
            "원격 창 상태: {}",
            st.status
        );
        assert!(
            app.status.contains("cancelled"),
            "메인 상태: {}",
            app.status
        );
        assert!(
            matches!(app.modal, Modal::None),
            "메뉴 등 다른 창이 열리지 않는다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 비교 중 목록 응답이 원격 창 잠금을 풀어도 다시 잠기고, 그 상태에서 Esc 로 비교만 취소된다.
#[test]
fn remote_list_refresh_during_compare_keeps_the_lock_and_esc_cancels_compare() {
    use crate::remote_ui::{NetConn, RemotePaneState};
    let dir = std::env::temp_dir().join(format!("ndir_cmplock_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut app = App::new(Config::load(), Some(dir.clone()));
    app.refresh();
    let mut def = ServerDef::blank();
    def.name = "nas".to_string();
    def.host = "127.0.0.1".to_string();
    def.port = port;
    def.user = "u".to_string();
    app.net_conn = Some(NetConn {
        server: def,
        password: String::new(),
    });
    let mut pane = RemotePaneState::new("nas", "/home/u", "/home/u", &["/".to_string()]);
    pane.busy = false;
    app.net = Some(pane);
    app.net_focus = true;

    app.begin_compare_folders(dir.clone(), "/home/u".to_string());
    // Alt-R 새로 고침이 목록 응답을 받아 apply_list 가 busy 를 계산한 상황을 흉내 낸다.
    if let Some(st) = app.net.as_mut() {
        st.pending = Some((7, "/home/u".to_string()));
        assert!(st.apply_list(7, "/home/u", Ok(vec![])));
        assert!(!st.busy, "apply_list 만으로는 비교 잠금을 모른다");
    }
    app.hold_compare_lock();
    let st = app.net.as_ref().unwrap();
    assert!(st.busy, "비교가 도는 동안 다시 잠근다");
    let cancel = app.compare_job.as_ref().unwrap().cancel.clone();
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(
        cancel.load(std::sync::atomic::Ordering::Relaxed),
        "Esc 는 창을 닫지 않고 비교를 취소한다"
    );
    assert!(app.compare_job.is_none());
    assert!(app.net.is_some(), "네트워크 창 유지");
    assert!(!app.net.as_ref().unwrap().busy);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 오른쪽 폴더가 왼쪽 폴더를 가리키는 링크여도 비교 복사가 원본을 비우지 않는다.
#[test]
#[cfg(unix)]
fn folder_compare_copy_through_a_link_keeps_the_source() {
    let base = std::env::temp_dir().join(format!("ndir_cmplink_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (left, right) = (base.join("left"), base.join("right"));
    std::fs::create_dir_all(left.join("sub")).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::write(left.join("sub/x"), b"contents").unwrap();
    std::os::unix::fs::symlink(left.join("sub"), right.join("sub")).unwrap();

    let mut app = App::new(Config::load(), Some(left.clone()));
    app.local_compare_now(left.clone(), right.clone());
    press(
        &mut app,
        crossterm::event::KeyCode::Right,
        crossterm::event::KeyModifiers::ALT,
    );
    assert!(matches!(app.modal, Modal::Confirm(_)), "복사 확인창");
    press(
        &mut app,
        crossterm::event::KeyCode::Char('y'),
        crossterm::event::KeyModifiers::NONE,
    );
    wait_task(&mut app);
    assert_eq!(std::fs::read(left.join("sub/x")).unwrap(), b"contents");
    assert!(app.status.contains("failed"), "{}", app.status);
    match &app.modal {
        Modal::Message(st) => assert!(
            st.lines.iter().any(|l| l.contains("into itself")),
            "이유를 알린다: {:?}",
            st.lines
        ),
        other => panic!("결과 창이어야 한다: {}", modal_name(other)),
    }
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(matches!(app.modal, Modal::Compare(_)), "닫으면 비교 화면");
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
}

/// 서버의 파일 이름에 든 명령은 실행되지 않고, 고친 내용은 원래 이름으로 되올라간다.
#[test]
#[cfg(unix)]
fn remote_edit_does_not_run_commands_in_the_file_name() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_editinj_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    let name = "a';touch INJECTED;'%f $(touch INJECTED).txt";
    std::fs::write(sshd.dir.join(name), b"original").unwrap();

    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    for (i, template) in [
        "echo 0 > %f",
        "echo 1 > %F",
        "echo 2 > \"%f\"",
        "sh -c 'echo 3 > %f'",
    ]
    .iter()
    .enumerate()
    {
        app.cfg.hotkeys[2] = template.to_string();
        select_remote(&mut app, name);
        press(
            &mut app,
            crossterm::event::KeyCode::F(3),
            crossterm::event::KeyModifiers::NONE,
        );
        wait_for(&mut app, |a| a.run_request.is_some(), "edit request");
        let req = app.run_request.take().unwrap();
        let ok = std::process::Command::new("sh")
            .arg("-c")
            .arg(&req.cmd)
            .current_dir(&local)
            .status()
            .unwrap();
        assert!(ok.success(), "{}", req.cmd);
        let temp_root = app.edit_after.as_ref().unwrap().temp_root.clone();
        app.finish_remote_edit();
        // 원격 이름은 로컬에서 쓸 수 없는 이름일 수 있으므로 그 이름의 로컬 파일을 만들지 않는다.
        assert_eq!(std::fs::read_dir(&temp_root).unwrap().count(), 1);
        wait_task(&mut app);
        assert_eq!(
            std::fs::read_to_string(sshd.dir.join(name)).unwrap(),
            format!("{i}\n"),
            "원래 이름으로 되올린다: {} / {}",
            req.cmd,
            app.status
        );
        wait_for(&mut app, net_ready, "refreshed listing");
    }
    assert_eq!(
        std::fs::read_dir(&local).unwrap().count(),
        0,
        "이름에 든 명령이 실행됐다"
    );
    drop(app);
    std::fs::remove_dir_all(&local).ok();
}

/// 두 폴더를 만들고 원격 폴더 비교 창을 연다. (로컬 폴더, 원격 폴더)
fn open_remote_compare(app: &mut App, local: &Path, remote: &Path) {
    app.open_net_window();
    app.server_pick_accept();
    wait_for(app, |a| a.net.is_some(), "network window");
    wait_for(app, net_ready, "root listing");
    app.begin_compare_folders(local.to_path_buf(), remote.to_string_lossy().to_string());
    wait_for(app, |a| matches!(a.modal, Modal::Compare(_)), "compare");
}

/// 비교 창의 `c` — 크기·날짜가 다른 파일만 내용으로 비교해 그 자리에서 바꾸고 아무것도 올리지
/// 않는다. 복사 뒤 새로 고쳐도 같은 방법으로 비교하고, Esc 는 비교만 멈춘다. (26-12-31)
#[test]
fn c_compares_the_contents_of_the_files_that_differ_in_size_or_date() {
    use crate::ssh::compare::CompareState as CS;
    use crossterm::event::{KeyCode, KeyModifiers};
    use std::time::SystemTime;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("sub")).unwrap();
    let remote = sshd.remote_dir("ckey");
    std::fs::create_dir_all(remote.join("sub")).unwrap();
    let old = SystemTime::now() - Duration::from_secs(1000);
    let later = old + Duration::from_secs(100);
    let write = |path: &Path, bytes: &[u8], time: SystemTime| {
        std::fs::write(path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    };
    for (name, l, r, r_time) in [
        ("cr.md", &b"a\r\nb\r\n"[..], &b"a\nb\n"[..], old),
        ("date.md", b"same", b"same", later),
        ("sub/edit.md", b"abcd", b"abXd", later),
        ("unread.md", b"abcd", b"abXd", old),
    ] {
        write(&local.join(name), l, old);
        write(&remote.join(name), r, r_time);
    }
    write(&local.join("left.md"), b"l", old);
    write(&remote.join("right.md"), b"r", old);
    let mut app = setup(&sshd, &local);
    open_remote_compare(&mut app, &local, &remote);
    let states = |app: &mut App| -> Vec<(String, CS)> {
        let rows = compare_state(app).result.rows.iter();
        let rows = rows.filter(|r| r.rel != "sub");
        rows.map(|r| (r.rel.clone(), r.state)).collect()
    };
    let list = |all: [CS; 6]| -> Vec<(String, CS)> {
        let names = [
            "cr.md",
            "date.md",
            "left.md",
            "right.md",
            "sub/edit.md",
            "unread.md",
        ];
        let names = names.iter().map(|n| n.to_string());
        names.zip(all).collect()
    };
    let before = list([
        CS::Differs,
        CS::RemoteNewer,
        CS::LocalOnly,
        CS::RemoteOnly,
        CS::RemoteNewer,
        CS::Same,
    ]);
    assert_eq!(states(&mut app), before);

    // Esc 는 비교만 멈춘다 — 창과 이전 결과는 그대로다.
    press(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert!(app.checking_contents() && app.task.is_none());
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.compare_job.is_none(), "멈춘다");
    assert_eq!(states(&mut app), before);
    assert!(!app.net.as_ref().unwrap().busy, "원격 창 잠금을 푼다");

    // 크기·날짜가 같은 unread.md 는 읽지 않으므로 그대로 `=` 다.
    press(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    wait_inside_compare(&mut app);
    let mut after = list([
        CS::Same,
        CS::Same,
        CS::LocalOnly,
        CS::RemoteOnly,
        CS::Differs,
        CS::Same,
    ]);
    assert_eq!(states(&mut app), after);
    assert_eq!(
        app.status,
        "Contents of 3 file(s) compared: 2 same, 1 different"
    );
    assert_eq!(std::fs::read(remote.join("cr.md")).unwrap(), b"a\nb\n");
    assert!(!remote.join("left.md").exists(), "올리지 않는다");

    // 다른 파일을 복사하면 `=` 가 되고, 내용이 같다고 나온 파일도 `=` 로 남는다.
    compare_state(&mut app).marked.insert("sub/edit.md".into());
    press(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    press(&mut app, KeyCode::Char('y'), KeyModifiers::NONE);
    wait_inside_compare(&mut app);
    after[4].1 = CS::Same;
    assert_eq!(states(&mut app), after, "{}", app.status);
    assert_eq!(std::fs::read(remote.join("sub/edit.md")).unwrap(), b"abcd");
    let _ = std::fs::remove_dir_all(&local);
}

/// 폴더 비교에서 Enter 로 열어 본 결과는 Esc 로 나오면 그 줄에 반영되고, 새로 고쳐도 남는다.
/// 줄을 고쳐 서버에 저장한 결과도 마찬가지다. (26-12-31)
#[test]
fn a_viewed_file_shows_its_result_in_the_server_folder_compare() {
    use crate::ssh::compare::CompareState as CS;
    use crossterm::event::{KeyCode, KeyModifiers};
    use std::time::SystemTime;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_viewed_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    let remote = sshd.remote_dir("viewed");
    let old = SystemTime::now() - Duration::from_secs(1000);
    let later = old + Duration::from_secs(100);
    let write = |path: &Path, bytes: &[u8], time: SystemTime| {
        std::fs::write(path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    };
    for (name, l, r, r_time) in [
        ("a_cr.md", &b"a\r\nb\r\n"[..], &b"a\nb\n"[..], old),
        ("b_date.md", b"same\n", b"same\n", later),
        ("c_bin", b"\0same", b"\0same", later),
        ("d_hidden.md", b"abcd\n", b"abXd\n", old),
        ("e_edit.md", b"one\n", b"two\n", later),
        ("f_new.md", b"x\n", b"x\n", later),
    ] {
        write(&local.join(name), l, old);
        write(&remote.join(name), r, r_time);
    }
    let mut app = setup(&sshd, &local);
    open_remote_compare(&mut app, &local, &remote);
    let states = |app: &mut App| -> Vec<CS> {
        let rows = compare_state(app).result.rows.iter();
        rows.map(|r| r.state).collect()
    };
    use CS::{Differs, RemoteNewer, Same};
    let mut want = vec![
        Differs,
        RemoteNewer,
        RemoteNewer,
        Same,
        RemoteNewer,
        RemoteNewer,
    ];
    assert_eq!(states(&mut app), want);
    let key = |app: &mut App, code: KeyCode| press(app, code, KeyModifiers::NONE);
    // 이진 파일은 안내 창으로 알려 주고, 닫으면 역시 비교 창으로 돌아온다.
    for (row, state) in [(0, Same), (1, Same), (2, Same), (3, Differs), (4, Differs)] {
        compare_state(&mut app).set_sel(row);
        key(&mut app, KeyCode::Enter);
        wait_for(
            &mut app,
            |a| matches!(a.modal, Modal::FileDiff(_) | Modal::Message(_)),
            "file compare",
        );
        key(&mut app, KeyCode::Esc);
        want[row] = state;
        assert_eq!(states(&mut app), want, "row {row}");
        assert_eq!(compare_state(&mut app).sel, row, "커서는 그대로");
    }
    assert_eq!(compare_state(&mut app).result.same, 3);

    // e_edit.md 의 줄을 서버 쪽으로 복사해 저장하면 올린 뒤 `=` 가 된다. 열어 본 다른 파일의 결과도
    // 새로 고친 뒤에 남고, 열어 보지 않은 f_new.md 는 날짜로 판정한 그대로다.
    key(&mut app, KeyCode::Enter);
    wait_for(&mut app, |a| matches!(a.modal, Modal::FileDiff(_)), "diff");
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('y'));
    assert!(app.task.is_some(), "{}", app.status);
    wait_inside_compare(&mut app);
    assert_eq!(std::fs::read(remote.join("e_edit.md")).unwrap(), b"one\n");
    want[4] = Same;
    assert_eq!(states(&mut app), want, "{}", app.status);

    // `c` 를 눌러도 열어 본 d_hidden.md 는 내용으로 판정한다(크기·날짜는 같다).
    key(&mut app, KeyCode::Char('c'));
    wait_inside_compare(&mut app);
    want[5] = Same;
    assert_eq!(states(&mut app), want, "{}", app.status);

    // 서버에만 있던 파일의 줄을 받아 저장하면 다시 비교해 `=` 가 된다.
    write(&remote.join("g_only.md"), b"new\n", old);
    app.refresh_compare("");
    wait_inside_compare(&mut app);
    want.push(CS::RemoteOnly);
    assert_eq!(states(&mut app), want);
    compare_state(&mut app).set_sel(6);
    key(&mut app, KeyCode::Enter);
    wait_for(&mut app, |a| matches!(a.modal, Modal::FileDiff(_)), "diff");
    key(&mut app, KeyCode::Left);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('y'));
    wait_inside_compare(&mut app);
    assert_eq!(std::fs::read(local.join("g_only.md")).unwrap(), b"new\n");
    want[6] = Same;
    assert_eq!(states(&mut app), want, "{}", app.status);
    let _ = std::fs::remove_dir_all(&local);
}

/// 폴더 하나와 파일 둘을 표시하고 `c` 를 누르면 크기·날짜가 같아도 그것들의 내용을 비교한다. 표시가
/// 없으면 같지 않은 파일만, 골라서 연 비교면 전부 비교한다. (26-12-31)
#[test]
fn c_compares_the_selected_files_and_folders() {
    use crate::ssh::compare::{CompareOptions, CompareState as CS};
    use crossterm::event::{KeyCode, KeyModifiers};
    use CS::{Differs, RemoteNewer, Same};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpsel_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    let remote = sshd.remote_dir("sel");
    let old = std::time::SystemTime::now() - Duration::from_secs(1000);
    let write = |path: std::path::PathBuf, bytes: &[u8], late: u64| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(old + Duration::from_secs(late)).unwrap();
    };
    for (name, l, r, late) in [
        ("dir/in/deep.md", b"abcd", b"abXd", 0),
        ("dir/same.md", b"abcd", b"abcd", 0),
        ("f1.md", b"abcd", b"abXd", 0),
        ("f2.md", b"abcd", b"abcd", 0),
        ("f3.md", b"abcd", b"abXd", 0),
        ("late.md", b"abcd", b"abcd", 100),
    ] {
        write(local.join(name), l, 0);
        write(remote.join(name), r, late);
    }
    let mut app = setup(&sshd, &local);
    open_remote_compare(&mut app, &local, &remote);
    let key = |app: &mut App, code: KeyCode| press(app, code, KeyModifiers::NONE);
    let states = |app: &mut App| -> Vec<CS> {
        let rows = compare_state(app).result.rows.iter();
        let rows = rows.filter(|r| r.on_both_as_files());
        rows.map(|r| r.state).collect()
    };
    assert_eq!(
        states(&mut app),
        [Same, Same, Same, Same, Same, RemoteNewer]
    );

    // 접힌 줄: dir, f1, f2, f3, late — 앞의 셋을 표시한다.
    for _ in 0..3 {
        key(&mut app, KeyCode::Char(' '));
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(compare_state(&mut app).marked.len(), 3, "폴더도 표시된다");
    key(&mut app, KeyCode::Char('c'));
    assert!(app.checking_contents(), "{}", app.status);
    wait_inside_compare(&mut app);
    assert_eq!(
        app.status,
        "Contents of 4 file(s) compared: 2 same, 2 different"
    );
    let want = [Differs, Same, Differs, Same, Same, RemoteNewer];
    assert_eq!(states(&mut app), want, "표시하지 않은 f3·late 는 그대로");
    let mut marked: Vec<String> = compare_state(&mut app).marked.iter().cloned().collect();
    marked.sort();
    assert_eq!(marked, ["dir", "f1.md"], "같아진 표시만 지운다");

    // 표시한 폴더와 파일을 함께 복사한다. 폴더 안의 표시는 두 번 복사하지 않는다.
    let st = compare_state(&mut app);
    st.marked.insert("dir/in/deep.md".to_string());
    assert_eq!(st.copy_items(true, true).0.len(), 2);
    press(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    match &app.modal {
        Modal::Confirm(st) => assert!(
            st.message.contains("2 items") && st.message.contains("1 folder(s) are copied whole"),
            "{}",
            st.message
        ),
        other => panic!("확인창이어야 한다: {}", modal_name(other)),
    }
    key(&mut app, KeyCode::Char('y'));
    wait_inside_compare(&mut app);
    let deep = std::fs::read(remote.join("dir/in/deep.md")).unwrap();
    assert_eq!(deep, b"abcd", "{}", app.status);
    assert_eq!(
        states(&mut app),
        [Same, Same, Same, Same, Same, RemoteNewer]
    );
    assert!(compare_state(&mut app).marked.is_empty());

    // 표시가 없으면 같지 않은 파일(late)만 비교한다 — f3 는 그대로다.
    key(&mut app, KeyCode::Char('c'));
    wait_inside_compare(&mut app);
    assert_eq!(
        app.status,
        "Contents of 1 file(s) compared: 1 same, 0 different"
    );
    assert_eq!(states(&mut app), [Same; 6]);
    key(&mut app, KeyCode::Char('c'));
    assert!(app.compare_job.is_none() && app.status.contains("Space"));
    key(&mut app, KeyCode::Esc);

    // 목록에서 골라 연 비교는 고른 것이 곧 지정한 것이다.
    write(remote.join("dir/in/deep.md"), b"abXd", 50);
    write(local.join("dir/in/deep.md"), b"abcd", 50);
    let names = ["dir", "f2.md", "f3.md"].map(String::from).to_vec();
    let names = Some(names);
    let to = remote.to_string_lossy().to_string();
    app.begin_compare_names(local.clone(), to, names, CompareOptions::default());
    wait_for(&mut app, |a| matches!(a.modal, Modal::Compare(_)), "result");
    assert_eq!(states(&mut app), [Same; 4]);
    key(&mut app, KeyCode::Char('c'));
    wait_inside_compare(&mut app);
    assert_eq!(states(&mut app), [Differs, Same, Same, Differs]);
    drop(app);

    // 로컬 폴더끼리도 표시하고 `c` 를 누르면 지금 내용으로 다시 비교한다.
    let mut app = App::new(Config::load(), Some(local.clone()));
    app.local_compare_now(local.clone(), remote.clone());
    let at = states(&mut app).len() - 1;
    assert_eq!(states(&mut app)[at], Same);
    write(remote.join("late.md"), b"XXXX", 0);
    compare_state(&mut app).set_sel(4);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Char('c'));
    assert!(app.checking_contents(), "{}", app.status);
    wait_inside_compare(&mut app);
    assert_eq!(
        app.status,
        "Contents of 1 file(s) compared: 0 same, 1 different"
    );
    assert_eq!(states(&mut app)[at], Differs);
    let _ = std::fs::remove_dir_all(&local);
}

/// 로컬 폴더끼리의 비교에서 파일을 고쳐 저장하면 그 줄이 바로 바뀐다. 없던 쪽에 저장하면 다시
/// 비교한다. (26-12-31)
#[test]
fn saving_from_the_file_compare_updates_the_local_folder_compare() {
    use crate::ssh::compare::CompareState as CS;
    use crossterm::event::{KeyCode, KeyModifiers};
    let base = std::env::temp_dir().join(format!("ndir_savedrow_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (left, right) = (base.join("left"), base.join("right"));
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::write(left.join("a.md"), b"one longer\ntwo\n").unwrap();
    std::fs::write(right.join("a.md"), b"1\n2\n").unwrap();
    std::fs::write(left.join("b.md"), b"only\n").unwrap();
    servers::save(&[]).unwrap();
    let mut app = App::new(Config::load(), Some(left.clone()));
    app.refresh();
    app.local_compare_now(left.clone(), right.clone());
    let key = |app: &mut App, code: KeyCode| press(app, code, KeyModifiers::NONE);
    let state = |app: &mut App, row: usize| compare_state(app).result.rows[row].state;

    // 한 줄만 고쳐 저장하면 아직 다르고, 나머지도 고치면 같아진다. 저장하지 않으면 그대로다.
    for (answer, down, want) in [
        ('y', false, CS::Differs),
        ('n', true, CS::Differs),
        ('y', true, CS::Same),
    ] {
        key(&mut app, KeyCode::Enter);
        if down {
            key(&mut app, KeyCode::Down);
        }
        key(&mut app, KeyCode::Right);
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Char(answer));
        assert_eq!(state(&mut app, 0), want, "{answer} {down}");
    }
    let size = compare_state(&mut app).result.rows[0].remote.as_ref();
    assert_eq!(size.unwrap().size, 15, "저장한 크기");

    compare_state(&mut app).set_sel(1);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('y'));
    wait_inside_compare(&mut app);
    assert_eq!(state(&mut app, 1), CS::Same, "{}", app.status);
    drop(app);
    let _ = std::fs::remove_dir_all(&base);
}

/// 서버와의 폴더 비교에서 연 파일은 양쪽 모두, 서버에만 있는 파일도 색이 있다. (26-12-31)
#[test]
fn files_opened_from_a_server_folder_compare_are_coloured() {
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpcolor_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    let remote = sshd.dir.join("colors");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::write(local.join("a.rs"), b"let a = 1;\n").unwrap();
    std::fs::write(remote.join("a.rs"), b"let abc = 1;\n").unwrap();
    std::fs::write(remote.join("b.rs"), b"let b = 1;\n").unwrap();
    for (row, name) in ["a.rs", "b.rs"].into_iter().enumerate() {
        let mut app = setup(&sshd, &local);
        open_remote_compare(&mut app, &local, &remote);
        let keys = [crossterm::event::KeyCode::Down].repeat(row);
        for key in keys.into_iter().chain([crossterm::event::KeyCode::Enter]) {
            press(&mut app, key, crossterm::event::KeyModifiers::NONE);
        }
        wait_for(
            &mut app,
            |a| matches!(a.modal, Modal::FileDiff(_)),
            "file diff",
        );
        let Modal::FileDiff(st) = &mut app.modal else {
            unreachable!()
        };
        assert_eq!(st.right_title, name);
        if row == 1 {
            // 로컬에는 없던 파일 — 줄을 받아 와도 색이 있다.
            assert!(st.copy_row(false, 10));
        }
        st.prepare_colors(0, 10);
        for left in [true, false] {
            assert_eq!(st.line_runs(left, 0)[0].0, 3, "{name} left={left}: let");
        }
    }
    let _ = std::fs::remove_dir_all(&local);
}

/// 작업과 새로 고침이 끝날 때까지 돌리며 **매번** 비교 창이 열려 있는지 본다.
/// 덮어쓰기를 물으면 Enter 로 답한다. 본 파일 진행 값들과 물은 횟수를 돌려준다.
fn wait_inside_compare(app: &mut App) -> (Vec<(u64, u64)>, usize) {
    let deadline = Instant::now() + Duration::from_secs(25);
    let (mut seen, mut asked) = (Vec::new(), 0);
    while app.task.is_some() || app.compare_job.is_some() {
        assert!(Instant::now() < deadline, "timeout: {}", app.status);
        app.poll_remote();
        app.poll_compare();
        app.poll_task();
        if let Some(task) = &app.task {
            seen.push(task.file_bytes);
        }
        if matches!(app.modal, Modal::Conflict(_)) {
            assert!(app.conflict_back.is_some(), "비교 창을 뒤에 둔다");
            asked += 1;
            press(
                app,
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE,
            );
        }
        assert!(
            matches!(app.modal, Modal::Compare(_)),
            "비교 창 밖으로 나왔다: {} {:?}",
            modal_name(&app.modal),
            match &app.modal {
                Modal::Message(st) => st.lines.clone(),
                _ => Vec::new(),
            }
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    (seen, asked)
}

/// 지금 열려 있는 폴더 비교 창.
fn compare_state(app: &mut App) -> &mut crate::remote_ui::CompareState {
    match &mut app.modal {
        Modal::Compare(st) => st,
        other => panic!("비교 창이어야 한다: {}", modal_name(other)),
    }
}

/// 비교 창에서 표시한 파일만 Ctrl-C 로 올리고 내려받으며, 그동안 비교 창이 닫히지 않는다.
#[test]
fn ctrl_c_copies_the_marked_files_without_leaving_the_remote_compare() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpctrlc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("sub")).unwrap();
    let remote = sshd.remote_dir("ctrlc");
    let big = vec![7u8; 40_000_000];
    std::fs::write(local.join("sub/big.bin"), &big).unwrap();
    std::fs::write(local.join("one.txt"), b"local one").unwrap();
    std::fs::write(local.join("other.txt"), b"not selected").unwrap();
    std::fs::write(remote.join("one.txt"), b"old").unwrap();
    std::fs::create_dir_all(remote.join("deep/er")).unwrap();
    std::fs::write(remote.join("deep/er/r.txt"), b"remote file").unwrap();
    let mut app = setup(&sshd, &local);
    open_remote_compare(&mut app, &local, &remote);

    // 올리기: 표시한 두 개만. 원격에만 있는 표시는 빠진다고 알린다.
    for rel in ["one.txt", "sub/big.bin", "deep/er/r.txt"] {
        compare_state(&mut app).marked.insert(rel.to_string());
    }
    press(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    match &app.modal {
        Modal::Confirm(st) => {
            for want in [
                "2 files",
                "one.txt",
                "sub/big.bin",
                "overwritten",
                "1 selected",
            ] {
                assert!(st.message.contains(want), "{want}: {}", st.message);
            }
        }
        other => panic!("확인창이어야 한다: {}", modal_name(other)),
    }
    assert_eq!(std::fs::read(remote.join("one.txt")).unwrap(), b"old");
    press(&mut app, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(app.task.is_some(), "{}", app.status);
    let (seen, asked) = wait_inside_compare(&mut app);
    assert_eq!(asked, 0, "확인받은 덮어쓰기는 다시 묻지 않는다");
    assert!(
        seen.iter()
            .any(|(done, total)| *total == big.len() as u64 && *done > 0),
        "파일별 진행을 알린다: {seen:?}"
    );
    assert_eq!(std::fs::read(remote.join("one.txt")).unwrap(), b"local one");
    assert_eq!(std::fs::read(remote.join("sub/big.bin")).unwrap(), big);
    assert!(!remote.join("other.txt").exists(), "고르지 않은 파일");
    assert!(app.status.contains("2 uploaded"), "{}", app.status);
    let st = compare_state(&mut app);
    let left: Vec<&String> = st.marked.iter().collect();
    assert_eq!(left, ["deep/er/r.txt"], "복사된 표시만 지운다");

    // 내려받기: 오른쪽에 포커스. 로컬에 없는 하위 폴더와 이미 있는 파일도 된다.
    std::fs::write(remote.join("one.txt"), b"newer remote").unwrap();
    st.focus_right = true;
    st.marked.insert("one.txt".to_string());
    press(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    press(&mut app, KeyCode::Char('y'), KeyModifiers::NONE);
    let (_, asked) = wait_inside_compare(&mut app);
    assert_eq!(asked, 0);
    assert_eq!(
        std::fs::read(local.join("deep/er/r.txt")).unwrap(),
        b"remote file",
        "{}",
        app.status
    );
    assert_eq!(
        std::fs::read(local.join("one.txt")).unwrap(),
        b"newer remote"
    );
    let _ = std::fs::remove_dir_all(&local);
}

/// `a`(모두 올리기)로 덮어쓰기를 물어도, 새로 고치는 중에 닫아도 비교 창이 제멋대로 바뀌지 않는다.
#[test]
fn upload_all_asks_over_the_compare_and_esc_stops_the_refresh() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpchg_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    let remote = sshd.remote_dir("changed");
    std::fs::write(local.join("a.txt"), b"longer local").unwrap();
    std::fs::write(remote.join("a.txt"), b"old").unwrap();
    let mut app = setup(&sshd, &local);
    open_remote_compare(&mut app, &local, &remote);
    press(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
    let (_, asked) = wait_inside_compare(&mut app);
    assert_eq!(asked, 1);
    assert_eq!(
        std::fs::read(remote.join("a.txt")).unwrap(),
        b"longer local"
    );
    assert_eq!(compare_state(&mut app).result.changed, 0, "새로 고쳤다");

    std::fs::write(local.join("a.txt"), b"changed again").unwrap();
    app.refresh_compare("");
    assert!(app.compare_job.is_some());
    // 새로 고치는 중에는 복사를 시작하지 않고, Esc 로 닫으면 결과가 와도 다시 열리지 않는다.
    press(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    press(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert!(app.task.is_none() && matches!(app.modal, Modal::Compare(_)));
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.compare_job.is_none());
    for _ in 0..40 {
        app.poll_remote();
        app.poll_compare();
        assert!(matches!(app.modal, Modal::None));
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&local);
}

/// 비교 창에서 올리는 중에 Esc 를 누르면 전송만 취소되고 비교 창은 그대로다.
#[test]
fn esc_cancels_a_copy_but_keeps_the_remote_compare_open() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpesc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("a.txt"), b"longer local").unwrap();
    let remote = sshd.remote_dir("esc");
    std::fs::write(remote.join("a.txt"), b"old").unwrap();
    let mut app = setup(&sshd, &local);
    open_remote_compare(&mut app, &local, &remote);
    press(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    press(&mut app, KeyCode::Char('y'), KeyModifiers::NONE);
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    wait_inside_compare(&mut app);
    assert!(app.status.contains("cancelled"), "{}", app.status);
    assert_eq!(std::fs::read(remote.join("a.txt")).unwrap(), b"old");
    let _ = std::fs::remove_dir_all(&local);
}

/// 표시한 항목이 있으면 Alt-P 는 어느 창에서든 짝을 묻지 않고 그 항목들만 비교한다.
/// 복사한 뒤 새로 고쳐도 같은 범위다.
#[test]
fn alt_p_compares_only_the_items_marked_on_either_side() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpmark_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    let remote = sshd.dir.clone();
    for (root, text) in [(&local, "local side"), (&remote, "remote")] {
        std::fs::create_dir_all(root.join("A")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::fs::write(root.join("A/in.txt"), text).unwrap();
        std::fs::write(root.join("other/skip.txt"), text).unwrap();
        std::fs::write(root.join("skip.txt"), text).unwrap();
    }
    std::fs::write(remote.join("B.txt"), b"only remote").unwrap();
    std::fs::write(remote.join(".conf"), b"hidden").unwrap();
    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    let alt_p = |app: &mut App| press(app, KeyCode::Char('p'), KeyModifiers::ALT);
    // 옵션 창에서 *.txt 빼기를 끄고 시작한다.
    let start = |app: &mut App| {
        for code in [
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::Char(' '),
            KeyCode::Enter,
        ] {
            press(app, code, KeyModifiers::NONE);
        }
    };
    let rels = |app: &mut App| -> Vec<String> {
        let rows = &compare_state(app).result.rows;
        rows.iter().map(|r| r.rel.clone()).collect()
    };

    // 표시가 없으면(다른 폴더의 옛 표시도) 예전처럼 짝을 고른다.
    app.net_focus = true;
    app.marked.insert(local.join("other/skip.txt"));
    app.net.as_mut().unwrap().sel = 1; // `..` 다음 줄
    alt_p(&mut app);
    assert!(app.compare_pick.is_some() && app.compare_job.is_none());
    app.cancel_compare_pick(false);

    // 숨김 파일을 표시한 뒤 숨겨도 비교 대상에서 빠지지 않는다(다른 표시가 있든 없든).
    std::fs::write(local.join(".conf"), b"local hidden").unwrap();
    app.net_focus = false;
    for other in [None, Some("A")] {
        app.toggle_hidden();
        app.marked.clear();
        app.marked.insert(local.join(".conf"));
        app.marked.extend(other.map(|n| local.join(n)));
        app.toggle_hidden();
        assert!(!app.all.iter().any(|e| e.name == ".conf"));
        alt_p(&mut app);
        assert!(app.compare_pick.is_none());
        start(&mut app);
        wait_for(
            &mut app,
            |a| matches!(a.modal, Modal::Compare(_)),
            "compare",
        );
        let want: &[&str] = if other.is_some() {
            &[".conf", "A", "A/in.txt"]
        } else {
            &[".conf"]
        };
        assert_eq!(rels(&mut app), want);
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    }
    app.marked.clear();
    std::fs::remove_file(local.join(".conf")).unwrap();

    // 로컬에서만 여러 개를 표시해도 원격 쪽을 고르지 않고 바로 비교한다.
    app.net_focus = false;
    app.marked.insert(local.join("A"));
    app.marked.insert(local.join("skip.txt"));
    alt_p(&mut app);
    assert!(app.compare_pick.is_none(), "짝을 묻지 않는다");
    start(&mut app);
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Compare(_)),
        "compare",
    );
    assert_eq!(rels(&mut app), ["A", "A/in.txt", "skip.txt"]);
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    app.marked.clear();

    // 로컬 폴더 A + 원격 파일 B — 두 창 모두에서 같은 결과.
    app.marked.insert(local.join("A"));
    app.net.as_mut().unwrap().marked.insert("B.txt".to_string());
    for net_focus in [true, false] {
        app.net_focus = net_focus;
        alt_p(&mut app);
        assert!(app.compare_pick.is_none(), "짝을 묻지 않는다");
        start(&mut app);
        wait_for(
            &mut app,
            |a| matches!(a.modal, Modal::Compare(_)),
            "compare",
        );
        assert_eq!(rels(&mut app), ["A", "A/in.txt", "B.txt"]);
        assert!(compare_state(&mut app).title.contains("(2 selected)"));
        if net_focus {
            press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        }
    }

    // 모두 올린 뒤에도 고른 항목만 남고, 고르지 않은 파일은 그대로다.
    press(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
    assert!(app.task.is_some(), "{}", app.status);
    wait_inside_compare(&mut app);
    assert_eq!(rels(&mut app), ["A", "A/in.txt", "B.txt"]);
    let read = |rel: &str| std::fs::read_to_string(remote.join(rel)).unwrap();
    assert_eq!(read("A/in.txt"), "local side");
    assert_eq!(read("skip.txt"), "remote");
    assert_eq!(read("other/skip.txt"), "remote");
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE);

    // 숨김 파일만 골라도 목록에 보인다.
    wait_for(&mut app, net_ready, "listing after copy");
    app.marked.clear();
    let pane = app.net.as_mut().unwrap();
    pane.marked.clear();
    pane.marked.insert(".conf".to_string());
    alt_p(&mut app);
    start(&mut app);
    wait_for(
        &mut app,
        |a| matches!(a.modal, Modal::Compare(_)),
        "compare",
    );
    assert_eq!(compare_state(&mut app).visible_rows().len(), 1);
    let _ = std::fs::remove_dir_all(&local);
}

/// 정렬은 어느 창에서 바꾸든 두 목록에 함께 적용되고, 글자 키는 두 목록에서 똑같이 찾는다.
#[test]
fn sort_and_letter_jump_work_the_same_in_both_lists() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_sortsync_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(&local).unwrap();
    let remote = sshd.remote_dir("sorted");
    for root in [&local, &remote] {
        for (name, size) in [("a.txt", 1), ("Qa.md", 30), ("qb.txt", 20), ("tt.zip", 10)] {
            std::fs::write(root.join(name), vec![b'x'; size]).unwrap();
        }
    }
    let mut app = setup(&sshd, &local);
    app.sort_quick(crate::fsutil::SortKey::Size);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    app.remote_list(&remote.to_string_lossy());
    wait_for(&mut app, net_ready, "sorted listing");

    let lists = |app: &App| -> [Vec<String>; 2] {
        let here = app.view.iter().map(|i| &app.all[*i]);
        [
            here.filter(|e| !e.is_parent)
                .map(|e| e.name.clone())
                .collect(),
            app.net
                .as_ref()
                .unwrap()
                .visible()
                .iter()
                .map(|e| e.name.clone())
                .collect(),
        ]
    };
    let check = |app: &App, want: [&str; 4], what: &str| {
        for list in lists(app) {
            assert_eq!(list, want, "{what}");
        }
    };
    check(
        &app,
        ["Qa.md", "qb.txt", "tt.zip", "a.txt"],
        "접속 전에 고른 정렬",
    );
    let by_name = ["a.txt", "Qa.md", "qb.txt", "tt.zip"];
    let reversed = ["tt.zip", "qb.txt", "Qa.md", "a.txt"];
    for remote_focus in [false, true] {
        app.net_focus = remote_focus;
        press(&mut app, KeyCode::Char('N'), KeyModifiers::SHIFT);
        check(&app, by_name, "Shift-N");
        press(&mut app, KeyCode::Char('_'), KeyModifiers::SHIFT);
        check(&app, reversed, "Shift--");
        press(&mut app, KeyCode::Char('_'), KeyModifiers::SHIFT);
        press(&mut app, KeyCode::Char('s'), KeyModifiers::SHIFT);
        check(&app, ["Qa.md", "qb.txt", "tt.zip", "a.txt"], "Shift-S");
        press(&mut app, KeyCode::Char('E'), KeyModifiers::NONE);
        check(&app, ["Qa.md", "a.txt", "qb.txt", "tt.zip"], "Shift-E");
        press(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
        check(&app, ["Qa.md", "qb.txt", "tt.zip", "a.txt"], "Ctrl-S");
        press(&mut app, KeyCode::Char('T'), KeyModifiers::SHIFT);
        assert_eq!(app.net.as_ref().unwrap().sort, app.cfg.sort, "Shift-T");

        // 글자 찾기 — 같은 글자를 또 누르면 다음, 끝이면 처음으로 돈다.
        press(&mut app, KeyCode::Char('N'), KeyModifiers::SHIFT);
        press(&mut app, KeyCode::Home, KeyModifiers::NONE);
        for (key, want) in [
            ('q', "Qa.md"),
            ('q', "qb.txt"),
            ('q', "Qa.md"),
            ('t', "tt.zip"),
        ] {
            press(&mut app, KeyCode::Char(key), KeyModifiers::NONE);
            let at = if remote_focus {
                app.net.as_ref().unwrap().selected().unwrap().name.clone()
            } else {
                app.current_entry().unwrap().name.clone()
            };
            assert_eq!(at, want, "{key} (remote: {remote_focus})");
        }
    }
    press(&mut app, KeyCode::Char('z'), KeyModifiers::NONE);
    let pane = app.net.as_ref().unwrap();
    assert!(pane.status.contains("No file starts with 'z'"));
    assert_eq!(pane.selected().unwrap().name, "tt.zip");
    // 경로 입력은 `/` 로 연다.
    press(&mut app, KeyCode::Char('/'), KeyModifiers::NONE);
    assert!(app.net.as_ref().unwrap().prompt.is_some());
    let _ = std::fs::remove_dir_all(&local);
}

/// 같은 폴더를 로컬과 서버로 함께 열면 모든 정렬·숨김 표시에서 두 목록이 똑같다.
#[cfg(unix)]
#[test]
fn the_same_folder_looks_the_same_in_both_lists() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let dir = sshd.remote_dir("same");
    for (name, size) in [
        (".zshrc", 5),
        ("a.txt", 30),
        ("README", 7),
        ("readme", 7),
        ("b.tar.gz", 2),
        ("C.TXT", 30),
        (".x.md", 1),
        ("end.", 9),
        ("m1", 4),
        ("k9.rs", 4),
    ] {
        std::fs::write(dir.join(name), vec![b'x'; size]).unwrap();
    }
    for name in ["zdir", "Adir", ".hdir", "big"] {
        std::fs::create_dir(dir.join(name)).unwrap();
    }
    // 폴더 자체의 크기를 키운다 — 크기 정렬에 영향을 주면 안 된다.
    for i in 0..300 {
        std::fs::write(dir.join("big").join(format!("{i}-{}", "n".repeat(60))), b"").unwrap();
    }
    std::os::unix::fs::symlink(dir.join("zdir"), dir.join("link-dir")).unwrap();
    std::os::unix::fs::symlink(dir.join("a.txt"), dir.join("link-file")).unwrap();
    std::os::unix::fs::symlink("nowhere", dir.join("link-broken")).unwrap();

    let mut app = setup(&sshd, &dir);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    app.remote_list(&dir.to_string_lossy());
    wait_for(&mut app, net_ready, "same folder");
    type Row = (String, bool, u64);
    let lists = |app: &App| -> [Vec<Row>; 2] {
        let size = |is_dir: bool, n: u64| if is_dir { 0 } else { n };
        let here = app
            .view
            .iter()
            .map(|i| &app.all[*i])
            .filter(|e| !e.is_parent);
        let there = app.net.as_ref().unwrap().visible();
        [
            here.map(|e| (e.name.clone(), e.is_dir, size(e.is_dir, e.size)))
                .collect(),
            there
                .iter()
                .map(|e| (e.name.clone(), e.is_dir, size(e.is_dir, e.size)))
                .collect(),
        ]
    };
    use crate::fsutil::SortKey;
    for key in [
        SortKey::Name,
        SortKey::Ext,
        SortKey::Size,
        SortKey::Time,
        SortKey::None,
    ] {
        for (dirs_first, desc, hidden) in [
            (true, false, false),
            (true, true, true),
            (false, false, true),
            (false, true, false),
        ] {
            app.cfg.dirs_first = dirs_first;
            app.cfg.descending = desc;
            app.cfg.show_hidden = hidden;
            app.sort_quick(key);
            let [here, there] = lists(&app);
            assert_eq!(here, there, "{} {dirs_first} {desc} {hidden}", key.label());
            assert_eq!(here.len(), if hidden { 17 } else { 14 });
        }
    }
    // `.` 은 어느 창에서 눌러도 두 목록에 함께 적용된다.
    for net_focus in [false, true] {
        app.net_focus = net_focus;
        for _ in 0..2 {
            let before = app.cfg.show_hidden;
            press(&mut app, KeyCode::Char('.'), KeyModifiers::NONE);
            assert_eq!(app.cfg.show_hidden, !before);
            assert_eq!(app.net.as_ref().unwrap().show_hidden, !before);
        }
    }
}

/// 폴더 링크를 복사·이동해도 링크가 가리키는 폴더는 그대로다(올리기·내려받기, 하나·여럿).
#[cfg(unix)]
#[test]
fn copying_or_moving_a_folder_link_never_touches_its_target() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let base = std::env::temp_dir().join(format!("ndir_linkmove_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let mut failed = Vec::new();
    for (n, (download, moving, many)) in [
        (true, true, false),
        (true, false, false),
        (true, true, true),
        (false, true, false),
        (false, false, false),
        (false, true, true),
    ]
    .into_iter()
    .enumerate()
    {
        let what = format!("download {download}, move {moving}, many {many}");
        let local = base.join(format!("local{n}"));
        let real = base.join(format!("real{n}"));
        std::fs::create_dir_all(real.join("sub")).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(real.join("a.txt"), b"keep").unwrap();
        std::fs::write(real.join("sub/b.txt"), b"keep").unwrap();
        let remote = sshd.remote_dir(&format!("data{n}"));
        let (from, to) = if download {
            (&remote, &local)
        } else {
            (&local, &remote)
        };
        std::os::unix::fs::symlink(&real, from.join("link")).unwrap();
        std::fs::write(from.join("plain.txt"), b"plain").unwrap();

        let mut app = setup(&sshd, &local);
        app.open_net_window();
        app.server_pick_accept();
        wait_for(&mut app, |a| a.net.is_some(), "network window");
        wait_for(&mut app, net_ready, "root listing");
        app.remote_list(&remote.to_string_lossy());
        wait_for(&mut app, net_ready, "data listing");
        app.net_focus = download;
        let names: &[&str] = if many {
            &["link", "plain.txt"]
        } else {
            &["link"]
        };
        for name in names {
            if download {
                app.net.as_mut().unwrap().marked.insert(name.to_string());
            } else {
                app.marked.insert(local.join(name));
            }
        }
        let key = if moving { 'w' } else { 'c' };
        press(&mut app, KeyCode::Char(key), KeyModifiers::CONTROL);
        if !download {
            press(&mut app, KeyCode::Char('y'), KeyModifiers::NONE);
        }
        assert!(app.task.is_some(), "{what}: {}", app.status);
        let mut report = String::new();
        let deadline = Instant::now() + Duration::from_secs(25);
        while app.task.is_some() {
            assert!(Instant::now() < deadline, "{what}: timeout");
            app.poll_task();
            std::thread::sleep(Duration::from_millis(5));
        }
        report.push_str(&app.status);
        if let Modal::Message(m) = &app.modal {
            report.push_str(&m.lines.join("\n"));
        }
        let kept = real.join("a.txt").is_file() && real.join("sub/b.txt").is_file();
        let link = crate::fsutil::is_symlink(&from.join("link"));
        let skipped = !to.join("link").join("a.txt").exists();
        let told = report.contains("not followed");
        let plain = !many || (to.join("plain.txt").is_file() && !from.join("plain.txt").exists());
        if !(kept && link && skipped && told && plain) {
            failed.push(format!(
                "{what}: kept {kept}, link {link}, skipped {skipped}, told {told}, plain {plain}: {report}"
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    let _ = std::fs::remove_dir_all(&base);
}

/// 서버와 폴더를 비교하기 전에 옵션을 묻고, 고른 대로 빼고 비교한다. 폴더를 통째로 복사해도
/// 비교에서 뺀(화면에 없던) 파일은 어느 쪽으로도 건드리지 않는다.
#[test]
fn the_remote_compare_asks_what_to_skip_and_copies_only_that() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpask_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    let remote = sshd.dir.clone();
    let skipped = [
        "d/log/x.bin",
        "d/a.LOG",
        "d/n.txt",
        "d/in/Logs/y.bin",
        "d/tmp/z.bin",
        "d/in/temp/z.bin",
        "d/node_modules/m/i.js",
        "d/in/Target/o.bin",
        "d/in/__pycache__/c.pyc",
        "d/.venv/lib/s.py",
    ];
    for (root, text) in [(&local, "local side"), (&remote, "remote")] {
        for name in skipped.iter().chain(&["d/logs.md", "d/in/c.rs", "top.txt"]) {
            std::fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
            std::fs::write(root.join(name), text).unwrap();
        }
    }
    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    app.net_focus = false;
    app.marked.insert(local.join("d"));
    app.marked.insert(local.join("top.txt"));
    let key = |app: &mut App, code| press(app, code, KeyModifiers::NONE);

    // Esc 는 비교를 시작하지 않는다.
    press(&mut app, KeyCode::Char('p'), KeyModifiers::ALT);
    match &app.modal {
        Modal::CompareAsk(st) => {
            assert_eq!(
                st.items().iter().map(|(_, on)| *on).collect::<Vec<_>>(),
                [[true; 7].as_slice(), &[false; 7]].concat()
            );
        }
        other => panic!("옵션 창이어야 한다: {}", modal_name(other)),
    }
    key(&mut app, KeyCode::Esc);
    assert!(matches!(app.modal, Modal::None) && app.compare_job.is_none());

    // 처음 값 그대로 — log·logs·tmp·temp 폴더, Node·Rust·Python 빌드 폴더, *.log, *.txt 가 빠진다. 직접 표시한 파일은 빼지 않는다.
    press(&mut app, KeyCode::Char('p'), KeyModifiers::ALT);
    key(&mut app, KeyCode::Enter);
    wait_for(&mut app, |a| matches!(a.modal, Modal::Compare(_)), "result");
    let rels = |app: &mut App| -> Vec<String> {
        let rows = &compare_state(app).result.rows;
        rows.iter().map(|r| r.rel.clone()).collect()
    };
    let kept = ["d", "d/in", "d/in/c.rs", "d/logs.md", "top.txt"];
    assert_eq!(rels(&mut app), kept);

    // 폴더 d 를 내려받고 다시 올린다.
    let read = |root: &Path, rel: &str| std::fs::read_to_string(root.join(rel)).unwrap();
    for (arrow, from) in [(KeyCode::Left, "remote"), (KeyCode::Right, "again!")] {
        std::fs::write(local.join("d/in/c.rs"), "again!").unwrap();
        press(&mut app, arrow, KeyModifiers::ALT);
        match &app.modal {
            Modal::Confirm(st) => assert!(
                st.message.contains("Not copied")
                    && st
                        .message
                        .contains("log/, logs/, tmp/, temp/, *.log, *.txt, build folders (Node, Rust, Python)"),
                "{}",
                st.message
            ),
            other => panic!("확인창이어야 한다: {}", modal_name(other)),
        }
        key(&mut app, KeyCode::Enter);
        wait_inside_compare(&mut app);
        assert_eq!(read(&local, "d/in/c.rs"), from, "{}", app.status);
        assert_eq!(read(&remote, "d/in/c.rs"), from, "{}", app.status);
        for name in skipped {
            assert_eq!(read(&local, name), "local side", "{name}");
            assert_eq!(read(&remote, name), "remote", "{name}");
        }
        assert_eq!(rels(&mut app), kept, "새로 고쳐도 같은 범위");
    }
    key(&mut app, KeyCode::Esc);

    // 옵션을 끄면 모두 비교한다.
    press(&mut app, KeyCode::Char('p'), KeyModifiers::ALT);
    for _ in 0..7 {
        key(&mut app, KeyCode::Char(' '));
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    wait_for(&mut app, |a| matches!(a.modal, Modal::Compare(_)), "result");
    for name in skipped {
        assert!(rels(&mut app).contains(&name.to_string()), "{name}");
    }
    drop(app);
    let _ = std::fs::remove_dir_all(&local);
}

/// 내용 비교 — 크기·시각이 같아도 내용이 다르면 다르고, CR·시각만 다르면 같다. 두 번째부터는
/// 크기·시각이 그대로인 서버 파일을 다시 읽지 않는다.
#[test]
fn contents_compare_reads_an_unchanged_remote_file_only_once() {
    use crate::ssh::compare::{CompareOptions, CompareState as CS};
    use std::time::SystemTime;
    let Some(sshd) = TestSshd::start() else {
        return;
    };
    let local = std::env::temp_dir().join(format!("ndir_cmpcont_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&local);
    std::fs::create_dir_all(local.join("sub")).unwrap();
    let remote = sshd.remote_dir("cont");
    std::fs::create_dir_all(remote.join("sub")).unwrap();
    let old = SystemTime::now() - Duration::from_secs(1000);
    let write = |path: &Path, bytes: &[u8], time: SystemTime| {
        std::fs::write(path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    };
    let later = old + Duration::from_secs(100);
    let big = vec![3u8; 3_000_000];
    for (name, l, r, r_time) in [
        ("cr.md", &b"a\r\nb\r\n"[..], &b"a\nb\n"[..], old),
        ("sub/edit.md", b"abcd", b"abXd", old),
        ("time.md", b"same", b"same", later),
        ("bin", b"\0\r\n", b"\0\n", old),
        ("big.bin", &big, &big, old),
        ("grown.md", b"abcd", b"ab", old),
    ] {
        write(&local.join(name), l, old);
        write(&remote.join(name), r, r_time);
    }
    let mut app = setup(&sshd, &local);
    app.open_net_window();
    app.server_pick_accept();
    wait_for(&mut app, |a| a.net.is_some(), "network window");
    wait_for(&mut app, net_ready, "root listing");
    let compare = |app: &mut App, contents: bool| -> Vec<(String, CS)> {
        let opts = CompareOptions {
            contents,
            ..CompareOptions::default()
        };
        let remote_dir = remote.to_string_lossy().to_string();
        app.modal = Modal::None;
        app.begin_compare_names(local.clone(), remote_dir, None, opts);
        wait_for(app, |a| matches!(a.modal, Modal::Compare(_)), "result");
        let st = compare_state(app);
        assert!(st.result.warnings.is_empty(), "{:?}", st.result.warnings);
        let rows = st.result.rows.iter().filter(|r| r.rel != "sub");
        rows.map(|r| (r.rel.clone(), r.state)).collect()
    };
    let states = |list: &[(&str, CS)]| -> Vec<(String, CS)> {
        list.iter().map(|(n, s)| (n.to_string(), *s)).collect()
    };
    let by_size = compare(&mut app, false);
    assert!(by_size.contains(&("sub/edit.md".to_string(), CS::Same)));
    let mut want = states(&[
        ("big.bin", CS::Same),
        ("bin", CS::Differs),
        ("cr.md", CS::Same),
        ("grown.md", CS::Differs),
        ("sub/edit.md", CS::Differs),
        ("time.md", CS::Same),
    ]);
    assert_eq!(compare(&mut app, true), want);
    assert_eq!(compare_state(&mut app).result.same, 4, "sub 폴더 포함");

    // 비교한 두 폴더에는 아무것도 만들지 않고, 인덱스는 설정 폴더 안에만 둔다.
    assert_eq!(std::fs::read_dir(&remote).unwrap().count(), 6);
    assert_eq!(std::fs::read_dir(&local).unwrap().count(), 6);
    assert!(crate::ssh::content::index_root().is_dir());

    // 크기·시각을 그대로 두고 내용만 바꾸면 예전 해시를 쓴다 — 다시 읽지 않았다는 뜻이다.
    write(&remote.join("time.md"), b"SAME", later);
    assert_eq!(compare(&mut app, true), want);
    // 시각이 바뀌면 그 파일은 다시 읽는다.
    write(
        &remote.join("time.md"),
        b"SAME",
        later + Duration::from_secs(1),
    );
    want[5].1 = CS::Differs;
    assert_eq!(compare(&mut app, true), want);
    // 로컬 파일은 시각을 되돌려 놓아도 바뀐 것을 안다.
    #[cfg(unix)]
    {
        write(&local.join("time.md"), b"SAME", old);
        want[5].1 = CS::Same;
        assert_eq!(compare(&mut app, true), want);
    }
    // 크기·시각이 같고 내용만 다른 파일을 복사한 뒤에도 옛 해시를 쓰지 않는다(두 방향).
    for (key, text) in [
        (crossterm::event::KeyCode::Right, &b"abcd"[..]),
        (crossterm::event::KeyCode::Left, &b"wxyz"[..]),
    ] {
        if text == b"wxyz" {
            write(
                &remote.join("sub/edit.md"),
                text,
                old - Duration::from_secs(5),
            );
            write(
                &local.join("sub/edit.md"),
                b"1234",
                old - Duration::from_secs(5),
            );
            let rows = compare(&mut app, true);
            assert!(rows.contains(&("sub/edit.md".to_string(), CS::Differs)));
        }
        let st = compare_state(&mut app);
        st.expanded.insert("sub".to_string());
        let rows = st.visible_rows();
        let at =
            |v: &crate::remote_ui::CompareVisibleRow| st.result.rows[v.row].rel == "sub/edit.md";
        st.sel = rows.iter().position(at).unwrap();
        press(&mut app, key, crossterm::event::KeyModifiers::NONE);
        press(
            &mut app,
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        );
        wait_inside_compare(&mut app);
        for root in [&local, &remote] {
            assert_eq!(std::fs::read(root.join("sub/edit.md")).unwrap(), text);
        }
        let rows = &compare_state(&mut app).result.rows;
        let row = rows.iter().find(|r| r.rel == "sub/edit.md").unwrap();
        assert_eq!(row.state, CS::Same, "복사한 뒤에는 같다");
    }
    drop(app);
    let _ = std::fs::remove_dir_all(&local);
}

/// 로컬 폴더 비교는 내용까지 보고, 못 읽은 파일은 같다고 하지 않으며, Esc 로 취소된다.
#[test]
fn local_folder_compare_reads_contents_and_can_be_cancelled() {
    use crate::ssh::compare::CompareState as CS;
    let base = std::env::temp_dir().join(format!("ndir_cmplocal_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (left, right) = (base.join("l"), base.join("r"));
    for dir in [&left, &right] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("same.txt"), b"x").unwrap();
        // 이름 붙은 파이프는 열면 멈춘다 — 읽지 않고 넘어가야 한다.
        #[cfg(unix)]
        assert!(std::process::Command::new("mkfifo")
            .arg(dir.join("pipe"))
            .status()
            .unwrap()
            .success());
    }
    std::fs::write(left.join("edit.log"), b"one\r\n").unwrap();
    std::fs::write(right.join("edit.log"), b"two\r\n").unwrap();
    std::fs::write(left.join("cr.txt"), b"a\r\nb").unwrap();
    std::fs::write(right.join("cr.txt"), b"a\nb").unwrap();
    let mut app = App::new(Config::load(), Some(left.clone()));
    app.local_compare_now(left.clone(), right.clone());
    let st = compare_state(&mut app);
    let state = |name: &str| st.result.rows.iter().find(|r| r.rel == name).unwrap().state;
    assert_eq!(state("same.txt"), CS::Same);
    assert_eq!(state("cr.txt"), CS::Same);
    assert_eq!(state("edit.log"), CS::Differs, "로컬끼리는 빼지 않는다");
    #[cfg(unix)]
    {
        assert_eq!(state("pipe"), CS::Differs);
        assert_eq!(st.result.warnings.len(), 1, "{:?}", st.result.warnings);
    }

    app.modal = Modal::None;
    app.local_compare_folders(left.clone(), right.clone());
    assert!(matches!(app.modal, Modal::Comparing));
    let cancel = app.compare_job.as_ref().unwrap().cancel.clone();
    press(
        &mut app,
        crossterm::event::KeyCode::Esc,
        crossterm::event::KeyModifiers::NONE,
    );
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert!(app.compare_job.is_none() && matches!(app.modal, Modal::None));
    let _ = std::fs::remove_dir_all(&base);
}
