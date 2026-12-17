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

/// 서버 편집 창 아래에 보여 줄 인증 방식 설명 한 줄.
pub fn auth_hint(auth: AuthKind) -> &'static str {
    match auth {
        AuthKind::Agent => {
            "agent: keys loaded in ssh-agent (ssh-add ~/.ssh/id_ed25519); no password. Key file is a fallback."
        }
        AuthKind::Key => {
            "key: private key file — Enter on Key file picks from ~/.ssh; (auto) tries id_ed25519, id_ecdsa, id_rsa."
        }
        AuthKind::Password => {
            "password: user name + password — tick Save password to store it encrypted in the vault."
        }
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
    /// 키 파일을 비워 둔다 — `agent` 는 에이전트를 쓴 뒤 `~/.ssh` 기본 키를,
    /// `key` 는 `~/.ssh` 기본 키(id_ed25519, id_ecdsa, id_rsa)를 차례로 시도한다.
    Auto,
    /// 개인키 파일(목록에서 찾은 것 또는 설정에 이미 있던 경로).
    File(String),
    /// 경로를 직접 입력한다.
    Manual,
}

/// 키 파일 선택기 상태(서버 편집 창 안에서 Key file 칸의 Enter 로 연다).
#[derive(Clone, Debug)]
pub struct KeyPicker {
    pub choices: Vec<KeyChoice>,
    pub sel: usize,
    /// 어느 인증 방식에서 열렸는지 — `(auto)` 의 설명이 달라진다.
    pub auth: AuthKind,
}

impl KeyPicker {
    /// 현재 값과 `~/.ssh` 의 개인키 목록으로 선택기를 만든다.
    ///
    /// 지금 설정된 경로가 목록에 없거나 `~` 축약 경로여도 **현재 항목을 그대로 유지**한다
    /// (그냥 Enter 를 눌러도 기존 경로가 지워지지 않게).
    pub fn load(current: &Option<String>, auth: AuthKind) -> KeyPicker {
        let mut choices = vec![KeyChoice::Auto];
        let mut current_norm: Option<String> = current
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(crate::ssh::ssh_config::expand_home);
        let mut keys: Vec<String> = crate::ssh::connect::list_private_keys()
            .into_iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        // 현재 경로가 목록에 있으면 그 항목을, 없으면 목록 맨 앞에 따로 넣는다.
        let mut sel = 0usize;
        if let Some(cur) = current_norm.take() {
            match keys.iter().position(|k| same_key_path(k, &cur)) {
                Some(idx) => {
                    sel = idx + 1; // Auto 다음
                }
                None => {
                    keys.insert(0, cur);
                    sel = 1;
                }
            }
        }
        for path in keys {
            choices.push(KeyChoice::File(path));
        }
        choices.push(KeyChoice::Manual);
        KeyPicker { choices, sel, auth }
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

    /// 목록에 보여 줄 이름(인증 방식에 맞는 `(auto)` 설명 포함).
    pub fn label(&self, choice: &KeyChoice) -> String {
        match choice {
            KeyChoice::Auto => match self.auth {
                AuthKind::Agent => "(auto — agent first, then ~/.ssh default keys)".to_string(),
                _ => "(auto — id_ed25519, id_ecdsa, id_rsa)".to_string(),
            },
            KeyChoice::File(path) => crate::fsutil::short_path(std::path::Path::new(path)),
            KeyChoice::Manual => "(type a path…)".to_string(),
        }
    }
}

/// 두 키 경로가 같은 파일을 가리키는지 — `~` 를 편 뒤 경로 구성요소로 비교한다.
fn same_key_path(a: &str, b: &str) -> bool {
    let a = crate::ssh::ssh_config::expand_home(a);
    let b = crate::ssh::ssh_config::expand_home(b);
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(&a), std::fs::canonicalize(&b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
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

    /// 응답 요청 결과에서 경로만 꺼낸다(노드 번호는 별도로 확인).
    fn req_path(r: Option<(usize, String)>) -> Option<String> {
        r.map(|(_, p)| p)
    }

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
    fn key_picker_keeps_a_custom_current_path_and_expands_home() {
        // 목록에 없는 사용자 지정 경로 — Auto 다음에 그 경로가 들어가고 선택된다.
        let custom = Some("/opt/keys/my_key".to_string());
        let picker = KeyPicker::load(&custom, AuthKind::Key);
        assert_eq!(picker.choices[0], KeyChoice::Auto);
        assert_eq!(
            picker.choices[1],
            KeyChoice::File("/opt/keys/my_key".to_string()),
            "목록 밖 현재 경로를 유지"
        );
        assert_eq!(picker.selected(), Some(&pickup_file("/opt/keys/my_key")));
        // 그냥 Enter 를 눌러도 기존 값이 유지된다.
        assert!(matches!(picker.selected(), Some(KeyChoice::File(_))));

        // 현재 경로가 없으면 (auto) 가 선택된다.
        let none = KeyPicker::load(&None, AuthKind::Key);
        assert_eq!(none.sel, 0);
        assert_eq!(none.selected(), Some(&KeyChoice::Auto));

        // `~` 축약 경로는 펼쳐서 비교한다(목록 항목과 같은 파일이면 중복으로 넣지 않는다).
        let home = dirs::home_dir().unwrap();
        let abs = home.join(".ssh").join("id_ed25519");
        if abs.exists() {
            let tilde = Some("~/.ssh/id_ed25519".to_string());
            let p = KeyPicker::load(&tilde, AuthKind::Key);
            let matches: Vec<&KeyChoice> = p
                .choices
                .iter()
                .filter(|c| matches!(c, KeyChoice::File(x) if same_key_path(x, &abs.to_string_lossy())))
                .collect();
            assert_eq!(matches.len(), 1, "같은 파일을 두 번 넣지 않는다: {:?}", p.choices);
            assert!(matches!(p.selected(), Some(KeyChoice::File(_))));
        }
    }

    fn pickup_file(path: &str) -> KeyChoice {
        KeyChoice::File(path.to_string())
    }

    #[test]
    fn key_picker_auto_label_matches_the_auth_method() {
        let agent = KeyPicker::load(&None, AuthKind::Agent);
        assert!(
            agent.label(&KeyChoice::Auto).contains("agent first"),
            "agent 의 auto 는 에이전트 우선을 설명한다: {}",
            agent.label(&KeyChoice::Auto)
        );
        let key = KeyPicker::load(&None, AuthKind::Key);
        assert!(
            key.label(&KeyChoice::Auto).contains("id_ed25519"),
            "key 의 auto 는 기본 키 파일을 설명한다"
        );
        assert!(agent.label(&KeyChoice::Manual).contains("path"));
    }

    #[test]
    fn remote_tree_lists_drives_like_ncd() {
        let drives = vec!["C:/".to_string(), "D:/".to_string()];
        let tree = RemoteTree::new(&drives, "D:/Users/kyle");
        let rows = tree.visible_rows();
        let names: Vec<String> = rows
            .iter()
            .map(|r| tree.nodes[r.id].name.clone())
            .collect();
        // 드라이브 두 개가 최상위 행이고, D: 가 펼쳐져 Users/kyle 사슬이 보인다.
        assert_eq!(
            names,
            vec![
                "C:".to_string(),
                "D:".to_string(),
                "Users".to_string(),
                "kyle".to_string()
            ]
        );
        // C: 는 아직 안 읽었으므로 자식이 있다고 표시(로딩 전), 열려 있지 않다.
        assert!(!tree.nodes[tree.drives[0]].expanded);
        assert_eq!(tree.selected_path().as_deref(), Some("D:/Users/kyle"));
        assert!(tree.is_drive_root("C:/"));
        assert!(tree.is_drive_root("D:/"));
        assert!(!tree.is_drive_root("D:/Users"));

        // F3 — 다음 드라이브로 옮기고, 아직 전체 목록을 안 읽었으면 노드 번호·경로를 돌려준다.
        let mut tree = tree;
        let (node, want) = tree.cycle_drive().expect("C: 요청");
        assert_eq!(want, "C:/");
        assert_eq!(node, tree.drives[0]);
        assert_eq!(tree.selected_path().as_deref(), Some("C:/"));
        // 다시 누르면 D: 로 돌아오며, D: 도 사슬만 있는 상태라 전체 목록을 요청한다.
        let back = req_path(tree.cycle_drive());
        assert_eq!(back.as_deref(), Some("D:/"));
        assert!(tree.selected_path().unwrap().starts_with("D:/"));
        // 세 번째는 C: 로 가지만 이미 목록을 기다리는 중이라 다시 요청하지 않는다.
        assert!(tree.cycle_drive().is_none());
    }

    /// 사슬 노드는 실제 목록을 읽은 것이 아니므로 펼치면 원격의 전체 자식을 읽는다.
    #[test]
    fn remote_tree_chain_nodes_list_their_real_children() {
        let dir_entry = |name: &str| RemoteEntry {
            name: name.to_string(),
            is_dir: true,
            is_symlink: false,
            size: 0,
            mtime: None,
        };
        let mut tree = RemoteTree::new(&["/".to_string()], "/home/user");
        let id_of = |tree: &RemoteTree, path: &str| -> usize {
            tree.nodes.iter().position(|n| n.path == path).unwrap()
        };
        let root_id = id_of(&tree, "/");
        let home_id = id_of(&tree, "/home");
        assert!(!tree.nodes[root_id].loaded, "사슬 노드는 목록을 안 읽었다");
        assert!(!tree.nodes[home_id].loaded);
        assert!(tree.nodes[home_id].expanded, "사슬은 펼쳐진 채로 보인다");

        // /home 을 펼치면(이미 펼쳐져 있어도) 목록 요청 경로를 돌려준다.
        let rows = tree.visible();
        tree.sel = rows.iter().position(|&id| id == home_id).unwrap();
        let (node, want) = tree.expand().expect("목록 요청");
        assert_eq!(node, home_id);
        assert_eq!(want, "/home");
        assert!(tree.nodes[home_id].loading);
        tree.set_children(node, &[dir_entry("user"), dir_entry("other")]);
        let names: Vec<String> = tree
            .visible_rows()
            .iter()
            .map(|r| tree.nodes[r.id].name.clone())
            .collect();
        assert!(
            names.contains(&"other".to_string()),
            "형제 폴더가 보인다: {names:?}"
        );
        let user_id = id_of(&tree, "/home/user");
        assert!(tree.nodes[user_id].expanded, "원래 사슬 노드의 펼침 유지");

        // 루트 "/" 도 같은 방식 — /etc 같은 형제가 보인다.
        let rows = tree.visible();
        tree.sel = rows.iter().position(|&id| id == root_id).unwrap();
        let (node, want) = tree.expand().expect("목록 요청");
        assert_eq!(node, root_id);
        assert_eq!(want, "/");
        tree.set_children(node, &[dir_entry("home"), dir_entry("etc")]);
        let names: Vec<String> = tree
            .visible_rows()
            .iter()
            .map(|r| tree.nodes[r.id].name.clone())
            .collect();
        assert!(names.contains(&"etc".to_string()), "루트 형제: {names:?}");
        assert!(tree.nodes[root_id].expanded);
    }

    /// 화면에 붙은 순서(먼저 `/`, 다음 `/home`)로 펼쳐도 응답이 화면의 노드에 쌓인다.
    ///
    /// 예전에는 `/` 응답이 새 `/home` 노드를 만들어 화면에 붙이고, 뒤이은 `/home` 응답이
    /// 화면 밖 옛 사슬 노드에 들어가 형제 폴더가 영원히 안 보였다.
    #[test]
    fn remote_tree_responses_land_on_the_visible_node() {
        let dir = |name: &str| RemoteEntry {
            name: name.to_string(),
            is_dir: true,
            is_symlink: false,
            size: 0,
            mtime: None,
        };
        let mut tree = RemoteTree::new(&["/".to_string()], "/home/user");
        let id_of = |tree: &RemoteTree, path: &str| -> Option<usize> {
            tree.nodes.iter().position(|n| n.path == path)
        };
        let select = |tree: &mut RemoteTree, path: &str| {
            let rows = tree.visible();
            let id = tree.nodes.iter().position(|n| n.path == path).unwrap();
            tree.sel = rows.iter().position(|&r| r == id).unwrap();
        };

        // 1) 먼저 `/` 를 펼친다.
        select(&mut tree, "/");
        let (node, _) = tree.expand().expect("목록 요청");
        tree.set_children(node, &[dir("home"), dir("etc")]);
        let root_home = id_of(&tree, "/home").unwrap();
        let root_id = id_of(&tree, "/").unwrap();
        assert!(
            tree.nodes[root_id].children.contains(&root_home),
            "같은 경로의 사슬 `/home` 노드를 새로 만들지 않고 다시 쓴다"
        );
        let home_nodes = tree.nodes.iter().filter(|n| n.path == "/home").count();
        assert_eq!(home_nodes, 1, "같은 경로 노드는 하나만");

        // 2) 이어서 보이는 `/home` 을 펼친다 — 응답이 화면의 노드에 들어간다.
        select(&mut tree, "/home");
        let (node, want) = tree.expand().expect("목록 요청");
        assert_eq!(node, root_home);
        assert_eq!(want, "/home");
        tree.set_children(node, &[dir("user"), dir("other")]);
        let names: Vec<String> = tree
            .visible_rows()
            .iter()
            .map(|r| tree.nodes[r.id].name.clone())
            .collect();
        assert!(
            names.contains(&"other".to_string()),
            "형제 폴더가 화면에 보인다: {names:?}"
        );
        assert!(!tree.nodes[root_home].loading);
        assert!(tree.nodes[root_home].loaded);

        // 3) 실패하면 화면의 노드가 다시 요청 가능 상태가 된다(재시도).
        let other = id_of(&tree, "/home/other").unwrap();
        select(&mut tree, "/home/other");
        assert_eq!(req_path(tree.expand()).as_deref(), Some("/home/other"));
        assert!(tree.expand().is_none(), "기다리는 동안 재요청 안 함");
        tree.mark_failed(other);
        assert!(!tree.nodes[other].expanded, "실패하면 접힌다");
        assert!(!tree.nodes[other].loading);
        select(&mut tree, "/home/other");
        assert!(
            req_path(tree.expand()).as_deref() == Some("/home/other"),
            "실패 뒤 다시 펼치면 다시 요청한다"
        );
        assert!(tree.nodes[other].loading);
    }

    /// 최상위 드라이브 행과 같은 경로의 하위 폴더 행은 별개 노드로 유지된다.
    ///
    /// `/` 아래 `/mnt` 를 읽어 `/mnt/a` 를 만들 때 드라이브 행 `/mnt/a` 를 재사용하면
    /// 그 행의 이름·깊이가 하위 폴더 값으로 덮여 최상위 드라이브 표시가 망가진다.
    #[test]
    fn remote_tree_keeps_drive_rows_separate_from_child_rows() {
        let dir = |name: &str| RemoteEntry {
            name: name.to_string(),
            is_dir: true,
            is_symlink: false,
            size: 0,
            mtime: None,
        };
        let drives = vec![
            "/".to_string(),
            "/mnt/a".to_string(),
            "/mnt/b".to_string(),
        ];
        let mut tree = RemoteTree::new(&drives, "/home/user");
        let root_drive = tree.drives[0];
        let drive_a = tree.drives[1];
        assert_eq!(tree.nodes[drive_a].name, "/mnt/a");
        assert_eq!(tree.nodes[drive_a].depth, 0);

        let select_id = |tree: &mut RemoteTree, id: usize| {
            let rows = tree.visible();
            tree.sel = rows.iter().position(|&r| r == id).unwrap();
        };

        // 1) `/` 를 펼친다 — `mnt` 자식이 생긴다.
        select_id(&mut tree, root_drive);
        let (node, _) = tree.expand().expect("목록 요청");
        assert_eq!(node, root_drive);
        tree.set_children(node, &[dir("home"), dir("mnt"), dir("etc")]);
        let mnt_child = tree.nodes[root_drive]
            .children
            .iter()
            .copied()
            .find(|&c| tree.nodes[c].path == "/mnt")
            .expect("/mnt 자식");
        assert_ne!(mnt_child, drive_a);

        // 2) `/mnt` 목록에 `a` 가 있어도 드라이브 행 `/mnt/a` 는 그대로다.
        select_id(&mut tree, mnt_child);
        let (node, _) = tree.expand().expect("목록 요청");
        assert_eq!(node, mnt_child);
        tree.set_children(node, &[dir("a"), dir("b")]);
        let child_a = tree.nodes[mnt_child]
            .children
            .iter()
            .copied()
            .find(|&c| tree.nodes[c].path == "/mnt/a")
            .expect("/mnt/a 자식");
        assert_ne!(child_a, drive_a, "드라이브 행을 재사용하지 않는다");
        assert_eq!(tree.nodes[drive_a].name, "/mnt/a", "드라이브 이름 유지");
        assert_eq!(tree.nodes[drive_a].depth, 0, "드라이브 깊이 유지");
        assert_eq!(tree.nodes[drive_a].children.len(), 0, "드라이브 행은 안 건드림");
        assert_eq!(tree.nodes[child_a].name, "a");
        assert_eq!(tree.nodes[child_a].depth, 2);

        // 최상위 드라이브 행 세 개가 모두 보이고 이름·깊이가 그대로다.
        let rows = tree.visible_rows();
        let tops: Vec<String> = rows
            .iter()
            .filter(|r| tree.nodes[r.id].depth == 0)
            .map(|r| tree.nodes[r.id].name.clone())
            .collect();
        assert_eq!(tops, vec!["/", "/mnt/a", "/mnt/b"]);

        // 3) 하위 폴더 행에서 F3 — 소속 드라이브(/mnt/a)의 다음은 /mnt/b.
        select_id(&mut tree, child_a);
        let (node, want) = tree.cycle_drive().expect("/mnt/b 요청");
        assert_eq!(want, "/mnt/b");
        assert_eq!(node, tree.drives[2]);
        assert_eq!(tree.selected_path().as_deref(), Some("/mnt/b"));

        // 4) 드라이브 행에서 F3 도 같은 순서 — /mnt/a 다음은 /mnt/b.
        let drive_a_next = tree.cycle_drive(); // /mnt/b → /
        assert!(drive_a_next.is_none(), "/ 는 이미 목록을 읽은 상태");
        assert_eq!(tree.selected_path().as_deref(), Some("/"));
    }

    /// Unix 는 `/` 와 마운트가 함께 있으므로 가장 긴 일치로 소속 드라이브를 찾아야 한다.
    #[test]
    fn remote_tree_cycle_drive_uses_the_longest_matching_drive() {
        let drives = vec![
            "/".to_string(),
            "/mnt/a".to_string(),
            "/mnt/b".to_string(),
        ];
        let mut tree = RemoteTree::new(&drives, "/mnt/a/data");
        let id_of = |tree: &RemoteTree, path: &str| -> usize {
            tree.nodes.iter().position(|n| n.path == path).unwrap()
        };
        let data_id = id_of(&tree, "/mnt/a/data");
        let rows = tree.visible();
        tree.sel = rows.iter().position(|&id| id == data_id).unwrap();
        // /mnt/a 아래에 있으므로 다음은 /mnt/b 이어야 한다(/ 로 판단하면 /mnt/a 로 되돌아온다).
        let want = req_path(tree.cycle_drive());
        assert_eq!(want.as_deref(), Some("/mnt/b"));
        assert_eq!(tree.selected_path().as_deref(), Some("/mnt/b"));
        // 한 번 더 → / 로 돌아간다.
        let want = req_path(tree.cycle_drive());
        assert_eq!(want.as_deref(), Some("/"));
        // 또 → /mnt/a
        let want = req_path(tree.cycle_drive());
        assert_eq!(want.as_deref(), Some("/mnt/a"));
    }

    #[test]
    fn remote_tree_single_drive_has_no_cycle() {
        let tree = RemoteTree::new(&["/".to_string()], "/home/kyle");
        assert_eq!(tree.drives_len(), 1);
        let mut tree = tree;
        assert_eq!(tree.cycle_drive(), None, "드라이브가 하나면 F3 동작 없음");
        let names: Vec<String> = tree
            .visible_rows()
            .iter()
            .map(|r| tree.nodes[r.id].name.clone())
            .collect();
        assert_eq!(names, vec!["/".to_string(), "home".to_string(), "kyle".to_string()]);
    }

    #[test]
    fn drive_label_shows_the_letter_for_windows_roots() {
        assert_eq!(drive_label("C:/"), "C:");
        assert_eq!(drive_label("d:/"), "d:");
        assert_eq!(drive_label("/"), "/");
        assert_eq!(drive_label("/Volumes/usb"), "/Volumes/usb");
    }

    #[test]
    fn auth_hints_describe_each_method() {
        assert!(auth_hint(AuthKind::Agent).contains("ssh-add"));
        assert!(auth_hint(AuthKind::Key).contains("private key"));
        assert!(auth_hint(AuthKind::Password).contains("Save password"));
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
///
/// 드라이브/볼륨이 2개 이상이면 각각이 최상위 행이 된다(로컬 NCD 와 같은 모양). Windows
/// 서버는 `C:`, `D:` …, 그 밖의 서버는 `/` 와 마운트 지점(`/Volumes/*`, `/mnt/*`, …)이다.
#[derive(Clone, Debug)]
pub struct RemoteTree {
    pub nodes: Vec<RemoteNode>,
    /// 최상위 드라이브 노드 번호(순서대로).
    pub drives: Vec<usize>,
    /// 드라이브 경로 목록(다시 읽을 때 구조를 재구성하는 데 쓴다).
    pub drive_paths: Vec<String>,
    /// 기준 폴더(현재 위치) 노드 번호 — 처음 목록 요청을 보낼 노드.
    pub root_id: usize,
    /// 보이는 목록에서의 선택 위치.
    pub sel: usize,
    pub show_hidden: bool,
}

/// 드라이브 행에 보여 줄 이름 — Windows 드라이브 루트는 `C:`, 나머지는 경로 그대로.
pub fn drive_label(path: &str) -> String {
    match crate::ssh::windows_drive(path) {
        Some(letter) if path.trim_end_matches('/').len() <= 2 => format!("{letter}:"),
        _ => path.to_string(),
    }
}

/// `path` 가 속한 드라이브(가장 긴 일치)를 돌려준다.
fn drive_of(drives: &[String], path: &str) -> String {
    let mut best: Option<&String> = None;
    for d in drives {
        let matches = path == d
            || (path.starts_with(d.as_str())
                && (d.ends_with('/')
                    || path.as_bytes().get(d.len()) == Some(&b'/')));
        if matches {
            match best {
                Some(prev) if prev.len() >= d.len() => {}
                _ => best = Some(d),
            }
        }
    }
    best.cloned().unwrap_or_else(|| drives.first().cloned().unwrap_or_else(|| "/".to_string()))
}

impl RemoteTree {
    /// 드라이브 목록과 현재 폴더로 트리를 만든다.
    ///
    /// 드라이브마다 최상위 행을 만들고, `root` 가 속한 드라이브는 펼쳐 `root` 까지의
    /// 경로를 노드 사슬로 이어 둔다. 마지막 노드(`root`)는 아직 목록을 읽지 않았으므로
    /// 호출자가 그 경로의 목록을 요청해야 한다.
    pub fn new(drives: &[String], root: &str) -> RemoteTree {
        let mut drive_paths: Vec<String> = Vec::new();
        for d in drives {
            let d = crate::ssh::normalize_remote(d);
            if !drive_paths.contains(&d) {
                drive_paths.push(d);
            }
        }
        if drive_paths.is_empty() {
            drive_paths.push("/".to_string());
        }
        let root = crate::ssh::normalize_remote(root);
        let active = drive_of(&drive_paths, &root);
        let mut tree = RemoteTree {
            nodes: Vec::new(),
            drives: Vec::new(),
            drive_paths,
            root_id: 0,
            sel: 0,
            show_hidden: false,
        };
        for d in tree.drive_paths.clone() {
            let id = tree.push_node(d.clone(), drive_label(&d), 0);
            tree.drives.push(id);
        }
        tree.root_id = tree.drives[0];
        // root 가 속한 드라이브에서 root 까지 사슬을 만든다.
        let Some(&drive_id) = tree
            .drives
            .iter()
            .find(|&&id| tree.nodes[id].path == active)
        else {
            return tree;
        };
        let rest = root
            .strip_prefix(&active)
            .unwrap_or("")
            .trim_matches('/')
            .to_string();
        if rest.is_empty() {
            let node = &mut tree.nodes[drive_id];
            node.expanded = true;
            node.loading = true;
            tree.root_id = drive_id;
            tree.select_path(&root);
            return tree;
        }
        // 사슬: 드라이브 → (중간 폴더들) → root
        //
        // 중간 노드는 **경로를 보여 주기 위한 자리**일 뿐 실제 목록을 읽은 것이 아니다 —
        // `loaded = false` 로 둬서 접었다 펼치면(또는 선택해 펼치면) 원격의 전체 자식 목록을
        // 읽는다(형제 폴더가 보이도록). 마지막(root) 노드와 root 가 드라이브 자체인 경우만
        // 목록 요청을 기다린다(`loading = true`, 호출자가 root 목록을 요청한다).
        let mut parent = drive_id;
        let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        for (i, part) in parts.iter().enumerate() {
            let parent_path = tree.nodes[parent].path.clone();
            let child_path = crate::ssh::remote_join(&parent_path, part);
            let depth = tree.nodes[parent].depth + 1;
            let child = tree.push_node(child_path.clone(), part.to_string(), depth);
            tree.nodes[parent].children = vec![child];
            tree.nodes[parent].expanded = true;
            let last = i + 1 == parts.len();
            if !last {
                tree.nodes[child].expanded = true;
            } else {
                tree.nodes[child].expanded = true;
                tree.nodes[child].loading = true;
            }
            parent = child;
        }
        tree.root_id = parent;
        tree.select_path(&root);
        tree
    }

    /// 노드를 하나 추가하고 번호를 돌려준다.
    fn push_node(&mut self, path: String, name: String, depth: usize) -> usize {
        let id = self.nodes.len();
        self.nodes.push(RemoteNode {
            path,
            name,
            depth,
            expanded: false,
            loaded: false,
            loading: false,
            hidden: false,
            children: Vec::new(),
        });
        id
    }

    /// 기준 폴더 노드 번호(처음 목록 요청을 보낼 노드).
    pub fn root_node(&self) -> usize {
        self.root_id
    }

    /// 부모 노드 번호(드라이브 루트면 None). 같은 경로의 드라이브 행과 하위 폴더 행을
    /// 섞지 않도록 트리 연결(children)을 따라가며 찾는다.
    pub fn parent_id(&self, id: usize) -> Option<usize> {
        fn walk(tree: &RemoteTree, cur: usize, target: usize) -> Option<usize> {
            for &c in &tree.nodes[cur].children {
                if c == target {
                    return Some(cur);
                }
                if let Some(hit) = walk(tree, c, target) {
                    return Some(hit);
                }
            }
            None
        }
        self.drives.iter().find_map(|&d| walk(self, d, id))
    }

    /// 경로의 노드를 보이는 목록에서 선택한다.
    fn select_path(&mut self, path: &str) {
        let rows = self.visible();
        if let Some(pos) = rows
            .iter()
            .position(|&id| self.nodes[id].path == path)
        {
            self.sel = pos;
        }
    }

    /// 드라이브/볼륨 개수.
    pub fn drives_len(&self) -> usize {
        self.drives.len()
    }

    /// 드라이브/볼륨의 최상위 경로인지(이름 변경·삭제 금지).
    pub fn is_drive_root(&self, path: &str) -> bool {
        let p = crate::ssh::normalize_remote(path);
        self.drives.iter().any(|&id| self.nodes[id].path == p)
    }

    /// 선택한 노드가 속한 드라이브 노드 번호(가장 긴 일치 — `/` 와 `/mnt/a` 가 함께 있으면
    /// `/mnt/a` 아래 항목은 `/mnt/a` 로 판단한다).
    fn current_drive_id(&self) -> usize {
        let path = self.selected_path().unwrap_or_default();
        let active = drive_of(&self.drive_paths, &path);
        self.drives
            .iter()
            .copied()
            .find(|&id| self.nodes[id].path == active)
            .unwrap_or(self.drives[0])
    }

    /// 다음 드라이브로 옮겨 펼친다. 아직 목록을 안 읽은 드라이브면 (노드 번호, 경로)를 돌려준다.
    pub fn cycle_drive(&mut self) -> Option<(usize, String)> {
        if self.drives.len() < 2 {
            return None;
        }
        let cur_id = self.current_drive_id();
        let cur_pos = self
            .drives
            .iter()
            .position(|&id| id == cur_id)
            .unwrap_or(0);
        let next = (cur_pos + 1) % self.drives.len();
        let id = self.drives[next];
        // 아직 목록을 안 읽은 드라이브면 요청할 경로를 돌려준다(이미 기다리는 중이면 재요청 안 함).
        let needs_list = !self.nodes[id].loaded && !self.nodes[id].loading;
        self.expand_node(id);
        let rows = self.visible();
        if let Some(pos) = rows.iter().position(|&r| r == id) {
            self.sel = pos;
        }
        if needs_list {
            Some((id, self.nodes[id].path.clone()))
        } else {
            None
        }
    }

    /// 지정한 노드를 펼치고(이미 펼쳐졌으면 그대로) 자식이 없으면 목록을 기다린다.
    fn expand_node(&mut self, id: usize) {
        let node = &mut self.nodes[id];
        node.expanded = true;
        if !node.loaded {
            node.loading = true;
        }
    }

    /// 루트를 바꾼다(처음 상태로). 드라이브 목록은 유지한다.
    pub fn reset(&mut self, root: &str) {
        let keep_hidden = self.show_hidden;
        let drives = self.drive_paths.clone();
        *self = RemoteTree::new(&drives, root);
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
        let count = self.drives.len();
        for (i, &id) in self.drives.clone().iter().enumerate() {
            walk(self, id, String::new(), i + 1 == count, &mut out);
        }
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

    /// 노드를 펼친다. 아직 목록을 안 읽었으면 (노드 번호, 경로)를 돌려준다(요청용).
    ///
    /// 응답은 이 노드 번호에 연결해야 같은 경로를 가진 다른 행(드라이브 행과 하위 폴더
    /// 행)을 건드리지 않는다.
    pub fn expand(&mut self) -> Option<(usize, String)> {
        let id = self.selected_id()?;
        let node = &mut self.nodes[id];
        node.expanded = true;
        if node.loaded || node.loading {
            None
        } else {
            node.loading = true;
            Some((id, node.path.clone()))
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

    /// 읽어 온 자식 폴더를 **요청을 보낸 노드**(`node_id`)에 채운다(폴더만).
    ///
    /// 같은 경로라도 드라이브 행과 하위 폴더 행은 별개 노드로 둔다 — 경로로 찾으면 최상위
    /// 드라이브 행(`/mnt/a`)이 하위 폴더 노드로 바뀌어 이름·깊이가 망가진다. 이 노드의
    /// 이전 자식 중 같은 경로는 재사용해 펼침 상태를 유지한다(사슬 노드 포함).
    pub fn set_children(&mut self, node_id: usize, entries: &[RemoteEntry]) {
        if node_id >= self.nodes.len() {
            return;
        }
        let parent_path = self.nodes[node_id].path.clone();
        let depth = self.nodes[node_id].depth + 1;
        let old_children = self.nodes[node_id].children.clone();
        let mut children: Vec<usize> = Vec::new();
        for entry in entries {
            if !entry.is_dir || entry.is_symlink {
                continue;
            }
            let child_path = crate::ssh::remote_join(&parent_path, &entry.name);
            let existing = old_children
                .iter()
                .copied()
                .find(|&c| self.nodes[c].path == child_path && !children.contains(&c));
            let cid = match existing {
                Some(cid) => cid,
                None => self.push_node(child_path, entry.name.clone(), depth),
            };
            let node = &mut self.nodes[cid];
            node.name = entry.name.clone();
            node.depth = depth;
            node.hidden = entry.name.starts_with('.');
            children.push(cid);
        }
        self.nodes[node_id].children = children;
        self.nodes[node_id].loaded = true;
        self.nodes[node_id].loading = false;
    }

    /// 목록 읽기 실패 표시 — 요청을 보낸 노드를 접고 다시 요청 가능하게 되돌린다.
    pub fn mark_failed(&mut self, node_id: usize) {
        if node_id >= self.nodes.len() {
            return;
        }
        self.nodes[node_id].loading = false;
        self.nodes[node_id].expanded = false;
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
    /// 목록 응답을 기다리는 요청(요청 번호, 노드 번호, 경로).
    pub pending_list: Option<(u64, usize, String)>,
    /// 작업이 끝나면 다시 읽을 폴더(노드 번호, 경로).
    pub refresh_path: Option<(usize, String)>,
    pub next_id: u64,
    /// 연결·작업 중이면 키 입력을 잠근다.
    pub busy: bool,
}

impl RemotePickState {
    pub fn new(server_name: &str, home: &str, root: &str, drives: &[String]) -> RemotePickState {
        let tree = RemoteTree::new(drives, root);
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
    /// 네트워크 창 흐름이면 c(변경분)/a(전체) 선택을 기다린다.
    pub choose_scope: bool,
    pub title: String,
}

/// 네트워크 복사 흐름에서 유지하는 정보 — 선택 항목, 서버, 원격 목표 폴더.
#[derive(Clone, Debug)]
pub struct TransferFlow {
    /// 로컬 기준 폴더(파일 rel 은 이 폴더 기준).
    pub local_root: std::path::PathBuf,
    /// 선택한 최상위 이름들(이 이름들만 비교·전송). None 이면 local_root 전체.
    pub names: Option<Vec<String>>,
    /// 폴더 하나를 골랐으면 그 이름 — 원격 목표 폴더 아래에 같은 이름의 폴더로 만든다.
    pub folder_name: Option<String>,
    /// 선택 항목에 폴더가 하나라도 있으면 true — 폴더일 때만 compare 후 범위를 고른다.
    /// 파일만 골랐으면 compare 없이 바로 업로드한다(원격에 같은 이름이 있으면 충돌 창).
    pub has_folder: bool,
    /// Ctrl-C 로 로컬 선택을 담았는지 — 아직이면 목적지를 확정할 수 없다.
    pub armed: bool,
    pub server: Option<ServerDef>,
    pub password: String,
    /// 사용자가 고른 원격 폴더.
    pub remote_target: String,
    /// 실제 비교·전송 기준 원격 폴더(remote_target 또는 remote_target/folder_name).
    pub remote_root: String,
}

impl TransferFlow {
    /// 연결 정보만 담는 빈 흐름 — 로컬 선택은 Ctrl-C 로 복사를 시작할 때 채운다.
    pub fn empty() -> TransferFlow {
        TransferFlow {
            local_root: std::path::PathBuf::new(),
            names: None,
            folder_name: None,
            has_folder: false,
            armed: false,
            server: None,
            password: String::new(),
            remote_target: String::new(),
            remote_root: String::new(),
        }
    }
}
