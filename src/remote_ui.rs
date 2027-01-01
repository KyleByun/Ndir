//! 네트워크(서버) 관련 UI 상태 — 서버 편집 팝업, 연결 테스트 결과.
//!
//! 서버 목록 자체는 `servers.rs`(servers.json)에 있고, 여기에는 창을 다루는 상태만 둔다.

use std::collections::HashSet;
use std::sync::mpsc::Receiver;

use crate::fsutil::{SortFields, SortKey};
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
            "agent: keys loaded in ssh-agent (ssh-add ~/.ssh/id_ed25519); no password. Key file is a fallback — incl. .pem keys."
        }
        AuthKind::Key => {
            "key: private key file — Enter on Key file picks from ~/.ssh; (auto) tries id_ed25519, id_ecdsa, id_rsa. .pem keys (e.g. Lightsail) work too — type the path."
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
        AuthKind::Password => &[
            Name,
            Host,
            Port,
            User,
            Auth,
            Password,
            SavePassword,
            RemoteDir,
        ],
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
            KeyChoice::Manual => "(type a path — ~/.ssh key or .pem file)".to_string(),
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
        assert!(
            st.fields().contains(&ServerField::KeyFile),
            "agent: 키 파일 폴백 칸"
        );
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
                .filter(
                    |c| matches!(c, KeyChoice::File(x) if same_key_path(x, &abs.to_string_lossy())),
                )
                .collect();
            assert_eq!(
                matches.len(),
                1,
                "같은 파일을 두 번 넣지 않는다: {:?}",
                p.choices
            );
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

    fn dir_entry(name: &str) -> RemoteEntry {
        RemoteEntry {
            name: name.to_string(),
            is_dir: true,
            is_symlink: false,
            size: 0,
            mtime: None,
        }
    }

    fn file_entry(name: &str, size: u64, mtime: u64) -> RemoteEntry {
        RemoteEntry {
            name: name.to_string(),
            is_dir: false,
            is_symlink: false,
            size,
            mtime: Some(mtime),
        }
    }

    /// 목록 응답을 받은 원격 창(테스트용).
    fn loaded_pane(path: &str, entries: Vec<RemoteEntry>) -> RemotePaneState {
        let mut st = RemotePaneState::new("nas", "/home/kyle", path, &["/".to_string()]);
        st.pending = Some((1, path.to_string()));
        assert!(st.apply_list(1, path, Ok(entries)));
        st
    }

    /// 원격 창은 폴더 내용을 파일 목록으로 보여 준다 — `..` 행과 폴더·파일 행.
    #[test]
    fn remote_pane_lists_files_and_dirs_with_a_parent_row() {
        let mut st = loaded_pane(
            "/home/kyle",
            vec![dir_entry("docs"), file_entry("a.txt", 10, 100)],
        );
        assert!(st.has_parent());
        assert_eq!(st.path, "/home/kyle");
        assert!(!st.busy);
        // 행 0 은 `..`, 그 다음이 목록 항목.
        assert_eq!(st.row_count(), 3);
        assert!(st.parent_selected());
        assert_eq!(st.selected_path().as_deref(), Some("/home"));
        assert!(st.selected().is_none(), "부모 행은 항목이 아니다");

        st.sel = 1;
        let e = st.selected().expect("docs");
        assert_eq!((e.name.as_str(), e.is_dir), ("docs", true));
        assert_eq!(st.selected_path().as_deref(), Some("/home/kyle/docs"));
        st.sel = 2;
        assert_eq!(st.selected().unwrap().name, "a.txt");
        assert_eq!(st.selected().unwrap().size, 10);

        // 루트에는 `..` 행이 없다.
        let root = RemotePaneState::new("nas", "/home/kyle", "/", &["/".to_string()]);
        assert!(!root.has_parent());
        let win = RemotePaneState::new("nas", "C:/Users/k", "C:/", &["C:/".to_string()]);
        assert!(!win.has_parent(), "Windows 드라이브 루트에도 `..` 없음");
    }

    /// 숨김 토글과 마크(복사 대상) 동작.
    #[test]
    fn remote_pane_hidden_toggle_marks_and_copy_names() {
        let mut st = loaded_pane(
            "/data",
            vec![
                dir_entry("docs"),
                file_entry("a.txt", 1, 1),
                file_entry(".hidden", 2, 2),
            ],
        );
        assert_eq!(st.row_count(), 3, "`..` + docs + a.txt (.hidden 은 숨김)");
        assert!(st.visible().iter().all(|e| e.name != ".hidden"));

        // 마크가 없으면 선택 항목이 복사 대상.
        st.sel = 2; // a.txt
        assert_eq!(st.copy_names(), vec!["a.txt".to_string()]);

        // Space 로 표시하면 표시한 것만 대상이 된다.
        st.toggle_mark();
        assert!(st.marked.contains("a.txt"));
        st.sel = 1; // docs
        st.toggle_mark();
        assert_eq!(
            st.copy_names(),
            vec!["a.txt".to_string(), "docs".to_string()]
        );
        let items = st.selected_items();
        assert_eq!(items.len(), 2);
        assert!(items.iter().any(|(n, d)| n == "docs" && *d));

        // 부모 행만 선택했고 마크도 없으면 복사 대상 없음.
        st.marked.clear();
        st.sel = 0;
        assert!(st.copy_names().is_empty());
        assert!(st.parent_selected());

        // Ctrl-A: 보이는 항목 모두 표시 / 모두 해제.
        st.toggle_all_marks();
        assert_eq!(st.marked.len(), 2, "보이는 항목만 표시(숨김 제외)");
        st.toggle_all_marks();
        assert!(st.marked.is_empty());

        // 숨김 토글 — `.hidden` 이 보인다.
        st.set_view(SortKey::Name, false, true, true);
        assert!(st.visible().iter().any(|e| e.name == ".hidden"));
        // 표시한 이름 중 지금 폴더에 없는 것은 복사 대상에서 빠진다.
        st.marked.clear();
        st.marked.insert("a.txt".to_string());
        st.marked.insert("gone.txt".to_string());
        assert_eq!(st.copy_names(), vec!["a.txt".to_string()]);
    }

    /// 목록 응답은 요청 번호가 맞을 때만 반영하고 실패하면 상태만 알린다.
    #[test]
    fn remote_pane_applies_only_its_own_list_response() {
        let mut st = RemotePaneState::new("nas", "/home/kyle", "/home/kyle", &["/".to_string()]);
        st.pending = Some((7, "/home/kyle/docs".to_string()));
        st.busy = true;
        // 다른 요청 번호는 무시.
        assert!(!st.apply_list(6, "/other", Ok(vec![dir_entry("x")])));
        assert!(st.busy);
        assert_eq!(st.path, "/home/kyle");
        // 맞는 응답이 오면 경로·목록·선택을 바꾼다.
        assert!(st.apply_list(7, "/home/kyle/docs", Ok(vec![file_entry("b.txt", 5, 50)])));
        assert_eq!(st.path, "/home/kyle/docs");
        assert!(!st.busy);
        assert_eq!(st.sel, 0);
        assert_eq!(
            st.selected_path().as_deref(),
            Some("/home/kyle"),
            "`..` 행이 먼저"
        );

        // 실패하면 경로는 그대로, 상태만 알린다.
        st.pending = Some((8, "/nope".to_string()));
        st.busy = true;
        assert!(st.apply_list(8, "/nope", Err("no such dir".to_string())));
        assert_eq!(st.path, "/home/kyle/docs");
        assert!(!st.busy);
        assert!(st.status.contains("no such dir"));
    }

    /// 상위 폴더로 나오면 방금 있던 하위 폴더에 커서가 있어야 한다(맨 위로 튀지 않는다).
    #[test]
    fn remote_pane_puts_the_cursor_on_the_folder_we_left_when_going_up() {
        let mut st = loaded_pane(
            "/home/kyle/work",
            vec![
                dir_entry("a_dir"),
                dir_entry("deep"),
                file_entry("x.txt", 1, 1),
            ],
        );
        // `deep` 폴더로 들어간다.
        st.pending = Some((2, "/home/kyle/work/deep".to_string()));
        assert!(st.apply_list(
            2,
            "/home/kyle/work/deep",
            Ok(vec![file_entry("inner.txt", 1, 1)])
        ));
        assert_eq!(st.path, "/home/kyle/work/deep");
        assert_eq!(st.sel, 0);
        // 상위로 나온다 — 커서가 deep 에.
        st.pending = Some((3, "/home/kyle/work".to_string()));
        assert!(st.apply_list(
            3,
            "/home/kyle/work",
            Ok(vec![
                dir_entry("a_dir"),
                dir_entry("deep"),
                file_entry("x.txt", 1, 1)
            ])
        ));
        assert_eq!(st.path, "/home/kyle/work");
        assert_eq!(
            st.selected().map(|e| e.name.as_str()),
            Some("deep"),
            "나온 폴더(deep)에 커서"
        );
    }

    /// Shift-D 드라이브 목록의 처음 선택 — 소속 드라이브를 가장 긴 일치로 찾는다.
    #[test]
    fn remote_pane_finds_the_current_drive_index() {
        let drives = vec!["/".to_string(), "/mnt/a".to_string(), "/mnt/b".to_string()];
        let st = RemotePaneState::new("nas", "/home/kyle", "/mnt/a/data", &drives);
        assert_eq!(st.drive_index(), 1, "가장 긴 일치(/mnt/a)");
        let st = RemotePaneState::new("nas", "/home/kyle", "/mnt/b", &drives);
        assert_eq!(st.drive_index(), 2);
        let st = RemotePaneState::new("nas", "/home/kyle", "/home/kyle", &drives);
        assert_eq!(
            st.drive_index(),
            0,
            "어느 드라이브에도 안 속하면 첫 드라이브"
        );
        // Windows 드라이브.
        let win = RemotePaneState::new(
            "win",
            "C:/Users/k",
            "D:/work",
            &["C:/".to_string(), "D:/".to_string()],
        );
        assert_eq!(win.drive_index(), 1);
    }

    /// 반대쪽에서 고르는 비교(Alt-P) 상태 — 파일·폴더 종류 확인.
    #[test]
    fn compare_pick_expects_the_same_kind_on_the_other_pane() {
        let pick = ComparePick {
            want_dir: false,
            source_name: "a.txt".to_string(),
            source_path: "/local/a.txt".to_string(),
            from_local: true,
        };
        assert!(!pick.want_dir);
        // 시작 쪽이 로컬이면 반대쪽(고르는 쪽)은 원격 창이다.
        assert!(!pick.picker_is_local());
        let remote_start = ComparePick {
            want_dir: true,
            source_name: "docs".to_string(),
            source_path: "/home/kyle/docs".to_string(),
            from_local: false,
        };
        assert!(remote_start.picker_is_local());
        assert!(remote_start.want_dir);
    }

    #[test]
    fn auth_hints_describe_each_method() {
        assert!(auth_hint(AuthKind::Agent).contains("ssh-add"));
        assert!(auth_hint(AuthKind::Key).contains("private key"));
        assert!(
            auth_hint(AuthKind::Key).contains(".pem"),
            "키 파일 안내에 .pem 도 가능하다고 알린다"
        );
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
use crate::ssh::compare::{CompareOptions, BUILD_DIRS};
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

/// 원격 창(오른쪽/하단 패널) 상태 — 서버의 현재 폴더 내용을 로컬 목록과 같은 모양으로 보여 준다.
pub struct RemotePaneState {
    pub server_name: String,
    /// 접속한 서버의 홈.
    pub home: String,
    /// 지금 보고 있는 원격 폴더.
    pub path: String,
    /// 폴더 내용(숨김 포함, 서버가 준 순서 그대로).
    pub entries: Vec<RemoteEntry>,
    /// 화면 행 위치(0 = `..` 행, `..` 가 없으면 첫 항목).
    pub sel: usize,
    /// 숨김 항목 표시 — 로컬 목록의 설정을 따른다.
    pub show_hidden: bool,
    /// Space 로 표시한 이름들(복사·비교 대상).
    pub marked: HashSet<String>,
    /// 최상위 드라이브/볼륨(F3 순환용).
    pub drives: Vec<String>,
    pub status: String,
    pub prompt: Option<RemotePrompt>,
    /// 서버 창 영역의 내장 뷰어(F2/Ctrl-V — 임시로 받은 파일을 창 안에서 보여 준다).
    pub view: Option<crate::viewer::ViewState>,
    /// 삭제를 차례로 보내는 중인지(응답이 오면 다음 항목, 다 지우면 목록을 다시 읽는다).
    pub deleting: bool,
    /// 아직 서버로 보내지 않은 삭제 경로들(앞이 다음 차례).
    pub delete_queue: Vec<String>,
    /// 지금 서버 응답을 기다리는 삭제 경로.
    pub delete_current: Option<String>,
    /// 이번 삭제의 전체 수와 실패 항목("경로: 이유").
    pub delete_total: usize,
    pub delete_failed: Vec<String>,
    /// 삭제 실패 목록 — 목록을 다시 읽은 뒤 창으로 보여 준다(한 번 보여 주면 비운다).
    pub delete_report: Option<Vec<String>>,
    /// 목록 응답을 기다리는 요청(요청 번호, 경로).
    pub pending: Option<(u64, String)>,
    /// 작업이 끝나면 다시 읽을 폴더.
    pub refresh_path: Option<String>,
    /// F2/Ctrl-V 로 원격 파일을 읽어 오는 중이면 그 경로.
    pub read_pending: Option<String>,
    /// 정렬 기준 — 로컬 목록의 설정을 따른다(`App::sync_net_view`).
    pub sort: SortKey,
    /// 내림차순이면 true.
    pub desc: bool,
    /// 폴더를 파일보다 먼저 두면 true.
    pub dirs_first: bool,
    /// 글자로 찾아간 마지막 (글자, 항목 위치) — 같은 글자를 또 누르면 그다음부터 찾는다.
    pub last_jump: Option<(char, usize)>,
    /// 연결·목록·작업 중이면 키 입력을 잠근다.
    pub busy: bool,
}

impl RemotePaneState {
    /// 서버 연결 직후의 원격 창(처음 경로는 서버의 remote_dir 또는 홈).
    pub fn new(server_name: &str, home: &str, path: &str, drives: &[String]) -> RemotePaneState {
        let path = crate::ssh::normalize_remote(path);
        RemotePaneState {
            server_name: server_name.to_string(),
            home: home.to_string(),
            path,
            entries: Vec::new(),
            sel: 0,
            show_hidden: false,
            marked: HashSet::new(),
            drives: drives.to_vec(),
            status: String::new(),
            prompt: None,
            view: None,
            deleting: false,
            delete_queue: Vec::new(),
            delete_current: None,
            delete_total: 0,
            delete_failed: Vec::new(),
            delete_report: None,
            pending: None,
            refresh_path: None,
            read_pending: None,
            sort: SortKey::Name,
            desc: false,
            dirs_first: true,
            last_jump: None,
            busy: true,
        }
    }

    /// `..` 행이 있는지 — 루트(`/`, `C:/`)면 없다.
    pub fn has_parent(&self) -> bool {
        crate::ssh::remote_parent(&self.path) != self.path
    }

    /// 보이는 항목(숨김 설정·정렬에 따라). 로컬 목록과 같은 규칙(`SortFields`)으로 정렬한다.
    pub fn visible(&self) -> Vec<&RemoteEntry> {
        let list: Vec<&RemoteEntry> = self
            .entries
            .iter()
            .filter(|e| self.show_hidden || !e.name.starts_with('.'))
            .collect();
        let mut keyed: Vec<(SortFields, &RemoteEntry)> = list
            .into_iter()
            .map(|e| (SortFields::new(&e.name, e.is_dir, e.size, e.mtime), e))
            .collect();
        keyed.sort_by(|(a, _), (b, _)| a.order(b, self.sort, self.dirs_first, self.desc));
        keyed.into_iter().map(|(_, e)| e).collect()
    }

    /// 정렬과 숨김 표시를 바꾼다. 커서는 보던 항목에 그대로 둔다. (26-12-30)
    pub fn set_view(&mut self, sort: SortKey, desc: bool, dirs_first: bool, show_hidden: bool) {
        let old = (self.sort, self.desc, self.dirs_first, self.show_hidden);
        if old == (sort, desc, dirs_first, show_hidden) {
            return;
        }
        let keep = self.selected().map(|e| e.name.clone());
        (self.sort, self.desc, self.dirs_first) = (sort, desc, dirs_first);
        self.show_hidden = show_hidden;
        self.last_jump = None;
        if let Some(pos) = keep.and_then(|n| self.visible().iter().position(|e| e.name == n)) {
            self.sel = usize::from(self.has_parent()) + pos;
        }
        self.clamp_sel();
    }

    /// 글자로 시작하는 항목으로 간다. 같은 글자를 또 누르면 다음 항목(로컬 목록과 같다). (26-12-30)
    pub fn jump_letter(&mut self, ch: char) {
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        let off = usize::from(self.has_parent());
        let names: Vec<String> = self
            .visible()
            .iter()
            .map(|e| e.name.to_lowercase())
            .collect();
        let n = names.len();
        if n == 0 {
            return;
        }
        let (start, same) = match self.last_jump {
            Some((c, idx)) if c == lower => (idx + 1, true),
            _ => (self.sel.saturating_sub(off), false),
        };
        let found = (0..n)
            .map(|k| (start + k) % n)
            .find(|&i| names[i].starts_with(lower));
        if let Some(i) = found {
            self.sel = off + i;
            self.last_jump = Some((lower, i));
            self.status.clear();
        } else if !same {
            self.status = format!("No file starts with '{ch}'");
        }
    }

    /// 지금 정렬 기준 표시(상태줄용).
    pub fn sort_label(&self) -> String {
        format!(
            "Sort:{}",
            if self.desc {
                format!("{} ↓", self.sort.label())
            } else {
                self.sort.label().to_string()
            }
        )
    }

    /// 화면 열 단위 이동(Ctrl-Left/Right 이동이 아니라 Left/Right 키).
    pub fn move_column(&mut self, delta: i32, rows: usize) -> bool {
        if self.row_count() == 0 {
            return false;
        }
        let step = rows.max(1) as i32 * delta;
        let next = self.sel as i32 + step;
        self.sel = next.clamp(0, self.row_count() as i32 - 1) as usize;
        true
    }

    /// 한 화면(행 × 열)만큼 이동한다.
    pub fn page_move(&mut self, delta: i32, rows: usize, cols: usize) {
        let step = rows.max(1) * cols.max(1);
        self.move_sel(step as i32 * delta);
    }

    /// 화면에 그릴 행 수(`..` 포함).
    pub fn row_count(&self) -> usize {
        self.visible().len() + usize::from(self.has_parent())
    }

    /// 지금 선택한 항목(부모 행이면 None).
    pub fn selected(&self) -> Option<&RemoteEntry> {
        let off = usize::from(self.has_parent());
        if self.sel < off {
            return None;
        }
        self.visible().get(self.sel - off).copied()
    }

    /// `..` 행에 선택이 있는지.
    pub fn parent_selected(&self) -> bool {
        self.has_parent() && self.sel == 0
    }

    /// 선택한 항목의 전체 경로(부모 행이면 부모 경로).
    pub fn selected_path(&self) -> Option<String> {
        if self.parent_selected() {
            return Some(crate::ssh::remote_parent(&self.path));
        }
        self.selected()
            .map(|e| crate::ssh::remote_join(&self.path, &e.name))
    }

    /// 선택을 행 범위 안으로 맞춘다.
    pub fn clamp_sel(&mut self) {
        let n = self.row_count();
        self.sel = self.sel.min(n.saturating_sub(1));
    }

    pub fn move_sel(&mut self, delta: i32) {
        let n = self.row_count();
        if n == 0 {
            self.sel = 0;
            return;
        }
        let next = self.sel as i32 + delta;
        self.sel = next.clamp(0, n as i32 - 1) as usize;
        self.last_jump = None;
    }

    /// 선택 항목을 표시/해제(Space).
    pub fn toggle_mark(&mut self) {
        let Some(name) = self.selected().map(|e| e.name.clone()) else {
            return;
        };
        if !self.marked.remove(&name) {
            self.marked.insert(name);
        }
    }

    /// 보이는 항목을 모두 표시하거나(하나라도 빠졌으면) 모두 해제한다(Ctrl-A).
    pub fn toggle_all_marks(&mut self) {
        let names: Vec<String> = self.visible().iter().map(|e| e.name.clone()).collect();
        if names.iter().all(|n| self.marked.contains(n)) {
            self.marked.clear();
        } else {
            for n in names {
                self.marked.insert(n);
            }
        }
    }

    /// 복사 대상 이름 목록 — 표시한 것이 있으면 표시한 것(지금 폴더에 있는 것만), 없으면 선택 항목.
    pub fn copy_names(&self) -> Vec<String> {
        let existing: Vec<String> = self.entries.iter().map(|e| e.name.clone()).collect();
        let mut out: Vec<String> = self
            .marked
            .iter()
            .filter(|n| existing.contains(n))
            .cloned()
            .collect();
        out.sort();
        if !out.is_empty() {
            return out;
        }
        self.selected()
            .map(|e| vec![e.name.clone()])
            .unwrap_or_default()
    }

    /// 표시한 항목 이름만(지금 목록에 있는 것). 표시가 없으면 비어 있다. (26-12-30)
    pub fn marked_names(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| self.marked.contains(&e.name))
            .map(|e| e.name.clone())
            .collect()
    }

    /// 복사·비교 대상 (이름, 폴더 여부). 표시가 있으면 표시한 것, 없으면 선택 항목.
    /// 폴더 링크는 폴더로 치지 않는다 — 통째로 옮기면 링크 너머의 실제 파일이 지워진다.
    pub fn selected_items(&self) -> Vec<(String, bool)> {
        let names = self.copy_names();
        names
            .into_iter()
            .map(|n| {
                let is_dir = self
                    .entries
                    .iter()
                    .find(|e| e.name == n)
                    .map(|e| e.is_dir && !e.is_symlink)
                    .unwrap_or(false);
                (n, is_dir)
            })
            .collect()
    }

    /// 목록 요청을 보낸다(번호는 세션 전체가 함께 쓰는 값을 받는다 — 응답 섞임 방지).
    pub fn begin_list(&mut self, path: &str, id: u64) -> (u64, String) {
        let path = crate::ssh::normalize_remote(path);
        self.pending = Some((id, path.clone()));
        self.busy = true;
        (id, path)
    }

    /// 목록 응답을 반영한다. 요청 번호가 다르면 무시하고 false.
    ///
    /// 같은 폴더를 다시 읽은 경우(새로 고침)에는 선택한 이름과 표시를 유지한다 — 전송이
    /// 끝난 뒤 목록을 새로 읽어도 보고 있던 항목에서 커서가 튀지 않는다.
    pub fn apply_list(
        &mut self,
        id: u64,
        path: &str,
        result: Result<Vec<RemoteEntry>, String>,
    ) -> bool {
        if !self.pending.as_ref().is_some_and(|(pid, _)| *pid == id) {
            return false;
        }
        self.pending = None;
        // 다른 작업(삭제 큐·읽기·새로 고침)이 남아 있으면 잠금을 유지한다.
        self.busy = self.deleting || self.refresh_path.is_some() || self.read_pending.is_some();
        match result {
            Ok(entries) => {
                let new_path = crate::ssh::normalize_remote(path);
                let same_path = new_path == self.path;
                let keep_sel = if same_path {
                    self.selected().map(|e| e.name.clone())
                } else {
                    // 상위 폴더로 나오면 방금 있던 하위 폴더에 커서를 둔다 — 맨 위로 튀지 않게.
                    let old = self.path.clone();
                    if crate::remote_flow::parent_of(&old) == new_path {
                        old.rsplit('/')
                            .next()
                            .filter(|n| !n.is_empty())
                            .map(str::to_string)
                    } else {
                        None
                    }
                };
                let keep_marked: HashSet<String> = if same_path {
                    std::mem::take(&mut self.marked)
                } else {
                    HashSet::new()
                };
                self.path = new_path;
                self.entries = entries;
                self.last_jump = None;
                self.sel = 0;
                self.marked.clear();
                for name in keep_marked {
                    if self.entries.iter().any(|e| e.name == name) {
                        self.marked.insert(name);
                    }
                }
                if let Some(name) = keep_sel {
                    let off = usize::from(self.has_parent());
                    if let Some(pos) = self.visible().iter().position(|e| e.name == name) {
                        self.sel = off + pos;
                    }
                }
                self.status.clear();
            }
            Err(e) => {
                self.status = e;
            }
        }
        true
    }

    /// 지금 경로가 속한 드라이브/볼륨의 순번(Shift-D 드라이브 목록의 처음 선택).
    pub fn drive_index(&self) -> usize {
        let cur = drive_of(&self.drives, &self.path);
        self.drives
            .iter()
            .position(|d| crate::ssh::normalize_remote(d) == cur)
            .unwrap_or(0)
    }
}

/// 원격 창에서 입력 중인 것.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemotePrompt {
    Mkdir {
        text: String,
    },
    Rename {
        from: String,
        text: String,
    },
    /// 경로를 직접 입력해 그 폴더로 이동한다.
    Go {
        text: String,
    },
    /// Ctrl-T — 빈 파일을 만든다(이미 있으면 오류).
    NewFile {
        text: String,
    },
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

    /// 경로의 노드를 보이는 목록에서 선택한다.
    fn select_path(&mut self, path: &str) {
        let rows = self.visible();
        if let Some(pos) = rows.iter().position(|&id| self.nodes[id].path == path) {
            self.sel = pos;
        }
    }

    /// 화면에 그릴 줄 목록(펼쳐진 자식만, 숨김은 설정에 따라). NCD 와 같은 가지 모양.
    pub fn visible_rows(&self) -> Vec<RemoteVisibleRow> {
        fn walk(
            tree: &RemoteTree,
            id: usize,
            prefix: String,
            last: bool,
            out: &mut Vec<RemoteVisibleRow>,
        ) {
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
        let mut entries: Vec<&RemoteEntry> = entries.iter().collect();
        entries.sort_by_key(|e| e.name.to_lowercase());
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

/// Shift-D — 서버의 드라이브/볼륨 목록에서 골라 이동하는 창.
#[derive(Clone, Debug)]
pub struct RemoteDrivesState {
    pub items: Vec<String>,
    pub sel: usize,
}

/// Shift-F — 서버 폴더를 트리로 골라 이동하는 창의 상태.
#[derive(Clone, Debug)]
pub struct RemoteTreePickState {
    pub server_name: String,
    pub tree: RemoteTree,
    pub status: String,
    /// 목록 응답을 기다리는 요청(요청 번호, 노드 번호, 경로).
    pub pending: Option<(u64, usize, String)>,
}

impl RemoteTreePickState {
    /// 현재 원격 폴더를 기준으로 트리를 만든다(호출자가 기준 노드의 목록을 요청한다).
    pub fn new(server_name: &str, drives: &[String], root: &str) -> RemoteTreePickState {
        let tree = RemoteTree::new(drives, root);
        RemoteTreePickState {
            server_name: server_name.to_string(),
            tree,
            status: String::new(),
            pending: None,
        }
    }

    /// 목록 응답을 기다리는 상태인지(입력 잠금).
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// 이 요청 번호의 응답을 트리에 반영한다. 요청 번호가 다르면 무시하고 false.
    pub fn apply_list(&mut self, id: u64, result: Result<Vec<RemoteEntry>, String>) -> bool {
        if !self.pending.as_ref().is_some_and(|(pid, _, _)| *pid == id) {
            return false;
        }
        let (_, node, _) = self.pending.take().unwrap();
        match result {
            Ok(entries) => {
                self.tree.set_children(node, &entries);
                self.status.clear();
            }
            Err(e) => {
                self.tree.mark_failed(node);
                self.status = e;
            }
        }
        true
    }
}

/// `path` 가 속한 드라이브(가장 긴 일치)를 돌려준다.
fn drive_of(drives: &[String], path: &str) -> String {
    let path = crate::ssh::normalize_remote(path);
    let mut best: Option<String> = None;
    for d in drives {
        let d = crate::ssh::normalize_remote(d);
        let matches = path == d
            || (path.starts_with(d.as_str())
                && (d.ends_with('/') || path.as_bytes().get(d.len()) == Some(&b'/')));
        if matches {
            match &best {
                Some(prev) if prev.len() >= d.len() => {}
                _ => best = Some(d),
            }
        }
    }
    best.unwrap_or_else(|| {
        drives
            .first()
            .map(|d| crate::ssh::normalize_remote(d))
            .unwrap_or_else(|| "/".to_string())
    })
}

/// compare 결과 창 상태.
#[derive(Clone)]
pub struct CompareState {
    pub result: CompareResult,
    /// 보이는 줄 목록에서의 선택 위치.
    pub sel: usize,
    /// 서버와의 폴더 비교면 a(전체 업로드)를 기다린다.
    pub choose_scope: bool,
    pub title: String,
    /// c(내용 비교)·a(업로드)·복사에 쓸 스냅샷 — 그 비교를 시작할 때의 원본·목적지(중간에 바뀌지 않는다).
    pub upload: Option<CompareUpload>,
    /// 숨김 항목 표시 — 기본은 감춤(false), `.` 로 토글한다.
    pub hidden: bool,
    /// 펼쳐 둔 폴더 rel — 기본은 모두 접힘(false).
    pub expanded: HashSet<String>,
    /// 왼쪽(로컬) 기준 폴더 — 파일 보기(Enter)에 쓴다. 모르면 None.
    pub left_root: Option<std::path::PathBuf>,
    /// 오른쪽이 로컬 폴더일 때 그 경로(로컬끼리 비교) — 원격 비교면 None.
    pub right_local: Option<std::path::PathBuf>,
    /// 목록의 첫 보이는 줄 위치(스크롤 오프셋). 커서가 화면 밖으로 나갈 때만 움직인다.
    pub top: usize,
    /// 목록에 보이는 줄 수(그릴 때 채운다 — PageUp/PageDown·스크롤 판정에 쓴다).
    pub page: usize,
    /// 스페이스로 표시(선택)한 파일·폴더의 rel — 같아도 복사할 수 있게 화살표를 띄운다.
    pub marked: HashSet<String>,
    /// 키보드 포커스가 오른쪽(원격) 칸에 있는지 — 기본은 왼쪽(로컬). Tab 으로 뒤집는다.
    /// 포커스가 있는 쪽은 선택 막대가 밝게(현재 선택 색), 없는 쪽은 어두운 빨강으로 그린다.
    pub focus_right: bool,
    /// Enter 로 열어 내용을 본 파일들 — 새로 고칠 때도 크기·시각이 아니라 내용으로 비교한다.
    pub viewed: HashSet<String>,
}

impl CompareState {
    /// 폴더 비교 화면의 기본 상태 — 숨김 감춤, 모든 폴더 접힘, 선택은 처음.
    pub fn new(result: CompareResult, title: impl Into<String>) -> CompareState {
        CompareState {
            result,
            sel: 0,
            choose_scope: false,
            title: title.into(),
            upload: None,
            hidden: false,
            expanded: HashSet::new(),
            left_root: None,
            right_local: None,
            top: 0,
            page: 10,
            marked: HashSet::new(),
            focus_right: false,
            viewed: HashSet::new(),
        }
    }

    /// 커서를 보이는 줄 위치로 옮긴다 — 화면 안이면 스크롤하지 않고 커서만 움직인다
    /// (화면 밖으로 나갈 때만 `top` 을 밀어 올린다).
    pub fn set_sel(&mut self, sel: usize) {
        let n = self.visible_rows().len();
        self.sel = sel.min(n.saturating_sub(1));
        self.adjust_top();
    }

    /// 커서가 지금 보이는 범위 안에 있도록 `top` 만 맞춘다(범위 안이면 그대로).
    pub fn adjust_top(&mut self) {
        let page = self.page.max(1);
        let total = self.visible_rows().len();
        let max_top = total.saturating_sub(page);
        self.top = self.top.min(max_top);
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + page {
            self.top = self.sel + 1 - page;
        }
    }

    /// 위/아래 이동(보이는 줄 기준, 끝에서 멈춤).
    pub fn move_sel(&mut self, delta: i32) {
        let n = self.visible_rows().len();
        if n == 0 {
            self.sel = 0;
            self.top = 0;
            return;
        }
        let next = (self.sel as i32 + delta).clamp(0, n as i32 - 1) as usize;
        self.set_sel(next);
    }

    /// 지금 보이는 줄 목록 — 숨김 설정과 폴더 펼침 상태를 반영한 트리 순서(폴더 먼저·이름 순).
    pub fn visible_rows(&self) -> Vec<CompareVisibleRow> {
        use std::collections::HashMap;
        let hidden = |rel: &str| !self.hidden && rel_is_hidden(rel);
        let is_dir_row = |i: usize| -> bool {
            let row = &self.result.rows[i];
            row.local.as_ref().is_some_and(|e| e.is_dir)
                || row.remote.as_ref().is_some_and(|e| e.is_dir)
        };
        let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, row) in self.result.rows.iter().enumerate() {
            if hidden(&row.rel) {
                continue;
            }
            let parent = match row.rel.rfind('/') {
                Some(pos) => &row.rel[..pos],
                None => "",
            };
            children.entry(parent).or_default().push(i);
        }
        let base_name =
            |rel: &str| -> String { rel.rsplit('/').next().unwrap_or(rel).to_lowercase() };
        for list in children.values_mut() {
            list.sort_by(|&a, &b| {
                let (da, db) = (is_dir_row(a), is_dir_row(b));
                db.cmp(&da).then_with(|| {
                    let (ra, rb) = (&self.result.rows[a].rel, &self.result.rows[b].rel);
                    base_name(ra).cmp(&base_name(rb))
                })
            });
        }
        let mut out: Vec<CompareVisibleRow> = Vec::new();
        let mut stack: Vec<(usize, usize)> = Vec::new();
        if let Some(top) = children.get("") {
            for &i in top.iter().rev() {
                stack.push((i, 0));
            }
        }
        while let Some((i, depth)) = stack.pop() {
            let rel = self.result.rows[i].rel.as_str();
            let kids = children.get(rel);
            let has_children = is_dir_row(i) && kids.is_some_and(|k| !k.is_empty());
            let expanded = has_children && self.expanded.contains(rel);
            out.push(CompareVisibleRow {
                row: i,
                depth,
                has_children,
                expanded,
            });
            if expanded {
                if let Some(k) = kids {
                    for &c in k.iter().rev() {
                        stack.push((c, depth + 1));
                    }
                }
            }
        }
        out
    }

    /// 선택을 보이는 줄 범위 안으로 맞추고 스크롤도 맞춘다.
    pub fn clamp_compare_sel(&mut self) {
        let n = self.visible_rows().len();
        self.sel = self.sel.min(n.saturating_sub(1));
        self.adjust_top();
    }

    /// `c` 로 내용을 비교할 파일들(양쪽에 있는 것)과, 사용자가 지정한 것인지. 표시한 파일과 표시한
    /// 폴더 아래 전부, 표시가 없으면 골라서 연 비교는 전부, 아니면 같지 않은 것만이다. (26-12-31)
    pub fn files_to_check(&self) -> (HashSet<String>, bool) {
        let named = self.upload.as_ref().is_some_and(|u| u.names.is_some());
        let picked = named || !self.marked.is_empty();
        let wanted = |r: &crate::ssh::compare::CompareRow| {
            if !self.marked.is_empty() {
                self.marked.contains(&r.rel) || self.in_marked_folder(&r.rel)
            } else {
                named || r.state != crate::ssh::compare::CompareState::Same
            }
        };
        let rows = self.result.rows.iter();
        let rows = rows.filter(|r| r.on_both_as_files() && wanted(r));
        (rows.map(|r| r.rel.clone()).collect(), picked)
    }

    /// 위에 표시한 폴더가 있는지. (26-12-31)
    fn in_marked_folder(&self, rel: &str) -> bool {
        rel.match_indices('/')
            .any(|(at, _)| self.marked.contains(&rel[..at]))
    }

    /// 커서 항목의 상대 경로. (26-12-31)
    pub fn current_rel(&self) -> Option<String> {
        let visible = self.visible_rows();
        let row = visible.get(self.sel)?.row;
        Some(self.result.rows[row].rel.clone())
    }

    /// 파일 비교로 본 결과를 그 줄에 적는다 — 내용이 같으면 `=`, 다르면 `≠`. 한쪽에만 있는
    /// 파일의 상태는 그대로다. 같아진 파일의 표시는 지운다. (26-12-31)
    pub fn set_viewed(&mut self, rel: &str, same: bool) {
        use crate::ssh::compare::CompareState as State;
        self.viewed.insert(rel.to_string());
        let mut rows = self.result.rows.iter_mut();
        let Some(row) = rows.find(|r| r.rel == rel && r.on_both_as_files()) else {
            return;
        };
        if same && row.state.is_different() {
            self.marked.remove(rel);
        }
        row.state = if same { State::Same } else { State::Differs };
        self.result.recount();
    }

    /// 새 비교 결과로 바꾼다. 커서는 같은 항목에 두고, 이제 같아진 항목의 표시는 지운다.
    /// (26-12-30)
    pub fn replace_result(&mut self, result: CompareResult) {
        let current = self
            .visible_rows()
            .get(self.sel)
            .map(|v| self.result.rows[v.row].rel.clone());
        self.result = result;
        let mut different: HashSet<&str> = HashSet::new();
        for row in self.result.rows.iter().filter(|r| r.state.is_different()) {
            different.insert(&row.rel);
            // 안에 다른 것이 있는 폴더도 다른 항목이다.
            different.extend(row.rel.match_indices('/').map(|(at, _)| &row.rel[..at]));
        }
        self.marked.retain(|rel| different.contains(rel.as_str()));
        let pos = current.and_then(|rel| {
            self.visible_rows()
                .iter()
                .position(|v| self.result.rows[v.row].rel == rel)
        });
        if let Some(pos) = pos {
            self.sel = pos;
        }
        self.clamp_compare_sel();
    }

    /// 복사할 항목(상대 경로, 폴더인지)과 그쪽에 없어 빠진 표시 수. `use_marks` 이고 표시가
    /// 있으면 표시한 항목 전부, 아니면 커서 항목이다. 감춘 항목은 넣지 않는다. (26-12-30)
    pub fn copy_items(&self, from_left: bool, use_marks: bool) -> (Vec<(String, bool)>, usize) {
        let rows: Vec<&crate::ssh::compare::CompareRow> = if use_marks && !self.marked.is_empty() {
            self.result
                .rows
                .iter()
                // 표시한 폴더 안의 것은 폴더와 함께 복사되므로 따로 넣지 않는다.
                .filter(|r| self.marked.contains(&r.rel) && !self.in_marked_folder(&r.rel))
                .filter(|r| self.hidden || !rel_is_hidden(&r.rel))
                .collect()
        } else {
            self.visible_rows()
                .get(self.sel)
                .map(|v| &self.result.rows[v.row])
                .into_iter()
                .collect()
        };
        let total = rows.len();
        let items: Vec<(String, bool)> = rows
            .into_iter()
            .filter(|r| {
                if from_left {
                    r.local.is_some()
                } else {
                    r.remote.is_some()
                }
            })
            .map(|r| {
                let is_dir = r.local.as_ref().is_some_and(|e| e.is_dir)
                    || r.remote.as_ref().is_some_and(|e| e.is_dir);
                (r.rel.clone(), is_dir)
            })
            .collect();
        let left_out = total - items.len();
        (items, left_out)
    }

    /// 그 폴더 아래에 실제로 다른 항목(한쪽만·크기·종류)이 있는지 — 폴더를 밝게 칠할지,
    /// 화살표를 띄울지 판단한다(시각만 다른 Newer 항목은 치지 않는다).
    pub fn folder_has_changes(&self, rel: &str) -> bool {
        let prefix = format!("{rel}/");
        self.result
            .rows
            .iter()
            .any(|r| r.rel.starts_with(&prefix) && r.state.is_different())
    }
}

/// 폴더 비교 화면에 보이는 한 줄 — 폴더를 접고 펼친 결과.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareVisibleRow {
    /// `CompareResult.rows` 의 인덱스.
    pub row: usize,
    /// 트리 깊이(최상위 = 0).
    pub depth: usize,
    /// 자식(폴더 내용)이 있는 폴더인지 — 화살표를 보여 준다.
    pub has_children: bool,
    /// 지금 펼쳐져 있는지.
    pub expanded: bool,
}

/// 상대 경로의 어느 조각이든 `.` 으로 시작하면 숨김 항목이다.
pub fn rel_is_hidden(rel: &str) -> bool {
    rel.split('/').any(|s| s.starts_with('.'))
}

/// 서버와의 폴더 비교를 시작하기 전에 옵션을 묻는 창의 상태. (26-12-31)
#[derive(Clone, Debug)]
pub struct CompareAsk {
    pub local_root: std::path::PathBuf,
    pub remote_root: String,
    pub names: Option<Vec<String>>,
    pub opts: CompareOptions,
    /// 커서가 있는 줄(`items` 의 순서).
    pub sel: usize,
}

impl CompareAsk {
    /// 언어별 빌드 폴더 줄이 시작하는 자리.
    const BUILD_ROW: usize = 4;

    /// 각 줄의 이름과 켜져 있는지 — 언어별 빌드 폴더는 `BUILD_DIRS` 순서대로. (27-01-01)
    pub fn items(&self) -> Vec<(String, bool)> {
        let o = &self.opts;
        let mut items = vec![
            ("Skip log folders: log, logs".to_string(), o.skip_log_dirs),
            ("Skip temp folders: tmp, temp".to_string(), o.skip_temp_dirs),
            ("Skip *.log files".to_string(), o.skip_log_files),
            ("Skip *.txt files".to_string(), o.skip_txt_files),
        ];
        for (build, on) in BUILD_DIRS.iter().zip(o.skip_build) {
            let dirs = build.dirs.join(", ");
            items.push((format!("Skip {} folders: {dirs}", build.lang), on));
        }
        items.push(("Compare file contents".to_string(), o.contents));
        items
    }

    /// 커서 줄이 언어별 빌드 폴더면 그 폴더 이름들. (27-01-01)
    pub fn build_dirs(&self) -> Option<&'static [&'static str]> {
        let i = self.sel.checked_sub(Self::BUILD_ROW)?;
        BUILD_DIRS.get(i).map(|b| b.dirs)
    }

    /// 커서 줄을 켜거나 끈다. (26-12-31)
    pub fn toggle(&mut self) {
        let o = &mut self.opts;
        let flag = match self.sel {
            0 => &mut o.skip_log_dirs,
            1 => &mut o.skip_temp_dirs,
            2 => &mut o.skip_log_files,
            3 => &mut o.skip_txt_files,
            n => match o.skip_build.get_mut(n - Self::BUILD_ROW) {
                Some(build) => build,
                None => &mut o.contents,
            },
        };
        *flag = !*flag;
    }
}

/// 비교 결과에서 업로드를 시작할 때 쓰는 고정 원본·목적지.
#[derive(Clone, Debug)]
pub struct CompareUpload {
    pub local_root: std::path::PathBuf,
    pub remote_root: String,
    /// 골라서 비교한 이름들(None = 폴더 전체) — 새로 고칠 때도 같은 범위로 비교한다.
    pub names: Option<Vec<String>>,
    /// 비교할 때 고른 옵션 — 새로 고침과 폴더 복사도 같은 범위로 한다.
    pub opts: CompareOptions,
}

/// Alt-P — 반대쪽 창에서 짝을 고르는 중인 상태.
#[derive(Clone, Debug)]
pub struct ComparePick {
    /// 고를 항목의 종류(시작한 쪽이 폴더면 true).
    pub want_dir: bool,
    /// 시작한 쪽 항목 이름.
    pub source_name: String,
    /// 시작한 쪽 항목의 절대 경로(로컬이면 로컬 경로, 원격이면 원격 경로).
    pub source_path: String,
    /// 시작한 쪽이 로컬인지(그러면 고르는 쪽은 원격 창).
    pub from_local: bool,
}

impl ComparePick {
    /// 고르는 쪽이 로컬 목록인지.
    pub fn picker_is_local(&self) -> bool {
        !self.from_local
    }
}

/// 백그라운드 폴더 비교가 끝났을 때 만들 비교 창 정보(시작할 때의 입력을 고정해 둔다).
#[derive(Clone, Debug)]
pub struct CompareCtx {
    pub local_root: std::path::PathBuf,
    pub remote_root: String,
    /// 골라서 비교하는 이름들(None = 폴더 전체).
    pub names: Option<Vec<String>>,
    pub opts: CompareOptions,
    /// 로컬 폴더끼리의 비교면 오른쪽 폴더.
    pub right_local: Option<std::path::PathBuf>,
    pub title: String,
    /// 이미 열린 비교 창을 새로 고치는 중이면 끝난 뒤 보여 줄 작업 결과.
    pub refresh: Option<String>,
    /// 비교 창의 `c` 로 내용을 비교하는 중이면 그 파일들.
    pub checked: Option<HashSet<String>>,
}

/// 연결에 쓰는 서버 정보(비밀번호 포함 — 메모리에만 둔다).
#[derive(Clone, Debug)]
pub struct NetConn {
    pub server: ServerDef,
    pub password: String,
}
