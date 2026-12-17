//! Alt-N(서버로 복사) 흐름 — 서버 선택 → 인증 → 원격 폴더 선택 → compare → 업로드.
//!
//! 상태 기계는 `App` 의 필드(`flow`, `remote`, `compare_job`)에 있고, 여기에는
//! 그 전이를 다루는 메서드만 둔다(App 의 다른 모듈과 같은 방식).

use crate::app::{App, Modal};
use crate::remote_ui::{
    CompareState, RemotePickState, RemotePrompt, ServerAuthState, ServerPickState, TransferFlow,
};
use crate::servers::{AuthKind, ServerDef};
use crate::ssh::compare::UploadScope;
use crate::ssh::connect::{Credentials, Secret, Target, DEFAULT_TIMEOUT_MS};
use crate::ssh::session::{RemoteEvent, RemoteSession};
use crate::ssh::transfer::{spawn_compare, spawn_upload, UploadAuth, UploadPlan};
use crate::ssh::{normalize_remote, remote_join, remote_name, remote_parent};

impl App {
    /// Alt-N — 네트워크 창을 연다(오른쪽/하단에 붙는 패널).
    ///
    /// 이미 열려 있으면 그 창으로 키 포커스를 옮긴다. 아니면 서버 선택부터 시작하고,
    /// 연결이 되면 로컬 목록을 그대로 둔 채 네트워크 창을 띄운다.
    pub fn open_net_window(&mut self) {
        if self.net.is_some() {
            self.net_focus = true;
            return;
        }
        self.flow = Some(TransferFlow::empty());
        self.modal = Modal::ServerPick(ServerPickState::new());
    }

    /// Ctrl-C — 네트워크 창이 열려 있으면 로컬 선택을 소스로 목적지 폴더 고르기를 시작한다.
    pub fn begin_net_copy(&mut self) {
        if self.net.is_none() {
            return;
        }
        let sources = self.sources();
        if sources.is_empty() {
            self.status = "Nothing selected".to_string();
            return;
        }
        // 폴더가 하나라도 있으면 compare 로 바뀐 것만 고르고, 파일만 있으면 바로 올린다.
        let has_folder = sources.iter().any(|p| p.is_dir());
        // 폴더 하나만 골랐으면 그 폴더를, 여러 개/파일이면 현재 폴더에서 고른 이름만 다룬다.
        let (local_root, names, folder_name) = if sources.len() == 1 && sources[0].is_dir() {
            let p = sources[0].clone();
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            (p, None, if name.is_empty() { None } else { Some(name) })
        } else {
            let names: Vec<String> = sources
                .iter()
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
                .collect();
            (self.cwd.clone(), Some(names), None)
        };
        if self.flow.is_none() {
            self.flow = Some(TransferFlow::empty());
        }
        if let Some(f) = self.flow.as_mut() {
            f.local_root = local_root;
            f.names = names;
            f.folder_name = folder_name;
            f.has_folder = has_folder;
            f.armed = true;
        }
        self.net_focus = true;
        self.net_pick_target = true;
        if let Some(st) = self.net.as_mut() {
            st.focus_target = false;
            st.prompt = None;
            st.confirm = None;
            st.status = "Choose the target folder — Enter: copy here  Esc: cancel".to_string();
            st.target_text = st.tree.selected_path().unwrap_or_default();
        }
    }

    /// 네트워크 창을 닫는다(세션·비교 작업·흐름 정리).
    pub fn close_net_window(&mut self) {
        if let Some(job) = self.compare_job.take() {
            job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.remote = None;
        self.net = None;
        self.net_focus = false;
        self.net_pick_target = false;
        self.flow = None;
    }

    /// 지금 흐름의 연결 정보(서버 + 비밀번호).
    fn remote_auth(&self) -> Option<UploadAuth> {
        let flow = self.flow.as_ref()?;
        let def = flow.server.as_ref()?;
        Some(UploadAuth {
            target: Target::from_def(def, if def.port == 0 { 22 } else { def.port }),
            cred: Credentials {
                password: if flow.password.is_empty() {
                    None
                } else {
                    Some(Secret::new(flow.password.clone()))
                },
                passphrase: None,
            },
            timeout_ms: DEFAULT_TIMEOUT_MS,
        })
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
        if let Some(flow) = self.flow.as_mut() {
            flow.server = Some(def.clone());
            flow.password.clear();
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
        if let Some(flow) = self.flow.as_mut() {
            flow.server = Some(def.clone());
            flow.password = st.password.clone();
        }
        self.begin_remote_connect(def, st.password);
    }

    /// 원격 세션을 백그라운드에서 연다.
    fn begin_remote_connect(&mut self, def: ServerDef, password: String) {
        if let Some(flow) = self.flow.as_mut() {
            flow.server = Some(def);
            flow.password = password;
        }
        let Some(auth) = self.remote_auth() else { return };
        self.remote = Some(RemoteSession::spawn(auth));
    }

    /// 지금 흐름의 서버로 다시 연결한다(호스트키를 신뢰한 뒤 재시도).
    pub fn retry_remote_connect(&mut self) {
        let Some(flow) = self.flow.as_ref() else { return };
        let Some(def) = flow.server.clone() else { return };
        let password = flow.password.clone();
        self.remote = None;
        self.begin_remote_connect(def, password);
    }

    /// 원격 세션의 이벤트를 확인한다(있으면 처리하고 true).
    pub fn poll_remote(&mut self) -> bool {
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
        }
        true
    }

    fn handle_remote_event(&mut self, ev: RemoteEvent) {
        match ev {
            RemoteEvent::Connected(Ok(info)) => {
                let (name, root) = match self.flow.as_ref().and_then(|f| f.server.clone()) {
                    Some(def) => {
                        let root = def
                            .remote_dir
                            .as_deref()
                            .map(normalize_remote)
                            .unwrap_or_else(|| info.home.clone());
                        (def.display_name(), root)
                    }
                    None => (String::new(), info.home.clone()),
                };
                // 네트워크 창을 띄운다 — 로컬 목록은 그대로 보이고 키 포커스는 창으로 간다.
                let st = RemotePickState::new(&name, &info.home, &root, &info.drives);
                let node = st.tree.root_node();
                let path = st.tree.nodes[node].path.clone();
                self.net = Some(st);
                self.net_focus = true;
                self.net_pick_target = false;
                self.modal = Modal::None;
                self.remote_list(node, &path);
            }
            RemoteEvent::Connected(Err(crate::ssh::SshError::HostKeyUnknown(fp))) => {
                // 인증 전에 멈췄다 — 지문을 보여 주고 사용자가 신뢰를 확인해야 다시 연결한다.
                self.remote = None;
                let def = self.flow.as_ref().and_then(|f| f.server.clone());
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
                let def = self.flow.as_ref().and_then(|f| f.server.clone());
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
                if let Some(st) = self.net.as_mut() {
                    if st.pending_list.as_ref().is_some_and(|(pid, _, _)| *pid == id) {
                        let (_, node, _) = st.pending_list.take().unwrap();
                        st.busy = false;
                        match result {
                            Ok(entries) => st.tree.set_children(node, &entries[..]),
                            Err(e) => {
                                st.tree.mark_failed(node);
                                st.status = e.to_string();
                            }
                        }
                    }
                }
            }
            RemoteEvent::Op(result) => {
                let mut refresh: Option<(usize, String)> = None;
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
                if let Some((node, path)) = refresh {
                    self.remote_list(node, &path);
                }
            }
        }
    }

    /// 키 처리 중에 부르는 목록 요청(창 상태는 호출자가 들고 있다).
    ///
    /// 응답을 받을 노드 번호를 함께 보관한다 — 같은 경로라도 드라이브 행과 하위 폴더 행이
    /// 따로 있으므로 경로로 다시 찾으면 엉뚱한 노드에 쌓인다.
    pub fn remote_send_list(&mut self, st: &mut RemotePickState, node: usize, path: &str) {
        let id = st.next_id;
        st.next_id += 1;
        st.pending_list = Some((id, node, path.to_string()));
        st.busy = true;
        if let Some(session) = self.remote.as_ref() {
            session.list(id, path);
        }
    }

    /// 폴더 생성/이름 변경 입력을 실행한다.
    pub fn execute_remote_prompt(&mut self, st: &mut RemotePickState, prompt: RemotePrompt, text: String) {
        match prompt {
            RemotePrompt::Mkdir { .. } => {
                if invalid_remote_name(&text) {
                    st.status = "Invalid folder name".to_string();
                    return;
                }
                // 목록을 다시 읽을 노드는 지금 선택한 노드(없으면 기준 폴더 노드).
                let node = st.tree.selected_id().unwrap_or_else(|| st.tree.root_node());
                let base = st.tree.nodes[node].path.clone();
                let path = prompt_target(&base, &text);
                st.refresh_path = Some((node, base));
                st.status = format!("Creating {path}…");
                st.busy = true;
                if let Some(session) = self.remote.as_ref() {
                    session.mkdir(&path);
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
                // 이름이 바뀐 폴더의 부모 노드를 다시 읽는다.
                let node = st
                    .tree
                    .selected_id()
                    .and_then(|id| st.tree.parent_id(id))
                    .unwrap_or_else(|| st.tree.root_node());
                st.refresh_path = Some((node, parent));
                st.status = format!("Renaming to {text}…");
                st.busy = true;
                if let Some(session) = self.remote.as_ref() {
                    session.rename(&from, &to);
                }
            }
        }
    }

    /// 원격 폴더 목록을 요청한다(결과는 `poll_remote` 가 채운다).
    pub fn remote_list(&mut self, node: usize, path: &str) {
        let Some(st) = self.net.as_mut() else { return };
        let id = st.next_id;
        st.next_id += 1;
        st.pending_list = Some((id, node, path.to_string()));
        st.busy = true;
        if let Some(session) = self.remote.as_ref() {
            session.list(id, path);
        }
    }

    /// 원격 목표를 확정한다 — 폴더가 선택에 있으면 compare, 파일만 있으면 바로 업로드.
    pub fn accept_remote_target(&mut self, remote_path: &str) {
        let armed = self.flow.as_ref().is_some_and(|f| f.armed);
        if !armed {
            // Ctrl-C 로 로컬 선택을 담기 전에는 복사할 수 없다.
            if let Some(st) = self.net.as_mut() {
                st.busy = false;
                st.status = "Press Ctrl-C in the file list to start a copy".to_string();
            }
            return;
        }
        let has_folder = self.flow.as_ref().map(|f| f.has_folder).unwrap_or(true);
        if has_folder {
            self.begin_compare(remote_path);
        } else {
            self.begin_upload_files(remote_path);
        }
    }

    /// 파일만 고른 경우 — compare 없이 바로 업로드한다(원격에 같은 이름이 있으면 충돌 창).
    pub fn begin_upload_files(&mut self, remote_path: &str) {
        let Some(flow) = self.flow.clone() else { return };
        let Some(auth) = self.remote_auth() else { return };
        let remote_root = normalize_remote(remote_path);
        let names = flow.names.clone().unwrap_or_default();
        let mut files: Vec<super::ssh::compare::UploadFile> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        for name in &names {
            let path = flow.local_root.join(name);
            match std::fs::metadata(&path) {
                Ok(md) if md.is_file() => files.push(super::ssh::compare::UploadFile {
                    rel: name.clone(),
                    size: md.len(),
                    mtime: md
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs()),
                }),
                Ok(_) => missing.push(format!("{name}: not a regular file")),
                Err(e) => missing.push(format!("{name}: {e}")),
            }
        }
        if files.is_empty() {
            // 전부 읽지 못했으면 한 줄 상태가 아니라 스크롤 가능한 상세 창으로 이름과 이유를
            // 전부 보여 준다(긴 목록이 잘려 어떤 파일을 다시 골라야 할지 알 수 없게 되지 않게).
            let body = format!(
                "{} selected file(s) could not be read:\n\n{}",
                missing.len(),
                missing.join("\n")
            );
            if let Some(st) = self.net.as_mut() {
                st.busy = false;
                st.status = format!("Nothing to upload — {} file(s) unreadable", missing.len());
            }
            self.open_message("Nothing to upload", &body);
            return;
        }
        if let Some(f) = self.flow.as_mut() {
            f.remote_target = remote_root.clone();
            f.remote_root = remote_root.clone();
        }
        // 읽지 못한 항목은 실패로 넘겨 결과 창에 이름과 이유가 남게 한다(조용히 빼지 않는다).
        let plan = UploadPlan {
            local_root: flow.local_root,
            remote_root: remote_root.clone(),
            files,
            dirs: Vec::new(),
            warnings: Vec::new(),
            missing,
        };
        self.modal = Modal::None;
        self.status = format!("Uploading to {}", plan.remote_root);
        self.task = Some(spawn_upload(auth, plan));
    }

    /// 원격 폴더를 목표로 compare 를 시작한다(Alt-N 흐름).
    pub fn begin_compare(&mut self, remote_path: &str) {
        let Some(flow) = self.flow.clone() else { return };
        let Some(auth) = self.remote_auth() else { return };
        let target = normalize_remote(remote_path);
        let remote_root = match &flow.folder_name {
            Some(name) => remote_join(&target, name),
            None => target.clone(),
        };
        if let Some(f) = self.flow.as_mut() {
            f.remote_target = target;
            f.remote_root = remote_root.clone();
        }
        if let Some(st) = self.net.as_mut() {
            st.busy = true;
            st.status = format!("Comparing with {remote_root}…");
        }
        self.compare_job = Some(spawn_compare(
            auth,
            flow.local_root,
            remote_root,
            flow.names,
        ));
    }

    /// compare 결과를 확인한다(있으면 처리하고 true).
    pub fn poll_compare(&mut self) -> bool {
        let Some(job) = self.compare_job.as_ref() else {
            return false;
        };
        match job.rx.try_recv() {
            Ok(Ok(result)) => {
                self.compare_job = None;
                if let Some(st) = self.net.as_mut() {
                    st.busy = false;
                }
                self.modal = Modal::Compare(CompareState {
                    result,
                    sel: 0,
                    choose_scope: true,
                    title: "Compare".to_string(),
                });
                true
            }
            Ok(Err(e)) => {
                self.compare_job = None;
                if let Some(st) = self.net.as_mut() {
                    st.busy = false;
                    st.status = e.to_string();
                } else {
                    self.status = e.to_string();
                }
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.compare_job = None;
                true
            }
        }
    }

    /// compare 창에서 범위를 골라 업로드를 시작한다.
    pub fn compare_start_upload(&mut self, scope: UploadScope) {
        let (files, dirs, warnings) = match &self.modal {
            Modal::Compare(st) => {
                let (f, d) = st.result.upload_plan(scope);
                let warn: Vec<String> = st
                    .result
                    .warnings
                    .iter()
                    .map(|w| w.display_line())
                    .collect();
                (f, d, warn)
            }
            _ => return,
        };
        let Some(flow) = self.flow.clone() else { return };
        let Some(auth) = self.remote_auth() else { return };
        if files.is_empty() && dirs.is_empty() {
            if let Modal::Compare(st) = &mut self.modal {
                st.choose_scope = false;
                st.title = "Compare — nothing to upload".to_string();
            }
            return;
        }
        let plan = UploadPlan {
            local_root: flow.local_root,
            remote_root: flow.remote_root,
            files,
            dirs,
            warnings,
            missing: Vec::new(),
        };
        self.modal = Modal::None;
        self.status = format!("Uploading to {}", plan.remote_root);
        self.task = Some(spawn_upload(auth, plan));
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
    }
}

/// 원격 부모 폴더 계산(창 밖에서도 쓰도록).
pub fn parent_of(path: &str) -> String {
    remote_parent(path)
}

/// 원격 마지막 이름(창 밖에서도 쓰도록).
pub fn name_of(path: &str) -> String {
    remote_name(path)
}
