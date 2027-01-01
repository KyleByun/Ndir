//! 네트워크 창(Alt-N) 흐름 — 서버 연결 → 원격 파일 목록 → 양방향 복사 → Alt-P 비교.
//!
//! 상태 기계는 `App` 의 필드(`net`, `net_conn`, `remote`, `compare_job`, `compare_pick`,
//! `compare_ctx`)에 있고, 여기에는 그 전이를 다루는 메서드만 둔다(App 의 다른 모듈과 같은 방식).

use std::collections::HashSet;
use std::path::PathBuf;

use crate::app::{App, ConfirmAction, ConfirmState, Modal};
use crate::fsutil::SortKey;
use crate::remote_ui::{
    CompareCtx, ComparePick, CompareState, CompareUpload, NetConn, RemotePaneState, RemotePrompt,
    ServerAuthState, ServerPickState,
};
use crate::servers::{AuthKind, ServerDef};
use crate::ssh::compare::CompareOptions;
use crate::ssh::connect::{Credentials, Secret, Target, DEFAULT_TIMEOUT_MS};
use crate::ssh::session::{RemoteEvent, RemoteSession};
use crate::ssh::transfer::{
    spawn_compare, spawn_download, spawn_download_over, spawn_local_compare, spawn_upload,
    spawn_upload_selection, CompareRequest, UploadAuth, UploadPlan,
};
use crate::ssh::{normalize_remote, remote_join, remote_parent};

impl App {
    /// Alt-N — 네트워크 창을 연다(오른쪽/하단 패널).
    ///
    /// 이미 열려 있으면 그 창으로 키 포커스를 옮긴다. 아니면 서버 선택부터 시작하고,
    /// 연결이 되면 로컬 목록을 그대로 둔 채 네트워크 창을 띄운다.
    pub fn open_net_window(&mut self) {
        if self.net.is_some() {
            self.net_focus = true;
            return;
        }
        self.compare_pick = None;
        self.modal = Modal::ServerPick(ServerPickState::new());
    }

    /// 지금 연결 정보(서버 + 비밀번호).
    fn remote_auth(&self) -> Option<UploadAuth> {
        let conn = self.net_conn.as_ref()?;
        let def = &conn.server;
        Some(UploadAuth {
            target: Target::from_def(def, if def.port == 0 { 22 } else { def.port }),
            cred: Credentials {
                password: if conn.password.is_empty() {
                    None
                } else {
                    Some(Secret::new(conn.password.clone()))
                },
                passphrase: None,
            },
            timeout_ms: DEFAULT_TIMEOUT_MS,
        })
    }

    /// 같은 장비(이 컴퓨터)에 접속하려 하면 안내를 돌려준다 — 연결하지 않는다.
    ///
    /// 같은 장비에 붙으면 로컬 목록과 같은 파일을 양쪽에 보게 되어 위험하므로, 접속하는
    /// 대신 "같은 곳"이라고 알려 주고 멈춘다.
    fn local_host_refusal(&self, def: &ServerDef) -> Option<String> {
        #[cfg(test)]
        if self.allow_local_connect {
            return None;
        }
        let port = if def.port == 0 { 22 } else { def.port };
        if crate::ssh::local::is_local_host(&def.host, port) {
            return Some(format!(
                "Same machine — {} is this computer (already in the local list, not connected)",
                def.display_name()
            ));
        }
        None
    }

    /// 서버 선택 창에서 Enter — 비밀번호 인증이면 입력 창을, 아니면 바로 연결한다.
    pub fn server_pick_accept(&mut self) {
        let def = match &mut self.modal {
            Modal::ServerPick(st) => match st.selected() {
                Some(d) => d,
                None => {
                    st.status = "No servers — press n to add one".to_string();
                    return;
                }
            },
            _ => return,
        };
        if let Some(msg) = self.local_host_refusal(&def) {
            if let Modal::ServerPick(st) = &mut self.modal {
                st.status = msg;
            }
            return;
        }
        if def.auth == AuthKind::Password {
            // 볼트에 저장된 비밀번호가 있으면 묻지 않고 바로 연결한다.
            if let Some(password) = crate::secret::load_password(&def.name) {
                self.begin_remote_connect(def, password);
                return;
            }
            self.modal = Modal::ServerAuth(ServerAuthState::new(def));
            return;
        }
        self.begin_remote_connect(def, String::new());
    }

    /// 비밀번호 입력 창에서 Enter.
    pub fn server_auth_accept(&mut self, mut st: ServerAuthState) {
        if let Some(msg) = self.local_host_refusal(&st.def) {
            st.status = msg;
            self.modal = Modal::ServerAuth(st);
            return;
        }
        let user = st.user.trim().to_string();
        if user.is_empty() {
            st.status = "User is required".to_string();
            self.modal = Modal::ServerAuth(st);
            return;
        }
        if st.password.is_empty() {
            st.status = "Password is required".to_string();
            self.modal = Modal::ServerAuth(st);
            return;
        }
        let mut def = st.def.clone();
        def.user = user;
        self.begin_remote_connect(def, st.password.clone());
    }

    /// 원격 세션을 백그라운드에서 연다.
    fn begin_remote_connect(&mut self, def: ServerDef, password: String) {
        if let Some(msg) = self.local_host_refusal(&def) {
            self.status = msg;
            return;
        }
        self.net_conn = Some(NetConn {
            server: def,
            password,
        });
        let Some(auth) = self.remote_auth() else {
            return;
        };
        self.remote = Some(RemoteSession::spawn(auth));
    }

    /// 지금 서버로 다시 연결한다(호스트키를 신뢰한 뒤 재시도).
    pub fn retry_remote_connect(&mut self) {
        let Some(conn) = self.net_conn.clone() else {
            return;
        };
        if let Some(msg) = self.local_host_refusal(&conn.server) {
            self.status = msg;
            return;
        }
        self.remote = None;
        self.begin_remote_connect(conn.server, conn.password);
    }

    /// 원격 세션의 이벤트를 확인한다(있으면 처리하고 true).
    pub fn poll_remote(&mut self) -> bool {
        // 종료 확인창이 떠 있으면 결과·실패 창이 그 확인창을 덮지 않게 미룬다.
        if self.quit_confirm_open() {
            return false;
        }
        let Some(session) = self.remote.as_ref() else {
            return false;
        };
        let mut events = Vec::new();
        while let Ok(ev) = session.rx.try_recv() {
            events.push(ev);
        }
        if events.is_empty() {
            return false;
        }
        for ev in events {
            self.handle_remote_event(ev);
            // 비교 중에는 목록 응답·읽기 응답 등이 원격 창 잠금을 풀지 못하게 다시 잠근다.
            self.hold_compare_lock();
        }
        true
    }

    /// 비교 작업이 도는 동안 원격 창 입력 잠금을 유지한다 — 응답 처리(`apply_list` 등)가
    /// `busy` 를 다시 계산해 풀어 버려도 비교가 끝날 때까지는 잠가 둔다.
    pub(crate) fn hold_compare_lock(&mut self) {
        if self.compare_job.is_none() {
            return;
        }
        let Some(pane) = self.net.as_mut() else {
            return;
        };
        // 다른 작업(삭제·목록·새로 고침·읽기)이 남아 있지 않을 때만 비교가 잠금을 소유한다.
        if pane.pending.is_none()
            && pane.refresh_path.is_none()
            && pane.read_pending.is_none()
            && !pane.deleting
        {
            pane.busy = true;
        }
    }

    fn handle_remote_event(&mut self, ev: RemoteEvent) {
        match ev {
            RemoteEvent::Connected(Ok(info)) => {
                let (name, path) = match self.net_conn.as_ref().map(|c| c.server.clone()) {
                    Some(def) => {
                        let path = def
                            .remote_dir
                            .as_deref()
                            .map(|d| normalize_remote(d.trim()))
                            .unwrap_or_else(|| info.home.clone());
                        (def.display_name(), path)
                    }
                    None => (String::new(), info.home.clone()),
                };
                // 네트워크 창을 띄운다 — 로컬 목록은 그대로 보이고 키 포커스는 창으로 간다.
                let st = RemotePaneState::new(&name, &info.home, &path, &info.drives);
                self.net = Some(st);
                self.sync_net_view();
                self.net_focus = true;
                self.compare_pick = None;
                self.modal = Modal::None;
                self.remote_list(&path);
            }
            RemoteEvent::Connected(Err(crate::ssh::SshError::HostKeyUnknown(fp))) => {
                // 인증 전에 멈췄다 — 지문을 보여 주고 사용자가 신뢰를 확인해야 다시 연결한다.
                self.remote = None;
                let def = self.net_conn.as_ref().map(|c| c.server.clone());
                let (name, message) = match &def {
                    Some(d) => (
                        d.name.clone(),
                        format!(
                            "Unknown host key for {} ({}@{}:{})\n{}\nTrust it and connect?",
                            d.display_name(),
                            d.user,
                            d.host,
                            d.port,
                            fp
                        ),
                    ),
                    None => (
                        String::new(),
                        format!("Unknown host key\n{fp}\nTrust it and connect?"),
                    ),
                };
                self.return_modal = Some(Box::new(Modal::ServerPick(ServerPickState::new())));
                self.modal = Modal::Confirm(crate::app::ConfirmState {
                    title: "Host key".to_string(),
                    message,
                    action: crate::app::ConfirmAction::TrustHostKey {
                        name,
                        fingerprint: fp,
                    },
                });
            }
            RemoteEvent::Connected(Err(e)) => {
                self.remote = None;
                let msg = e.to_string();
                let def = self.net_conn.as_ref().map(|c| c.server.clone());
                match def {
                    Some(def) if def.auth == AuthKind::Password => {
                        let mut st = ServerAuthState::new(def);
                        st.status = msg;
                        self.modal = Modal::ServerAuth(st);
                    }
                    Some(_) => {
                        let mut st = ServerPickState::new();
                        st.status = msg;
                        self.modal = Modal::ServerPick(st);
                    }
                    None => {
                        self.modal = Modal::None;
                        self.status = msg;
                    }
                }
            }
            RemoteEvent::Listed { id, result } => {
                // 트리 고르기 창이 목록을 기다리는 중이면 그 창에 반영한다.
                if let Modal::RemoteTreePick(st) = &mut self.modal {
                    if st.pending.as_ref().is_some_and(|(pid, _, _)| *pid == id) {
                        st.apply_list(id, result.map_err(|e| e.to_string()));
                        return;
                    }
                }
                let mut report: Option<Vec<String>> = None;
                if let Some(st) = self.net.as_mut() {
                    let path = st
                        .pending
                        .as_ref()
                        .filter(|(pid, _)| *pid == id)
                        .map(|(_, p)| p.clone())
                        .unwrap_or_default();
                    if st.apply_list(id, &path, result.map_err(|e| e.to_string())) {
                        // 삭제 실패는 목록을 다시 읽은 뒤에 창으로 보여 준다(상태줄은 지워지므로).
                        if let Some(lines) = st.delete_report.take() {
                            st.status = format!("{} item(s) could not be deleted", lines.len());
                            report = Some(lines);
                        }
                    }
                }
                if let Some(lines) = report {
                    // 다른 창(입력·확인)이 떠 있으면 덮지 않고 그 창 위에 띄운다 —
                    // 닫으면 원래 화면(입력 중이던 내용 포함)으로 돌아간다.
                    let body = lines.join("\n");
                    let back = std::mem::replace(&mut self.modal, Modal::None);
                    if matches!(back, Modal::None) {
                        self.open_message("Delete failed", &body);
                    } else {
                        self.open_message_over("Delete failed", &body, back);
                    }
                }
            }
            RemoteEvent::Read(result) => {
                // 읽어 온 바이트를 — 편집 요청이면 임시 파일로 저장해 명령을 실행하고,
                // 파일 비교(Alt-P)면 차이 화면을 열고, 아니면(F2/Ctrl-V) 서버 창 영역의
                // 내부 뷰어로 연다.
                let path = self.net.as_mut().and_then(|st| st.read_pending.take());
                if let Some(st) = self.net.as_mut() {
                    st.busy = st.pending.is_some() || st.refresh_path.is_some();
                }
                // 폴더 비교에서 Enter 로 연 파일 — 원격 사본을 읽었으면 파일 비교로,
                // 로컬 사본과 견준다. Esc 를 누르면 비교 화면으로 돌아간다.
                if let Some(pd) = self.pending_compare_diff.take() {
                    match result {
                        Ok(bytes) => {
                            self.compare_back = Some(pd.back);
                            self.open_file_diff_targets(
                                &pd.left_name,
                                &pd.right_name,
                                &pd.left_bytes,
                                &bytes,
                                pd.left_target,
                                pd.right_target,
                            );
                        }
                        Err(e) => {
                            self.status = e.to_string();
                            self.modal = Modal::Compare(*pd.back);
                        }
                    }
                    return;
                }
                if let Some(pdiff) = self.pending_diff.take() {
                    match result {
                        Ok(remote_bytes) => match std::fs::read(&pdiff.local_path) {
                            Ok(local_bytes) => {
                                let (dir, name) = match pdiff.remote_path.rsplit_once('/') {
                                    Some((d, n)) => (d.to_string(), n.to_string()),
                                    None => (pdiff.remote_path.clone(), pdiff.remote_name.clone()),
                                };
                                self.open_file_diff_targets(
                                    &pdiff.local_name,
                                    &pdiff.remote_name,
                                    &local_bytes,
                                    &remote_bytes,
                                    Some(crate::diff::DiffSideTarget::Local(
                                        pdiff.local_path.clone(),
                                    )),
                                    Some(crate::diff::DiffSideTarget::Remote { dir, name }),
                                );
                            }
                            Err(e) => {
                                self.status = format!("{}: {e}", pdiff.local_path.display());
                            }
                        },
                        Err(e) => {
                            if let Some(st) = self.net.as_mut() {
                                st.status = e.to_string();
                            }
                        }
                    }
                    return;
                }
                if let Some(edit) = self.pending_edit.take() {
                    match result {
                        Ok(bytes) => match write_edit_temp(&edit, &bytes) {
                            Ok((temp_root, temp_file, digest)) => {
                                let cmd = match expand_remote_command(
                                    &edit.template,
                                    &temp_file.to_string_lossy(),
                                    &edit.remote_dir,
                                ) {
                                    Ok(cmd) => cmd,
                                    Err(e) => {
                                        let _ = std::fs::remove_dir_all(&temp_root);
                                        if let Some(st) = self.net.as_mut() {
                                            st.status = e;
                                        }
                                        return;
                                    }
                                };
                                self.edit_after = Some(EditAfter {
                                    remote_dir: edit.remote_dir,
                                    name: edit.name,
                                    temp_root,
                                    temp_file,
                                    orig_digest: digest,
                                    command: cmd.clone(),
                                });
                                self.run_request = Some(crate::app::RunRequest {
                                    cmd,
                                    capture: false,
                                });
                            }
                            Err(e) => {
                                if let Some(st) = self.net.as_mut() {
                                    st.status = format!("Cannot edit: {e}");
                                }
                            }
                        },
                        Err(e) => {
                            if let Some(st) = self.net.as_mut() {
                                st.status = e.to_string();
                            }
                        }
                    }
                    return;
                }
                let mut view: Option<(String, Vec<u8>)> = None;
                if let Some(st) = self.net.as_mut() {
                    match result {
                        Ok(bytes) => {
                            let name = path
                                .as_deref()
                                .map(crate::ssh::remote_name)
                                .unwrap_or_else(|| "remote file".to_string());
                            st.status.clear();
                            view = Some((name, bytes));
                        }
                        Err(e) => st.status = e.to_string(),
                    }
                }
                if let Some((name, bytes)) = view {
                    let vs = crate::viewer::ViewState::from_bytes(&name, &bytes);
                    // 서버 창 영역의 뷰어로 연다 — 로컬 창은 그대로 보이고 Tab 으로 오간다.
                    if let Some(pane) = self.net.as_mut() {
                        pane.view = Some(vs);
                    }
                }
            }
            RemoteEvent::Deleted(result) => {
                self.finish_one_remote_delete(result);
            }
            RemoteEvent::Op(result) => {
                let mut refresh: Option<String> = None;
                if let Some(st) = self.net.as_mut() {
                    st.busy = false;
                    match result {
                        Ok(msg) => {
                            st.status = msg;
                            refresh = st.refresh_path.take();
                        }
                        Err(e) => {
                            st.refresh_path = None;
                            st.status = e.to_string();
                        }
                    }
                }
                if let Some(path) = refresh {
                    self.remote_list(&path);
                }
            }
        }
    }

    /// 서버 창의 기능키 — 로컬 목록과 같은 규칙이다(F2 는 보기, F1~F9·Shift·Ctrl 은 hotkey).
    pub fn net_function_key(&mut self, n: u8, shift: bool, ctrl: bool) {
        use crate::config::HotkeyKind;
        match n {
            1 if shift => self.open_settings(),
            10 => self.open_mcd(),
            11 => self.open_qcd(),
            12 => {
                if ctrl {
                    self.open_settings();
                } else {
                    self.open_menu();
                }
            }
            13 => self.open_settings(),
            2 if !shift && !ctrl => self.view_remote_selected(),
            14..=21 => self.run_net_hotkey(HotkeyKind::Shift, (n - 12) as usize),
            1..=9 => {
                let kind = if ctrl {
                    HotkeyKind::Ctrl
                } else if shift {
                    HotkeyKind::Shift
                } else {
                    HotkeyKind::Plain
                };
                self.run_net_hotkey(kind, n as usize);
            }
            _ => {}
        }
    }

    /// 서버 창에서 hotkey 실행 — 로컬 hotkey 와 같은 명령을 원격 선택 항목에 대해 실행한다.
    ///
    /// 명령이 `%f`/`%F` 를 쓰고 원격 **파일**을 고르고 있으면 그 파일을 임시로 내려받아
    /// 임시 경로로 명령(예: nano)을 실행하고, 끝난 뒤 내용이 바뀌었으면 서버로 되올린다.
    /// 그 밖에는 `%d`/`%D` 를 원격 현재 폴더로 바꿔 그대로 실행한다.
    pub fn run_net_hotkey(&mut self, kind: crate::config::HotkeyKind, n: usize) {
        use crate::config::HotkeyKind;
        if kind == HotkeyKind::Shift && n == 1 {
            self.open_settings();
            return;
        }
        if kind == HotkeyKind::Plain && n == 2 {
            self.view_remote_selected();
            return;
        }
        let cmd = self.hotkey_command(kind, n);
        if cmd.trim().is_empty() {
            let idx = crate::config::slot_index(kind, n);
            self.open_input(
                crate::app::InputKind::Hotkey(idx),
                &format!("{} shortcut", kind.label(n)),
                "",
            );
            self.status = format!("{} has no command yet - type one", kind.label(n));
            return;
        }
        if cmd.trim() == "help" {
            self.open_help();
            return;
        }
        let Some(pane) = self.net.as_ref() else {
            return;
        };
        let dir = pane.path.clone();
        let selected = pane.selected().cloned();
        let wants_file = cmd.contains("%f") || cmd.contains("%F");
        // 원격 파일 편집 — 임시로 받아 명령을 실행하고 바뀌면 되올린다.
        if wants_file {
            match selected {
                Some(e) if !e.is_dir => {
                    let path = remote_join(&dir, &e.name);
                    self.pending_edit = Some(PendingEdit {
                        template: cmd,
                        remote_dir: dir,
                        name: e.name.clone(),
                    });
                    if let Some(pane) = self.net.as_mut() {
                        pane.status = format!("Reading {}…", e.name);
                        pane.read_pending = Some(path.clone());
                        pane.busy = true;
                    }
                    if let Some(session) = self.remote.as_ref() {
                        session.read_file(&path);
                    }
                    return;
                }
                Some(e) => {
                    // 폴더는 임시로 받을 수 없으므로 원격 경로 문자열로 확장해 실행한다.
                    let target = remote_join(&dir, &e.name);
                    self.run_remote_hotkey(&cmd, &target, &dir);
                    return;
                }
                None => {
                    if let Some(pane) = self.net.as_mut() {
                        pane.status = "Select a file first".to_string();
                    }
                    return;
                }
            }
        }
        self.run_remote_hotkey(&cmd, &dir, &dir);
    }

    /// 서버 창 hotkey 의 변수를 바꿔 실행을 요청한다. 안전하게 넣을 수 없으면 이유를 알린다.
    fn run_remote_hotkey(&mut self, cmd: &str, file: &str, dir: &str) {
        match expand_remote_command(cmd, file, dir) {
            Ok(cmd) => {
                self.run_request = Some(crate::app::RunRequest {
                    cmd,
                    capture: false,
                });
            }
            Err(e) => {
                if let Some(pane) = self.net.as_mut() {
                    pane.status = e;
                }
            }
        }
    }

    /// 명령 실행이 끝난 뒤 — 편집용 임시 파일이 바뀌었으면 서버의 원래 경로로 되올린다.
    ///
    /// 바뀌지 않았을 때: 터미널 편집기(nano 등)는 끝난 것이 확실하므로 그 편집의 임시
    /// 폴더만 지운다. GUI 편집기는 명령이 먼저 끝나도 창이 아직 열려 있을 수 있으므로
    /// (저장이 나중에 일어남) 수정본을 보존하고 자동 업로드를 하지 않는다고 알린다.
    pub fn finish_remote_edit(&mut self) {
        let Some(after) = self.edit_after.take() else {
            return;
        };
        let changed = std::fs::read(&after.temp_file)
            .map(|b| content_digest(&b) != after.orig_digest)
            .unwrap_or(false);
        if !changed {
            if crate::fsutil::is_gui_command(&after.command, &self.cwd) {
                self.status = format!(
                    "GUI editor: {} not uploaded automatically — edited copy kept at {}",
                    after.name,
                    after.temp_file.display()
                );
            } else {
                self.status = format!("No changes: {}", after.name);
                let _ = std::fs::remove_dir_all(&after.temp_root);
            }
            return;
        }
        let Some(auth) = self.remote_auth() else {
            return;
        };
        let size = std::fs::metadata(&after.temp_file)
            .map(|m| m.len())
            .unwrap_or(0);
        let mtime = std::fs::metadata(&after.temp_file)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        // 임시 파일은 안전한 이름으로 열었을 수 있다. 원격 이름은 로컬에서 쓸 수 없는 이름일 수
        // 있으므로(Windows 의 `?`·`:` 등) 로컬 경로를 따로 넘긴다.
        let plan = UploadPlan {
            local_root: after.temp_root.clone(),
            remote_root: after.remote_dir.clone(),
            files: vec![crate::ssh::compare::UploadFile {
                rel: after.name.clone(),
                size,
                mtime,
                local: Some(after.temp_file.clone()),
            }],
            dirs: Vec::new(),
            warnings: Vec::new(),
            missing: Vec::new(),
            move_source: false,
            move_top: Vec::new(),
            overwrite_existing: true,
        };
        self.net_refresh = true;
        self.status = format!("Uploading {} to {}", after.name, after.remote_dir);
        if let Some(pane) = self.net.as_mut() {
            pane.status = format!("Uploading {}…", after.name);
        }
        // 성공이 확인될 때까지 수정본(임시 폴더)을 보관한다 — 결과는 작업 완료 때 처리.
        self.edit_upload = Some(after);
        self.task = Some(spawn_upload(auth, plan));
    }

    /// 편집한 원격 파일의 되올리기 작업이 끝났을 때 — 성공이면 임시 파일을 지우고,
    /// 실패면 수정본을 보존하고 경로·복구 방법을 알린다.
    pub fn finish_edit_upload(&mut self, summary: &str) {
        let Some(after) = self.edit_upload.take() else {
            return;
        };
        let ok = summary.starts_with("Upload done")
            && summary.contains("1 uploaded")
            && summary.contains("0 failed");
        if ok {
            let _ = std::fs::remove_dir_all(&after.temp_root);
            self.status = format!("Uploaded {} to {}", after.name, after.remote_dir);
        } else {
            let path = after.temp_file.display().to_string();
            self.status = format!("Upload failed — edited copy kept at {path}");
            self.open_message(
                "Upload failed",
                &format!(
                    "Could not upload {} to {}.\nThe edited copy is kept at:\n{}\n\nCopy it back manually (Ctrl-C from the local pane) or fix the connection and edit again.",
                    after.name, after.remote_dir, path
                ),
            );
        }
    }

    /// 서버 창의 Shift+글자 — Shift-D(드라이브 목록), Shift-F(폴더 트리 고르기),
    /// Shift-R(다시 읽기, 로컬 목록의 Shift-R 과 같은 규칙 — Alt-R 의 대체 키).
    pub fn remote_shift_char(&mut self, c: char) {
        match c.to_ascii_lowercase() {
            'd' => self.open_remote_drives(),
            'f' => self.open_remote_tree_pick(),
            'r' => {
                let Some(cur) = self.net.as_ref().map(|st| st.path.clone()) else {
                    return;
                };
                self.remote_list(&cur);
            }
            'z' | 'h' => self.toggle_hidden(),
            'n' => self.remote_sort(|app| app.sort_quick(SortKey::Name)),
            'e' => self.remote_sort(|app| app.sort_quick(SortKey::Ext)),
            's' => self.remote_sort(|app| app.sort_quick(SortKey::Size)),
            't' => self.remote_sort(|app| app.sort_quick(SortKey::Time)),
            _ => {
                // 로컬 목록처럼 맡은 기능이 없는 글자는 이름 찾기로 쓴다.
                if let (true, Some(st)) = (c.is_ascii_uppercase(), self.net.as_mut()) {
                    st.jump_letter(c);
                }
            }
        }
    }

    /// 서버 창에서 누른 정렬 키 — 로컬과 함께 쓰는 정렬을 바꾸고 상태 줄에 알린다. (26-12-30)
    pub fn remote_sort(&mut self, change: impl FnOnce(&mut App)) {
        change(self);
        if let Some(st) = self.net.as_mut() {
            st.status = st.sort_label();
        }
    }

    /// 서버 창 Shift-D — 서버 드라이브/볼륨 목록 창을 연다(Enter 로 그곳으로 이동).
    pub fn open_remote_drives(&mut self) {
        let Some(st) = self.net.as_ref() else {
            return;
        };
        if st.drives.is_empty() {
            if let Some(st) = self.net.as_mut() {
                st.status = "No drives on the server".to_string();
            }
            return;
        }
        let items = st.drives.clone();
        let sel = st.drive_index();
        self.modal = Modal::RemoteDrives(crate::remote_ui::RemoteDrivesState { items, sel });
    }

    /// 서버 창 Shift-F — 서버 폴더 트리 고르기 창을 연다(기준 폴더 목록은 응답을 기다린다).
    pub fn open_remote_tree_pick(&mut self) {
        let Some(st) = self.net.as_ref() else {
            return;
        };
        let mut pick =
            crate::remote_ui::RemoteTreePickState::new(&st.server_name, &st.drives, &st.path);
        let node = pick.tree.root_node();
        let path = pick.tree.nodes[node].path.clone();
        self.remote_tree_pick_list(&mut pick, node, &path);
        self.modal = Modal::RemoteTreePick(pick);
    }

    /// 원격 목록 요청 번호(네트워크 창·트리 창이 함께 쓰는 하나의 수열).
    fn next_remote_req_id(&mut self) -> u64 {
        self.remote_req_id += 1;
        self.remote_req_id
    }

    /// 트리 고르기 창의 노드 목록을 요청한다(응답은 `poll_remote` 가 그 창에 반영한다).
    pub fn remote_tree_pick_list(
        &mut self,
        pick: &mut crate::remote_ui::RemoteTreePickState,
        node: usize,
        path: &str,
    ) {
        let id = self.next_remote_req_id();
        pick.pending = Some((id, node, path.to_string()));
        if let Some(session) = self.remote.as_ref() {
            session.list(id, path);
        }
    }

    /// 원격 폴더 목록을 요청한다(결과는 `poll_remote` 가 채운다).
    pub fn remote_list(&mut self, path: &str) {
        if self.net.is_none() {
            return;
        }
        let id = self.next_remote_req_id();
        let Some(st) = self.net.as_mut() else { return };
        let (id, path) = st.begin_list(path, id);
        if let Some(session) = self.remote.as_ref() {
            session.list(id, &path);
        }
    }

    /// 원격 폴더 생성/이름 변경/경로 이동 입력을 실행한다.
    pub fn execute_remote_prompt(
        &mut self,
        st: &mut RemotePaneState,
        prompt: RemotePrompt,
        text: String,
    ) {
        match prompt {
            // Go 는 키 처리 쪽에서 직접 remote_list 로 보낸다(여기 오면 할 일 없음).
            RemotePrompt::Go { .. } => {}
            RemotePrompt::Mkdir { .. } => {
                if invalid_remote_name(&text) {
                    st.status = "Invalid folder name".to_string();
                    return;
                }
                let base = st.path.clone();
                let path = prompt_target(&base, &text);
                st.refresh_path = Some(base);
                st.status = format!("Creating {path}…");
                st.busy = true;
                if let Some(session) = self.remote.as_ref() {
                    session.mkdir(&path);
                }
            }
            RemotePrompt::NewFile { .. } => {
                if invalid_remote_name(&text) {
                    st.status = "Invalid file name".to_string();
                    return;
                }
                let base = st.path.clone();
                let path = prompt_target(&base, &text);
                st.refresh_path = Some(base);
                st.status = format!("Creating file {text}…");
                st.busy = true;
                if let Some(session) = self.remote.as_ref() {
                    session.create_file(&path);
                }
            }
            RemotePrompt::Rename { from, .. } => {
                if invalid_remote_name(&text) {
                    st.status = "Invalid folder name".to_string();
                    return;
                }
                let parent = parent_of(&from);
                let to = prompt_target(&parent, &text);
                if to == from {
                    return;
                }
                st.refresh_path = Some(parent);
                st.status = format!("Renaming to {text}…");
                st.busy = true;
                if let Some(session) = self.remote.as_ref() {
                    session.rename(&from, &to);
                }
            }
        }
    }

    /// F2 / Ctrl-V — 선택한 원격 파일을 읽어 와 내부 뷰어로 보여 준다(임시 다운로드).
    pub fn view_remote_selected(&mut self) {
        let Some(st) = self.net.as_mut() else {
            return;
        };
        let Some(e) = st.selected().cloned() else {
            st.status = "Select a file to view".to_string();
            return;
        };
        if e.is_dir {
            st.status = "Cannot view a directory".to_string();
            return;
        }
        let path = remote_join(&st.path, &e.name);
        st.read_pending = Some(path.clone());
        st.status = format!("Reading {}…", e.name);
        st.busy = true;
        if let Some(session) = self.remote.as_ref() {
            session.read_file(&path);
        }
    }

    /// 지금 원격 창에서 여러 항목 삭제가 진행 중인지 — 이 동안은 입력과 창 사이
    /// 복사·이동을 모두 막는다(삭제 큐와 섞이면 옮긴 파일이 삭제될 수 있다).
    pub fn remote_deleting(&self) -> bool {
        self.net.as_ref().is_some_and(|st| st.deleting)
    }

    /// 삭제가 진행 중이라 복사·이동을 막고 남은 항목 수를 알린다.
    fn block_while_deleting(&mut self) -> bool {
        if !self.remote_deleting() {
            return false;
        }
        let left = self
            .net
            .as_ref()
            .map(|st| st.delete_queue.len() + usize::from(st.delete_current.is_some()))
            .unwrap_or(0);
        self.status = format!("Remote delete in progress ({left} left)");
        true
    }

    /// 원격 선택(또는 표시한 항목들)을 로컬 목록의 현재 폴더로 내려받는다.
    ///
    /// `move_mode` 면 내려받기가 확인된 원격 원본을 지운다(이동).
    pub fn begin_net_download(&mut self, move_mode: bool) {
        if self.block_while_deleting() {
            return;
        }
        let Some(auth) = self.remote_auth() else {
            return;
        };
        let Some(pane) = self.net.as_ref() else {
            return;
        };
        let items = pane.selected_items();
        if items.is_empty() {
            return;
        }
        let remote_cwd = pane.path.clone();
        let local_cwd = self.cwd.clone();
        // 폴더 하나만 골랐으면 그 폴더를 로컬 cwd 아래 같은 이름으로 만든다.
        let single_dir = items.len() == 1 && items[0].1;
        let (remote_root, names, local_root) = if single_dir {
            let name = items[0].0.clone();
            (remote_join(&remote_cwd, &name), None, local_cwd.join(&name))
        } else {
            let names: Vec<String> = items.iter().map(|(n, _)| n.clone()).collect();
            (remote_cwd, Some(names), local_cwd)
        };
        self.compare_pick = None;
        self.cancel_compare_job();
        self.modal = Modal::None;
        self.net_refresh = true;
        self.status = format!(
            "{} to {}",
            if move_mode { "Moving" } else { "Downloading" },
            local_root.display()
        );
        self.task = Some(spawn_download(
            auth,
            remote_root,
            names,
            local_root,
            move_mode,
        ));
    }

    /// 로컬 선택(또는 표시한 항목들)을 원격 창의 현재 폴더로 올린다.
    ///
    /// 먼저 무엇을 어디로 올릴지 확인창(Enter=yes / Esc=no)을 띄우고, 확인해야 시작한다.
    /// `move_mode` 면 올리기가 확인된 로컬 원본을 지운다(이동).
    pub fn begin_net_copy(&mut self, move_mode: bool) {
        if self.block_while_deleting() {
            return;
        }
        let Some(auth) = self.remote_auth() else {
            return;
        };
        let Some(remote_cwd) = self.net.as_ref().map(|p| p.path.clone()) else {
            return;
        };
        let sources = self.sources();
        if sources.is_empty() {
            self.status = "Nothing selected".to_string();
            return;
        }
        // 폴더 하나만 골랐으면 그 폴더를 원격 cwd 아래 같은 이름으로 만든다.
        // 폴더 링크는 이름으로 넘겨 건너뛰고 알리게 한다(링크 너머의 파일을 옮기지 않는다).
        let single_dir =
            sources.len() == 1 && sources[0].is_dir() && !crate::fsutil::is_symlink(&sources[0]);
        let (local_root, names, remote_root) = if single_dir {
            let p = sources[0].clone();
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if name.is_empty() {
                (p, None, remote_cwd.clone())
            } else {
                let dest = remote_join(&remote_cwd, &name);
                (p, None, dest)
            }
        } else {
            let names: Vec<String> = sources
                .iter()
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                .collect();
            (self.cwd.clone(), Some(names), remote_cwd.clone())
        };
        // 확인창에 보여 줄 항목 이름(폴더는 `/` 를 붙인다).
        let labels: Vec<String> = sources
            .iter()
            .filter_map(|p| {
                p.file_name().map(|n| {
                    let mut s = n.to_string_lossy().to_string();
                    if p.is_dir() {
                        s.push('/');
                    }
                    s
                })
            })
            .collect();
        // 대상 원격 폴더에 같은 이름이 이미 있으면 확인창에 미리 알린다(올리는 중에도 묻는다).
        let existing: Vec<String> = {
            let selected: Vec<String> = sources
                .iter()
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                .collect();
            self.net
                .as_ref()
                .map(|p| {
                    p.entries
                        .iter()
                        .filter(|e| selected.iter().any(|n| n == &e.name))
                        .map(|e| e.name.clone())
                        .collect()
                })
                .unwrap_or_default()
        };
        let message = net_upload_confirm_message(&labels, &remote_root, &existing, move_mode);
        self.pending_net_upload = Some(PendingNetUpload {
            auth,
            local_root,
            names,
            remote_root,
            move_mode,
        });
        self.return_modal = None;
        self.compare_pick = None;
        self.cancel_compare_job();
        self.modal = Modal::Confirm(ConfirmState {
            title: if move_mode { "Move" } else { "Upload" }.to_string(),
            message,
            action: ConfirmAction::NetUpload,
        });
    }

    /// 확인창에서 Enter(yes) 를 누르면 보관해 둔 업로드·이동을 실제로 시작한다.
    pub fn start_pending_net_upload(&mut self) {
        let Some(req) = self.pending_net_upload.take() else {
            return;
        };
        self.modal = Modal::None;
        self.net_refresh = true;
        self.status = format!(
            "{} to {}",
            if req.move_mode { "Moving" } else { "Uploading" },
            req.remote_root
        );
        self.task = Some(spawn_upload_selection(
            req.auth,
            req.local_root,
            req.names,
            req.remote_root,
            req.move_mode,
        ));
    }

    /// Alt-P — 지금 포커스가 있는 쪽의 선택 항목과 짝을 **반대쪽에서 고르게** 한다.
    ///
    /// 고르기를 시작하는 순간 진행 중이던 비교는 취소·폐기한다 — 반대쪽 항목을 고르는 동안
    /// 이전 비교 결과 창이 끼어들어 선택을 방해하지 않게.
    pub fn start_compare_pick(&mut self) {
        if self.net.is_none() {
            self.status = "Open the network window with Alt-N first".to_string();
            return;
        }
        // 어느 쪽이든 Space 로 표시한 항목이 있으면 짝을 고르지 않고 그 항목들만 바로 비교한다.
        let names = self.marked_compare_names();
        if !names.is_empty() {
            self.compare_marked(names);
            return;
        }
        let (pick, picker_is_local) = if self.net_focus {
            // 원격 창의 선택 → 로컬 목록에서 고르게 한다.
            let Some(pane) = self.net.as_ref() else {
                return;
            };
            let Some(e) = pane.selected() else {
                if let Some(pane) = self.net.as_mut() {
                    pane.status = "Select a file or folder to compare".to_string();
                }
                return;
            };
            let pick = ComparePick {
                want_dir: e.is_dir,
                source_name: e.name.clone(),
                source_path: pane.selected_path().unwrap_or_default(),
                from_local: false,
            };
            (pick, true)
        } else {
            // 로컬 목록의 선택 → 원격 창에서 고르게 한다.
            let Some(e) = self.current_entry().cloned() else {
                self.status = "Select an item to compare".to_string();
                return;
            };
            if e.is_parent {
                self.status = "Select a file or folder to compare".to_string();
                return;
            }
            let pick = ComparePick {
                want_dir: e.is_dir,
                source_name: e.name.clone(),
                source_path: e.path.to_string_lossy().to_string(),
                from_local: true,
            };
            (pick, false)
        };
        // 새 비교 대상 고르기 — 이전 비교는 여기서 접는다(결과가 와도 창을 열지 않는다).
        self.cancel_compare_job();
        self.net_focus = !picker_is_local;
        let what = if pick.want_dir { "folder" } else { "file" };
        let msg = format!("Select the {what} to compare with {}", pick.source_name);
        self.compare_pick = Some(pick);
        if picker_is_local {
            // 고르는 쪽(로컬 목록)에는 아래 상태 줄로 안내한다.
            self.status = msg;
            if let Some(pane) = self.net.as_mut() {
                pane.status.clear();
            }
        } else {
            self.status.clear();
            if let Some(pane) = self.net.as_mut() {
                pane.status = msg;
            }
        }
    }

    /// 로컬 목록과 서버 창에서 표시한 이름을 합친 목록(지금 두 폴더에 있는 것만). (26-12-30)
    fn marked_compare_names(&self) -> Vec<String> {
        // 표시한 뒤 숨긴 항목도 빠지지 않게 화면 목록이 아니라 표시 자체를 본다.
        let mut names: Vec<String> = self
            .marked
            .iter()
            .filter(|p| p.parent() == Some(self.cwd.as_path()))
            .filter_map(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .collect();
        if let Some(pane) = self.net.as_ref() {
            names.extend(pane.marked_names());
        }
        names.sort();
        names.dedup();
        names
    }

    /// 표시한 이름들만 지금 로컬 폴더와 서버 폴더 사이에서 비교한다. (26-12-30)
    fn compare_marked(&mut self, names: Vec<String>) {
        let Some(pane) = self.net.as_mut() else {
            return;
        };
        // 목록을 읽는 중이면 표시와 폴더가 어긋날 수 있다.
        if pane.pending.is_some() || pane.refresh_path.is_some() {
            pane.status = "Wait for the listing, then press Alt-P again".to_string();
            return;
        }
        let remote_dir = pane.path.clone();
        self.compare_pick = None;
        self.ask_compare(self.cwd.clone(), remote_dir, Some(names));
    }

    /// 비교 짝 고르기 취소(Esc).
    pub fn cancel_compare_pick(&mut self, to_local: bool) {
        self.compare_pick = None;
        self.net_focus = !to_local;
        if let Some(pane) = self.net.as_mut() {
            pane.status.clear();
        }
    }

    /// 반대쪽(로컬 목록)에서 고른 항목으로 비교를 시작한다.
    pub fn accept_compare_pick_local(&mut self, pick: ComparePick) {
        let Some(e) = self.current_entry().cloned() else {
            return;
        };
        if e.is_parent {
            self.status = format!("Select a {}", kind_word(pick.want_dir));
            return;
        }
        if e.is_dir != pick.want_dir {
            self.status = format!(
                "Select a {} to compare (the other side is a {})",
                kind_word(pick.want_dir),
                kind_word(!pick.want_dir)
            );
            return;
        }
        // 원격 쪽 항목은 고르라고 했던 창(원격 창)의 현재 선택이다.
        let remote = self.net.as_ref().and_then(|p| p.selected().cloned());
        self.compare_pick = None;
        if let Some(pane) = self.net.as_mut() {
            pane.status.clear();
        }
        if pick.want_dir {
            self.ask_compare(e.path.clone(), normalize_remote(&pick.source_path), None);
        } else {
            let Some(r) = remote else { return };
            self.begin_compare_files(
                e.name.clone(),
                e.path.clone(),
                r.name.clone(),
                pick.source_path.clone(),
            );
        }
    }

    /// 반대쪽(원격 창)에서 고른 항목으로 비교를 시작한다.
    pub fn accept_compare_pick_remote(&mut self, pick: ComparePick) {
        let Some(pane) = self.net.as_ref() else {
            return;
        };
        let Some(e) = pane.selected().cloned() else {
            return;
        };
        if e.is_dir != pick.want_dir {
            let msg = format!(
                "Select a {} to compare (the other side is a {})",
                kind_word(pick.want_dir),
                kind_word(!pick.want_dir)
            );
            if let Some(p) = self.net.as_mut() {
                p.status = msg;
            }
            return;
        }
        let remote_path = remote_join(&pane.path, &e.name);
        let name = e.name.clone();
        let is_dir = e.is_dir;
        self.compare_pick = None;
        if is_dir {
            let local_dir = PathBuf::from(&pick.source_path);
            self.ask_compare(local_dir, remote_path, None);
        } else {
            self.begin_compare_files(
                pick.source_name.clone(),
                PathBuf::from(&pick.source_path),
                name,
                remote_path,
            );
        }
    }

    /// 서버와의 폴더 비교 — 시작하기 전에 뺄 것과 비교 방법을 묻는다. (26-12-31)
    fn ask_compare(
        &mut self,
        local_root: PathBuf,
        remote_root: String,
        names: Option<Vec<String>>,
    ) {
        // 돌던 비교의 결과가 이 창을 덮지 않게 먼저 접는다.
        self.cancel_compare_job();
        self.status.clear();
        self.modal = Modal::CompareAsk(crate::remote_ui::CompareAsk {
            local_root,
            remote_root,
            names,
            opts: CompareOptions::preset(),
            sel: 0,
        });
    }

    /// 두 폴더를 비교한다(로컬 폴더 ↔ 원격 폴더). `names` 가 있으면 그 이름의 파일·폴더만
    /// 비교한다. 결과 창에서 a 로 올릴 수도 있다. (26-12-30)
    pub fn begin_compare_names(
        &mut self,
        local_dir: PathBuf,
        remote_dir: String,
        names: Option<Vec<String>>,
        opts: CompareOptions,
    ) {
        self.start_compare_names(local_dir, remote_dir, names, opts, HashSet::new());
    }

    /// `begin_compare_names` 와 같고, `viewed` 의 파일은 늘 내용으로 비교한다. (26-12-31)
    fn start_compare_names(
        &mut self,
        local_dir: PathBuf,
        remote_dir: String,
        names: Option<Vec<String>>,
        opts: CompareOptions,
        viewed: HashSet<String>,
    ) {
        let Some(auth) = self.remote_auth() else {
            return;
        };
        self.cancel_compare_job();
        let remote_dir = normalize_remote(&remote_dir);
        let title = format!(
            "Compare {}{} ↔ remote:{}",
            match &names {
                Some(n) => format!("({} selected) ", n.len()),
                None => String::new(),
            },
            crate::fsutil::short_path(&local_dir),
            remote_dir
        );
        self.status = format!(
            "Comparing {} ↔ {}…",
            crate::fsutil::short_path(&local_dir),
            remote_dir
        );
        if let Some(pane) = self.net.as_mut() {
            pane.status = "Comparing…".to_string();
            // 비교 중에는 원격 창 입력을 잠근다(폴더 변경 등으로 결과가 어긋나지 않게).
            // 취소·완료·실패 때 cancel_compare_job / poll_compare 가 다시 푼다.
            pane.busy = true;
        }
        self.compare_ctx = Some(CompareCtx {
            local_root: local_dir.clone(),
            remote_root: remote_dir.clone(),
            names: names.clone(),
            opts,
            right_local: None,
            title,
            refresh: None,
            checked: None,
        });
        let req = CompareRequest {
            local_root: local_dir,
            remote_root: remote_dir,
            names,
            opts,
            viewed,
            index_root: crate::ssh::content::index_root(),
        };
        self.compare_job = Some(spawn_compare(auth, req));
    }

    /// 파일과 파일을 비교한다 — 좌우 분할 차이 화면으로 연다.
    ///
    /// 로컬 파일은 바로 읽을 수 있지만 원격 파일은 세션에 읽기를 요청한 뒤
    /// (`RemoteEvent::Read`) 차이를 계산해 창을 연다. 진행 중이던 폴더 비교는 먼저
    /// 취소해 늦게 도착한 결과가 이 창을 덮지 않게 한다.
    fn begin_compare_files(
        &mut self,
        local_name: String,
        local_path: PathBuf,
        remote_name: String,
        remote_path: String,
    ) {
        self.cancel_compare_job();
        let md = match std::fs::metadata(&local_path) {
            Ok(md) => md,
            Err(e) => {
                self.status = format!("{}: {e}", local_path.display());
                return;
            }
        };
        if md.len() > crate::viewer::VIEW_LIMIT {
            self.status = format!("{}: file too large ({} bytes)", local_name, md.len());
            return;
        }
        let Some(_) = self.remote.as_ref() else {
            self.status = "Not connected".to_string();
            return;
        };
        let remote_path = normalize_remote(&remote_path);
        self.pending_diff = Some(PendingDiff {
            local_name,
            local_path,
            remote_name: remote_name.clone(),
            remote_path: remote_path.clone(),
        });
        if let Some(pane) = self.net.as_mut() {
            pane.read_pending = Some(remote_path.clone());
            pane.status = format!("Reading {}…", remote_name);
            pane.busy = true;
        }
        if let Some(session) = self.remote.as_ref() {
            session.read_file(&remote_path);
        }
    }

    /// Alt-P — 비교. 네트워크 창이 열려 있으면 반대쪽 선택과, 닫혀 있으면 로컬의 다른 항목과.
    pub fn start_compare(&mut self) {
        if self.net.is_some() {
            self.start_compare_pick();
        } else {
            self.start_local_compare_pick();
        }
    }

    /// Alt-P (네트워크 창 닫힘) — 선택 항목을 다른 로컬 파일/폴더와 비교한다.
    ///
    /// 두 경우 모두 **폴더 고르기(NCD)** 를 먼저 연다: 폴더면 고른 폴더와 바로 비교하고,
    /// 파일이면 고른 폴더의 파일 목록에서 파일을 골라 비교한다.
    pub fn start_local_compare_pick(&mut self) {
        let Some(e) = self.current_entry().cloned() else {
            self.status = "Select an item to compare".to_string();
            return;
        };
        if e.is_parent {
            self.status = "Select an item to compare".to_string();
            return;
        }
        let mode = if e.is_dir {
            crate::app::ChooseDirMode::CompareFolder {
                source: e.path.clone(),
            }
        } else {
            crate::app::ChooseDirMode::ComparePickFile {
                source: e.path.clone(),
            }
        };
        self.modal = Modal::ChooseDir(self.new_choose_dir(mode, Vec::new(), None));
        self.return_modal = None;
    }

    /// Alt-P 파일 비교 — 고른 폴더의 파일 목록에서 비교할 파일을 고르게 한다.
    pub fn open_file_compare_pick(&mut self, source: &std::path::Path, folder: &std::path::Path) {
        // 숨김 파일도 받아 두고, 보일지는 목록의 숨김 표시 설정을 따르며 창에서 `.` 로
        // 뒤집을 수 있다(숨김 파일만 있는 폴더에서도 고를 수 있게).
        let items: Vec<(String, PathBuf, u64)> = match crate::fsutil::scan_dir(folder, true) {
            Ok(list) => list
                .into_iter()
                .filter(|ent| !ent.is_parent && !ent.is_dir && ent.path != source)
                .map(|ent| (ent.name, ent.path, ent.size))
                .collect(),
            Err(err) => {
                self.status = format!("{}: {err}", folder.display());
                return;
            }
        };
        if items.is_empty() {
            self.status = format!("No files to compare in {}", folder.display());
            return;
        }
        // 파일 고르기 창은 늘 **이름(알파벳) 순** — 정렬·표시 설정과 무관하게 찾기 쉽게.
        let mut items = items;
        items.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        let source_name = source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        self.modal = Modal::LocalFilePick(crate::app::LocalFilePickState {
            source_name,
            source_path: source.to_path_buf(),
            items,
            folder: folder.to_path_buf(),
            sel: 0,
            show_hidden: self.cfg.show_hidden,
            // 원본 파일이 왼쪽 절반에 있으면 창을 오른쪽에, 오른쪽 절반이면 왼쪽에 띄운다.
            on_right: self.cursor_in_left_half(),
            page: 10,
            last_jump: None,
        });
    }

    /// 두 파일 내용과 **저장 대상**을 함께 줘 차이 화면을 연다(바이너리 파일은 안내만 한다;
    /// 줄 복사 뒤 Esc 로 저장).
    pub fn open_file_diff_targets(
        &mut self,
        left_name: &str,
        right_name: &str,
        left: &[u8],
        right: &[u8],
        left_target: Option<crate::diff::DiffSideTarget>,
        right_target: Option<crate::diff::DiffSideTarget>,
    ) {
        let binary = left.contains(&0) || right.contains(&0);
        if binary {
            let msg = if left == right {
                format!(
                    "{left_name} ↔ {right_name}\nBinary files are identical ({} bytes)",
                    left.len()
                )
            } else {
                format!(
                    "{left_name} ↔ {right_name}\nBinary files differ ({} vs {} bytes)",
                    left.len(),
                    right.len()
                )
            };
            // 폴더 비교에서 열었으면 안내를 닫을 때 그 화면으로 돌아간다.
            match self.compare_back.take() {
                Some(mut back) => {
                    if let Some(rel) = back.current_rel() {
                        back.set_viewed(&rel, left == right);
                    }
                    self.open_message_over("Compare", &msg, Modal::Compare(*back));
                }
                None => self.open_message("Compare", &msg),
            }
            return;
        }
        // 손실 없는 바이트 비교 — 줄 끝·마지막 개행·잘못된 UTF-8 도 그대로 견준다.
        self.status.clear();
        let mut st = crate::diff::DiffState::new(left_name, right_name, left, right);
        st.left_target = left_target;
        st.right_target = right_target;
        // 폴더 비교에서 열었으면 본 결과를 그 줄에 적어 둔다 — 닫으면 바로 보인다. (26-12-31)
        if let Some(back) = self.compare_back.as_mut() {
            if let Some(rel) = back.current_rel() {
                back.set_viewed(&rel, st.diff.hunks.is_empty());
            }
        }
        self.modal = Modal::FileDiff(st);
    }

    /// Alt-P (네트워크 창 닫힘) — 로컬 파일 두 개를 차이 화면으로 비교한다.
    pub fn begin_local_file_diff(&mut self, left: &std::path::Path, right: &std::path::Path) {
        let read = |p: &std::path::Path| -> Result<Vec<u8>, String> {
            let md = std::fs::metadata(p).map_err(|e| e.to_string())?;
            if md.len() > crate::viewer::VIEW_LIMIT {
                return Err(format!("file too large ({} bytes)", md.len()));
            }
            std::fs::read(p).map_err(|e| e.to_string())
        };
        let name = |p: &std::path::Path| -> String {
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        };
        let (left_name, right_name) = (name(left), name(right));
        let (lb, rb) = match (read(left), read(right)) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) => {
                self.status = format!("{left_name}: {e}");
                return;
            }
            (_, Err(e)) => {
                self.status = format!("{right_name}: {e}");
                return;
            }
        };
        self.open_file_diff_targets(
            &left_name,
            &right_name,
            &lb,
            &rb,
            Some(crate::diff::DiffSideTarget::Local(left.to_path_buf())),
            Some(crate::diff::DiffSideTarget::Local(right.to_path_buf())),
        );
    }

    /// Alt-P (네트워크 창 닫힘) — 로컬 폴더 두 개를 파일 내용까지 비교한다(업로드 없음).
    /// 시간이 걸릴 수 있으므로 진행 창을 띄우고 뒤에서 한다. (26-12-31)
    pub fn local_compare_folders(&mut self, left: PathBuf, right: PathBuf) {
        self.begin_local_compare(left, right);
        self.modal = Modal::Comparing;
    }

    /// 테스트용 — 로컬 비교를 시작하고 결과 창이 열릴 때까지 기다린다.
    #[cfg(test)]
    pub fn local_compare_now(&mut self, left: PathBuf, right: PathBuf) {
        self.local_compare_folders(left, right);
        while self.compare_job.is_some() {
            self.poll_compare();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// 테스트용 — 옵션 없이(모두 넣고 크기·시각만) 서버 폴더와 비교를 시작한다.
    #[cfg(test)]
    pub fn begin_compare_folders(&mut self, local_dir: PathBuf, remote_dir: String) {
        self.begin_compare_names(local_dir, remote_dir, None, CompareOptions::default());
    }

    /// 로컬 폴더 비교를 시작한다. 끝나면 `poll_compare` 가 결과를 연다.
    fn begin_local_compare(&mut self, left: PathBuf, right: PathBuf) {
        self.cancel_compare_job();
        let title = format!(
            "Compare {} ↔ {}",
            crate::fsutil::short_path(&left),
            crate::fsutil::short_path(&right)
        );
        self.status.clear();
        self.compare_ctx = Some(CompareCtx {
            local_root: left.clone(),
            remote_root: crate::fsutil::short_path(&right),
            names: None,
            opts: CompareOptions {
                contents: true,
                ..CompareOptions::default()
            },
            right_local: Some(right.clone()),
            title,
            refresh: None,
            checked: None,
        });
        self.compare_job = Some(spawn_local_compare(left, right));
    }

    /// 진행 중인 비교를 취소하고 결과를 무효화한다(새 복사·다른 비교를 시작할 때).
    pub fn cancel_compare_job(&mut self) {
        if let Some(job) = self.compare_job.take() {
            job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.compare_ctx = None;
        // 비교가 소유한 잠금만 푼다 — 폴더 생성·이름 변경·삭제(refresh_path)나 목록 요청
        // (pending)의 잠금은 그 응답이 올 때까지 유지한다.
        if let Some(pane) = self.net.as_mut() {
            if compare_owns_busy(pane) {
                pane.busy = false;
            }
        }
    }

    /// compare 결과를 확인한다(있으면 처리하고 true).
    pub fn poll_compare(&mut self) -> bool {
        // 종료 확인창이 떠 있으면 결과 창이 그 확인창을 덮지 않게 미룬다.
        if self.quit_confirm_open() {
            return false;
        }
        let Some(job) = self.compare_job.as_ref() else {
            return false;
        };
        match job.rx.try_recv() {
            Ok(Ok(result)) => {
                self.compare_job = None;
                // 결과를 버리는 경로에서도 비교가 잠근 원격 창을 먼저 푼다.
                if let Some(pane) = self.net.as_mut() {
                    if compare_owns_busy(pane) {
                        pane.busy = false;
                    }
                }
                // 짝을 고르는 중이거나 이전 비교가 취소됐으면(ctx 없음) 결과를 버린다.
                if self.compare_pick.is_some() {
                    self.compare_ctx = None;
                    return true;
                }
                let Some(ctx) = self.compare_ctx.take() else {
                    return true;
                };
                if let Some(pane) = self.net.as_mut() {
                    pane.busy = pane.pending.is_some() || pane.refresh_path.is_some();
                    pane.status.clear();
                }
                if let Some(mut summary) = ctx.refresh {
                    if let Some(checked) = &ctx.checked {
                        summary = checked_summary(&result, checked);
                    }
                    // 열려 있는 창의 내용만 바꾼다. 그사이 닫혔으면 다시 열지 않는다.
                    if let Some(st) = self.open_compare_mut() {
                        st.replace_result(result);
                        // 새로 고칠 때도 이 파일들은 내용으로 비교한다.
                        st.viewed.extend(ctx.checked.into_iter().flatten());
                        if let Some(upload) = st.upload.as_mut() {
                            // `c` 로 비교한 뒤에는 복사 뒤 새로 고침도 같은 방법으로 한다.
                            upload.opts = ctx.opts;
                        }
                    }
                    self.status = summary;
                    return true;
                }
                self.status.clear();
                let mut st = CompareState::new(result, ctx.title);
                st.left_root = Some(ctx.local_root.clone());
                if ctx.right_local.is_some() {
                    st.right_local = ctx.right_local;
                    self.modal = Modal::Compare(st);
                    return true;
                }
                st.choose_scope = true;
                // 고른 항목이 숨김 파일이면 처음부터 보이게 한다.
                st.hidden = ctx.names.iter().flatten().any(|n| n.starts_with('.'));
                st.upload = Some(CompareUpload {
                    names: ctx.names,
                    opts: ctx.opts,
                    local_root: ctx.local_root,
                    remote_root: ctx.remote_root,
                });
                self.modal = Modal::Compare(st);
                true
            }
            Ok(Err(e)) => {
                self.compare_job = None;
                self.compare_ctx = None;
                let msg = e.to_string();
                if let Some(pane) = self.net.as_mut() {
                    pane.busy = pane.pending.is_some() || pane.refresh_path.is_some();
                    pane.status = msg.clone();
                }
                self.status = msg;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                // 메인 상태줄에도 진행 상황(확인한 파일 수 / 전체 파일 수)을 보여 준다.
                self.refresh_compare_status();
                false
            }
            Err(_) => {
                self.compare_job = None;
                self.compare_ctx = None;
                self.status = "Compare failed".to_string();
                if matches!(self.modal, Modal::Comparing) {
                    self.modal = Modal::None;
                }
                if let Some(pane) = self.net.as_mut() {
                    if compare_owns_busy(pane) {
                        pane.busy = false;
                    }
                }
                true
            }
        }
    }

    /// 비교가 도는 동안 상태줄 문구에 지금까지 확인한 파일 수를 반영한다.
    fn refresh_compare_status(&mut self) {
        let Some(ctx) = self.compare_ctx.as_ref() else {
            return;
        };
        let Some(job) = self.compare_job.as_ref() else {
            return;
        };
        let Ok(p) = job.progress.lock() else {
            return;
        };
        let label = p.count_label();
        drop(p);
        let local = crate::fsutil::short_path(&ctx.local_root);
        let remote = ctx.remote_root.clone();
        self.status = format!("Comparing {local} ↔ {remote}  ({label})…");
    }

    /// 화면에 열려 있거나 결과 창 바로 뒤에 있는 폴더 비교 창. (26-12-30)
    fn open_compare_mut(&mut self) -> Option<&mut CompareState> {
        if let Modal::Compare(st) = &mut self.modal {
            return Some(st);
        }
        match self.return_modal.as_deref_mut() {
            Some(Modal::Compare(st)) => Some(st),
            _ => None,
        }
    }

    /// 비교 창에서 복사할 항목들의 옛 해시를 인덱스에서 지운다. (26-12-31)
    fn forget_compared<'a>(
        upload: &CompareUpload,
        auth: &UploadAuth,
        rels: impl Iterator<Item = &'a str>,
    ) {
        let root = crate::ssh::content::index_root();
        let (remote, local) = (&upload.remote_root, &upload.local_root);
        let mut index = crate::ssh::content::CompareIndex::open(&root, &auth.target, remote, local);
        index.forget(&rels.collect());
    }

    /// 비교 창에서 시작한 작업이 끝났을 때 창을 닫지 않고 다시 비교한다. 요약은 창 아래 줄에,
    /// 실패한 항목(`info`)이 있으면 창 위에 보여 준다. (26-12-30)
    pub fn refresh_compare(&mut self, info: &str) {
        let Modal::Compare(st) = &self.modal else {
            return;
        };
        let viewed = st.viewed.clone();
        let summary = std::mem::take(&mut self.status);
        if let (Some(left), Some(right)) = (st.left_root.clone(), st.right_local.clone()) {
            self.begin_local_compare(left, right);
            if let Some(ctx) = self.compare_ctx.as_mut() {
                ctx.refresh = Some(summary);
            }
        } else if let Some(upload) = st.upload.clone() {
            // 비교 창을 닫았을 때 원격 목록에도 새 파일이 보이게 함께 다시 읽는다.
            if let Some(path) = self.net.as_ref().map(|p| p.path.clone()) {
                self.remote_list(&path);
                self.start_compare_names(
                    upload.local_root,
                    upload.remote_root,
                    upload.names,
                    upload.opts,
                    viewed,
                );
            }
            match self.compare_ctx.as_mut() {
                Some(ctx) => ctx.refresh = Some(summary),
                None => self.status = summary,
            }
        }
        if !info.is_empty() {
            let back = std::mem::replace(&mut self.modal, Modal::None);
            self.open_message_over("Task result", info, back);
        }
    }

    /// 폴더 비교 화면에서 항목을 반대쪽으로 복사한다(`→` = 오른쪽, `←` = 왼쪽). `use_marks` 면
    /// Space 로 표시한 항목 전부, 표시가 없으면 커서 항목이다.
    /// 바로 복사하지 않고 Yes/No 확인창(`Modal::Confirm`)을 먼저 띄운다.
    pub fn compare_copy_selected(
        &mut self,
        st: &CompareState,
        dir: CompareCopyDir,
        use_marks: bool,
    ) -> bool {
        // 복사 뒤 새로 고치는 중에는 화면의 내용이 옛것이므로 시작하지 않는다.
        if self.compare_job.is_some() {
            return false;
        }
        let to_right = dir == CompareCopyDir::Right;
        let (items, left_out) = st.copy_items(to_right, use_marks);
        if items.is_empty() {
            let side = if to_right { "left" } else { "right" };
            self.status = format!("Nothing on the {side} to copy");
            return false;
        }
        let Some(left_root) = st.left_root.clone() else {
            self.status = "Copy is not available in this compare".to_string();
            return false;
        };
        if st.right_local.is_none() && st.upload.is_none() {
            self.status = "Copy is not available in this compare".to_string();
            return false;
        }
        // 원격으로 올릴 때는 고른 항목(폴더면 그 아래 전체)만 담은 계획을 지금 뽑아 둔다.
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        if to_right && st.right_local.is_none() {
            for (rel, _) in &items {
                let (f, d) = upload_plan_for_rel(&st.result, rel);
                files.extend(f);
                dirs.extend(d);
            }
            dirs.sort();
            dirs.dedup();
        }
        // 목적지 — `→` 는 오른쪽 폴더, `←` 는 왼쪽 폴더로 간다(확인 문구와 실제 복사 대상이
        // 같은 폴더를 가리켜야 한다).
        let (dest, kind) = match (dir, &st.right_local) {
            (CompareCopyDir::Right, Some(right)) => (right.display().to_string(), "folder"),
            (CompareCopyDir::Right, None) => (
                st.upload
                    .as_ref()
                    .map(|u| format!("remote:{}", u.remote_root))
                    .unwrap_or_default(),
                "remote folder",
            ),
            (CompareCopyDir::Left, _) => (left_root.display().to_string(), "folder"),
        };
        let on_both = |rel: &str| {
            st.result
                .rows
                .iter()
                .any(|r| r.rel == rel && r.local.is_some() && r.remote.is_some())
        };
        let replaces = items.iter().any(|(rel, _)| on_both(rel));
        let arrow = if to_right { "→" } else { "←" };
        let mut message = match items.as_slice() {
            [(rel, is_dir)] => format!(
                "Copy {arrow} {rel}{} to {dest} ({kind})?{}",
                if *is_dir { "/" } else { "" },
                match (is_dir, replaces) {
                    (true, true) =>
                        "\n\nThe whole folder is copied. Existing files are overwritten.",
                    (true, false) => "\n\nThe whole folder is copied.",
                    (false, true) => "\n\nThe existing file is overwritten.",
                    (false, false) => "",
                }
            ),
            many => {
                const MAX_SHOWN: usize = 8;
                let folders = many.iter().filter(|(_, is_dir)| *is_dir).count();
                let what = if folders > 0 { "items" } else { "files" };
                let mut m = format!("Copy {arrow} {} {what} to {dest} ({kind})?\n", many.len());
                for (rel, is_dir) in many.iter().take(MAX_SHOWN) {
                    m.push_str(&format!("\n  {rel}{}", if *is_dir { "/" } else { "" }));
                }
                if many.len() > MAX_SHOWN {
                    m.push_str(&format!("\n  ... and {} more", many.len() - MAX_SHOWN));
                }
                if folders > 0 {
                    m.push_str(&format!("\n\n{folders} folder(s) are copied whole."));
                }
                if replaces {
                    m.push_str("\n\nExisting files are overwritten.");
                }
                m
            }
        };
        let skipped = st.upload.as_ref().map(|u| u.opts.skipped_label());
        if let Some(skipped) = skipped.filter(|s| !s.is_empty()) {
            if items.iter().any(|(_, is_dir)| *is_dir) {
                message.push_str(&format!(
                    "\n\nNot copied (left out of this compare): {skipped}"
                ));
            }
        }
        if left_out > 0 {
            message.push_str(&format!(
                "\n\n{left_out} selected file(s) are not on this side and are left out."
            ));
        }
        self.compare_copy = Some(CompareCopy {
            dir,
            items,
            left_root,
            right_local: st.right_local.clone(),
            upload: st.upload.clone(),
            files,
            dirs,
        });
        self.return_modal = Some(Box::new(Modal::Compare(st.clone())));
        self.modal = Modal::Confirm(ConfirmState {
            title: "Copy".to_string(),
            message,
            action: ConfirmAction::CompareCopy,
        });
        true
    }

    /// 폴더 비교 복사 확인(yes) — 실제로 복사한다. 비교 창은 그대로 두고, 끝나면
    /// `refresh_compare` 가 그 자리에서 결과를 새로 고친다.
    pub fn start_compare_copy(&mut self, req: CompareCopy) {
        let what = match req.items.as_slice() {
            [(rel, _)] => rel.clone(),
            many => format!("{} items", many.len()),
        };
        // 로컬끼리 비교.
        if let Some(right) = &req.right_local {
            let (src_root, dst_root) = match req.dir {
                CompareCopyDir::Right => (&req.left_root, right),
                CompareCopyDir::Left => (right, &req.left_root),
            };
            let mut pairs = Vec::new();
            for (rel, is_dir) in &req.items {
                let dst = join_rel_path(dst_root, rel);
                // 한쪽은 파일, 다른 쪽은 폴더면 통째로 바뀌므로 복사하지 않는다.
                if dst.exists() && dst.is_dir() != *is_dir {
                    self.status = format!("Copy failed: {rel}: file and folder differ");
                    return;
                }
                pairs.push((join_rel_path(src_root, rel), dst));
            }
            self.status = format!("Copying {what}");
            self.task = Some(crate::task::spawn_copy_over(pairs));
            return;
        }
        // 원격 비교 — 올리기(→) 또는 내려받기(←).
        let Some(upload) = req.upload else {
            return;
        };
        let Some(auth) = self.remote_auth() else {
            return;
        };
        Self::forget_compared(
            &upload,
            &auth,
            req.items.iter().map(|(rel, _)| rel.as_str()),
        );
        match req.dir {
            CompareCopyDir::Right => {
                let plan = UploadPlan {
                    local_root: req.left_root,
                    remote_root: upload.remote_root.clone(),
                    files: req.files,
                    dirs: req.dirs,
                    warnings: Vec::new(),
                    missing: Vec::new(),
                    move_source: false,
                    move_top: Vec::new(),
                    overwrite_existing: true,
                };
                self.status = format!("Uploading {what} to {}", upload.remote_root);
                self.task = Some(spawn_upload(auth, plan));
            }
            CompareCopyDir::Left => {
                self.status = format!("Downloading {what} to {}", req.left_root.display());
                self.task = Some(spawn_download_over(
                    auth,
                    upload.remote_root,
                    req.items.into_iter().map(|(rel, _)| rel).collect(),
                    req.left_root,
                    upload.opts,
                ));
            }
        }
    }

    /// 파일 비교에서 Esc 로 닫으며 저장할지 묻기 시작한다(고친 쪽만 순서대로).
    pub fn begin_diff_save(&mut self, st: crate::diff::DiffState) {
        let mut todo = Vec::new();
        if st.left_changed() && st.left_target.is_some() {
            todo.push(crate::app::DiffSaveSide::Left);
        }
        if st.right_changed() && st.right_target.is_some() {
            todo.push(crate::app::DiffSaveSide::Right);
        }
        if todo.is_empty() {
            self.close_file_diff();
            return;
        }
        self.pending_diff_save = Some(DiffSaveFlow {
            st: Box::new(st),
            todo,
            save_left: false,
            save_right: false,
        });
        self.ask_next_diff_save();
    }

    /// 아직 묻지 않은 쪽이 있으면 그 쪽을 묻는 확인창을 연다 — 다 물었으면 저장하고 닫는다.
    fn ask_next_diff_save(&mut self) {
        let Some(flow) = self.pending_diff_save.as_ref() else {
            return;
        };
        let Some(side) = flow.todo.first().copied() else {
            let flow = self.pending_diff_save.take();
            if let Some(flow) = flow {
                self.finish_diff_save(flow);
            }
            return;
        };
        let name = match side {
            crate::app::DiffSaveSide::Left => flow.st.left_title.clone(),
            crate::app::DiffSaveSide::Right => flow.st.right_title.clone(),
        };
        self.modal = Modal::Confirm(ConfirmState {
            title: "Save".to_string(),
            message: format!("Save changes to {name}?"),
            action: ConfirmAction::DiffSave { side },
        });
    }

    /// 저장 확인(yes/no) 응답 — 다음 쪽을 묻거나 저장을 마치고 닫는다.
    pub fn diff_save_answer(&mut self, side: crate::app::DiffSaveSide, yes: bool) {
        let Some(flow) = self.pending_diff_save.as_mut() else {
            return;
        };
        match side {
            crate::app::DiffSaveSide::Left => flow.save_left = yes,
            crate::app::DiffSaveSide::Right => flow.save_right = yes,
        }
        if flow.todo.first() == Some(&side) {
            flow.todo.remove(0);
        }
        self.ask_next_diff_save();
    }

    /// 파일 비교 저장을 마무리한다 — 저장하기로 한 쪽을 쓰고, 확인창 아래 화면으로 돌아간다.
    fn finish_diff_save(&mut self, flow: DiffSaveFlow) {
        let st = flow.st;
        let (mut left_saved, mut right_saved) = (false, false);
        if let Some(target) = st.left_target.as_ref().filter(|_| flow.save_left) {
            left_saved = self.save_diff_side(target, &st.left_bytes(), &st.left_title);
        }
        if let Some(target) = st.right_target.as_ref().filter(|_| flow.save_right) {
            right_saved = self.save_diff_side(target, &st.right_bytes(), &st.right_title);
        }
        self.close_file_diff();
        if let (true, Modal::ModifiedResults(list)) = (right_saved, &mut self.modal) {
            list.refresh();
        }
        self.show_saved_diff(&st, left_saved, right_saved);
    }

    /// 파일 비교에서 저장한 결과를 돌아온 폴더 비교의 그 줄에 반영한다. 서버로 올리는 중이면
    /// 작업이 끝난 뒤 새로 고치면서 내용으로 다시 비교한다. (26-12-31)
    fn show_saved_diff(&mut self, st: &crate::diff::DiffState, left: bool, right: bool) {
        if !(left || right) || self.task.is_some() {
            return;
        }
        let Modal::Compare(back) = &mut self.modal else {
            return;
        };
        let Some(rel) = back.current_rel() else {
            return;
        };
        let mut rows = back.result.rows.iter_mut();
        let Some(row) = rows.find(|r| r.rel == rel && r.on_both_as_files()) else {
            // 한쪽에만 있던 파일이 새로 생겼다 — 위 폴더까지 바뀔 수 있어 다시 비교한다.
            self.refresh_compare("");
            return;
        };
        let sides = [
            (left, &st.left_target, &mut row.local),
            (right, &st.right_target, &mut row.remote),
        ];
        for (saved, target, entry) in sides {
            if let (true, Some(crate::diff::DiffSideTarget::Local(path)), Some(entry)) =
                (saved, target, entry)
            {
                if let Ok(md) = std::fs::metadata(path) {
                    entry.size = md.len();
                    let since = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH);
                    entry.mtime = md
                        .modified()
                        .ok()
                        .and_then(|t| since(t).ok())
                        .map(|d| d.as_secs());
                }
            }
        }
        back.set_viewed(&rel, st.same_after_save(left, right));
    }

    /// 파일 비교를 닫는다 — 폴더 비교나 바뀐 파일 목록에서 열었으면 그 화면으로 돌아간다.
    pub fn close_file_diff(&mut self) {
        if self.restore_modified() {
            return;
        }
        if let Some(back) = self.compare_back.take() {
            self.modal = Modal::Compare(*back);
        } else {
            self.modal = Modal::None;
        }
    }

    /// 파일 비교의 한쪽 내용을 저장 대상에 쓴다(로컬은 바로, 원격은 임시 파일로 올린다).
    /// 썼거나 올리기 시작했으면 true.
    fn save_diff_side(
        &mut self,
        target: &crate::diff::DiffSideTarget,
        bytes: &[u8],
        name: &str,
    ) -> bool {
        match target {
            crate::diff::DiffSideTarget::Local(path) => {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let wrote = std::fs::write(path, bytes);
                self.status = match &wrote {
                    Ok(()) => format!("Saved {}", path.display()),
                    Err(e) => format!("Save failed: {path:?}: {e}"),
                };
                wrote.is_ok()
            }
            crate::diff::DiffSideTarget::Remote { dir, name: file } => {
                let Some(auth) = self.remote_auth() else {
                    return false;
                };
                let temp_root = std::env::temp_dir().join(format!(
                    "ndir-diffsave-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0)
                ));
                // 원격 이름은 로컬에서 쓸 수 없는 이름일 수 있으므로 안전한 이름으로 바꾼다.
                let temp_file = temp_root.join(edit_temp_name(file));
                let wrote = std::fs::create_dir_all(&temp_root)
                    .and_then(|_| std::fs::write(&temp_file, bytes));
                if let Err(e) = wrote {
                    self.status = format!("Save failed: {name}: {e}");
                    return false;
                }
                let plan = UploadPlan {
                    local_root: temp_root,
                    remote_root: dir.clone(),
                    files: vec![crate::ssh::compare::UploadFile {
                        rel: file.clone(),
                        size: bytes.len() as u64,
                        mtime: None,
                        local: Some(temp_file),
                    }],
                    dirs: Vec::new(),
                    warnings: Vec::new(),
                    missing: Vec::new(),
                    move_source: false,
                    move_top: Vec::new(),
                    overwrite_existing: true,
                };
                self.net_refresh = true;
                self.status = format!("Uploading {file} to {dir}");
                self.task = Some(spawn_upload(auth, plan));
                true
            }
        }
    }

    /// 폴더 비교 화면에서 파일에 Enter — 그 두 사본을 **파일 비교(차이 화면)** 로 연다.
    ///
    /// Esc 로 닫으면 이 비교 화면에 그대로 돌아온다(접기·펼침·선택 유지). 로컬끼리
    /// 비교면 양쪽 로컬 파일을 바로 읽고, 원격이 있으면 원격 사본을 세션으로 읽어 온 뒤
    /// 견준다. 한쪽에만 있는 파일은 없는 쪽을 빈 내용으로 놓고 차이를 보여 준다.
    pub fn compare_open_selected_diff(&mut self) {
        let st = match &self.modal {
            Modal::Compare(st) => st.clone(),
            _ => return,
        };
        let visible = st.visible_rows();
        let Some(v) = visible.get(st.sel) else {
            return;
        };
        let row = &st.result.rows[v.row];
        let rel = row.rel.clone();
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let missing = crate::diff::MISSING_TITLE.to_string();

        // 로컬끼리 비교 — 양쪽 로컬 파일을 읽어 바로 차이 화면으로.
        if let (Some(lroot), Some(rroot)) = (st.left_root.clone(), st.right_local.clone()) {
            let lpath = join_rel_path(&lroot, &rel);
            let rpath = join_rel_path(&rroot, &rel);
            let left = if row.local.is_some() {
                read_compare_file(&lpath)
            } else {
                Ok(Vec::new())
            };
            let right = if row.remote.is_some() {
                read_compare_file(&rpath)
            } else {
                Ok(Vec::new())
            };
            match (left, right) {
                (Ok(lb), Ok(rb)) => {
                    let lname = if row.local.is_some() {
                        name.clone()
                    } else {
                        missing.clone()
                    };
                    let rname = if row.remote.is_some() {
                        name.clone()
                    } else {
                        missing.clone()
                    };
                    self.compare_back = Some(Box::new(st));
                    self.open_file_diff_targets(
                        &lname,
                        &rname,
                        &lb,
                        &rb,
                        Some(crate::diff::DiffSideTarget::Local(lpath)),
                        Some(crate::diff::DiffSideTarget::Local(rpath)),
                    );
                }
                (Err(e), _) | (_, Err(e)) => self.status = e,
            }
            return;
        }

        // 원격 비교 — 로컬 사본이 있으면 먼저 읽어 두고, 원격 사본을 세션으로 요청한다.
        let Some(upload) = st.upload.clone() else {
            return;
        };
        let local_bytes = if row.local.is_some() {
            match st.left_root.as_ref().map(|r| join_rel_path(r, &rel)) {
                Some(path) => match read_compare_file(&path) {
                    Ok(b) => Some(b),
                    Err(e) => {
                        self.status = e;
                        return;
                    }
                },
                None => None,
            }
        } else {
            None
        };
        if row.remote.is_none() {
            // 원격에는 없는 파일 — 로컬 내용만 빈 오른쪽과 견준다.
            if let Some(lb) = local_bytes {
                let lpath = st.left_root.as_ref().map(|r| join_rel_path(r, &rel));
                self.compare_back = Some(Box::new(st));
                self.open_file_diff_targets(
                    &name,
                    &missing,
                    &lb,
                    &[],
                    lpath.map(crate::diff::DiffSideTarget::Local),
                    None,
                );
            }
            return;
        }
        if self.remote.is_none() {
            self.status = "Not connected".to_string();
            return;
        }
        let remote_path = remote_join(&upload.remote_root, &rel);
        let (left_name, left_bytes) = match local_bytes {
            Some(b) => (name.clone(), b),
            None => (missing, Vec::new()),
        };
        if let Some(pane) = self.net.as_mut() {
            pane.read_pending = Some(remote_path.clone());
            pane.status = format!("Reading {rel}…");
        }
        let (rdir, rname) = match remote_path.rsplit_once('/') {
            Some((d, n)) => (d.to_string(), n.to_string()),
            None => (remote_path.clone(), name.clone()),
        };
        let ltarget = st
            .left_root
            .as_ref()
            .map(|r| crate::diff::DiffSideTarget::Local(join_rel_path(r, &rel)));
        self.pending_compare_diff = Some(PendingCompareDiff {
            back: Box::new(st),
            left_name,
            left_bytes,
            right_name: name,
            left_target: ltarget,
            right_target: Some(crate::diff::DiffSideTarget::Remote {
                dir: rdir,
                name: rname,
            }),
        });
        if let Some(session) = self.remote.as_ref() {
            session.read_file(&remote_path);
        }
    }

    /// 비교 창의 `c` — 표시한 파일·폴더를, 표시가 없으면 같지 않은 파일을 모두 내용으로 비교해
    /// 그 자리에서 `=`/`≠` 로 바꾼다. 아무것도 복사하지 않는다. (26-12-31)
    pub fn compare_contents(&mut self) {
        let Modal::Compare(st) = &self.modal else {
            return;
        };
        if self.compare_job.is_some() {
            return;
        }
        let (checked, picked) = st.files_to_check();
        if checked.is_empty() {
            self.status = if picked {
                "No selected file is on both sides"
            } else {
                "No different file on both sides - select files or folders with Space to compare them"
            }
            .to_string();
            return;
        }
        if let (Some(left), Some(right)) = (st.left_root.clone(), st.right_local.clone()) {
            // 로컬끼리는 늘 내용으로 비교한다 — 지금 내용으로 다시 비교한다.
            self.begin_local_compare(left, right);
        } else if let Some(upload) = st.upload.clone() {
            let mut opts = upload.opts;
            let mut viewed = st.viewed.clone();
            if picked {
                viewed.extend(checked.iter().cloned());
            } else {
                opts.changed_contents = !opts.contents;
            }
            self.start_compare_names(
                upload.local_root,
                upload.remote_root,
                upload.names,
                opts,
                viewed,
            );
        }
        if let Some(ctx) = self.compare_ctx.as_mut() {
            ctx.refresh = Some(String::new());
            ctx.checked = Some(checked);
        }
    }

    /// `c` 로 시작한 내용 비교가 도는 중인지. (26-12-31)
    pub fn checking_contents(&self) -> bool {
        self.compare_job.is_some()
            && self
                .compare_ctx
                .as_ref()
                .is_some_and(|c| c.checked.is_some())
    }

    /// compare 창에서 모든 로컬 파일의 업로드를 시작한다(비교할 때의 스냅샷 그대로 올린다).
    pub fn compare_start_upload(&mut self) {
        let (files, dirs, warnings, upload) = match &self.modal {
            // 새로 고치는 중이면 결과가 바뀔 수 있으므로 시작하지 않는다.
            Modal::Compare(st) if self.compare_job.is_none() => {
                let (f, d) = st.result.upload_plan();
                let warn: Vec<String> = st
                    .result
                    .warnings
                    .iter()
                    .map(|w| w.display_line())
                    .collect();
                (f, d, warn, st.upload.clone())
            }
            _ => return,
        };
        let Some(snapshot) = upload else { return };
        let Some(auth) = self.remote_auth() else {
            return;
        };
        if files.is_empty() && dirs.is_empty() {
            if let Modal::Compare(st) = &mut self.modal {
                st.choose_scope = false;
                st.title = "Compare — nothing to upload".to_string();
            }
            return;
        }
        Self::forget_compared(&snapshot, &auth, files.iter().map(|f| f.rel.as_str()));
        let plan = UploadPlan {
            local_root: snapshot.local_root,
            remote_root: snapshot.remote_root,
            files,
            dirs,
            warnings,
            missing: Vec::new(),
            move_source: false,
            move_top: Vec::new(),
            overwrite_existing: false,
        };
        self.net_refresh = true;
        self.status = format!("Uploading to {}", plan.remote_root);
        self.task = Some(spawn_upload(auth, plan));
    }

    /// Ctrl-R / F6 — 선택한 원격 항목의 이름을 바꾸는 입력창을 연다.
    pub fn remote_begin_rename(&mut self, st: &mut RemotePaneState) {
        let Some(e) = st.selected().cloned() else {
            st.status = "Select a file or folder to rename".to_string();
            return;
        };
        let path = remote_join(&st.path, &e.name);
        if path == st.home {
            st.status = "Cannot rename the home folder".to_string();
            return;
        }
        st.prompt = Some(RemotePrompt::Rename {
            text: e.name.clone(),
            from: path,
        });
    }

    /// Ctrl-D / Del / F8 — 삭제 확인 팝업(`Modal::Confirm`)을 연다.
    ///
    /// 로컬 목록과 같은 규칙 — 표시한 항목이 있으면 표시한 것이 대상이고(커서 항목이 아니다),
    /// 없으면 커서 항목 하나다. 다른 확인창과 같은 팝업 박스로 보여 주고 Enter/y 로 확인한다.
    pub fn remote_begin_delete(&mut self, st: &mut RemotePaneState) {
        let names = st.copy_names();
        if names.is_empty() {
            st.status = "Select a file or folder to delete".to_string();
            return;
        }
        let mut paths: Vec<String> = names.iter().map(|n| remote_join(&st.path, n)).collect();
        if paths.contains(&st.home) {
            st.status = "Cannot delete the home folder".to_string();
            return;
        }
        paths.sort();
        let message = remote_delete_confirm_message(&paths);
        self.modal = Modal::Confirm(ConfirmState {
            title: "Confirm delete".to_string(),
            message,
            action: ConfirmAction::RemoteDelete { paths },
        });
    }

    /// 삭제 확인(y) — 대상들을 차례로 서버로 보낸다(한 항목이 끝나면 다음 항목).
    pub fn remote_delete_confirmed(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let Some(st) = self.net.as_mut() else {
            return;
        };
        if self.remote.is_none() {
            st.status = "Not connected".to_string();
            return;
        }
        st.deleting = true;
        st.delete_total = paths.len();
        st.delete_failed.clear();
        st.delete_report = None;
        st.delete_queue = paths;
        st.status = format!("Deleting {} item(s)…", st.delete_total);
        st.busy = true;
        let first = st.delete_queue.remove(0);
        st.delete_current = Some(first.clone());
        if let Some(session) = self.remote.as_ref() {
            session.delete(&first);
        }
    }

    /// 삭제 응답 하나를 받았을 때 — 다음 항목을 보내거나, 다 끝났으면 목록을 다시 읽는다.
    fn finish_one_remote_delete(&mut self, result: Result<String, crate::ssh::SshError>) {
        let mut next: Option<String> = None;
        let mut refresh: Option<String> = None;
        if let Some(st) = self.net.as_mut() {
            if let Err(e) = result {
                // 어느 항목이 왜 실패했는지 남긴다(끝나면 창으로 보여 준다).
                let path = st.delete_current.clone().unwrap_or_default();
                st.delete_failed.push(format!("{path}: {e}"));
            }
            st.delete_current = None;
            if st.delete_queue.is_empty() {
                st.deleting = false;
                st.busy = false;
                let total = st.delete_total;
                let failed = st.delete_failed.len();
                st.status = if failed == 0 {
                    format!("Deleted {total} item(s)")
                } else {
                    format!(
                        "Deleted {} item(s), {} failed",
                        total.saturating_sub(failed),
                        failed
                    )
                };
                if failed > 0 {
                    st.delete_report = Some(st.delete_failed.clone());
                }
                refresh = Some(st.path.clone());
            } else {
                let path = st.delete_queue.remove(0);
                let left = st.delete_queue.len() + 1;
                st.status = format!("Deleting… {left} left");
                st.delete_current = Some(path.clone());
                next = Some(path);
            }
        }
        if let Some(path) = next {
            if let Some(session) = self.remote.as_ref() {
                session.delete(&path);
            }
        }
        if let Some(path) = refresh {
            self.remote_list(&path);
        }
    }

    /// 네트워크 창을 닫는다(세션·비교 작업·연결 정보 정리). 진행 중인 원격 전송도 취소한다.
    pub fn close_net_window(&mut self) {
        self.net_refresh = false;
        self.local_view = None;
        self.cancel_compare_job();
        self.compare_pick = None;
        // 창을 닫으면 아직 끝나지 않은 원격 전송(업로드/다운로드)도 멈춘다.
        if let Some(task) = self.task.as_ref() {
            if task.title == "Upload" || task.title == "Download" {
                task.request_cancel();
            }
        }
        self.pending_diff = None;
        self.pending_edit = None;
        self.pending_net_upload = None;
        self.remote = None;
        self.net = None;
        self.net_focus = false;
        self.net_conn = None;
    }
}

/// 업로드·이동 확인창에서 Enter(yes)를 누를 때까지 보관하는 요청.
pub struct PendingNetUpload {
    pub auth: UploadAuth,
    pub local_root: PathBuf,
    pub names: Option<Vec<String>>,
    pub remote_root: String,
    pub move_mode: bool,
}

/// 업로드 전 확인창 문구 — 올릴 항목 목록, 대상 원격 폴더, 같은 이름이 있으면 알린다.
pub fn net_upload_confirm_message(
    items: &[String],
    remote_root: &str,
    existing: &[String],
    move_mode: bool,
) -> String {
    let verb = if move_mode { "Move" } else { "Upload" };
    let mut msg = format!("{verb} {} item(s) to {remote_root}?\n", items.len());
    const MAX_SHOWN: usize = 10;
    let shown = items.len().min(MAX_SHOWN);
    for name in &items[..shown] {
        msg.push_str(&format!("\n  {name}"));
    }
    if items.len() > shown {
        msg.push_str(&format!("\n  ... and {} more", items.len() - shown));
    }
    if !existing.is_empty() {
        msg.push_str(&format!(
            "\n\nSame name already exists on the server:\n  {}\nThey will be overwritten only after you confirm.",
            existing.join(", ")
        ));
    }
    msg
}

/// 원격 삭제 확인창 문구 — 지울 서버 경로 목록(최대 8개 + 나머지 수)을 보여 준다.
pub fn remote_delete_confirm_message(paths: &[String]) -> String {
    let mut msg = format!("Delete {} item(s) on the server?", paths.len());
    msg.push_str("\n\n");
    const MAX_SHOWN: usize = 8;
    for p in paths.iter().take(MAX_SHOWN) {
        msg.push_str("  ");
        msg.push_str(p);
        msg.push('\n');
    }
    if paths.len() > MAX_SHOWN {
        msg.push_str("  ...\n");
    }
    msg.push_str("\nThis cannot be undone. Directories are removed with all contents.");
    msg
}

/// Alt-P 파일 비교로 원격 파일 내용을 읽어 오는 중이면 그 정보.
#[derive(Clone, Debug)]
pub struct PendingDiff {
    pub local_name: String,
    pub local_path: PathBuf,
    pub remote_name: String,
    /// 서버 쪽 전체 경로 — 저장 대상(원격)을 만들 때 쓴다.
    pub remote_path: String,
}

/// 폴더 비교 화면에서 항목을 반대쪽으로 복사하는 방향.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareCopyDir {
    /// 왼쪽(로컬·왼쪽 폴더) → 오른쪽(원격·오른쪽 폴더) — 화면의 `→`.
    Right,
    /// 오른쪽 → 왼쪽 — 화면의 `←`.
    Left,
}

/// 폴더 비교에서 확인(yes)을 기다리는 항목 복사 요청.
pub struct CompareCopy {
    pub dir: CompareCopyDir,
    /// 복사할 항목들 — (비교 기준 상대 경로, 폴더인지).
    pub items: Vec<(String, bool)>,
    /// 왼쪽(로컬) 기준 폴더.
    pub left_root: PathBuf,
    /// 오른쪽이 로컬 폴더(로컬끼리 비교)일 때 그 경로.
    pub right_local: Option<PathBuf>,
    /// 원격 비교의 업로드 스냅샷(원격 기준 폴더).
    pub upload: Option<CompareUpload>,
    /// 폴더를 통째로 복사할 때 올릴 파일·폴더 목록(원격 올리기용, 비교 결과에서 뽑는다).
    pub files: Vec<crate::ssh::compare::UploadFile>,
    pub dirs: Vec<String>,
}

/// 파일 비교에서 Esc 로 닫으며 저장할지 묻는 흐름의 상태.
pub struct DiffSaveFlow {
    /// 닫으려는 파일 비교 상태(고친 문서 포함).
    pub st: Box<crate::diff::DiffState>,
    /// 아직 묻지 않은 쪽(왼쪽 → 오른쪽 순서).
    pub todo: Vec<crate::app::DiffSaveSide>,
    /// 사용자가 저장하기로 한 쪽.
    pub save_left: bool,
    pub save_right: bool,
}

/// 폴더 비교에서 Enter 로 연 파일 비교 — 원격 사본을 읽어 오는 동안 보관한다.
pub struct PendingCompareDiff {
    /// 차이를 닫으면 돌아갈 비교 화면.
    pub back: Box<crate::remote_ui::CompareState>,
    /// 왼쪽(로컬) 이름 — 로컬 사본이 없으면 `(missing)`.
    pub left_name: String,
    /// 왼쪽(로컬) 내용 — 로컬 사본이 없으면 빈 내용.
    pub left_bytes: Vec<u8>,
    /// 오른쪽(원격) 이름.
    pub right_name: String,
    /// 양쪽 저장 대상(줄 복사 뒤 Esc 로 저장).
    pub left_target: Option<crate::diff::DiffSideTarget>,
    pub right_target: Option<crate::diff::DiffSideTarget>,
}

/// `c` 로 비교한 파일들의 결과 요약. (26-12-31)
fn checked_summary(
    result: &crate::ssh::compare::CompareResult,
    checked: &HashSet<String>,
) -> String {
    let rows = result.rows.iter();
    let rows: Vec<_> = rows
        .filter(|r| checked.contains(&r.rel) && r.on_both_as_files())
        .collect();
    let same = rows
        .iter()
        .filter(|r| r.state == crate::ssh::compare::CompareState::Same)
        .count();
    format!(
        "Contents of {} file(s) compared: {same} same, {} different",
        rows.len(),
        rows.len() - same
    )
}

/// 비교 화면에서 여는 로컬 파일을 읽는다 — 너무 크면 오류 문구를 돌려준다.
fn read_compare_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let md = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if md.len() > crate::viewer::VIEW_LIMIT {
        return Err(format!(
            "{}: file too large ({} bytes)",
            path.display(),
            md.len()
        ));
    }
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// 서버 창 hotkey 로 원격 파일을 편집할 때의 진행 상태 — 받아 온 뒤 임시 파일로 실행한다.
#[derive(Clone, Debug)]
pub struct PendingEdit {
    /// hotkey 에 적힌 명령 원문.
    pub template: String,
    /// 원격 폴더(되올리기 기준).
    pub remote_dir: String,
    /// 파일 이름.
    pub name: String,
}

/// 명령 실행이 끝난 뒤 되올리기를 기다리는 상태.
#[derive(Clone, Debug)]
pub struct EditAfter {
    pub remote_dir: String,
    pub name: String,
    pub temp_root: PathBuf,
    pub temp_file: PathBuf,
    /// 받은 직후 내용의 요약값 — 바뀌었는지 판단한다.
    pub orig_digest: u64,
    /// 실제로 실행한 명령(임시 경로로 확장한 것) — GUI 편집기인지 판단한다.
    pub command: String,
}

/// 셸이 특별하게 다루지 않는 글자인지(따옴표 없이 넣어도 명령이 되지 않는다).
fn shell_plain(c: char) -> bool {
    c.is_alphanumeric() || (!c.is_ascii() && !c.is_control()) || "/._-+=@,:~".contains(c)
}

/// Windows 가 장치로 다루는 이름인지(`AUX.txt` 처럼 확장자가 있어도 파일로 열 수 없다).
/// (2026-12-23)
fn windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end().to_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    let mut rest = port.unwrap_or_default().chars();
    matches!((rest.next(), rest.next()), (Some(c), None) if "0123456789¹²³".contains(c))
}

/// 편집용 임시 파일 이름 — 서버가 준 이름에서 셸이 특별하게 다루는 글자를 `_` 로 바꾸고,
/// Windows 가 파일로 열 수 없는 이름을 피한다.
fn edit_temp_name(name: &str) -> String {
    // Windows 는 이름 끝의 공백과 점을 버리므로 공백을 바꾸기 전 이름으로 확인한다.
    let reserved = windows_reserved(name);
    let mut safe: String = name
        .chars()
        .map(|c| {
            if shell_plain(c) && !"/:".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.ends_with('.') {
        safe.pop();
        safe.push('_');
    }
    if reserved {
        safe.insert(0, '_');
    }
    safe
}

/// 편집용 임시 파일을 만든다 — 편집마다 **따로** 만든 임시 폴더에 쓴다.
///
/// 파일 이름은 서버가 정한 것이라 명령에 넣어도 안전한 이름(`edit_temp_name`)으로 바꾼다.
/// 폴더를 편집마다 새로 만들어, 실패해 보존한 수정본이 다음 편집이나 다른 파일의 정리에
/// 덮이거나 지워지지 않게 한다.
fn write_edit_temp(edit: &PendingEdit, bytes: &[u8]) -> std::io::Result<(PathBuf, PathBuf, u64)> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("ndir-edit-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&root)?;
    let file = root.join(edit_temp_name(&edit.name));
    std::fs::write(&file, bytes)?;
    Ok((root, file, content_digest(bytes)))
}

/// 내용 요약값(FNV-1a 64bit) — 임시 파일이 바뀌었는지 싸게 견준다.
fn content_digest(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// 서버 창 hotkey 명령의 `%f`/`%F`/`%d`/`%D` 를 바꾼다.
///
/// `file` 은 `%f`/`%F` 에 넣을 경로(원격 파일이면 임시 파일 경로, 폴더면 원격 경로),
/// `dir` 은 `%d`/`%D` 에 넣을 원격 폴더다. 이름은 서버가 정하므로 소문자 변수도 인용한다.
///
/// 사용자가 따옴표 안에 변수를 적었으면(`"%f"`) 따옴표를 더하지 않고 그대로 넣는다. 그 값에
/// 셸이 특별하게 다루는 글자가 있으면 안전하게 넣을 방법이 없으므로 실행하지 않는다.
fn expand_remote_command(cmd: &str, file: &str, dir: &str) -> Result<String, String> {
    expand_remote_for(cfg!(windows), cmd, file, dir)
}

/// `expand_remote_command` 의 본체 — `windows` 면 `cmd.exe`, 아니면 `sh` 규칙으로 인용한다.
fn expand_remote_for(windows: bool, cmd: &str, file: &str, dir: &str) -> Result<String, String> {
    crate::fsutil::expand_vars(cmd, |var, before| {
        let value = if matches!(var, 'F' | 'f') { file } else { dir };
        let quoted = inside_quotes(windows, before);
        let safe = if windows {
            // 큰따옴표 안에서도 특별한 글자는 이것뿐이다(`\\` 는 경로 구분자).
            !value.contains(['"', '%', '\n', '\r'])
        } else {
            !quoted || value.chars().all(|c| c == ' ' || shell_plain(c))
        };
        if !safe {
            return Err(format!(
                "Not run: special characters in {value} — use %{var} without quotes"
            ));
        }
        Ok(match (quoted, windows) {
            (true, _) => value.to_string(),
            (false, true) => format!("\"{value}\""),
            (false, false) => format!("'{}'", value.replace('\'', "'\\''")),
        })
    })
}

/// 명령의 이 지점이 따옴표(또는 백틱) 안인지.
fn inside_quotes(windows: bool, before: &str) -> bool {
    let mut open: Option<char> = None;
    let mut chars = before.chars();
    while let Some(c) = chars.next() {
        match (open, c) {
            (None | Some('"') | Some('`'), '\\') if !windows => {
                chars.next();
            }
            (None, '"') => open = Some(c),
            (None, '\'' | '`') if !windows => open = Some(c),
            (Some(q), _) if q == c => open = None,
            _ => {}
        }
    }
    open.is_some()
}

/// 한 항목(파일 또는 그 아래 전체)을 올릴 파일·폴더 목록으로 뽑는다(폴더 비교의 `→`).
fn upload_plan_for_rel(
    result: &crate::ssh::compare::CompareResult,
    rel: &str,
) -> (Vec<crate::ssh::compare::UploadFile>, Vec<String>) {
    let mut files = Vec::new();
    let mut dirs = crate::ssh::compare::parent_dirs(rel);
    let prefix = format!("{rel}/");
    for row in &result.rows {
        if row.rel != rel && !row.rel.starts_with(&prefix) {
            continue;
        }
        let Some(local) = &row.local else {
            continue;
        };
        if local.is_dir {
            if !dirs.contains(&row.rel) {
                dirs.push(row.rel.clone());
            }
        } else {
            files.push(crate::ssh::compare::UploadFile {
                rel: row.rel.clone(),
                size: local.size,
                mtime: local.mtime,
                local: None,
            });
        }
    }
    (files, dirs)
}

/// 기준 폴더에 상대 경로(`/` 구분)를 이어 로컬 경로를 만든다.
fn join_rel_path(root: &std::path::Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

/// 파일/폴더를 가리키는 한 단어.
fn kind_word(is_dir: bool) -> &'static str {
    if is_dir {
        "folder"
    } else {
        "file"
    }
}

/// 원격 이름 변경·생성의 대상 경로를 만든다(`/a/b` + `c` → `/a/b/c`).
pub fn prompt_target(base: &str, name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        return base.to_string();
    }
    remote_join(base, name)
}

/// 입력한 이름이 경로 구분자를 포함하는지(폴더 이름에는 쓸 수 없다).
pub fn invalid_remote_name(name: &str) -> bool {
    let n = name.trim();
    n.is_empty() || n == "." || n == ".." || n.contains('/') || n.contains('\0')
}

/// RemotePrompt 가 지금 무엇을 하려는지 한 줄 설명.
pub fn prompt_title(prompt: &RemotePrompt) -> &'static str {
    match prompt {
        RemotePrompt::Mkdir { .. } => "New folder name",
        RemotePrompt::Rename { .. } => "Rename to",
        RemotePrompt::Go { .. } => "Go to path",
        RemotePrompt::NewFile { .. } => "New file name",
    }
}

/// 원격 부모 폴더 계산(창 밖에서도 쓰도록).
pub fn parent_of(path: &str) -> String {
    remote_parent(path)
}

/// 원격 창에서 지원하지 않는 명령을 눌렀을 때의 상태줄 안내(로컬 목록에서 하라고 알린다).
pub fn remote_unsupported(pane: &mut RemotePaneState, what: &str) {
    pane.status = format!("{what} — local list only (Tab to local)");
}

/// 지금 원격 창의 잠금(`busy`)이 비교만의 것인지 — 목록 요청(`pending`)이나 폴더 작업
/// (`refresh_path`)이 걸려 있으면 그 응답이 올 때까지 잠금을 유지해야 한다.
pub fn compare_owns_busy(pane: &RemotePaneState) -> bool {
    pane.busy
        && pane.pending.is_none()
        && pane.refresh_path.is_none()
        && pane.read_pending.is_none()
        && !pane.deleting
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 임시 파일 이름은 Windows 의 장치 이름을 피하고, 나머지 이름은 바꾸지 않는다.
    #[test]
    fn edit_temp_name_avoids_windows_device_names() {
        for (name, expected) in [
            ("AUX.txt", "_AUX.txt"),
            ("con", "_con"),
            ("NUL.tar.gz", "_NUL.tar.gz"),
            ("lpt9.log", "_lpt9.log"),
            ("COM¹", "_COM¹"),
            ("aux .txt", "_aux_.txt"),
            ("report.", "report_"),
            ("a?b:c*.txt", "a_b_c_.txt"),
        ] {
            assert_eq!(edit_temp_name(name), expected);
        }
        for name in [
            "notes.txt",
            "Makefile",
            "console.txt",
            "COM10",
            "com",
            "보고서.md",
            ".bashrc",
        ] {
            assert_eq!(edit_temp_name(name), name);
        }
    }

    /// 원격 폴더 이름(`%d`, 폴더의 `%f`)은 바꿀 수 없으므로 인용만으로 막아야 한다.
    #[test]
    fn remote_folder_names_are_always_quoted() {
        let bad = "/srv/a';touch X;'%f $(touch X)";
        let sh = |cmd: &str| expand_remote_for(false, cmd, bad, bad);
        let quoted = r"'/srv/a'\'';touch X;'\''%f $(touch X)'";
        for var in ["%f", "%F", "%d", "%D"] {
            assert_eq!(sh(&format!("ls {var}")).unwrap(), format!("ls {quoted}"));
            assert_eq!(
                sh(&format!("ls \\\"{var}")).unwrap(),
                format!("ls \\\"{quoted}"),
                "이스케이프한 따옴표는 따옴표가 아니다"
            );
            for cmd in [
                format!("ls \"{var}\""),
                format!("sh -c 'ls {var}'"),
                format!("ls `echo {var}`"),
            ] {
                assert!(sh(&cmd).is_err(), "{cmd}");
            }
        }
        let plain = expand_remote_for(false, "ls \"%d\" %d", "", "/srv/my dir").unwrap();
        assert_eq!(plain, "ls \"/srv/my dir\" '/srv/my dir'");
    }

    #[test]
    fn windows_paths_work_inside_and_outside_quotes() {
        let path = r"C:\Temp\ndir-edit\a b.txt";
        let win = |cmd: &str, v: &str| expand_remote_for(true, cmd, v, "/srv");
        let want = format!("notepad \"{path}\"");
        assert_eq!(win("notepad %f", path).unwrap(), want);
        assert_eq!(win("notepad \"%f\"", path).unwrap(), want);
        assert!(win("notepad %f", "/srv/a\"&calc&\"").is_err());
    }
}
