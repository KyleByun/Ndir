//! 네트워크(서버) 관련 UI 상태 — 서버 편집 팝업, 연결 테스트 결과.
//!
//! 서버 목록 자체는 `servers.rs`(servers.json)에 있고, 여기에는 창을 다루는 상태만 둔다.

use std::sync::mpsc::Receiver;

use crate::servers::{AuthKind, ServerDef};

/// 서버 편집 팝업의 입력 필드.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerField {
    Name,
    Host,
    Port,
    User,
    Auth,
    KeyFile,
    Password,
    SavePassword,
    RemoteDir,
}

impl ServerField {
    pub fn label(self) -> &'static str {
        match self {
            ServerField::Name => "Name",
            ServerField::Host => "Host",
            ServerField::Port => "Port",
            ServerField::User => "User",
            ServerField::Auth => "Auth",
            ServerField::KeyFile => "Key file",
            ServerField::Password => "Password",
            ServerField::SavePassword => "Save password",
            ServerField::RemoteDir => "Remote dir",
        }
    }

    /// 글자를 입력받는 칸인지(나머지는 Enter 로 토글만 한다).
    pub fn is_text(self) -> bool {
        !matches!(self, ServerField::Auth | ServerField::SavePassword)
    }
}

/// 인증 방식에 따라 편집 창에 보여 줄 필드 목록.
///
/// - `agent`: 비밀번호 칸이 없다. Key file 은 선택 사항(에이전트에 그 키가 없을 때만 시도).
/// - `key`: Key file 칸이 보인다(목록에서 고르거나 직접 입력).
/// - `password`: Password / Save password 칸이 보이고 **Key file 은 숨긴다**.
pub fn fields_for(auth: AuthKind) -> &'static [ServerField] {
    use ServerField::*;
    match auth {
        AuthKind::Agent => &[Name, Host, Port, User, Auth, KeyFile, RemoteDir],
        AuthKind::Key => &[Name, Host, Port, User, Auth, KeyFile, RemoteDir],
        AuthKind::Password => &[Name, Host, Port, User, Auth, Password, SavePassword, RemoteDir],
    }
}

/// 키 파일 선택 목록의 한 항목.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyChoice {
    /// 지정하지 않음 — `~/.ssh` 의 기본 키(id_ed25519, id_ecdsa, id_rsa)를 차례로 시도한다.
    Auto,
    /// `~/.ssh` 에서 찾은 개인키 파일.
    File(String),
    /// 경로를 직접 입력한다.
    Manual,
}

impl KeyChoice {
    /// 목록에 보여 줄 이름.
    pub fn label(&self) -> String {
        match self {
            KeyChoice::Auto => "(auto — id_ed25519, id_ecdsa, id_rsa)".to_string(),
            KeyChoice::File(path) => crate::fsutil::short_path(std::path::Path::new(path)),
            KeyChoice::Manual => "(type a path…)".to_string(),
        }
    }
}

/// 키 파일 선택기 상태(서버 편집 창 안에서 Key file 칸의 Enter 로 연다).
#[derive(Clone, Debug)]
pub struct KeyPicker {
    pub choices: Vec<KeyChoice>,
    pub sel: usize,
}

impl KeyPicker {
    /// 현재 값과 `~/.ssh` 의 개인키 목록으로 선택기를 만든다.
    pub fn load(current: &Option<String>) -> KeyPicker {
        let mut choices = vec![KeyChoice::Auto];
        for path in crate::ssh::connect::list_private_keys() {
            choices.push(KeyChoice::File(path.to_string_lossy().to_string()));
        }
        choices.push(KeyChoice::Manual);
        let sel = current
            .as_deref()
            .and_then(|cur| {
                choices.iter().position(|c| match c {
                    KeyChoice::File(p) => p == cur,
                    _ => false,
                })
            })
            .unwrap_or(0);
        KeyPicker { choices, sel }
    }

    /// 위/아래 이동(끝에서 돌아온다).
    pub fn move_sel(&mut self, delta: i32) {
        let n = self.choices.len() as i32;
        if n == 0 {
            return;
        }
        self.sel = ((self.sel as i32 + delta).rem_euclid(n)) as usize;
    }

    pub fn selected(&self) -> Option<&KeyChoice> {
        self.choices.get(self.sel)
    }
}

/// 서버 편집 팝업 상태.
pub struct ServerEditState {
    /// 편집 중인 서버 정보.
    pub def: ServerDef,
    /// 입력한 비밀번호(비밀번호 인증일 때만 쓴다).
    pub password: String,
    /// 커서가 있는 필드.
    pub field: usize,
    /// 지금 글자를 입력 중인지.
    pub editing: bool,
    /// 입력 중인 글자.
    pub edit_text: String,
    /// 팝업 아래 상태 줄(테스트 결과·오류).
    pub status: String,
    /// 연결 테스트가 백그라운드에서 돌고 있는지.
    pub testing: bool,
    /// 테스트가 성공하면 저장까지 할지(저장 키로 시작했는지).
    pub pending_save: bool,
    /// 처음 본 호스트키의 지문 — 사용자가 `y` 로 신뢰를 확인하면 `def.host_key` 에 넣는다.
    pub pending_trust: Option<String>,
    /// 키 파일 선택기가 열려 있으면 Some.
    pub key_picker: Option<KeyPicker>,
    /// 새로 추가하는 서버인지(아니면 기존 서버 편집).
    pub is_new: bool,
    /// 편집 전 이름(기존 서버를 찾아 교체할 때 쓴다).
    pub original_name: String,
}

impl ServerEditState {
    /// 새 서버 편집 상태.
    pub fn new(def: ServerDef, password: String, is_new: bool) -> ServerEditState {
        let original_name = def.name.clone();
        ServerEditState {
            def,
            password,
            field: 0,
            editing: false,
            edit_text: String::new(),
            status: String::new(),
            testing: false,
            pending_save: false,
            pending_trust: None,
            key_picker: None,
            is_new,
            original_name,
        }
    }

    /// 지금 인증 방식에서 보여 줄 필드 목록.
    pub fn fields(&self) -> &'static [ServerField] {
        fields_for(self.def.auth)
    }

    pub fn field(&self) -> ServerField {
        let fields = self.fields();
        fields[self.field.min(fields.len() - 1)]
    }

    /// 필드 이동(위/아래). 보이는 필드 안에서만 돈다.
    pub fn move_field(&mut self, delta: i32) {
        let n = self.fields().len() as i32;
        self.field = ((self.field as i32 + delta).rem_euclid(n)) as usize;
        self.editing = false;
        self.edit_text.clear();
    }

    /// 인증 방식이 바뀐 뒤 커서를 보이는 필드 안으로 맞춘다(같은 필드가 남아 있으면 유지).
    fn reclamp_field(&mut self, previous: ServerField) {
        let fields = self.fields();
        self.field = fields
            .iter()
            .position(|f| *f == previous)
            .unwrap_or_else(|| self.field.min(fields.len() - 1));
        self.editing = false;
        self.edit_text.clear();
        self.key_picker = None;
    }

    /// 지금 필드의 값(입력 시작할 때 미리 채운다).
    pub fn value_text(&self) -> String {
        match self.field() {
            ServerField::Name => self.def.name.clone(),
            ServerField::Host => self.def.host.clone(),
            ServerField::Port => self.def.port.to_string(),
            ServerField::User => self.def.user.clone(),
            ServerField::Auth => self.def.auth.label().to_string(),
            ServerField::KeyFile => match &self.def.key_file {
                Some(p) => crate::fsutil::short_path(std::path::Path::new(p)),
                // agent 는 키 파일 없이도 동작한다(에이전트에 맡김).
                None if self.def.auth == AuthKind::Agent => "(agent only)".to_string(),
                None => "(auto)".to_string(),
            },
            ServerField::Password => self.password.clone(),
            ServerField::SavePassword => on_off(self.def.save_password),
            ServerField::RemoteDir => self.def.remote_dir.clone().unwrap_or_default(),
        }
    }

    /// 입력한 글자를 지금 필드에 반영한다.
    pub fn apply_text(&mut self, text: String) {
        let trimmed = text.trim().to_string();
        match self.field() {
            ServerField::Name => self.def.name = trimmed,
            ServerField::Host => self.def.host = trimmed,
            ServerField::Port => {
                let port = trimmed.parse::<u16>().unwrap_or(0);
                self.def.port = if port == 0 { 22 } else { port };
            }
            ServerField::User => self.def.user = trimmed,
            ServerField::KeyFile => {
                self.def.key_file = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            }
            ServerField::Password => self.password = text,
            ServerField::RemoteDir => {
                self.def.remote_dir = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            }
            ServerField::Auth | ServerField::SavePassword => {}
        }
    }

    /// 토글 필드(Auth / Save password)를 한 단계 바꾼다.
    ///
    /// Auth 를 바꾸면 보이는 필드가 바뀐다 — Key file 은 key 일 때만, Password/Save password 는
    /// password 일 때만 보인다.
    pub fn toggle(&mut self) {
        match self.field() {
            ServerField::Auth => {
                let previous = self.field();
                self.def.auth = self.def.auth.next();
                self.reclamp_field(previous);
            }
            ServerField::SavePassword => self.def.save_password = !self.def.save_password,
            _ => {}
        }
    }

    /// 키 선택기에서 고른 값을 반영한다.
    pub fn apply_key_choice(&mut self, choice: &KeyChoice) {
        match choice {
            KeyChoice::Auto => self.def.key_file = None,
            KeyChoice::File(path) => self.def.key_file = Some(path.clone()),
            KeyChoice::Manual => {
                self.edit_text = self.def.key_file.clone().unwrap_or_default();
                self.editing = true;
            }
        }
    }

    /// 화면에 보여 줄 값(비밀번호는 가린다).
    pub fn display_value(&self, field: ServerField) -> String {
        match field {
            ServerField::Name => self.def.name.clone(),
            ServerField::Host => self.def.host.clone(),
            ServerField::Port => self.def.port.to_string(),
            ServerField::User => self.def.user.clone(),
            ServerField::Auth => self.def.auth.label().to_string(),
            ServerField::KeyFile => self.def.key_file.clone().unwrap_or_default(),
            ServerField::Password => {
                if self.password.is_empty() {
                    "(needed for password auth)".to_string()
                } else {
                    "•".repeat(self.password.chars().count().min(24))
                }
            }
            ServerField::SavePassword => {
                if self.def.auth == AuthKind::Password {
                    on_off(self.def.save_password)
                } else {
                    "(password auth only)".to_string()
                }
            }
            ServerField::RemoteDir => self.def.remote_dir.clone().unwrap_or_default(),
        }
    }

    /// 저장 가능한지(호스트·사용자 이름이 있어야 한다).
    pub fn validate(&self) -> Result<(), String> {
        if self.def.host.trim().is_empty() {
            return Err("Host is required".into());
        }
        if self.def.user.trim().is_empty() {
            return Err("User is required".into());
        }
        if self.def.auth == AuthKind::Password && self.password.is_empty() {
            return Err("Password is required for password auth".into());
        }
        Ok(())
    }
}

fn on_off(v: bool) -> String {
    if v {
        "On".to_string()
    } else {
        "Off".to_string()
    }
}

/// 줄바꿈을 고려한 표시 줄 수(좁은 터미널에서 문장이 영역 밖으로 넘치지 않게).
pub fn wrapped_line_count(text: &str, width: usize) -> usize {
    let width = width.max(1);
    let mut total = 0usize;
    for line in text.lines() {
        let w = line.width();
        total += if w == 0 { 1 } else { (w + width - 1) / width };
    }
    total.max(1)
}

/// 처음 보는 호스트키를 신뢰할지 묻는 문장(지문 전체를 포함).
pub fn trust_prompt_text(def: &ServerDef, fp: &str) -> String {
    format!(
        "Unknown host key for {}\n{}@{}:{}\n\n{}\n\nTrust this host key and connect?",
        def.display_name(),
        def.user,
        def.host,
        def.port,
        fp
    )
}

/// 신뢰 확인 화면의 배치 — 그리기와 `y` 승인 판정이 같은 값을 쓴다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrustLayout {
    /// 화면 안에 들어가는 팝업 폭·높이.
    pub rect_w: u16,
    pub rect_h: u16,
    /// 테두리 안쪽 크기.
    pub inner_w: usize,
    pub inner_h: usize,
    /// 지문을 포함한 문장이 전부 들어가는가. 들어가지 않으면 신뢰를 승인하지 않는다.
    pub fits: bool,
    /// 문장이 차지하는 줄 수(줄바꿈 포함).
    pub text_lines: u16,
    /// 전체를 보여 주는 데 필요한 최소 높이.
    pub needed_h: u16,
}

/// 최소한 이 폭(안쪽 칸 수)보다 좁으면 지문을 읽기 어렵다고 본다.
pub const TRUST_MIN_INNER_WIDTH: usize = 20;

/// 화면 크기로 신뢰 확인 팝업 배치를 계산한다.
///
/// 팝업은 화면 높이를 거의 다 쓸 수 있고(서버 필드 대신 지문을 보여 주는 별도 화면),
/// 문장 전체가 들어가지 않으면 `fits = false`.
pub fn trust_layout(screen_w: u16, screen_h: u16, text: &str) -> TrustLayout {
    let rect_w = screen_w.saturating_sub(6).clamp(44, 74).min(screen_w);
    let inner_w = rect_w.saturating_sub(2).max(1) as usize;
    let text_lines = wrapped_line_count(text, inner_w) as u16;
    let needed_h = text_lines.saturating_add(2);
    let rect_h = needed_h.min(screen_h).max(2);
    let inner_h = rect_h.saturating_sub(2) as usize;
    let fits = screen_w > 0
        && screen_h > 0
        && inner_w >= TRUST_MIN_INNER_WIDTH
        && inner_h >= text_lines as usize;
    TrustLayout {
        rect_w,
        rect_h,
        inner_w,
        inner_h,
        fits,
        text_lines,
        needed_h,
    }
}

/// Alt-N 의 호스트키 확인창(`Modal::Confirm`) 배치 — `draw_confirm` 계산과 맞춘다.
///
/// `fits` 가 false 면 지문을 온전히 보여 줄 수 없으므로 `y`/`Enter` 승인을 거부해야 한다.
pub fn confirm_trust_layout(screen_w: u16, screen_h: u16, text: &str) -> TrustLayout {
    let rect_w = 62u16.min(screen_w).max(2);
    let inner_w = rect_w.saturating_sub(4).max(1) as usize;
    let text_lines = wrapped_line_count(text, inner_w) as u16;
    let needed_h = text_lines.saturating_add(5);
    let rect_h = needed_h.min(screen_h).max(2);
    let inner_h = rect_h.saturating_sub(4) as usize;
    let fits = screen_w > 0
        && screen_h > 0
        && inner_w >= TRUST_MIN_INNER_WIDTH
        && rect_h >= needed_h
        && inner_h >= text_lines as usize;
    TrustLayout {
        rect_w,
        rect_h,
        inner_w,
        inner_h,
        fits,
        text_lines,
        needed_h,
    }
}

/// 메시지 창(경고 상세 등)의 실제 안쪽 폭 — `popup_rect` 와 같은 계산을 그대로 쓴다.
pub fn message_inner_width(screen_w: u16) -> usize {
    let want = screen_w.saturating_sub(8).min(90);
    let popup = want.max(2).min(screen_w);
    popup.saturating_sub(4).max(1) as usize
}

/// 백그라운드 연결 테스트 결과.
pub struct ProbeOutcome {
    pub ok: bool,
    /// 처음 보는 호스트키라 인증 전에 멈췄다 — 지문을 사용자에게 확인받아야 한다.
    pub trust_needed: bool,
    pub message: String,
    pub fingerprint: Option<String>,
}

/// 백그라운드 연결 테스트 작업.
pub struct ProbeJob {
    pub rx: Receiver<ProbeOutcome>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_applies_text_to_the_right_field() {
        let mut st = ServerEditState::new(ServerDef::blank(), String::new(), true);
        st.field = 1; // Host
        st.apply_text(" 10.0.0.5 ".into());
        assert_eq!(st.def.host, "10.0.0.5");
        st.field = 2; // Port
        st.apply_text("2222".into());
        assert_eq!(st.def.port, 2222);
        st.apply_text("abc".into());
        assert_eq!(st.def.port, 22, "잘못된 포트는 기본값");
        st.field = 4; // Auth
        st.toggle();
        assert_eq!(st.def.auth, AuthKind::Key);
        st.toggle();
        assert_eq!(st.def.auth, AuthKind::Password);
        st.toggle();
        assert_eq!(st.def.auth, AuthKind::Agent);
    }

    #[test]
    fn password_is_masked_and_required_for_password_auth() {
        let mut st = ServerEditState::new(ServerDef::blank(), String::new(), true);
        st.def.host = "h".into();
        st.def.user = "u".into();
        st.def.auth = AuthKind::Password;
        st.field = 5; // Password (Name,Host,Port,User,Auth,Password,…)
        assert_eq!(st.field(), ServerField::Password);
        st.apply_text("secret".into());
        assert_eq!(st.display_value(ServerField::Password), "••••••");
        assert!(st.validate().is_ok());
        st.apply_text(String::new());
        assert!(st.validate().is_err(), "비밀번호 인증인데 비어 있으면 거부");
    }

    #[test]
    fn field_move_wraps_around() {
        let mut st = ServerEditState::new(ServerDef::blank(), String::new(), true);
        st.move_field(-1);
        assert_eq!(st.field(), ServerField::RemoteDir);
        st.move_field(1);
        assert_eq!(st.field(), ServerField::Name);
    }

    #[test]
    fn fields_follow_the_auth_method() {
        let mut st = ServerEditState::new(ServerDef::blank(), String::new(), true);
        assert_eq!(st.def.auth, AuthKind::Agent);
        assert!(st.fields().contains(&ServerField::KeyFile), "agent: 키 파일 폴백 칸");
        assert!(!st.fields().contains(&ServerField::Password));
        assert!(!st.fields().contains(&ServerField::SavePassword));

        st.field = 4; // Auth
        assert_eq!(st.field(), ServerField::Auth);
        st.toggle();
        assert_eq!(st.def.auth, AuthKind::Key);
        assert!(st.fields().contains(&ServerField::KeyFile));
        assert!(!st.fields().contains(&ServerField::Password));

        st.toggle();
        assert_eq!(st.def.auth, AuthKind::Password);
        assert!(
            !st.fields().contains(&ServerField::KeyFile),
            "비밀번호면 Key file 숨김"
        );
        assert!(st.fields().contains(&ServerField::Password));
        assert!(st.fields().contains(&ServerField::SavePassword));
        assert_eq!(st.field(), ServerField::Auth, "커서는 Auth 에 남는다");
        // 보이는 필드 수 안에서만 돈다.
        st.field = st.fields().len() - 1;
        assert_eq!(st.field(), ServerField::RemoteDir);
        st.move_field(1);
        assert_eq!(st.field(), ServerField::Name);
    }

    #[test]
    fn key_choice_sets_or_clears_the_key_file() {
        let mut st = ServerEditState::new(ServerDef::blank(), String::new(), true);
        st.apply_key_choice(&KeyChoice::File("/home/k/.ssh/id_ed25519".into()));
        assert_eq!(st.def.key_file.as_deref(), Some("/home/k/.ssh/id_ed25519"));
        st.apply_key_choice(&KeyChoice::Auto);
        assert_eq!(st.def.key_file, None);
        st.apply_key_choice(&KeyChoice::File("/home/k/.ssh/id_rsa".into()));
        st.apply_key_choice(&KeyChoice::Manual);
        assert!(st.editing, "직접 입력은 글자 입력 모드로");
        assert_eq!(st.edit_text, "/home/k/.ssh/id_rsa", "현재 값을 미리 채운다");
    }
}

use unicode_width::UnicodeWidthStr;

use crate::ssh::compare::CompareResult;
use crate::ssh::sftp::RemoteEntry;

/// Alt-N: 서버 선택 창 상태.
pub struct ServerPickState {
    pub servers: Vec<ServerDef>,
    pub sel: usize,
    pub status: String,
    /// 연결 중이면 true — 키 입력을 잠근다.
    pub busy: bool,
}

impl ServerPickState {
    /// 디스크에서 서버 목록을 읽어 창을 만든다.
    pub fn new() -> ServerPickState {
        ServerPickState {
            servers: crate::servers::load(),
            sel: 0,
            status: String::new(),
            busy: false,
        }
    }

    /// 목록을 다시 읽는다(서버 추가/편집 후).
    pub fn reload(&mut self) {
        self.servers = crate::servers::load();
        if self.sel >= self.servers.len() {
            self.sel = self.servers.len().saturating_sub(1);
        }
    }

    pub fn selected(&self) -> Option<ServerDef> {
        self.servers.get(self.sel).cloned()
    }
}

/// 비밀번호 인증 입력 창 상태.
pub struct ServerAuthState {
    pub def: ServerDef,
    /// 사용자 이름(기본값은 서버 정의의 user).
    pub user: String,
    pub password: String,
    /// 0 = user, 1 = password.
    pub field: usize,
    pub status: String,
    pub busy: bool,
}

impl ServerAuthState {
    pub fn new(def: ServerDef) -> ServerAuthState {
        let user = def.user.clone();
        ServerAuthState {
            def,
            user,
            password: String::new(),
            field: 1,
            status: String::new(),
            busy: false,
        }
    }
}

/// 원격 트리에서 화면에 그릴 한 줄.
#[derive(Clone, Debug)]
pub struct RemoteVisibleRow {
    pub id: usize,
    pub prefix: String,
    pub expanded: bool,
    pub has_children: bool,
}

/// 원격 폴더 트리의 한 노드.
#[derive(Clone, Debug)]
pub struct RemoteNode {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub expanded: bool,
    pub loaded: bool,
    pub loading: bool,
    pub hidden: bool,
    pub children: Vec<usize>,
}

/// 원격 폴더 트리(폴더만 보여 준다 — NCD 모양).
#[derive(Clone, Debug)]
pub struct RemoteTree {
    pub nodes: Vec<RemoteNode>,
    /// 보이는 목록에서의 선택 위치.
    pub sel: usize,
    pub show_hidden: bool,
}

impl RemoteTree {
    /// 루트 하나만 있는 트리.
    pub fn new(root: &str) -> RemoteTree {
        let name = if root == "/" {
            "/".to_string()
        } else {
            crate::ssh::remote_name(root)
        };
        RemoteTree {
            nodes: vec![RemoteNode {
                path: root.to_string(),
                name: if name.is_empty() { root.to_string() } else { name },
                depth: 0,
                expanded: false,
                loaded: false,
                loading: false,
                hidden: false,
                children: Vec::new(),
            }],
            sel: 0,
            show_hidden: false,
        }
    }

    /// 루트를 바꾼다(처음 상태로).
    pub fn reset(&mut self, root: &str) {
        let keep_hidden = self.show_hidden;
        *self = RemoteTree::new(root);
        self.show_hidden = keep_hidden;
    }

    /// 화면에 그릴 줄 목록(펼쳐진 자식만, 숨김은 설정에 따라). NCD 와 같은 가지 모양.
    pub fn visible_rows(&self) -> Vec<RemoteVisibleRow> {
        fn walk(tree: &RemoteTree, id: usize, prefix: String, last: bool, out: &mut Vec<RemoteVisibleRow>) {
            let node = &tree.nodes[id];
            let depth = node.depth;
            let connector = if depth == 0 {
                String::new()
            } else if last {
                "└─".to_string()
            } else {
                "├─".to_string()
            };
            out.push(RemoteVisibleRow {
                id,
                prefix: format!("{prefix}{connector}"),
                expanded: node.expanded,
                has_children: if node.loaded {
                    !node.children.is_empty()
                } else {
                    !node.loading
                },
            });
            if node.expanded {
                let child_prefix = if depth == 0 {
                    String::new()
                } else if last {
                    format!("{prefix}  ")
                } else {
                    format!("{prefix}│ ")
                };
                let visible_children: Vec<usize> = node
                    .children
                    .iter()
                    .copied()
                    .filter(|&c| tree.show_hidden || !tree.nodes[c].hidden)
                    .collect();
                let count = visible_children.len();
                for (i, c) in visible_children.into_iter().enumerate() {
                    walk(tree, c, child_prefix.clone(), i + 1 == count, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self, 0, String::new(), true, &mut out);
        out
    }

    /// 보이는 노드 번호 목록.
    pub fn visible(&self) -> Vec<usize> {
        self.visible_rows().into_iter().map(|r| r.id).collect()
    }

    pub fn selected_id(&self) -> Option<usize> {
        self.visible().get(self.sel).copied()
    }

    pub fn selected_path(&self) -> Option<String> {
        self.selected_id().map(|id| self.nodes[id].path.clone())
    }

    pub fn move_sel(&mut self, delta: i32) {
        let len = self.visible().len();
        if len == 0 {
            self.sel = 0;
            return;
        }
        let next = self.sel as i32 + delta;
        self.sel = next.clamp(0, len as i32 - 1) as usize;
    }

    /// 노드를 펼친다. 아직 목록을 안 읽었으면 그 경로를 돌려준다(요청용).
    pub fn expand(&mut self) -> Option<String> {
        let id = self.selected_id()?;
        let node = &mut self.nodes[id];
        node.expanded = true;
        if node.loaded || node.loading {
            None
        } else {
            node.loading = true;
            Some(node.path.clone())
        }
    }

    /// 펼쳐진 노드를 접는다(안 펼쳐져 있으면 부모로 이동).
    pub fn collapse(&mut self) {
        if let Some(id) = self.selected_id() {
            if self.nodes[id].expanded {
                self.nodes[id].expanded = false;
                return;
            }
            // 부모로 이동
            let vis = self.visible();
            let pos = vis.iter().position(|&v| v == id).unwrap_or(0);
            for (i, &vid) in vis.iter().enumerate().rev().take(pos) {
                if self.nodes[vid].depth < self.nodes[id].depth {
                    self.sel = i;
                    return;
                }
            }
        }
    }

    /// 읽어 온 자식 폴더를 노드에 채운다(폴더만). 펼침 상태는 경로로 이어받는다.
    pub fn set_children(&mut self, path: &str, entries: &[RemoteEntry]) {
        let Some(id) = self.nodes.iter().position(|n| n.path == path) else {
            return;
        };
        let depth = self.nodes[id].depth + 1;
        let old: Vec<RemoteNode> = self.nodes[id]
            .children
            .iter()
            .map(|&c| self.nodes[c].clone())
            .collect();
        let mut children = Vec::new();
        for entry in entries {
            if !entry.is_dir || entry.is_symlink {
                continue;
            }
            let child_path = crate::ssh::remote_join(&self.nodes[id].path.clone(), &entry.name);
            let mut node = RemoteNode {
                path: child_path.clone(),
                name: entry.name.clone(),
                depth,
                expanded: false,
                loaded: false,
                loading: false,
                hidden: entry.name.starts_with('.'),
                children: Vec::new(),
            };
            if let Some(prev) = old.iter().find(|o| o.path == child_path) {
                node.expanded = prev.expanded;
                node.loaded = prev.loaded;
                node.children = prev.children.clone();
            }
            let new_id = self.nodes.len();
            self.nodes.push(node);
            children.push(new_id);
        }
        self.nodes[id].children = children;
        self.nodes[id].loaded = true;
        self.nodes[id].loading = false;
    }

    /// 목록 읽기 실패 표시.
    pub fn mark_failed(&mut self, path: &str) {
        if let Some(id) = self.nodes.iter().position(|n| n.path == path) {
            self.nodes[id].loading = false;
            self.nodes[id].expanded = false;
        }
    }

}

/// 원격 폴더 고르기 창에서 입력 중인 것.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemotePrompt {
    Mkdir { text: String },
    Rename { from: String, text: String },
}

/// 원격 폴더 고르기 창 상태(Alt-N 흐름).
pub struct RemotePickState {
    pub server_name: String,
    pub tree: RemoteTree,
    /// 접속한 서버의 홈(선택한 기준 폴더).
    pub home: String,
    /// 기준 폴더(서버의 remote_dir 또는 홈).
    pub root: String,
    /// Target 입력줄 포커스.
    pub focus_target: bool,
    pub target_text: String,
    pub prompt: Option<RemotePrompt>,
    /// 삭제 확인 중인 경로.
    pub confirm: Option<String>,
    pub status: String,
    /// 목록 응답을 기다리는 요청(번호, 경로).
    pub pending_list: Option<(u64, String)>,
    /// 작업이 끝나면 다시 읽을 폴더.
    pub refresh_path: Option<String>,
    pub next_id: u64,
    /// 연결·작업 중이면 키 입력을 잠근다.
    pub busy: bool,
}

impl RemotePickState {
    pub fn new(server_name: &str, home: &str, root: &str) -> RemotePickState {
        let mut tree = RemoteTree::new(root);
        tree.nodes[0].expanded = true;
        RemotePickState {
            server_name: server_name.to_string(),
            tree,
            home: home.to_string(),
            root: root.to_string(),
            focus_target: false,
            target_text: root.to_string(),
            prompt: None,
            confirm: None,
            status: String::new(),
            pending_list: None,
            refresh_path: None,
            next_id: 1,
            busy: false,
        }
    }
}

/// compare 결과 창 상태.
pub struct CompareState {
    pub result: CompareResult,
    pub sel: usize,
    /// Alt-N 흐름이면 c(변경분)/a(전체) 선택을 기다린다.
    pub choose_scope: bool,
    pub title: String,
    /// Esc 로 돌아갈 원격 폴더 창(Alt-N 흐름).
    pub back: Option<Box<RemotePickState>>,
}

/// Alt-N 흐름에서 유지하는 정보 — 선택 항목, 서버, 원격 목표 폴더.
#[derive(Clone, Debug)]
pub struct TransferFlow {
    /// 로컬 기준 폴더(파일 rel 은 이 폴더 기준).
    pub local_root: std::path::PathBuf,
    /// 선택한 최상위 이름들(이 이름들만 비교·전송). None 이면 local_root 전체.
    pub names: Option<Vec<String>>,
    /// 폴더 하나를 골랐으면 그 이름 — 원격 목표 폴더 아래에 같은 이름의 폴더로 만든다.
    pub folder_name: Option<String>,
    pub server: Option<ServerDef>,
    pub password: String,
    /// 사용자가 고른 원격 폴더.
    pub remote_target: String,
    /// 실제 비교·전송 기준 원격 폴더(remote_target 또는 remote_target/folder_name).
    pub remote_root: String,
}
