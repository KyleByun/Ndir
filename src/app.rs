use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use ratatui::layout::Rect;

use crate::config::{Config, HotkeyKind};
use crate::find::{FindResultsState, FindState};
use crate::fsutil::{self, Entry, SortKey};
use crate::mcd::McdState;
use crate::settings::SettingsState;
use crate::task::{ConflictChoice, TaskHandle, TaskMsg};
use crate::viewer::{MessageState, ViewState, ZipState};

/// 뷰어가 어디에 있는지 — 검색 입력이 돌아갈 곳.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewPane {
    /// 전체 화면 모달 뷰어(네트워크 창이 닫혀 있을 때).
    Modal,
    /// 로컬 목록 창 영역의 뷰어.
    Local,
    /// 서버 창 영역의 뷰어.
    Net,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputKind {
    Command,
    Filter,
    /// 내부 뷰어의 검색어 입력 (Ctrl-F) — 어느 뷰어로 돌아갈지 함께 적는다.
    ViewSearch {
        pane: ViewPane,
    },
    /// zip 으로 묶을 이름 입력 (Ctrl-Z). 화면 가운데에 뜬다.
    ZipName {
        sources: Vec<PathBuf>,
    },
    Rename {
        path: PathBuf,
        mcd: bool,
    },
    Mkdir {
        parent: PathBuf,
        mcd: bool,
    },
    /// Ctrl-T: 빈 파일을 만든다(이름을 입력받는다).
    NewFile {
        parent: PathBuf,
    },
    Hotkey(usize),
}

pub struct InputState {
    pub kind: InputKind,
    pub text: String,
    pub cursor: usize,
    pub hist: Option<usize>,
    pub title: String,
}

impl InputState {
    pub fn new(kind: InputKind, title: impl Into<String>, text: impl Into<String>) -> InputState {
        let text = text.into();
        let cursor = text.chars().count();
        InputState {
            kind,
            text,
            cursor,
            hist: None,
            title: title.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum ConfirmAction {
    Delete {
        paths: Vec<PathBuf>,
        mcd: bool,
        permanent: bool,
    },
    /// Settings > Network 에서 서버 하나를 지운다.
    DeleteServer { name: String },
    /// 처음 보는 호스트키를 사용자가 신뢰했다 — 지문을 저장하고 다시 연결한다.
    TrustHostKey { name: String, fingerprint: String },
    /// 원격 업로드·이동 확인 — Enter(yes)를 누르면 보관된 요청(`pending_net_upload`)을 시작한다.
    NetUpload,
    /// 원격 창에서 고른 항목(서버 경로)을 지운다 — Enter(yes) 로 확인한다.
    RemoteDelete { paths: Vec<String> },
    /// 폴더 비교에서 한 항목(파일/폴더)을 반대쪽으로 복사한다 — Enter(yes) 로 확인한다.
    CompareCopy,
    /// 파일 비교에서 고친 쪽을 저장할지 묻는다 — Enter(yes)/n(no).
    DiffSave { side: DiffSaveSide },
    /// 바깥 화면에서 Esc — Enter 를 누르면 프로그램을 끝낸다.
    Quit,
}

/// 파일 비교에서 저장할지 물을 때 어느 쪽인지.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffSaveSide {
    Left,
    Right,
}

pub struct ConfirmState {
    pub title: String,
    pub message: String,
    pub action: ConfirmAction,
}

/// 폴더를 고르는 창이 무엇을 하려는지.
#[derive(Clone, Debug)]
pub enum ChooseDirMode {
    Copy,
    Move,
    /// zip 풀기: 고른 폴더에 푼다.
    ExtractZip {
        archive: PathBuf,
        selected: Vec<String>,
    },
    /// Alt-P 로컬 폴더 비교: 고른 폴더와 이 폴더를 비교한다.
    CompareFolder {
        source: PathBuf,
    },
    /// Alt-P 로컬 파일 비교: 고른 폴더에서 파일을 골라 이 파일과 비교한다.
    ComparePickFile {
        source: PathBuf,
    },
}

/// 폴더 고르기 창에서 지금 키를 받는 쪽.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirFocus {
    /// 위쪽 폴더 트리(NCD 처럼 접고 펼친다).
    Tree,
    /// 아래쪽 Target 입력줄.
    Input,
}

pub struct ChooseDirState {
    /// 목적지 고르기 창 — 커서 쪽에 붙여 띄운다.
    pub anchored: bool,
    pub mode: ChooseDirMode,
    pub sources: Vec<PathBuf>,
    /// 대상 폴더를 고르는 트리 — NCD 와 같은 모양·조작(화살표로 접기/펼치기).
    pub tree: McdState,
    pub focus: DirFocus,
    pub input: String,
    pub cursor: usize,
    /// Esc 로 돌아갈 화면(압축 내용 보기 등). 목록에서 열었으면 None.
    /// `return_modal` 은 트리 안 작업(F6/F7/F8)에서 이 창으로 되돌아오는 데 쓰이므로
    /// 창 자체의 복귀 대상은 여기에 따로 보관한다.
    pub back: Option<Box<Modal>>,
}

pub struct ConflictState {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub reply: std::sync::mpsc::Sender<ConflictChoice>,
    pub sel: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Copy,
    Move,
    Rename,
    Delete,
    View,
    Mkdir,
    NewFile,
    Sort(SortKey),
    CycleSort,
    ToggleDesc,
    ToggleHidden,
    ToggleAttrs,
    ToggleExes,
    ToggleLower,
    Columns(usize),
    Compress,
    Extract,
    Find,
    FindModified,
    FindHistory,
    Filter,
    Mcd,
    Qcd,
    Drives,
    Root,
    PrevDir,
    Refresh,
    Command,
    Settings,
    NetworkServers,
    Help,
    About,
    Quit,
}

const QCD_LABEL: &str = "QCD (F11 / Ctrl-Q)";

/// Tools > Network servers — Alt-N(맥은 Option 이 Alt 로 안 오는 터미널이 있어 Ctrl-L).
#[cfg(target_os = "macos")]
const NETWORK_LABEL: &str = "Network servers (Ctrl-L)";
#[cfg(not(target_os = "macos"))]
const NETWORK_LABEL: &str = "Network servers (Alt-N)";

/// File > Find history — Alt-F(맥은 Option 이 Alt 로 안 오는 터미널이 있어 Ctrl-H).
#[cfg(target_os = "macos")]
const FIND_HISTORY_LABEL: &str = "Find history (Ctrl-H)";
#[cfg(not(target_os = "macos"))]
const FIND_HISTORY_LABEL: &str = "Find history (Alt-F)";

pub const MENU: [(&str, &[(MenuAction, &str)]); 5] = [
    (
        "File",
        &[
            (MenuAction::Copy, "Copy (Ctrl-C)"),
            (MenuAction::Move, "Move (Ctrl-M)"),
            (MenuAction::Rename, "Rename (Ctrl-R)"),
            (MenuAction::Delete, "Delete (Ctrl-D)"),
            (MenuAction::View, "View (Ctrl-V)"),
            (MenuAction::Compress, "Compress to zip (Ctrl-Z)"),
            (MenuAction::Extract, "Extract archive (Ctrl-E)"),
            (MenuAction::Mkdir, "New directory (Ctrl-N)"),
            (MenuAction::NewFile, "New file (Ctrl-T)"),
            (MenuAction::Find, "Find files (Ctrl-F)"),
            (MenuAction::FindModified, "Find modified files (Alt-M)"),
            (MenuAction::FindHistory, FIND_HISTORY_LABEL),
            (MenuAction::Filter, "Filter (?)"),
            (MenuAction::Command, "Run command (/)"),
        ],
    ),
    (
        "View",
        &[
            (MenuAction::CycleSort, "Cycle sort (Ctrl-S)"),
            (MenuAction::Sort(SortKey::Name), "Sort by name (Shift-N)"),
            (MenuAction::Sort(SortKey::Ext), "Sort by ext (Shift-E)"),
            (MenuAction::Sort(SortKey::Size), "Sort by size (Shift-S)"),
            (MenuAction::Sort(SortKey::Time), "Sort by date (Shift-T)"),
            (MenuAction::Sort(SortKey::None), "No sorting"),
            (MenuAction::ToggleDesc, "Reverse order (Shift--)"),
            (MenuAction::ToggleHidden, "Hidden files (Shift-Z)"),
            (MenuAction::ToggleAttrs, "Hidden+attrs (Shift-A)"),
            (MenuAction::ToggleExes, "Executables only (Shift-G)"),
            (MenuAction::ToggleLower, "Lowercase names (Shift-L)"),
            (MenuAction::Columns(2), "2 columns (Ctrl-Left)"),
            (MenuAction::Columns(3), "3 columns"),
            (MenuAction::Columns(4), "4 columns"),
        ],
    ),
    (
        "Go",
        &[
            (MenuAction::Mcd, "Directory tree (F10 NCD)"),
            (MenuAction::Qcd, QCD_LABEL),
            (MenuAction::Drives, "Drives / volumes (Shift-D)"),
            (MenuAction::Root, "Root (backslash)"),
            (MenuAction::PrevDir, "Previous dir (Ctrl-BS)"),
            (MenuAction::Refresh, "Refresh (Alt-R)"),
        ],
    ),
    (
        "Tools",
        &[
            (MenuAction::NetworkServers, NETWORK_LABEL),
            (MenuAction::Settings, "Settings (Shift-F1)"),
            (MenuAction::Help, "Help (F1)"),
            (MenuAction::About, "About"),
        ],
    ),
    ("Exit", &[(MenuAction::Quit, "Quit (Ctrl-X)")]),
];

pub struct MenuState {
    pub cat: usize,
    pub item: usize,
}

/// 상단 기능키 바가 보여줄 세트. 터미널이 modifier 단독 입력을 알려주면 바뀐다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BarMod {
    #[default]
    Plain,
    Shift,
    Ctrl,
    Alt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyHit {
    Plain(usize),
    Shift(usize),
    Ctrl(usize),
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionHit {
    Copy,
    Move,
    Rename,
    Delete,
    View,
    Compress,
    Hidden,
    Filter,
    Columns,
    Menu,
    Mcd,
    Qcd,
    /// Alt-P Compare — 네트워크 창이 열려 있을 때만 하단 바에 보인다.
    Compare,
}

/// 비교 화면 가운데의 복사 화살표 클릭 영역 — 어느 줄의 어느 방향인지.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyArrowHit {
    /// 그린 줄 위치(폴더 비교는 보이는 줄 순번, 파일 비교는 diff 행 번호).
    pub row: usize,
    /// true = `→`(오른쪽으로 복사), false = `←`(왼쪽으로 복사).
    pub to_right: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Hits {
    pub list: Rect,
    /// 선택한 파일 줄의 화면 y. 팝업을 커서 쪽에 붙일 때 쓴다.
    pub sel_row: Option<u16>,
    pub col_w: u16,
    pub list_height: u16,
    /// 창 영역 뷰어의 본문 높이(마지막으로 그린 값) — 로컬/서버 창 각각.
    pub view_h_local: u16,
    pub view_h_net: u16,
    /// 창 영역 뷰어를 마지막으로 그린 자리 — 휠을 어느 뷰어가 받을지 정한다.
    pub view_local: Rect,
    pub view_net: Rect,
    /// 파일 비교(차이 화면)의 본문 높이(마지막으로 그린 값) — F3/F4 이동에 쓴다.
    pub diff_h: u16,
    /// 네트워크 창 목록의 한 열 행 수(마지막으로 그린 값) — Left/Right·PageUp/Down 이동에 쓴다.
    pub net_rows: u16,
    pub fkeys: Vec<(Rect, KeyHit)>,
    pub actions: Vec<(Rect, ActionHit)>,
    /// 메시지 창에서 클릭할 수 있는 링크 줄의 화면 영역.
    pub message_links: Vec<(Rect, String)>,
    /// 비교 화면(폴더 비교·파일 비교) 가운데의 복사 화살표 클릭 영역.
    pub copy_arrows: Vec<(Rect, CopyArrowHit)>,
}

pub struct QcdState {
    pub sel: usize,
    /// NCD 로 폴더를 고르는 중이면 그때 고른 폴더를 이 칸에 저장한다.
    pub picking: bool,
}

/// 이동 가능한 드라이브/볼륨 목록. Shift-D 로 열고 Enter 로 바로 이동한다.
pub struct DrivesState {
    pub items: Vec<PathBuf>,
    pub sel: usize,
}

/// Alt-P(네트워크 창 닫힘) 파일 비교 — 고른 폴더의 파일에서 비교 대상을 고른다.
pub struct LocalFilePickState {
    /// 비교를 시작한 파일(왼쪽).
    pub source_name: String,
    pub source_path: PathBuf,
    /// 고른 폴더의 파일들(이름, 경로, 크기 — 숨김 파일 포함).
    pub items: Vec<(String, PathBuf, u64)>,
    /// 목록을 보여 주는 폴더(제목에 쓴다).
    pub folder: PathBuf,
    /// 보이는 목록에서의 선택 위치.
    pub sel: usize,
    /// 숨김 파일도 보여 줄지(처음엔 메인 목록의 숨김 표시 설정을 따른다).
    pub show_hidden: bool,
    /// 원본 파일이 목록 왼쪽 절반에 있었는지 — 그렇다면 창을 오른쪽에 띄운다.
    pub on_right: bool,
    /// 마지막으로 그린 목록 높이(PageUp/PageDown 이동에 쓴다).
    pub page: usize,
    /// 마지막 글자 점프(글자, 위치) — 같은 글자를 또 누르면 다음 파일로 넘어간다.
    pub last_jump: Option<(char, usize)>,
}

impl LocalFilePickState {
    /// 지금 보이는 항목(숨김 설정에 따라).
    pub fn visible(&self) -> Vec<&(String, PathBuf, u64)> {
        self.items
            .iter()
            .filter(|(name, _, _)| self.show_hidden || !name.starts_with('.'))
            .collect()
    }

    /// 선택을 보이는 항목 범위 안으로 맞춘다(연속 글자 점프는 끊는다).
    pub fn clamp_sel(&mut self) {
        let n = self.visible().len();
        self.sel = self.sel.min(n.saturating_sub(1));
        self.last_jump = None;
    }

    /// 커서를 그 위치로 옮긴다(연속 글자 점프는 끊는다 — 메인 목록과 같은 규칙).
    pub fn set_sel(&mut self, sel: usize) {
        self.sel = sel;
        self.last_jump = None;
    }

    /// 위/아래 이동(끝에서 반대 끝으로 돈다).
    pub fn move_sel(&mut self, delta: i32) {
        let n = self.visible().len();
        if n == 0 {
            self.sel = 0;
            self.last_jump = None;
            return;
        }
        let next = self.sel as i32 + delta;
        self.sel = next.rem_euclid(n as i32) as usize;
        self.last_jump = None;
    }

    /// 숨김 표시를 뒤집고 선택을 범위 안으로 맞춘다.
    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.clamp_sel();
    }

    /// 그 글자로 시작하는 파일로 커서를 옮긴다 — 같은 글자를 또 누르면 다음 파일로 간다.
    pub fn jump_letter(&mut self, c: char) {
        let lower = c.to_lowercase().next().unwrap_or(c);
        let visible = self.visible();
        let n = visible.len();
        if n == 0 {
            return;
        }
        let start = match self.last_jump {
            Some((prev, idx)) if prev == lower => (idx + 1) % n,
            _ => self.sel,
        };
        let mut found = None;
        for k in 0..n {
            let idx = (start + k) % n;
            if visible[idx].0.to_lowercase().starts_with(lower) {
                found = Some(idx);
                break;
            }
        }
        if let Some(idx) = found {
            self.sel = idx;
            self.last_jump = Some((lower, idx));
        }
    }
}

pub struct HelpState {
    pub top: usize,
}

pub enum Modal {
    None,
    Input(InputState),
    Confirm(ConfirmState),
    ChooseDir(ChooseDirState),
    Conflict(ConflictState),
    View(ViewState),
    Zip(ZipState),
    Mcd(McdState),
    Qcd(QcdState),
    Drives(DrivesState),
    Menu(MenuState),
    Settings(SettingsState),
    Help(HelpState),
    Message(MessageState),
    /// Ctrl-F: 찾기 입력창.
    Find(FindState),
    /// 찾기 결과 목록.
    FindResults(FindResultsState),
    /// Alt-F: 최근 찾기 기록.
    FindHistory(FindHistoryState),
    /// 최근 수정된 파일 찾기 — 기간 고르기.
    ModifiedAsk(crate::modified::ModifiedAsk),
    /// 최근 수정된 파일 찾기 — 결과 목록.
    ModifiedResults(crate::modified::ModifiedState),
    /// Settings > Network 에서 연 서버 편집 팝업.
    ServerEdit(crate::remote_ui::ServerEditState),
    /// Alt-N: 서버 선택.
    ServerPick(crate::remote_ui::ServerPickState),
    /// 비밀번호 인증 입력.
    ServerAuth(crate::remote_ui::ServerAuthState),
    /// 서버와 폴더를 비교하기 전에 무엇을 빼고 어떻게 비교할지 묻는 창.
    CompareAsk(crate::remote_ui::CompareAsk),
    /// 로컬 폴더끼리 비교하는 동안의 진행 창(Esc 취소).
    Comparing,
    /// 로컬/원격 compare 결과(서버 비교면 c 내용 비교, a 업로드).
    Compare(crate::remote_ui::CompareState),
    /// 서버 창 Shift-D — 서버 드라이브/볼륨 목록.
    RemoteDrives(crate::remote_ui::RemoteDrivesState),
    /// 서버 창 Shift-F — 서버 폴더 트리 고르기.
    RemoteTreePick(crate::remote_ui::RemoteTreePickState),
    /// Alt-P 파일 비교 — 좌우 분할 차이 화면(Beyond Compare 모양).
    FileDiff(crate::diff::DiffState),
    /// Alt-P (네트워크 창 닫힘) 파일 비교 — 비교할 다른 파일 고르기.
    LocalFilePick(LocalFilePickState),
}

/// 찾기 기록 목록 상태.
pub struct FindHistoryState {
    pub entries: Vec<crate::config::FindHistoryEntry>,
    pub sel: usize,
}

/// 지금 시각을 유닉스 초로 돌려준다(기록용).
fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct RunRequest {
    pub cmd: String,
    pub capture: bool,
}

/// 백그라운드 폴더 크기 측정 작업.
/// 마퀴 스크롤: 한 칸 이동에 걸리는 시간(0.3초).
pub const MARQUEE_STEP_MS: u128 = 300;
/// 마퀴 스크롤: 양 끝에서 멈춰 있는 시간(칸 수 × 0.3초 = 약 1.5초).
pub const MARQUEE_HOLD: usize = 5;

pub struct MeasureJob {
    pub root: PathBuf,
    pub rx: Receiver<crate::size_index::MeasureMsg>,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// 다 잰 폴더 수.
    pub done: usize,
    /// 지금까지 찾은 폴더 수(다 잰 것 포함).
    pub found: usize,
    /// 다 잰 최상위 하위 폴더 수.
    pub units_done: usize,
    /// 최상위 하위 폴더 수(4 미만이면 진행률 대신 움직이는 바를 쓴다).
    pub units_total: usize,
    /// 시작 시각(경과 시간 표시).
    pub started: std::time::Instant,
}

impl MeasureJob {
    /// 진행률 0~100. 최상위 하위 폴더가 4개 미만이면 알 수 없어 None.
    pub fn percent(&self) -> Option<u16> {
        if self.units_total < 4 {
            return None;
        }
        Some(((self.units_done * 100) / self.units_total).min(100) as u16)
    }
}

pub struct App {
    pub cfg: Config,
    pub cwd: PathBuf,
    pub all: Vec<Entry>,
    pub view: Vec<usize>,
    pub sel: usize,
    pub marked: HashSet<PathBuf>,
    pub filter: Option<String>,
    pub status: String,
    pub modal: Modal,
    pub return_modal: Option<Box<Modal>>,
    pub task: Option<TaskHandle>,
    pub task_info: Vec<String>,
    pub prev_dirs: Vec<PathBuf>,
    pub last_jump: Option<(char, usize)>,
    pub cmd_history: Vec<String>,
    pub should_quit: bool,
    pub run_request: Option<RunRequest>,
    pub info_rx: Option<Receiver<String>>,
    /// 서버 연결 테스트(백그라운드). 진행 중이면 Some.
    pub probe: Option<crate::remote_ui::ProbeJob>,
    /// 원격 세션(네트워크 창). 열려 있으면 Some.
    pub remote: Option<crate::ssh::session::RemoteSession>,
    /// 비교 작업(백그라운드). 진행 중이면 Some.
    pub compare_job: Option<crate::ssh::transfer::CompareJob>,
    /// 네트워크 창(Alt-N, 오른쪽 또는 하단 패널). 열려 있으면 Some.
    pub net: Option<crate::remote_ui::RemotePaneState>,
    /// 키 입력이 네트워크 창으로 가는지(아니면 로컬 목록).
    pub net_focus: bool,
    /// 네트워크 연결 정보(서버·비밀번호). 연결이 끊겨도 다시 연결할 수 있게 남긴다.
    pub net_conn: Option<crate::remote_ui::NetConn>,
    /// Alt-P 로 반대쪽에서 비교 짝을 고르는 중이면 Some.
    pub compare_pick: Option<crate::remote_ui::ComparePick>,
    /// 네트워크 창 흐름의 전송이 끝나면 원격 목록을 다시 읽어야 하는지(작업 시작 때 세운다).
    pub net_refresh: bool,
    /// 로컬 창 영역의 내장 뷰어(네트워크 창이 열려 있을 때만 쓴다 — 닫혀 있으면 모달 뷰어).
    pub local_view: Option<ViewState>,
    /// 서버 창 hotkey 로 원격 파일을 편집하려고 읽어 오는 중이면 그 정보.
    pub pending_edit: Option<crate::remote_flow::PendingEdit>,
    /// 원격 목록 요청 번호 — 네트워크 창과 Shift-F 트리가 함께 쓴다(응답이 섞이지 않게).
    pub remote_req_id: u64,
    /// 업로드·이동 확인창에서 Enter 를 누르면 시작할 요청.
    pub pending_net_upload: Option<crate::remote_flow::PendingNetUpload>,
    /// Alt-P 파일 비교로 원격 파일 내용을 읽어 오는 중이면 그 정보.
    pub pending_diff: Option<crate::remote_flow::PendingDiff>,
    /// 폴더 비교에서 연 파일 비교(또는 메시지)를 닫으면 돌아갈 비교 화면.
    pub compare_back: Option<Box<crate::remote_ui::CompareState>>,
    /// 최근 수정된 파일 목록에서 연 뷰어를 닫으면 돌아갈 그 목록.
    pub modified_back: Option<Box<crate::modified::ModifiedState>>,
    /// 폴더 비교에서 Enter 로 연 원격 파일의 차이를 읽어 오는 동안 보관하는 정보.
    pub pending_compare_diff: Option<crate::remote_flow::PendingCompareDiff>,
    /// 폴더 비교 화면에서 확인을 기다리는 항목 복사 요청(→/←).
    pub compare_copy: Option<crate::remote_flow::CompareCopy>,
    /// 파일 비교에서 Esc 로 닫으며 저장할지 순서대로 묻는 중이면 그 상태.
    pub pending_diff_save: Option<crate::remote_flow::DiffSaveFlow>,
    /// 덮어쓰기를 묻는 동안 뒤에 두는 폴더 비교 창 — 답하면 그대로 돌아온다.
    pub conflict_back: Option<Box<crate::remote_ui::CompareState>>,
    /// 편집한 원격 파일의 되올리기 작업이 끝나면 임시 파일을 정리하기 위해 보관한다.
    pub edit_upload: Option<crate::remote_flow::EditAfter>,
    /// 명령 실행이 끝나면 되올리기를 기다리는 편집 정보.
    pub edit_after: Option<crate::remote_flow::EditAfter>,
    /// 테스트용 — 같은 장비(localhost)로의 접속 거부를 건너뛴다(테스트 sshd 가 127.0.0.1 에
    /// 뜨므로 기본 true, 거부 흐름을 검증할 때만 false 로 둔다). 배포 빌드에는 없다.
    #[cfg(test)]
    pub allow_local_connect: bool,
    /// 진행 중인 폴더 비교의 입력(끝나면 비교 창을 만들 때 쓴다).
    pub compare_ctx: Option<crate::remote_ui::CompareCtx>,
    /// 마지막으로 그린 화면 크기(폭, 높이). 아직 그리기 전이면 (0, 0).
    pub screen: (u16, u16),
    /// NCD 폴더 크기 측정 작업(백그라운드). 진행 중이면 Some.
    pub measure: Option<MeasureJob>,
    pub bar_mod: BarMod,
    /// modifier 조합 키를 눌렀을 때 그 세트를 유지할 시각(터미널이 단독 modifier 를
    /// 보내지 않는 경우의 대체 표시).
    /// 현재까지 단독 modifier 이벤트를 한 번이라도 받았는지.
    pub saw_modifier_event: bool,
    /// 터미널이 키티 키보드 프로토콜을 지원한다고 응답했는지.
    pub keyboard_enhanced: bool,
    pub hits: Hits,
    pub free: Option<u64>,
    pub total: Option<u64>,
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    pub last_click: Option<(std::time::Instant, u16, u16)>,
    /// Tab 으로 왔다갔다 하는 상대 폴더. 없으면 Tab 이 폴더 선택(NCD)을 연다.
    pub alt_dir: Option<PathBuf>,
    /// 목록 시간 칸에 쓸 chrono 형식(설정의 `date_format` 을 시작할 때 풀어 둔다).
    pub date_fmt: String,
    /// 입력 칸 커서 블록을 켤 차례인지(깜빡임).
    pub cursor_blink: bool,
    /// 선택한 줄의 파일명이 칸보다 길어 마퀴 스크롤 중인지(그리는 중에 갱신).
    pub marquee_on: bool,
    /// 마퀴 스크롤 기준 시각 — 선택이 바뀌면 처음부터 다시 시작한다.
    pub marquee_start: std::time::Instant,
    /// 마지막으로 그린 선택 위치(바뀌면 마퀴를 처음부터).
    pub marquee_sel: Option<usize>,
    /// 트리(NCD·폴더 고르기) 안에서 시작한 작업 — 끝나면 같은 트리로 돌아간다.
    pub tree_after_task: bool,
}

/// 상위 폴더로 돌아온 직후 — 방금 나온 폴더(하위 폴더) 이름에 커서를 둔다.
fn select_leaving_child(app: &mut App, left: &std::path::Path) {
    let Some(name) = left.file_name() else {
        return;
    };
    if left.parent() != Some(app.cwd.as_path()) {
        return;
    }
    app.select_name(&name.to_string_lossy());
}

impl App {
    pub fn new(cfg: Config, start: Option<PathBuf>) -> App {
        let cwd = start
            .or_else(|| cfg.last_dir.clone())
            .or_else(|| std::env::current_dir().ok())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let cmd_history = cfg.cmd_history.clone();
        // cfg 를 옮기기 전에 설정에서 뽑아 둔다.
        let tab_dir = cfg.tab_dir.clone();
        let date_fmt = crate::fsutil::resolve_date_format(&cfg.date_format);
        let mut app = App {
            cfg,
            cwd,
            all: Vec::new(),
            view: Vec::new(),
            sel: 0,
            marked: HashSet::new(),
            filter: None,
            status: String::new(),
            modal: Modal::None,
            return_modal: None,
            task: None,
            task_info: Vec::new(),
            prev_dirs: Vec::new(),
            last_jump: None,
            cmd_history,
            should_quit: false,
            run_request: None,
            info_rx: None,
            probe: None,
            remote: None,
            compare_job: None,
            net: None,
            net_focus: false,
            net_conn: None,
            compare_pick: None,
            net_refresh: false,
            local_view: None,
            pending_edit: None,
            remote_req_id: 0,
            pending_net_upload: None,
            pending_diff: None,
            compare_back: None,
            modified_back: None,
            pending_compare_diff: None,
            compare_copy: None,
            pending_diff_save: None,
            conflict_back: None,
            edit_upload: None,
            edit_after: None,
            #[cfg(test)]
            allow_local_connect: true,
            compare_ctx: None,
            screen: (0, 0),
            measure: None,
            bar_mod: BarMod::Plain,
            saw_modifier_event: false,
            keyboard_enhanced: false,
            hits: Hits::default(),
            free: None,
            total: None,
            files: 0,
            dirs: 0,
            bytes: 0,
            last_click: None,
            alt_dir: tab_dir,
            date_fmt,
            cursor_blink: true,
            marquee_on: false,
            marquee_start: std::time::Instant::now(),
            marquee_sel: None,
            tree_after_task: false,
        };
        app.refresh();
        app
    }

    pub fn refresh(&mut self) {
        self.sync_net_view();
        match fsutil::scan_dir(&self.cwd, self.cfg.show_hidden) {
            Ok(mut list) => {
                fsutil::sort_entries(
                    &mut list,
                    self.cfg.sort,
                    self.cfg.dirs_first,
                    self.cfg.descending,
                );
                self.all = list;
                self.rebuild_view();
                self.marked.retain(|p| p.exists());
            }
            Err(e) => {
                self.status = format!("{}: {e}", self.cwd.display());
                self.all.clear();
                self.view.clear();
                self.sel = 0;
                self.recompute_stats();
            }
        }
    }

    pub fn rebuild_view(&mut self) {
        let filter = self.filter.clone();
        let exes_only = self.cfg.exes_only;
        self.view = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                if e.is_parent {
                    return true;
                }
                if exes_only && !(e.is_dir || e.is_exec) {
                    return false;
                }
                match filter.as_deref() {
                    Some(f) if !f.is_empty() => fsutil::matches_filter(&e.lower, f),
                    _ => true,
                }
            })
            .map(|(i, _)| i)
            .collect();
        if self.sel >= self.view.len() {
            self.sel = self.view.len().saturating_sub(1);
        }
        self.recompute_stats();
    }

    fn recompute_stats(&mut self) {
        let mut files = 0;
        let mut dirs = 0;
        let mut bytes = 0u64;
        for idx in &self.view {
            let e = &self.all[*idx];
            if e.is_parent {
                continue;
            }
            if e.is_dir {
                dirs += 1;
            } else {
                files += 1;
                bytes += e.size;
            }
        }
        self.files = files;
        self.dirs = dirs;
        self.bytes = bytes;
        self.free = fsutil::free_space(&self.cwd);
        self.total = fsutil::total_space(&self.cwd);
    }

    pub fn current_entry(&self) -> Option<&Entry> {
        let idx = *self.view.get(self.sel)?;
        self.all.get(idx)
    }

    pub fn current_path(&self) -> Option<PathBuf> {
        self.current_entry().map(|e| e.path.clone())
    }

    pub fn rows(&self) -> usize {
        (self.hits.list_height as usize).max(1)
    }

    pub fn cols(&self) -> usize {
        self.cfg.columns.clamp(2, 4)
    }

    pub fn capacity(&self) -> usize {
        self.rows() * self.cols()
    }

    /// 지금 커서가 목록의 왼쪽 절반(앞쪽 열)에 있는지 — 고르기 창을 반대쪽에 띄우는 데 쓴다.
    ///
    /// 열 가운데가 화면 중앙보다 왼쪽이면 왼쪽 절반이다(2열이면 첫 열, 3열이면 첫 열만).
    pub fn cursor_in_left_half(&self) -> bool {
        let cols = self.cols().max(1);
        let rows = self.rows().max(1);
        let cap = rows * cols;
        let col = (self.sel % cap) / rows;
        col * 2 + 1 < cols
    }

    pub fn move_sel(&mut self, delta: i32) {
        if self.view.is_empty() {
            return;
        }
        let next = self.sel as i32 + delta;
        self.sel = next.clamp(0, self.view.len() as i32 - 1) as usize;
        self.last_jump = None;
        self.reset_marquee();
    }

    /// 마퀴 스크롤을 처음(맨 앞)부터 다시 시작한다 — 선택이 바뀔 때 부른다.
    pub fn reset_marquee(&mut self) {
        self.marquee_start = std::time::Instant::now();
    }

    /// 선택한 줄 이름의 마퀴 오프셋(표시 폭 기준). 넘치지 않으면 0.
    ///
    /// `0.3초에 한 칸` 씩 오른쪽 끝(확장자까지)으로 갔다가 다시 왼쪽으로 돌아온다.
    /// 양 끝에서는 잠깐(`MARQUEE_HOLD` 칸 분량) 멈춰 읽을 시간을 준다.
    pub fn marquee_offset(&self, name_w: usize, text_w: usize) -> usize {
        if name_w == 0 || text_w <= name_w {
            return 0;
        }
        let max = text_w - name_w;
        let steps = (self.marquee_start.elapsed().as_millis() / MARQUEE_STEP_MS) as usize;
        let cycle = MARQUEE_HOLD + max + MARQUEE_HOLD + max;
        let t = steps % cycle.max(1);
        if t < MARQUEE_HOLD {
            0
        } else if t < MARQUEE_HOLD + max {
            t - MARQUEE_HOLD
        } else if t < MARQUEE_HOLD * 2 + max {
            max
        } else {
            max - (t - (MARQUEE_HOLD * 2 + max))
        }
    }

    pub fn move_column(&mut self, delta: i32) {
        if self.view.is_empty() {
            return;
        }
        let step = self.rows() as i32 * delta;
        let next = self.sel as i32 + step;
        self.sel = next.clamp(0, self.view.len() as i32 - 1) as usize;
    }

    pub fn page_move(&mut self, delta: i32) {
        let step = self.capacity().max(1) as i32 * delta;
        self.move_sel(step);
    }

    pub fn select_first(&mut self) {
        self.sel = 0;
    }

    /// 목록에서 이름이 같은 항목을 골라 화면에 보이게 한다.
    pub fn select_name(&mut self, name: &str) {
        if let Some(pos) = self.view.iter().position(|i| self.all[*i].name == name) {
            self.sel = pos;
        }
    }

    pub fn select_last(&mut self) {
        self.sel = self.view.len().saturating_sub(1);
    }

    /// 로컬 목록의 정렬·숨김 표시 설정을 서버 창에도 똑같이 적용한다. (26-12-30)
    pub fn sync_net_view(&mut self) {
        let cfg = &self.cfg;
        if let Some(pane) = self.net.as_mut() {
            pane.set_view(cfg.sort, cfg.descending, cfg.dirs_first, cfg.show_hidden);
        }
    }

    pub fn jump_letter(&mut self, ch: char) {
        if self.view.is_empty() {
            return;
        }
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        let (start, same) = match self.last_jump {
            Some((c, idx)) if c == lower => ((idx + 1) % self.view.len(), true),
            _ => (self.sel, false),
        };
        let n = self.view.len();
        let mut found = None;
        for k in 0..n {
            let idx = (start + k) % n;
            let e = &self.all[self.view[idx]];
            if !e.is_parent && e.lower.starts_with(lower) {
                found = Some(idx);
                break;
            }
        }
        if let Some(idx) = found {
            self.sel = idx;
            self.last_jump = Some((lower, idx));
        } else if !same {
            self.status = format!("No file starts with '{ch}'");
        }
    }

    pub fn chdir(&mut self, path: PathBuf) {
        if path == self.cwd {
            return;
        }
        if !path.is_dir() {
            self.status = format!("Not a directory: {}", path.display());
            return;
        }
        if std::fs::read_dir(&path).is_err() {
            self.status = format!("Permission denied: {}", path.display());
            return;
        }
        let from = self.cwd.clone();
        self.prev_dirs.push(from.clone());
        if self.prev_dirs.len() > 40 {
            self.prev_dirs.remove(0);
        }
        self.cwd = path;
        self.filter = None;
        self.sel = 0;
        self.last_jump = None;
        self.marked.clear();
        self.save_last_dir();
        self.refresh();
        // 상위 폴더로 나오면 방금 있던 폴더(하위 폴더)에 커서를 둔다 — 맨 위로 튀지 않게.
        select_leaving_child(self, &from);
    }

    pub fn go_parent(&mut self) {
        if let Some(p) = self.cwd.parent() {
            let p = p.to_path_buf();
            self.chdir(p);
        }
    }

    pub fn go_root(&mut self) {
        let root = if cfg!(windows) {
            self.cwd
                .ancestors()
                .last()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("C:\\"))
        } else {
            PathBuf::from("/")
        };
        self.chdir(root);
    }

    pub fn go_prev(&mut self) {
        if let Some(p) = self.prev_dirs.pop() {
            let cur = self.cwd.clone();
            self.cwd = p;
            self.prev_dirs.push(cur.clone());
            self.sel = 0;
            self.filter = None;
            self.refresh();
            // 바로 전에 있던 폴더가 지금 폴더의 하위 폴더면 그 폴더에 커서를 둔다.
            select_leaving_child(self, &cur);
        }
    }

    pub fn toggle_mark(&mut self) {
        let Some(cur) = self.current_entry() else {
            return;
        };
        if cur.is_parent {
            return;
        }
        let path = cur.path.clone();
        if !self.marked.insert(path.clone()) {
            self.marked.remove(&path);
        }
        self.move_sel(1);
    }

    pub fn toggle_all_marks(&mut self) {
        let all_marked = self
            .view
            .iter()
            .filter(|i| !self.all[**i].is_parent)
            .all(|i| self.marked.contains(&self.all[*i].path));
        let paths: Vec<PathBuf> = self
            .view
            .iter()
            .filter(|i| !self.all[**i].is_parent)
            .map(|i| self.all[*i].path.clone())
            .collect();
        if all_marked {
            self.marked.clear();
        } else {
            for p in paths {
                self.marked.insert(p);
            }
        }
    }

    pub fn sources(&self) -> Vec<PathBuf> {
        if !self.marked.is_empty() {
            let mut v: Vec<PathBuf> = self.marked.iter().cloned().collect();
            v.sort();
            return v;
        }
        match self.current_entry() {
            Some(e) if !e.is_parent => vec![e.path.clone()],
            _ => Vec::new(),
        }
    }

    pub fn set_sort(&mut self, key: SortKey) {
        self.cfg.sort = key;
        self.save_view_prefs();
        self.refresh();
    }

    pub fn set_columns(&mut self, n: usize) {
        self.cfg.columns = n.clamp(2, 4);
        self.save_view_prefs();
        self.clamp_selection_to_page();
    }

    fn clamp_selection_to_page(&mut self) {
        if self.sel >= self.view.len() {
            self.sel = self.view.len().saturating_sub(1);
        }
    }

    pub fn open_settings(&mut self) {
        self.return_modal = None;
        // 설정 창을 열 때 디스크의 최신 설정을 다시 읽는다(다른 인스턴스의 변경 반영).
        self.reload_cfg();
        self.alt_dir = self.cfg.tab_dir.clone();
        self.refresh();
        self.modal = Modal::Settings(SettingsState::new());
    }

    pub fn close_settings(&mut self) {
        self.modal = Modal::None;
        self.refresh();
    }

    /// 설정 창을 열고 지정한 탭의 내용에 포커스를 준다(서버 등록은 Settings > Network 탭).
    /// 지금은 테스트에서만 쓴다 — 메뉴의 Network servers 는 네트워크 창을 연다.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn open_settings_tab(&mut self, tab: crate::settings::SettingsTab) {
        self.open_settings();
        if let Modal::Settings(st) = &mut self.modal {
            st.tab = tab.index();
            st.pane = crate::settings::SettingsPane::Content;
            st.row = 0;
        }
    }

    /// 서버 편집 팝업을 연다(뒤의 창은 `return_modal` 에 보관한다).
    pub fn open_server_edit(&mut self, def: crate::servers::ServerDef, is_new: bool) {
        // 뒤로 돌아갈 창이 실제로 열려 있을 때만 보관한다 — `Modal::None`(파일 목록)을
        // 보관하면 저장 후 설정 화면이 아니라 목록으로 나가 버린다.
        if !matches!(self.modal, Modal::ServerEdit(_) | Modal::None) {
            let back = std::mem::replace(&mut self.modal, Modal::None);
            self.return_modal = Some(Box::new(back));
        }
        // 저장된 비밀번호가 있으면 미리 채운다(볼트에서만 읽는다).
        let password = crate::secret::load_password(&def.name).unwrap_or_default();
        let st = crate::remote_ui::ServerEditState::new(def, password, is_new);
        self.modal = Modal::ServerEdit(st);
    }

    /// 서버 연결 테스트를 백그라운드 스레드에서 시작한다.
    ///
    /// 처음 보는 호스트키면 인증 전에 멈추고 `trust_needed` 로 돌아온다(사용자 확인 필요).
    pub fn start_probe(&mut self, def: crate::servers::ServerDef, password: String) {
        let (tx, rx) = std::sync::mpsc::channel();
        let cred = crate::ssh::connect::Credentials {
            password: if password.is_empty() {
                None
            } else {
                Some(crate::ssh::connect::Secret::new(password))
            },
            passphrase: None,
        };
        std::thread::spawn(move || {
            let outcome = crate::ssh::probe::probe_server(
                &def,
                &cred,
                crate::ssh::connect::DEFAULT_TIMEOUT_MS,
            );
            let _ = tx.send(outcome);
        });
        self.probe = Some(crate::remote_ui::ProbeJob { rx });
    }

    /// 연결 테스트 결과를 확인한다(있으면 반영하고 true).
    pub fn poll_probe(&mut self) -> bool {
        let Some(job) = self.probe.as_ref() else {
            return false;
        };
        match job.rx.try_recv() {
            Ok(out) => {
                self.probe = None;
                self.finish_probe(out);
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.probe = None;
                true
            }
        }
    }

    /// 테스트 결과를 지금 열린 창(편집 팝업 또는 설정)에 반영한다.
    fn finish_probe(&mut self, out: crate::remote_ui::ProbeOutcome) {
        let modal = std::mem::replace(&mut self.modal, Modal::None);
        match modal {
            Modal::ServerEdit(mut st) => {
                st.testing = false;
                st.status = out.message.clone();
                // 처음 보는 호스트키 — 인증은 하지 않았으니 사용자에게 지문을 보여 주고
                // y(신뢰)/n(취소)을 받는다.
                if out.trust_needed {
                    // 전용 확인 화면이 지문 전체를 보여 준다(상태 줄에는 짧게만).
                    st.pending_trust = out.fingerprint.clone();
                    st.status = "Unknown host key — confirm to trust".to_string();
                    self.modal = Modal::ServerEdit(st);
                    return;
                }
                if out.ok {
                    if let Some(fp) = out.fingerprint.clone() {
                        if st.def.host_key.is_none() {
                            st.def.host_key = Some(fp);
                        }
                    }
                    if st.pending_save {
                        st.pending_save = false;
                        self.save_server_from_edit(st);
                        return;
                    }
                } else {
                    st.pending_save = false;
                }
                self.modal = Modal::ServerEdit(st);
            }
            Modal::Settings(mut st) => {
                let msg = if out.trust_needed {
                    "Unknown host key — edit the server to trust it".to_string()
                } else {
                    out.message
                };
                st.set_status(msg);
                self.modal = Modal::Settings(st);
            }
            other => self.modal = other,
        }
    }

    /// 편집 팝업의 내용을 servers.json 에 저장하고 뒤의 창으로 돌아간다.
    fn save_server_from_edit(&mut self, mut st: crate::remote_ui::ServerEditState) {
        let mut list = crate::servers::load();
        if st.is_new {
            if !st.def.name.trim().is_empty() && list.iter().any(|s| s.name == st.def.name) {
                st.status = format!("A server named '{}' already exists", st.def.name);
                self.modal = Modal::ServerEdit(st);
                return;
            }
            if st.def.name.trim().is_empty() {
                st.def.name = st.def.address();
            }
            list.push(st.def.clone());
        } else {
            match list.iter_mut().find(|s| s.name == st.original_name) {
                Some(slot) => *slot = st.def.clone(),
                None => list.push(st.def.clone()),
            }
        }
        if let Err(e) = crate::servers::save(&list) {
            st.status = format!("Save failed: {e}");
            self.modal = Modal::ServerEdit(st);
            return;
        }
        // 비밀번호: 사용자가 저장을 켰으면 볼트에 넣고, 아니면 지운다.
        let store = st.def.auth == crate::servers::AuthKind::Password
            && st.def.save_password
            && !st.password.is_empty();
        let _ = if store {
            crate::secret::save_password(&st.def.name, &st.password)
        } else {
            crate::secret::remove_password(&st.def.name)
        };
        if !st.is_new && st.original_name != st.def.name {
            let _ = crate::secret::remove_password(&st.original_name);
        }
        let saved = st.def.display_name();
        if let Some(back) = self.return_modal.take() {
            let mut back = *back;
            if let Modal::Settings(settings) = &mut back {
                settings.reload_servers();
                settings.set_status(format!("Saved: {saved}"));
            }
            if let Modal::ServerPick(pick) = &mut back {
                pick.reload();
                pick.status = format!("Saved: {saved}");
            }
            self.modal = back;
        } else {
            self.modal = Modal::None;
            self.status = format!("Saved: {saved}");
        }
    }

    /// `~/.ssh/config` 의 Host 별칭 중 아직 없는 것을 서버 목록에 추가한다. 추가한 수를 돌려준다.
    pub fn import_ssh_config(&mut self, st: &mut crate::settings::SettingsState) -> usize {
        let entries = crate::ssh::ssh_config::load_entries();
        let mut list = crate::servers::load();
        let mut added = 0;
        for entry in entries {
            if list
                .iter()
                .any(|s| s.name == entry.pattern || s.host == entry.host())
            {
                continue;
            }
            let mut def = crate::servers::ServerDef::blank();
            def.name = entry.pattern.clone();
            def.host = entry.host().to_string();
            def.user = entry.user.clone().unwrap_or_default();
            if let Some(port) = entry.port {
                def.port = port;
            }
            def.key_file = entry.key_file();
            def.auth = if def.key_file.is_some() {
                crate::servers::AuthKind::Key
            } else {
                crate::servers::AuthKind::Agent
            };
            list.push(def);
            added += 1;
        }
        if added > 0 {
            let _ = crate::servers::save(&list);
            st.reload_servers();
        }
        added
    }

    /// 폴더 트리를 만든다 — NCD·폴더 고르기·QCD 칸이 모두 이걸 써서 설정이 어긋나지 않는다.
    pub fn mcd_state(&self, start: &Path) -> McdState {
        // 폴더 트리의 숨김 표시는 파일 목록과 별개로 기억한다(`.` 를 각자 적용).
        McdState::new(start, self.cfg.ncd_show_hidden)
    }

    pub fn open_mcd(&mut self) {
        let st = self.mcd_state(&self.cwd.clone());
        self.modal = Modal::Mcd(st);
    }

    /// 폴더 선택 모드로 NCD 를 연다(Shift-F). 고른 폴더로 이동한다.
    pub fn open_mcd_pick(&mut self) {
        let mut st = self.mcd_state(&self.cwd.clone());
        st.pick = true;
        self.modal = Modal::Mcd(st);
    }

    /// 폴더 선택 모드에서 폴더를 골랐을 때: 이동하고 이전 위치를 기억한다.
    pub fn chdir_to_pick(&mut self, path: PathBuf) {
        let old = self.cwd.clone();
        self.chdir(path);
        if self.cwd != old {
            self.set_alt_dir(Some(old));
            self.status = format!("Folder: {}", fsutil::short_path(&self.cwd));
        }
    }

    /// Tab 짝 폴더를 바꾸고 그 시점에 바로 저장한다 — 다음 실행에서도 그대로 쓴다.
    pub fn set_alt_dir(&mut self, dir: Option<PathBuf>) {
        self.alt_dir = dir.clone();
        self.cfg.tab_dir = dir;
        self.save_tab_dir();
    }

    /// Tab: 짝이 되는 폴더가 있으면 서로 맞바꾸고, 없으면 NCD 로 폴더를 고르게 한다.
    pub fn toggle_dir(&mut self) {
        // Tab 을 누를 때 디스크의 최신 짝 폴더를 다시 읽는다(다른 인스턴스 변경 반영).
        if let Some(disk) = Config::load_tab_dir() {
            self.cfg.tab_dir = Some(disk.clone());
            self.alt_dir = Some(disk);
        }
        let Some(alt) = self.alt_dir.take() else {
            self.status = "Pick a folder to toggle with".to_string();
            self.open_mcd_pick();
            return;
        };
        if !alt.is_dir() {
            self.status = format!("Folder no longer exists: {}", fsutil::short_path(&alt));
            self.open_mcd_pick();
            return;
        }
        let old = self.cwd.clone();
        self.chdir(alt);
        self.set_alt_dir(Some(old));
        self.status = format!("Folder: {}", fsutil::short_path(&self.cwd));
    }

    pub fn open_qcd(&mut self) {
        // QCD 창을 열 때 디스크의 최신 슬롯을 다시 읽는다.
        self.cfg.qcd = Config::load_qcd();
        self.modal = Modal::Qcd(QcdState {
            sel: 0,
            picking: false,
        });
    }

    pub fn open_drives(&mut self) {
        let items = fsutil::drives();
        if items.is_empty() {
            self.status = "No drives found".to_string();
            return;
        }
        self.modal = Modal::Drives(DrivesState { items, sel: 0 });
    }

    pub fn open_menu(&mut self) {
        self.modal = Modal::Menu(MenuState { cat: 0, item: 0 });
    }

    pub fn open_help(&mut self) {
        self.modal = Modal::Help(HelpState { top: 0 });
    }

    /// Ctrl-F: 이 폴더 아래에서 파일을 찾는 입력창을 연다.
    pub fn open_find(&mut self) {
        let mut st = FindState {
            pattern: String::new(),
            text: String::new(),
            content: false,
            focus: crate::find::FindField::Pattern,
            cursor: 0,
        };
        st.focus_field(crate::find::FindField::Pattern);
        self.modal = Modal::Find(st);
    }

    /// 찾기 입력창의 값으로 검색을 시작하고 결과 목록을 연다.
    /// 시작할 때 조건을 설정에 기록해 Alt-F 로 다시 꺼내 볼 수 있게 한다.
    pub fn start_find(&mut self, st: &FindState) {
        let pattern = st.pattern.trim().to_string();
        if pattern.is_empty() && !(st.content && !st.text.trim().is_empty()) {
            self.status =
                "Type a name pattern (for example *.log) or a text to look for".to_string();
            return;
        }
        self.start_find_with(pattern, st.text.clone(), st.content, self.cwd.clone());
    }

    /// 조건을 지정해 찾기를 시작한다(기록에서 다시 열 때도 같은 길을 쓴다).
    pub fn start_find_with(&mut self, pattern: String, text: String, content: bool, root: PathBuf) {
        let text = if content { text } else { String::new() };
        self.cfg.push_find(crate::config::FindHistoryEntry {
            pattern: pattern.clone(),
            text: text.clone(),
            root: root.clone(),
            at: now_epoch(),
            hits: 0,
        });
        self.save_find_history();
        self.modal = Modal::FindResults(FindResultsState::start(root, pattern, text, content));
    }

    /// 결과 목록이 다 채워졌을 때 기록의 결과 수를 갱신한다.
    pub fn sync_find_hits(&mut self, st: &FindResultsState) {
        let hits = st.hits.len();
        let mut changed = false;
        if let Some(entry) = self
            .cfg
            .find_history
            .iter_mut()
            .find(|e| e.root == st.root && e.pattern == st.pattern && e.text == st.text)
        {
            if entry.hits != hits {
                entry.hits = hits;
                changed = true;
            }
        }
        if changed {
            self.save_find_history();
        }
    }

    /// NCD 에서 F9 — 선택 폴더 트리 크기를 백그라운드에서 잰다(화면이 멈추지 않는다).
    pub fn start_measure(&mut self, root: PathBuf) {
        if self.measure.is_some() {
            self.status = "Measuring is already running".to_string();
            return;
        }
        let (rx, cancel) = crate::size_index::spawn_measure(root.clone());
        self.measure = Some(MeasureJob {
            root,
            rx,
            cancel,
            done: 0,
            found: 1,
            units_done: 0,
            units_total: 0,
            started: std::time::Instant::now(),
        });
    }

    /// 측정을 그만둔다.
    pub fn cancel_measure(&mut self) {
        if let Some(job) = self.measure.take() {
            job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// 측정 진행/완료를 반영한다. 화면을 다시 그려야 하면 true.
    pub fn poll_measure(&mut self) -> bool {
        use crate::size_index::MeasureMsg;
        // 종료 확인창이 떠 있으면 결과 창이 그 확인창을 덮지 않게 미룬다.
        if self.quit_confirm_open() {
            return false;
        }
        let Some(job) = self.measure.as_mut() else {
            return false;
        };
        let mut changed = false;
        loop {
            match job.rx.try_recv() {
                Ok(MeasureMsg::Progress(p)) => {
                    job.done = p.done;
                    job.found = p.found.max(p.done);
                    job.units_done = p.units_done;
                    job.units_total = p.units_total;
                    changed = true;
                }
                Ok(MeasureMsg::Done(done)) => {
                    let root = job.root.clone();
                    let items = done.items;
                    crate::size_index::store_many(&items);
                    let total = items.iter().find(|(p, _)| *p == root).map(|(_, b)| *b);
                    // 루트가 빠졌으면 남은 항목이 모두 하위 폴더다(개수를 잘못 세지 않는다).
                    let folders = if total.is_some() {
                        items.len().saturating_sub(1)
                    } else {
                        items.len()
                    };
                    // 루트를 못 믿으면 0바이트라고 말하지 않는다(수치를 지어내지 않는다).
                    let mut msg = match total {
                        Some(bytes) => format!(
                            "Size of {}: {} ({} bytes, {} folders)",
                            root.display(),
                            crate::fsutil::size_with_unit(bytes),
                            bytes,
                            folders
                        ),
                        None => format!(
                            "Size of {}: unknown ({} readable folders)",
                            root.display(),
                            folders
                        ),
                    };
                    // 못 읽은 폴더가 있으면 그 사실을 숨기지 않는다(값도 저장하지 않았다).
                    if done.unreadable > 0 {
                        msg.push_str(&format!(
                            " — {} folder(s) unreadable, kept old values",
                            done.unreadable
                        ));
                    }
                    self.measure = None;
                    match &mut self.modal {
                        // 방금 잰 값으로 덮어쓴다(같은 창에서 다시 재도 새 값이 보이게).
                        Modal::Mcd(st) => {
                            st.refresh_sizes();
                            st.set_status(msg);
                        }
                        // 폴더 고르기 창의 트리도 F9 로 잰다.
                        Modal::ChooseDir(st) => {
                            st.tree.refresh_sizes();
                            st.tree.set_status(msg);
                        }
                        _ => self.status = msg,
                    }
                    return true;
                }
                Ok(MeasureMsg::Cancelled) => {
                    self.measure = None;
                    match &mut self.modal {
                        Modal::Mcd(st) => st.set_status("Measuring cancelled"),
                        Modal::ChooseDir(st) => st.tree.set_status("Measuring cancelled"),
                        _ => {}
                    }
                    return true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.measure = None;
                    return true;
                }
            }
        }
        changed
    }

    /// Alt-M(File > Find modified files) — 기간을 고르는 창을 연다. (27-01-01)
    pub fn open_find_modified(&mut self) {
        self.modified_back = None;
        let ask = crate::modified::ModifiedAsk::new(self.modified_roots());
        self.modal = Modal::ModifiedAsk(ask);
    }

    /// 찾을 폴더 — 이 목록에서 표시한 폴더들, 없으면 커서의 폴더, 파일 위면 현재 폴더. (27-01-01)
    fn modified_roots(&self) -> Vec<PathBuf> {
        // 표시한 뒤 숨긴 폴더는 목록에 없으므로 목록이 아니라 표시에서 찾는다.
        let here = |p: &&PathBuf| p.parent() == Some(self.cwd.as_path()) && p.is_dir();
        let mut roots: Vec<PathBuf> = self.marked.iter().filter(here).cloned().collect();
        roots.sort();
        if !roots.is_empty() {
            return roots;
        }
        match self.current_entry() {
            Some(e) if e.is_dir && !e.is_parent => vec![e.path.clone()],
            _ => vec![self.cwd.clone()],
        }
    }

    /// 고른 기간으로 찾기를 시작하고 결과 창을 연다. (27-01-01)
    pub fn start_find_modified(&mut self, ask: &crate::modified::ModifiedAsk) {
        let base = match ask.roots.as_slice() {
            [one] => one.clone(),
            _ => self.cwd.clone(),
        };
        let st = crate::modified::ModifiedState::start(ask, base);
        self.modal = Modal::ModifiedResults(st);
    }

    /// 고른 파일(왼쪽)을 마지막 커밋(오른쪽)과 나란히 비교한다. 닫으면 이 목록으로 돌아온다. (27-01-01)
    pub fn open_git_diff(&mut self, st: crate::modified::ModifiedState) {
        let Some(file) = st.files.get(st.sel).cloned() else {
            self.modal = Modal::ModifiedResults(st);
            return;
        };
        let name = file.name.to_string_lossy().to_string();
        match git_diff_state(&file, &name) {
            Ok(diff) => {
                self.status.clear();
                self.modified_back = Some(Box::new(st));
                self.modal = Modal::FileDiff(diff);
            }
            Err(msg) => {
                let body = format!("{name}\n{msg}");
                self.open_message_over("Compare", &body, Modal::ModifiedResults(st));
            }
        }
    }

    /// 최근 수정된 파일 목록에서 연 뷰어나 비교 화면을 닫고 목록으로 돌아간다. 아니면 false. (27-01-01)
    pub fn restore_modified(&mut self) -> bool {
        let Some(back) = self.modified_back.take() else {
            return false;
        };
        self.modal = Modal::ModifiedResults(*back);
        true
    }

    /// Alt-F: 최근 찾기 기록 10건을 보여 준다.
    pub fn open_find_history(&mut self) {
        if self.cfg.find_history.is_empty() {
            self.status = "No find history yet (Ctrl-F runs one)".to_string();
            return;
        }
        self.modal = Modal::FindHistory(FindHistoryState {
            entries: self.cfg.find_history.clone(),
            sel: 0,
        });
    }

    pub fn open_message(&mut self, title: &str, body: &str) {
        // 보통은 닫으면 목록으로 돌아간다 — 이전에 남은 복귀 대상은 버린다.
        self.return_modal = None;
        self.modal = Modal::Message(MessageState::new(title, body));
    }

    /// 아래 화면(트리 등) 위에 결과 창을 띄운다. 닫으면 그 화면으로 돌아간다.
    pub fn open_message_over(&mut self, title: &str, body: &str, back: Modal) {
        self.return_modal = Some(Box::new(back));
        self.modal = Modal::Message(MessageState::new(title, body));
    }

    /// About 창 — 주소 줄은 클릭해서 열 수 있다(밑줄 표시).
    pub fn open_about(&mut self) {
        let lines = crate::settings::about_help(
            self.keyboard_enhanced,
            self.cfg.bar_modifier_switch,
            self.saw_modifier_event,
        );
        let links = crate::settings::about_links(&lines);
        let body = lines.join("\n");
        self.modal = Modal::Message(MessageState::new("About", &body).with_links(links));
    }

    /// 링크를 기본 프로그램으로 연다(웹은 브라우저, mailto 는 메일 앱).
    pub fn open_link(&mut self, url: &str) {
        let cmd = fsutil::open_command(Path::new(url));
        self.run_request = Some(RunRequest {
            cmd,
            capture: false,
        });
        self.status = format!("Opening {url}");
    }

    pub fn hotkey_command(&self, kind: HotkeyKind, n: usize) -> String {
        let idx = crate::config::slot_index(kind, n);
        self.cfg.hotkeys.get(idx).cloned().unwrap_or_default()
    }

    pub fn run_hotkey(&mut self, kind: HotkeyKind, n: usize) {
        if kind == HotkeyKind::Shift && n == 1 {
            self.open_settings();
            return;
        }
        // F2 는 내부 뷰어로 고정되어 있다(설정에서 바꿀 수 없다).
        if kind == HotkeyKind::Plain && n == 2 {
            self.view_current();
            return;
        }
        let cmd = self.hotkey_command(kind, n);
        if cmd.trim().is_empty() {
            // 미지정 핫키는 바로 명령을 입력할 수 있게 한다.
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
        let cmd = self.expand_command(&cmd);
        self.run_request = Some(RunRequest {
            cmd,
            capture: false,
        });
    }

    pub fn expand_command(&self, cmd: &str) -> String {
        let cur = self.current_path().unwrap_or_else(|| self.cwd.clone());
        let expanded = fsutil::expand_vars(cmd, |var, _| {
            Ok::<_, std::convert::Infallible>(match var {
                'F' => fsutil::quote_arg(&cur),
                'f' => cur.display().to_string(),
                'D' => fsutil::quote_arg(&self.cwd),
                _ => self.cwd.display().to_string(),
            })
        });
        match expanded {
            Ok(s) => s,
            Err(never) => match never {},
        }
    }

    pub fn execute_command_line(&mut self, cmd: &str) {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            return;
        }
        self.push_history(trimmed);
        let expanded = self.expand_command(trimmed);
        self.run_request = Some(RunRequest {
            cmd: expanded,
            capture: true,
        });
    }

    fn push_history(&mut self, cmd: &str) {
        self.cmd_history.retain(|c| c != cmd);
        self.cmd_history.insert(0, cmd.to_string());
        self.cmd_history.truncate(50);
        self.cfg.cmd_history = self.cmd_history.clone();
        let hist = self.cfg.cmd_history.clone();
        Config::patch(move |c| c.cmd_history = hist);
    }

    /// 덮어쓰기 확인이 끝나면 뒤에 두었던 비교 창으로 돌아간다. (26-12-30)
    pub fn restore_conflict_back(&mut self) {
        if let Some(st) = self.conflict_back.take() {
            self.modal = Modal::Compare(*st);
        }
    }

    pub fn poll_task(&mut self) {
        // 종료 확인창이 떠 있는 동안에는 작업 소식을 처리하지 않는다 —
        // 충돌·결과 창이 확인창을 덮어쓰지 않게(확인을 취소하면 다음에 처리된다).
        if self.quit_confirm_open() {
            return;
        }
        let Some(task) = self.task.as_mut() else {
            return;
        };
        let mut messages = Vec::new();
        while let Ok(msg) = task.rx.try_recv() {
            messages.push(msg);
        }
        for msg in messages {
            match msg {
                TaskMsg::Progress {
                    done,
                    total,
                    done_bytes,
                    total_bytes,
                    current,
                } => {
                    task.done = done;
                    task.total = total;
                    task.done_bytes = done_bytes;
                    task.total_bytes = total_bytes;
                    task.current = current;
                }
                TaskMsg::FileProgress { done, total } => task.file_bytes = (done, total),
                TaskMsg::Conflict { src, dst, reply } => {
                    // 비교 창에서 시작한 복사면 그 창을 뒤에 두고 묻는다.
                    if let Modal::Compare(st) = std::mem::replace(&mut self.modal, Modal::None) {
                        self.conflict_back = Some(Box::new(st));
                    }
                    self.modal = Modal::Conflict(ConflictState {
                        src,
                        dst,
                        reply,
                        sel: 0,
                    });
                }
                TaskMsg::Info(s) => self.task_info.push(s),
                TaskMsg::Done { summary } => {
                    self.task = None;
                    self.status = summary;
                    let info = self.task_info.join("\n\n");
                    self.task_info.clear();
                    if self.tree_after_task {
                        // 트리 안에서 시작한 작업 — 같은 트리(고르기 창 포함)로 돌아간다.
                        self.tree_after_task = false;
                        self.restore_tree_after_task(&info);
                        return;
                    }
                    self.restore_conflict_back();
                    if matches!(self.modal, Modal::Compare(_)) {
                        // 비교 창에서 시작한 작업 — 창을 닫지 않고 그 자리에서 결과를 새로 고친다.
                        self.net_refresh = false;
                        self.refresh();
                        self.refresh_compare(&info);
                        return;
                    }
                    self.modal = Modal::None;
                    self.refresh();
                    // 원격 창으로 주고받은 작업이 끝나면 원격 목록을 다시 읽는다 — 올린 새
                    // 파일·바뀐 크기가 바로 보이게(실패·취소로 일부만 바뀐 경우도 포함).
                    if self.net_refresh {
                        self.net_refresh = false;
                        if let Some(path) = self.net.as_ref().map(|p| p.path.clone()) {
                            self.remote_list(&path);
                        }
                    }
                    // 원격 파일 편집의 되올리기가 끝났으면 임시 파일을 정리하거나 보존한다.
                    if self.edit_upload.is_some() {
                        let summary = self.status.clone();
                        self.finish_edit_upload(&summary);
                        return;
                    }
                    if !info.is_empty() {
                        self.open_message("Task result", &info);
                    }
                    return;
                }
            }
        }
        if matches!(self.modal, Modal::Conflict(_)) && self.task.is_some() {
            // 충돌 응답을 기다리는 동안은 다른 모달을 열지 않는다.
        }
    }

    /// 찾기 결과 목록이 아직 결과를 받는 중인지(그리는 동안 화면을 계속 새로 고친다).
    pub fn find_running(&self) -> bool {
        match &self.modal {
            Modal::FindResults(st) => !st.done,
            Modal::ModifiedResults(st) => !st.done,
            _ => false,
        }
    }

    /// 종료가 막혀 있는지 — 진행 중인 작업의 짧은 설명(없으면 None).
    pub fn work_in_progress(&self) -> Option<String> {
        if let Some(task) = self.task.as_ref() {
            let pct = (task.ratio() * 100.0).round() as u32;
            return Some(if task.total > 0 || task.total_bytes > 0 {
                format!("{} ({pct}%)", task.title)
            } else {
                task.title.clone()
            });
        }
        if self.remote_deleting() {
            let left = self
                .net
                .as_ref()
                .map(|st| st.delete_queue.len() + usize::from(st.delete_current.is_some()))
                .unwrap_or(0);
            return Some(format!("Remote delete ({left} left)"));
        }
        if self.compare_job.is_some() {
            return Some("Compare".to_string());
        }
        if self.find_running() {
            return Some("Find files".to_string());
        }
        if self.measure.is_some() {
            return Some("Folder size measure".to_string());
        }
        None
    }

    /// 종료 확인창이 지금 떠 있는지.
    pub fn quit_confirm_open(&self) -> bool {
        matches!(&self.modal, Modal::Confirm(st) if matches!(st.action, ConfirmAction::Quit))
    }

    /// 종료 확인창을 연다. `work` 가 있으면 진행 중인 작업을 알리고 확인을 받는다.
    pub fn open_quit_confirm(&mut self, work: Option<String>) {
        let message = match work {
            Some(w) => {
                format!("Task in progress: {w}\n\nQuit anyway? The running task will be stopped.")
            }
            None => "Quit Ndir?".to_string(),
        };
        self.modal = Modal::Confirm(ConfirmState {
            title: "Quit".to_string(),
            message,
            action: ConfirmAction::Quit,
        });
    }

    /// 종료 요청 — 진행 중인 작업이 있으면 확인창을 띄우고, 없으면 바로 종료한다.
    ///
    /// 확인창을 띄운 경우 false 를 돌려주며, Enter/y 로 확인하면 종료한다.
    pub fn request_quit(&mut self) -> bool {
        if let Some(work) = self.work_in_progress() {
            // 열려 있던 창은 확인을 취소(Esc)했을 때 그대로 돌아오게 보관한다.
            if !matches!(self.modal, Modal::None) && !self.quit_confirm_open() {
                let back = std::mem::replace(&mut self.modal, Modal::None);
                self.return_modal = Some(Box::new(back));
            }
            self.open_quit_confirm(Some(work));
            return false;
        }
        self.should_quit = true;
        true
    }

    /// 종료가 확인된 뒤 진행 중인 작업에 취소 신호를 보낸다.
    pub fn cancel_work_for_quit(&mut self) {
        if let Some(task) = self.task.as_ref() {
            task.request_cancel();
        }
        self.cancel_compare_job();
        self.cancel_measure();
    }

    /// 지금 화면에서 커서를 보여야 하는지 — 실제로 글자를 받는 곳이 있을 때만.
    /// 지금 글자를 입력받는 창인가 — kitty 플래그 8(모든 키를 CSI-u 로)을 잠시 끈다.
    /// 그 플래그가 켜져 있으면 Shift+8 이 `Char('8')+SHIFT` 로 와 `*` 를 입력할 수 없고
    /// IME 조합도 깨진다.
    pub fn is_text_entry(&self) -> bool {
        match &self.modal {
            Modal::Input(_) | Modal::ChooseDir(_) | Modal::Find(_) => true,
            // 서버 편집 팝업은 글자 칸을 편집할 때만 글자를 받는다.
            Modal::ServerEdit(st) => st.editing,
            // 로그인 입력과 네트워크 창의 Target/이름 입력도 글자를 받는다.
            Modal::ServerAuth(_) => true,
            Modal::None => self.net_text_entry(),
            _ => false,
        }
    }

    pub fn modal_has_cursor(&self) -> bool {
        match &self.modal {
            Modal::Input(_) => true,
            // 폴더 고르기 창은 아래 Target 입력줄에 포커스가 있을 때만 커서가 깜빡인다.
            Modal::ChooseDir(st) => st.focus == DirFocus::Input,
            // 찾기 상자는 체크박스가 아니라 무늬/문자열 칸에 있을 때만.
            Modal::Find(st) => st.focus != crate::find::FindField::Toggle,
            // 서버 편집 팝업은 글자를 입력하는 동안에만 커서를 보인다.
            Modal::ServerEdit(st) => st.editing,
            Modal::ServerAuth(_) => true,
            Modal::None => self.net_text_entry(),
            _ => false,
        }
    }

    /// 네트워크 창이 글자 입력(이름·경로 입력)을 받는 중인지.
    fn net_text_entry(&self) -> bool {
        self.net_focus && self.net.as_ref().is_some_and(|st| st.prompt.is_some())
    }

    pub fn poll_info(&mut self) {
        let Some(rx) = self.info_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(msg) => {
                self.info_rx = None;
                self.open_message("Directory info", &msg);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(_) => self.info_rx = None,
        }
    }

    /// QCD 슬롯만 디스크 최신 설정에 반영해 즉시 저장한다.
    pub fn save_qcd(&self) {
        let qcd = self.cfg.qcd.clone();
        Config::patch(move |c| c.qcd = qcd);
    }

    /// Tab 짝 폴더만 즉시 저장한다.
    pub fn save_tab_dir(&self) {
        let tab = self.cfg.tab_dir.clone();
        Config::patch(move |c| c.tab_dir = tab);
    }

    /// 펑션키 명령만 즉시 저장한다.
    pub fn save_hotkeys(&self) {
        let hotkeys = self.cfg.hotkeys.clone();
        Config::patch(move |c| c.hotkeys = hotkeys);
    }

    /// 표시·테마·정렬 등 보기 설정을 즉시 저장한다(다른 필드는 디스크 값을 유지).
    pub fn save_view_prefs(&self) {
        let cur = &self.cfg;
        Config::patch(|c| {
            c.columns = cur.columns;
            c.show_hidden = cur.show_hidden;
            c.ncd_show_hidden = cur.ncd_show_hidden;
            c.show_attrs = cur.show_attrs;
            c.lowercase = cur.lowercase;
            c.exes_only = cur.exes_only;
            c.sort = cur.sort;
            c.descending = cur.descending;
            c.dirs_first = cur.dirs_first;
            c.confirm_delete = cur.confirm_delete;
            c.delete_to_trash = cur.delete_to_trash;
            c.bar_modifier_switch = cur.bar_modifier_switch;
            c.date_format = cur.date_format.clone();
            c.theme = cur.theme;
            c.cmd_history = cur.cmd_history.clone();
        });
    }

    /// 디스크에서 최신 설정을 다시 읽어 메모리에 반영한다.
    pub fn reload_cfg(&mut self) {
        self.cfg = Config::load();
        self.cmd_history = self.cfg.cmd_history.clone();
        self.date_fmt = crate::fsutil::resolve_date_format(&self.cfg.date_format);
    }

    /// 마지막 폴더만 즉시 저장한다(다음 실행 시작 위치).
    pub fn save_last_dir(&self) {
        let dir = Some(self.cwd.clone());
        Config::patch(move |c| c.last_dir = dir);
    }

    /// 찾기 기록만 즉시 저장한다.
    pub fn save_find_history(&self) {
        let hist = self.cfg.find_history.clone();
        Config::patch(move |c| c.find_history = hist);
    }

    /// 최근 대상 폴더만 즉시 저장한다.
    pub fn save_recent_dest(&self) {
        let recent = self.cfg.recent_dest.clone();
        Config::patch(move |c| c.recent_dest = recent);
    }
}

/// 지금 파일(왼쪽)과 커밋의 내용(오른쪽, 고칠 수 없음)의 비교 화면. 안 되면 까닭을 준다. (27-01-01)
fn git_diff_state(
    file: &crate::modified::ModFile,
    name: &str,
) -> Result<crate::diff::DiffState, String> {
    use crate::diff::{DiffSideTarget, DiffState, MISSING_TITLE};
    let limit = crate::viewer::VIEW_LIMIT;
    let git = file.git.as_ref().ok_or("not compared with git")?;
    if git.change.submodule {
        return Err("A submodule (another repository) cannot be compared as a file".to_string());
    }
    let old = match &git.change.blob {
        Some(id) => Some(crate::git::blob(&git.root, id, limit)?),
        None => None,
    };
    let path = file.dir.join(&file.name);
    let mut editable = false;
    let found = std::fs::symlink_metadata(&path);
    let when = |t: chrono::DateTime<chrono::Local>| t.format("%Y-%m-%d %H:%M").to_string();
    let local_head = match found.as_ref().map(|md| md.modified()) {
        Ok(Ok(time)) => format!("Local  modified {}", when(time.into())),
        Ok(Err(_)) => "Local".to_string(),
        Err(_) => "Local  deleted".to_string(),
    };
    let commit = &git.commit;
    let at = chrono::DateTime::from_timestamp(commit.time, 0);
    let at = at.map_or_else(|| "-".to_string(), |t| when(t.into()));
    let commit_head = format!("Last commit  {at}  {}", commit.subject);
    let new = match found {
        Ok(md) if md.is_symlink() => {
            // git 은 링크가 가리키는 경로를 내용으로 적는다.
            let to = std::fs::read_link(&path).map_err(|e| e.to_string())?;
            Some(to.to_string_lossy().into_owned().into_bytes())
        }
        Ok(md) if !md.is_file() => return Err("Not a regular file now".to_string()),
        Ok(md) if md.len() > limit => {
            return Err(format!("file too large ({} bytes)", md.len()));
        }
        Ok(_) => {
            editable = true;
            Some(std::fs::read(&path).map_err(|e| e.to_string())?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let size = |side: &Option<Vec<u8>>| match side {
        Some(bytes) => format!("{} bytes", bytes.len()),
        None => "missing".to_string(),
    };
    if [&old, &new]
        .iter()
        .any(|s| s.as_ref().is_some_and(|b| b.contains(&0)))
    {
        let what = if old == new {
            "is identical"
        } else {
            "differs"
        };
        let (old, new) = (size(&old), size(&new));
        return Err(format!(
            "Binary file {what} (last commit: {old}, now: {new})"
        ));
    }
    let title = |side: &Option<Vec<u8>>| match side {
        Some(_) => name.to_string(),
        None => MISSING_TITLE.to_string(),
    };
    let (left, right) = (title(&new), title(&old));
    let bytes = |side: Option<Vec<u8>>| side.unwrap_or_default();
    let mut st = DiffState::new(&left, &right, &bytes(new), &bytes(old));
    // 색은 파일 이름으로 정했으니 제목만 바꾼다(오른쪽은 고치지 않아 다시 칠하지 않는다).
    st.right_title = format!("last commit: {right}");
    st.heads = Some((local_head, commit_head));
    st.locked = (!editable, true);
    st.left_target = editable.then_some(DiffSideTarget::Local(path));
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 커서가 왼쪽 절반(앞쪽 열)에 있는지 — 고르기 창을 반대쪽에 띄우는 판단.
    #[test]
    fn cursor_in_left_half_follows_the_column() {
        let dir = std::env::temp_dir().join(format!("ndir_lefthalf_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..10 {
            std::fs::write(dir.join(format!("f{i}.txt")), b"x").unwrap();
        }
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.cfg.columns = 2;
        app.refresh();
        app.hits.list_height = 7; // 한 열에 7행
        app.sel = 0;
        assert!(app.cursor_in_left_half(), "2열 첫 열은 왼쪽 절반");
        app.sel = 6;
        assert!(app.cursor_in_left_half());
        app.sel = 7;
        assert!(!app.cursor_in_left_half(), "2열 둘째 열은 오른쪽 절반");
        // 3열: 첫 열만 왼쪽 절반(가운데 열은 화면 중앙부터 시작).
        app.cfg.columns = 3;
        app.sel = 0;
        assert!(app.cursor_in_left_half());
        app.sel = 7;
        assert!(
            !app.cursor_in_left_half(),
            "3열 가운데 열은 왼쪽 절반이 아니다"
        );
        // 4열: 앞 두 열이 왼쪽 절반.
        app.cfg.columns = 4;
        app.sel = 0;
        assert!(app.cursor_in_left_half());
        app.sel = 7;
        assert!(app.cursor_in_left_half(), "4열 둘째 열은 왼쪽 절반");
        app.sel = 14;
        assert!(!app.cursor_in_left_half(), "4열 셋째 열은 오른쪽 절반");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn demo_app(tag: &str) -> App {
        let dir = std::env::temp_dir().join(format!("ndir_app_{tag}_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir));
        app.hits.list_height = 10;
        app.hits.col_w = 20;
        if let Some(i) = app.view.iter().position(|i| app.all[*i].name == "a.txt") {
            app.sel = i;
        }
        app
    }

    #[test]
    fn folder_picker_toggles_hidden_without_touching_the_list() {
        let dir = std::env::temp_dir().join(format!("ndir_pickhidden_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".hid/x")).unwrap();
        std::fs::create_dir_all(dir.join("vis")).unwrap();
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.cfg.show_hidden = false;
        // 압축 풀 대상 고르기 = NCD 와 같은 트리(McdState)를 쓴다.
        app.start_extract(dir.join("a.zip"), vec!["a.txt".to_string()], None);
        let tree_hidden = |app: &App| -> bool {
            match &app.modal {
                Modal::ChooseDir(st) => st.tree.show_hidden,
                _ => panic!("폴더 고르기 창이 열려 있어야 한다"),
            }
        };
        assert!(!tree_hidden(&app), "고르기 트리도 숨김 설정을 따른다");
        // `.` 는 이 트리만 바꾸고 파일 목록 설정은 그대로 둔다.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('.'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(tree_hidden(&app), "`.` 로 표시가 켜진다");
        assert!(!app.cfg.show_hidden, "파일 목록은 그대로");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 루트를 못 믿으면 0바이트라고 표시하지 않고 unknown 이라고 알린다.
    #[test]
    fn unknown_root_size_is_reported_as_unknown() {
        crate::size_index::isolated_index_test(|| {
            let dir = std::env::temp_dir().join(format!("ndir_unknown_{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let mut app = App::new(Config::default(), Some(dir.clone()));
            let (tx, rx) = std::sync::mpsc::channel();
            app.measure = Some(MeasureJob {
                root: dir.clone(),
                rx,
                cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                done: 0,
                found: 0,
                units_done: 0,
                units_total: 0,
                started: std::time::Instant::now(),
            });
            // 루트 값이 빠진 채(읽기 실패) 측정이 끝났다.
            tx.send(crate::size_index::MeasureMsg::Done(
                crate::size_index::MeasureDone {
                    items: Vec::new(),
                    unreadable: 2,
                },
            ))
            .unwrap();
            assert!(app.poll_measure());
            assert!(
                !app.status.contains("0 bytes"),
                "0바이트로 지어내지 않는다: {}",
                app.status
            );
            assert!(app.status.contains("unknown"), "{}", app.status);
            assert!(app.status.contains("unreadable"), "{}", app.status);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn dot_toggles_hidden_inside_ncd_only() {
        let dir = std::env::temp_dir().join(format!("ndir_ncdh_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("vis")).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.cfg.show_hidden = false;
        app.cfg.ncd_show_hidden = false;
        app.open_mcd();
        let ncd_show_hidden = |app: &App| -> bool {
            match &app.modal {
                Modal::Mcd(st) => st.show_hidden,
                _ => panic!("NCD 가 열려 있어야 한다"),
            }
        };
        assert!(!ncd_show_hidden(&app), "NCD 는 자기 설정을 따른다");
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('.'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(ncd_show_hidden(&app), "`.` 로 트리에 숨김이 보인다");
        assert!(!app.cfg.show_hidden, "파일 목록 설정은 건드리지 않는다");
        // 한 번 더: 다시 숨긴다.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('.'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(!ncd_show_hidden(&app), "다시 누르면 숨긴다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expand_command_substitutes_variables() {
        let mut app = demo_app("expand");
        let cwd = app.cwd.display().to_string();
        let file_path = app.cwd.join("a.txt");
        let file = file_path.display().to_string();
        let quoted_file = crate::fsutil::quote_arg(&file_path);
        let quoted_cwd = crate::fsutil::quote_arg(&app.cwd);
        let out = app.expand_command("nano %F");
        assert_eq!(out, format!("nano {quoted_file}"));
        assert_eq!(app.expand_command("cd %D"), format!("cd {quoted_cwd}"));
        assert_eq!(app.expand_command("echo %f"), format!("echo {}", file));
        assert_eq!(app.expand_command("echo %d"), format!("echo {}", cwd));
        assert_eq!(app.expand_command("date +%Y %"), "date +%Y %");
        // 파일 이름에 든 `%f` 는 다시 바뀌지 않는다(바뀌면 인용이 깨져 명령이 실행된다).
        app.cwd = app.cwd.join("x%f'y");
        let quoted_cwd = crate::fsutil::quote_arg(&app.cwd);
        assert_eq!(app.expand_command("cd %D"), format!("cd {quoted_cwd}"));
        app.cwd.pop();
        let _ = std::fs::remove_dir_all(&app.cwd);
    }

    #[test]
    fn toggle_mark_skips_parent_and_marks_file() {
        let mut app = demo_app("mark");
        app.sel = 0;
        assert!(app.current_entry().is_some_and(|e| e.is_parent));
        app.toggle_mark();
        assert!(app.marked.is_empty());
        let idx = app
            .view
            .iter()
            .position(|i| app.all[*i].name == "a.txt")
            .expect("a.txt listed");
        app.sel = idx;
        app.toggle_mark();
        assert_eq!(app.marked.len(), 1);
        assert_eq!(
            app.marked
                .iter()
                .next()
                .map(|p| p.file_name().unwrap().to_string_lossy().to_string()),
            Some("a.txt".to_string())
        );
        let _ = std::fs::remove_dir_all(&app.cwd);
    }

    #[test]
    fn viewer_f3_and_f4_walk_the_matches() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("viewkeys");
        app.hits.list_height = 2;
        let mut st = crate::viewer::ViewState {
            title: "t".to_string(),
            lines: vec!["hit".to_string(), "x".to_string(), "hit".to_string()],
            top: 0,
            hscroll: 0,
            shift: None,
            width: 0,
            height: 0,
            query: String::new(),
            hits: Vec::new(),
            cur: 0,
            hex: false,
            md: None,
            json: None,
            code: None,
            note: None,
            origin: (0, 0),
        };
        st.set_query("hit");
        app.modal = Modal::View(st);
        let cur = |app: &App| match &app.modal {
            Modal::View(v) => v.cur,
            _ => usize::MAX,
        };
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(cur(&app), 1, "F3 = 다음 결과");
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert_eq!(cur(&app), 0, "F3 은 끝에서 처음으로 돌아온다");
        app.handle_key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE));
        assert_eq!(cur(&app), 1, "F4 = 이전 결과");
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::SHIFT));
        assert_eq!(cur(&app), 0, "Shift-F3 = 이전 결과");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn about_lists_author_links_and_clicks_open_them() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut app = demo_app("about");
        app.keyboard_enhanced = true;
        let mut terminal = Terminal::new(TestBackend::new(104, 44)).unwrap();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        app.open_about();
        terminal.draw(|f| crate::ui::draw(&mut app, f)).unwrap();
        // 저자 정보와 주소 세 개가 링크로 잡힌다(웹 2 + 메일 1).
        let (lines, links) = match &app.modal {
            Modal::Message(st) => (st.lines.clone(), st.links.clone()),
            _ => panic!("About 창"),
        };
        let body = lines.join("\n");
        assert!(body.contains(crate::settings::AUTHOR_NAME), "{body}");
        assert!(body.contains(crate::settings::AUTHOR_EMAIL));
        assert!(body.contains(crate::settings::AUTHOR_SITE));
        assert!(body.contains(crate::settings::AUTHOR_GITHUB));
        assert_eq!(links.len(), 3, "링크 세 개: {links:?}");
        assert!(links.iter().any(|(_, u)| u == "https://geeknnerd.com/"));
        assert!(links.iter().any(|(_, u)| u.starts_with("mailto:")));
        // 링크 줄은 그려질 때 클릭 영역으로 기록된다.
        assert_eq!(
            app.hits.message_links.len(),
            3,
            "{:?}",
            app.hits.message_links
        );
        // 첫 링크(홈페이지)를 클릭하면 그 주소를 연다.
        let (rect, url) = app.hits.message_links[1].clone();
        assert_eq!(url, "https://geeknnerd.com/");
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + 3,
            row: rect.y,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        let req = app.run_request.as_ref().expect("열기 요청");
        assert!(req.cmd.contains("https://geeknnerd.com/"), "{}", req.cmd);
        assert!(
            matches!(app.modal, Modal::Message(_)),
            "About 창은 열린 채로 둔다"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn modifier_badge_clears_after_the_chord_is_used() {
        use crate::app::BarMod;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, ModifierKeyCode};
        let mut app = demo_app("badgeclear");
        // 단독 Ctrl press → 배지가 켜진다.
        app.handle_key(KeyEvent::new(
            KeyCode::Modifier(ModifierKeyCode::LeftControl),
            KeyModifiers::CONTROL,
        ));
        assert_eq!(app.bar_mod, BarMod::Ctrl, "누르면 배지가 켜진다");
        // Ctrl-N 을 쓰면 조합이 끝난 것이므로 배지를 지운다(터미널이 release 를 안 보내도).
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(app.bar_mod, BarMod::Plain, "조합을 쓰면 배지가 사라진다");
        // Shift 도 같다.
        app.handle_key(KeyEvent::new(
            KeyCode::Modifier(ModifierKeyCode::LeftShift),
            KeyModifiers::SHIFT,
        ));
        assert_eq!(app.bar_mod, BarMod::Shift);
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::SHIFT));
        assert_eq!(app.bar_mod, BarMod::Plain, "Shift 조합도 쓰면 사라진다");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn bar_does_not_guess_modifiers_from_combinations() {
        use crate::app::BarMod;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("barmod");
        // 조합키를 눌러도 바 세트는 그대로여야 한다(추측 제거).
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert_eq!(app.bar_mod, BarMod::Plain, "Ctrl-C 로 바가 바뀌지 않는다");
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(app.bar_mod, BarMod::Plain, "Ctrl-Z 로 바가 바뀌지 않는다");
        // 실제 modifier 단독 이벤트가 오는 터미널에서만 바뀐다.
        app.handle_key(KeyEvent::new(
            KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftControl),
            KeyModifiers::CONTROL,
        ));
        assert_eq!(app.bar_mod, BarMod::Ctrl, "단독 Ctrl 이벤트는 표시된다");
        app.handle_key(KeyEvent::new_with_kind(
            KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftControl),
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Release,
        ));
        assert_eq!(app.bar_mod, BarMod::Plain, "떼면 원래대로");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn shift_letters_sort_and_old_ctrl_letters_are_gone() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("shiftsort");
        // 대문자는 Shift 조합이 없는 터미널의 표현이다.
        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::NONE));
        assert_eq!(app.cfg.sort, SortKey::Ext, "Shift-E = 확장자 정렬");
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::SHIFT));
        assert_eq!(app.cfg.sort, SortKey::Size, "Shift-S = 크기 정렬");
        app.handle_key(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE));
        assert_eq!(app.cfg.sort, SortKey::Time, "Shift-T = 날짜 정렬");
        // 예전 Ctrl 조합은 이제 아무 일도 하지 않는다.
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(
            app.cfg.sort,
            SortKey::Time,
            "Ctrl-N 은 더 이상 정렬하지 않는다"
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert_eq!(
            app.cfg.sort,
            SortKey::Time,
            "Ctrl-E 도 더 이상 정렬하지 않는다"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn alt_r_and_ctrl_shift_r_refresh_the_folder() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("refresh");
        // 다른 곳에서 파일이 생긴 상황을 만든다.
        std::fs::write(app.cwd.join("new.txt"), "x").unwrap();
        app.status.clear();
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
        assert!(
            app.status.starts_with("Refreshed"),
            "Alt-R = 새로 읽기: {}",
            app.status
        );
        assert!(
            app.view.iter().any(|i| app.all[*i].name == "new.txt"),
            "새 파일이 목록에 들어와야 한다"
        );
        // Ctrl-Shift-R 도 같은 일을 하고, Ctrl-R 은 여전히 이름 변경이다.
        app.status.clear();
        app.modal = Modal::None;
        app.handle_key(KeyEvent::new(
            KeyCode::Char('r'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert!(
            app.status.starts_with("Refreshed"),
            "Ctrl-Shift-R 도 새로 읽기"
        );
        app.status.clear();
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(
            matches!(app.modal, Modal::Input(_)),
            "Ctrl-R 은 그대로 이름 변경"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn shift_letters_flip_display_toggles() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("shiftview");
        app.handle_key(KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::NONE));
        assert!(app.cfg.show_hidden, "Shift-Z = 숨김 파일 표시");
        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE));
        assert!(app.cfg.show_attrs, "Shift-A = 속성 표시");
        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        assert!(app.cfg.exes_only, "Shift-G = 실행 파일만");
        app.handle_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::NONE));
        assert!(app.cfg.lowercase, "Shift-L = 소문자 표시");
        app.handle_key(KeyEvent::new(KeyCode::Char('_'), KeyModifiers::NONE));
        assert!(
            app.cfg.descending,
            "Shift-- = 역순 (터미널은 '_' 로 보낸다)"
        );
        // 예전 Ctrl 조합은 이제 상태를 바꾸지 않는다.
        let (hidden, lower) = (app.cfg.show_hidden, app.cfg.lowercase);
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
        assert_eq!(
            app.cfg.show_hidden, hidden,
            "Ctrl-Z 는 더 이상 표시를 바꾸지 않는다"
        );
        assert_eq!(app.cfg.lowercase, lower, "Ctrl-L 도 더 이상 바꾸지 않는다");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn esc_opens_the_menu_and_exit_quits() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("escquit");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            matches!(app.modal, Modal::Menu(_)),
            "Esc 는 종료 확인창이 아니라 메뉴를 연다"
        );
        assert!(!app.should_quit);
        // Esc 로 메뉴를 닫으면 그대로 남는다.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        assert!(!app.should_quit);
        // 메뉴에서 Exit > Quit 은 확인창을 띄우고, Enter 로 끝난다.
        app.open_menu();
        for _ in 0..4 {
            app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(app.modal, Modal::Confirm(_)),
            "Quit 은 먼저 묻는다"
        );
        assert!(!app.should_quit);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.should_quit, "Enter 는 종료");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn ctrl_f_opens_the_find_box() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("findbox");
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(
            matches!(app.modal, Modal::Find(_)),
            "Ctrl-F 는 찾기 입력창을 연다"
        );
        // *.log 를 치고 Enter → 결과 목록.
        for ch in "*.log".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.modal {
            Modal::FindResults(st) => assert_eq!(st.pattern, "*.log"),
            _ => panic!("Enter 는 결과 목록을 연다"),
        }
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn find_is_remembered_and_alt_f_replays_it() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("findhist");
        app.cfg.find_history.clear();
        // 한 번 찾고 나면 기록이 하나 생긴다.
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        for ch in "*.log".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.cfg.find_history.len(), 1, "찾기 한 번 = 기록 한 건");
        assert_eq!(app.cfg.find_history[0].pattern, "*.log");
        assert_eq!(app.cfg.find_history[0].root, app.cwd);
        // 결과 화면을 닫고 Alt-F 로 기록을 연다.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert!(
            matches!(&app.modal, Modal::FindHistory(st) if st.entries.len() == 1),
            "Alt-F 는 기록 목록을 연다"
        );
        // Enter 로 같은 조건을 다시 실행한다.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.modal {
            Modal::FindResults(st) => {
                assert_eq!(st.pattern, "*.log");
                assert_eq!(st.root, app.cwd);
            }
            _ => panic!("Enter 는 그 찾기를 다시 실행한다"),
        }
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    /// 폴더 고르기 창을 연다(복사 대상 선택).
    fn open_picker(app: &mut App) {
        // 실제 new_choose_dir 와 같게 현재 폴더를 펼쳐 둔다.
        let mut tree = app.mcd_state(&app.cwd);
        tree.expand_here();
        app.modal = Modal::ChooseDir(ChooseDirState {
            anchored: true,
            mode: ChooseDirMode::Copy,
            sources: vec![app.cwd.join("a.txt")],
            tree,
            focus: DirFocus::Tree,
            input: String::new(),
            cursor: 0,
            back: None,
        });
    }

    /// 폴더 고르기 창의 트리에서 F7 로 새 폴더를 만들고 고르기 창으로 돌아온다.
    /// 진행 중인 작업이 끝날 때까지 폴링한다(테스트용).
    fn finish_task(app: &mut App) {
        let start = std::time::Instant::now();
        while app.task.is_some() && start.elapsed() < std::time::Duration::from_secs(5) {
            app.poll_task();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app.poll_task();
        assert!(app.task.is_none(), "작업이 끝나야 한다");
    }

    /// 고르기 창 트리에서 경로 하나를 선택한다(테스트용 — 터미널 폭에 기대지 않는다).
    fn select_in_picker(app: &mut App, path: &std::path::Path) {
        let Modal::ChooseDir(st) = &mut app.modal else {
            panic!("고르기 창이 열려 있어야 한다");
        };
        let rows = st.tree.visible();
        let idx = rows
            .iter()
            .position(|r| r.path == path)
            .unwrap_or_else(|| panic!("트리에 없는 경로: {}", path.display()));
        st.tree.sel = idx;
    }

    /// 고르기 창이 '돌아갈 화면'을 스스로 들고 있어, 트리 작업(F7) 뒤 Esc 로 그 화면에 돌아간다.
    #[test]
    fn picker_keeps_its_back_screen_across_tree_operations() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("ndir_pickback_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dst")).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        open_picker(&mut app);
        // 압축 보기 대신 아무 모달이나 '원래 화면'으로 지정한다(기전은 같다).
        if let Modal::ChooseDir(st) = &mut app.modal {
            st.back = Some(Box::new(Modal::Qcd(QcdState {
                sel: 1,
                picking: false,
            })));
        }
        select_in_picker(&mut app, &dir);
        app.handle_key(KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE));
        for ch in ["n", "e", "w"] {
            app.handle_key(KeyEvent::new(
                KeyCode::Char(ch.chars().next().unwrap()),
                KeyModifiers::NONE,
            ));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(dir.join("new").is_dir(), "폴더가 만들어졌다");
        assert!(
            matches!(app.modal, Modal::ChooseDir(_)),
            "고르기 창으로 돌아온다"
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        match &app.modal {
            Modal::Qcd(st) => assert_eq!(st.sel, 1, "원래 화면으로 돌아간다"),
            _ => panic!("원래 화면(back)으로 돌아가야 한다"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F8 로 현재 폴더(또는 그 조상)를 지우려 하면 창을 닫지 않고 이유를 보여 준다.
    #[test]
    fn picker_f8_protects_the_current_folder() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("ndir_pickprot_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let mut app = App::new(Config::default(), Some(dir.join("sub")));
        open_picker(&mut app);
        // 현재 폴더(sub) 자신 → 보호: 창 유지 + 이유 표시
        select_in_picker(&mut app, &dir.join("sub"));
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        match &mut app.modal {
            Modal::ChooseDir(st) => {
                assert!(dir.join("sub").is_dir(), "폴더는 그대로");
                let msg = st.tree.active_status().unwrap_or_default().to_string();
                assert!(msg.contains("Cannot delete"), "이유를 보여 준다: {msg}");
            }
            _ => panic!("고르기 창이 닫히면 안 된다"),
        }
        // 조상(dir)도 같다.
        let Modal::ChooseDir(st) = &mut app.modal else {
            unreachable!()
        };
        let rows = st.tree.visible();
        if let Some(idx) = rows.iter().position(|r| r.path == dir) {
            st.tree.sel = idx;
            app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
            assert!(matches!(app.modal, Modal::ChooseDir(_)), "조상도 창 유지");
            assert!(dir.is_dir(), "조상은 그대로");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 지우지 못한 항목이 있으면 실패로 보고한다(성공 메시지로 속이지 않는다).
    #[test]
    #[cfg(unix)]
    fn picker_f8_reports_a_failed_delete() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ndir_pickfail_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("locked/inner")).unwrap();
        std::fs::write(dir.join("locked/inner/x.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.cfg.confirm_delete = false;
        app.cfg.delete_to_trash = false;
        open_picker(&mut app);
        select_in_picker(&mut app, &dir.join("locked"));
        // 부모 폴더를 읽기 전용으로 만들어 삭제가 실패하게 한다.
        let mut perms = std::fs::metadata(&dir).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(&dir, perms).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        finish_task(&mut app);
        // 권한 복구(정리 가능하게).
        let mut perms = std::fs::metadata(&dir).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&dir, perms).unwrap();
        assert!(dir.join("locked").exists(), "실패했으니 남아 있어야 한다");
        let shown = format!("{}", app.status);
        assert!(shown.contains("failed"), "실패로 표시: {shown}");
        assert!(
            !shown.starts_with("Permanently deleted 1"),
            "성공으로 속이지 않는다: {shown}"
        );
        // 고르기 창(또는 오류 창) 이 살아 있다 — 오류 창이면 Esc 로 고르기 창으로.
        if matches!(app.modal, Modal::Message(_)) {
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }
        assert!(
            matches!(app.modal, Modal::ChooseDir(_)),
            "고르기 창으로 돌아온다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 삭제 확인을 끈 상태에서도 F8 뒤 고르기 창이 유지되고 항목이 지워진다.
    #[test]
    fn picker_f8_without_confirm_deletes_and_keeps_the_picker() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("ndir_picknoq_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub/inner")).unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.cfg.confirm_delete = false;
        app.cfg.delete_to_trash = false;
        open_picker(&mut app);
        select_in_picker(&mut app, &dir.join("sub"));
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        assert!(app.task.is_some(), "삭제는 워커가 한다");
        finish_task(&mut app);
        assert!(matches!(app.modal, Modal::ChooseDir(_)), "고르기 창 유지");
        assert!(!dir.join("sub").exists(), "항목이 지워진다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choose_dir_tree_creates_a_folder_with_f7() {
        let dir = std::env::temp_dir().join(format!("ndir_pickmkdir_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dst")).unwrap();
        std::fs::write(dir.join("f.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.join("dst")));
        app.cwd = dir.join("dst");
        app.refresh();
        open_picker(&mut app);
        let key =
            |app: &mut App, c: crossterm::event::KeyCode, m: crossterm::event::KeyModifiers| {
                app.handle_key(crossterm::event::KeyEvent::new(c, m));
            };
        // 트리에서 `dst` 를 고르고 F7 → New directory 입력창
        select_in_picker(&mut app, &dir.join("dst"));
        key(
            &mut app,
            crossterm::event::KeyCode::F(7),
            crossterm::event::KeyModifiers::NONE,
        );
        match &app.modal {
            Modal::Input(st) => assert_eq!(st.title, "New directory"),
            _ => panic!("폴더 이름 입력창이 열려야 한다"),
        }
        for ch in ["n", "e", "w"] {
            key(
                &mut app,
                crossterm::event::KeyCode::Char(ch.chars().next().unwrap()),
                crossterm::event::KeyModifiers::NONE,
            );
        }
        key(
            &mut app,
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        );
        assert!(dir.join("dst/new").is_dir(), "새 폴더가 만들어진다");
        match &app.modal {
            Modal::ChooseDir(st) => {
                assert_eq!(
                    st.tree.selected_path().as_deref(),
                    Some(dir.join("dst/new").as_path()),
                    "만든 폴더가 선택된다"
                );
            }
            _ => panic!("고르기 창으로 돌아와야 한다"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 폴더 고르기 창에서 F6 이름 변경·F8 삭제도 NCD 처럼 동작한다.
    #[test]
    fn choose_dir_tree_renames_and_deletes() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("ndir_pickdel_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dst/gone")).unwrap();
        std::fs::write(dir.join("f.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.join("dst")));
        app.refresh();
        open_picker(&mut app);
        // 현재 폴더(dst)를 펼쳐 `gone` 을 보이게 한 뒤 그 항목을 고른다(환경에 기대지 않게).
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        select_in_picker(&mut app, &dir.join("dst/gone"));
        app.handle_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE));
        match &app.modal {
            Modal::Input(st) => assert_eq!(st.title, "Rename"),
            _ => panic!("Rename 입력창이 열려야 한다"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
        for ch in ["k", "e", "p", "t"] {
            app.handle_key(KeyEvent::new(
                KeyCode::Char(ch.chars().next().unwrap()),
                KeyModifiers::NONE,
            ));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            dir.join("dst/kept").is_dir(),
            "이름이 바뀐다: {:?}",
            std::fs::read_dir(dir.join("dst"))
                .map(|rd| rd.flatten().map(|e| e.file_name()).collect::<Vec<_>>())
        );
        // F8 → 확인창 → Enter(예) → 삭제되고 고르기 창으로 돌아온다
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        match &app.modal {
            Modal::Confirm(_) => {}
            _ => panic!("삭제 확인창이 열려야 한다"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        finish_task(&mut app);
        assert!(!dir.join("dst/kept").exists(), "삭제된다");
        assert!(
            matches!(app.modal, Modal::ChooseDir(_)),
            "고르기 창으로 돌아온다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn picker_blinks_the_cursor_only_in_the_target_line() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("pickercursor");
        open_picker(&mut app);
        // 트리에 포커스가 있는 동안에는 커서를 보이지 않는다.
        assert!(!app.modal_has_cursor(), "트리 포커스에서는 커서를 숨긴다");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(app.modal_has_cursor(), "Target 으로 옮기면 커서가 보인다");
        app.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert!(!app.modal_has_cursor(), "다시 트리로 오면 커서를 숨긴다");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn picker_typing_lands_in_target_only_after_tab() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("pickerfocus");
        open_picker(&mut app);
        // 트리에 포커스가 있을 때 글자를 눌러도 Target 은 비어 있어야 한다.
        for ch in "/tmp".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        match &app.modal {
            Modal::ChooseDir(st) => {
                assert_eq!(st.focus, DirFocus::Tree);
                assert!(
                    st.input.is_empty(),
                    "트리 포커스에서는 Target 에 입력되지 않는다"
                );
            }
            _ => panic!("폴더 고르기 창"),
        }
        // Tab 으로 Target 으로 옮긴 뒤에는 입력된다.
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        for ch in "/tmp".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        match &app.modal {
            Modal::ChooseDir(st) => {
                assert_eq!(st.focus, DirFocus::Input);
                assert_eq!(st.input, "/tmp");
            }
            _ => panic!("폴더 고르기 창"),
        }
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn picker_enter_uses_tree_selection_until_target_is_focused() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("pickerenter");
        // 트리 항목은 cwd 에서 바로 만든 경로다 — 시스템 경로 형식을 그대로 쓴다
        // (Windows 의 canonicalize `\\?\` 접두사가 붙지 않게).
        let sub = app.cwd.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        open_picker(&mut app);
        // 트리에서 cwd 를 펼치고 첫 폴더(sub)로 이동한다.
        match &mut app.modal {
            Modal::ChooseDir(st) => st.tree.expand_here(),
            _ => unreachable!(),
        }
        // 선택한 폴더(sub)에서 Enter → 그 폴더로 복사가 시작된다.
        if let Modal::ChooseDir(st) = &mut app.modal {
            st.tree.expand_here();
        }
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        let picked = match &app.modal {
            Modal::ChooseDir(st) => st.tree.selected_path(),
            _ => None,
        };
        assert_eq!(picked.as_deref(), Some(sub.as_path()), "트리 선택은 sub");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.task.is_some(), "트리 선택으로 작업이 시작된다");
        assert_eq!(
            app.cfg.recent_dest.first(),
            Some(&sub),
            "대상 폴더가 기록된다"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn picker_enter_in_target_uses_the_typed_path() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("pickertarget");
        let typed = std::fs::canonicalize(&app.cwd).unwrap().join("typed");
        std::fs::create_dir_all(&typed).unwrap();
        open_picker(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        for ch in typed.to_string_lossy().chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.task.is_some(), "Target 입력으로 작업이 시작된다");
        assert_eq!(
            app.cfg.recent_dest.first(),
            Some(&typed),
            "입력한 경로가 대상"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn alt_f_opens_history_instead_of_jumping() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("altf");
        // Alt-F 는 'f' 점프가 아니라 찾기 기록이어야 한다(기록이 없으면 안내만).
        app.status.clear();
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert!(
            app.status.contains("find history"),
            "Alt-F 는 점프하지 않는다: {}",
            app.status
        );
        assert!(matches!(app.modal, Modal::None));
        // 기록이 있으면 목록이 열린다.
        app.cfg.push_find(crate::config::FindHistoryEntry {
            pattern: "*.log".to_string(),
            text: String::new(),
            root: app.cwd.clone(),
            at: 1,
            hits: 2,
        });
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert!(
            matches!(&app.modal, Modal::FindHistory(st) if st.entries.len() == 1),
            "Alt-F 는 기록 목록을 연다"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn qcd_number_keys_jump_or_pick() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("qcdnum");
        app.cfg.qcd = vec![None; 10];
        let first = std::fs::canonicalize(&app.cwd).unwrap().join("one");
        std::fs::create_dir_all(&first).unwrap();
        app.cfg.qcd[0] = Some(first.clone());
        app.save_qcd();
        // 1번(채워짐) → 숫자 '1' 로 바로 이동.
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert_eq!(app.cwd, first, "숫자 1 = 1번 칸으로 이동");
        assert!(matches!(app.modal, Modal::None), "이동하면 창은 닫힌다");
        // 3번(빈 칸) → 숫자 '3' 으로 폴더 선택창.
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
        assert!(
            matches!(&app.modal, Modal::Mcd(st) if st.pick),
            "빈 칸은 NCD 선택 모드"
        );
        assert!(
            matches!(app.return_modal.as_deref(), Some(Modal::Qcd(q)) if q.sel == 2 && q.picking),
            "3번 칸에 저장할 준비"
        );
        // 0 은 10번 칸이다.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.open_qcd();
        app.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE));
        assert!(
            matches!(&app.modal, Modal::Mcd(_)) || matches!(app.modal, Modal::None),
            "0 은 10번 칸(빈 칸이므로 선택기 또는 닫힘)"
        );
        let _ = std::fs::remove_dir_all(app.cwd.parent().unwrap_or(&app.cwd));
    }

    #[test]
    fn qcd_assign_saves_the_current_folder() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("qcdassign");
        app.cfg.qcd = vec![None; 10];
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert_eq!(
            app.cfg.qcd[0].as_ref(),
            Some(&app.cwd),
            "a = 현재 폴더 지정"
        );
        assert!(matches!(app.modal, Modal::Qcd(_)), "창은 열린 채로 둔다");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn qcd_empty_slot_enter_opens_the_folder_picker_and_stores() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("qcdpick");
        app.cfg.qcd = vec![None; 10];
        let sub = app.cwd.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        // 빈 칸에서 Enter → NCD 선택 모드가 열린다.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(&app.modal, Modal::Mcd(st) if st.pick),
            "빈 칸 Enter 는 NCD 선택 모드"
        );
        assert!(
            matches!(app.return_modal.as_deref(), Some(Modal::Qcd(q)) if q.picking),
            "돌아갈 QCD 창을 기억한다"
        );
        // 트리에서 하위 폴더(sub)를 골라 Enter → 이동하지 않고 칸에 저장하고 QCD 로 돌아온다.
        match &mut app.modal {
            Modal::Mcd(st) => {
                let rows = st.visible();
                let at = rows
                    .iter()
                    .position(|r| r.path == sub)
                    .expect("트리에 sub 가 보인다");
                st.sel = at;
            }
            _ => panic!("NCD 선택 모드"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.cfg.qcd[0].as_ref(), Some(&sub), "고른 폴더가 저장된다");
        assert!(matches!(app.modal, Modal::Qcd(_)), "QCD 창으로 돌아온다");
        // 채워진 칸에서 Enter → 그 폴더로 이동한다.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.cwd, sub, "채워진 칸은 이동");
        assert!(matches!(app.modal, Modal::None));
        let _ = std::fs::remove_dir_all(app.cwd.parent().unwrap());
    }

    #[test]
    fn ctrl_q_opens_qcd_on_every_platform() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("ctrlq");
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        assert!(
            matches!(app.modal, Modal::Qcd(_)),
            "Ctrl-Q 는 QCD 를 연다(F11 과 같음, 플랫폼 무관)"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn ctrl_n_and_ctrl_t_create_a_folder_and_a_file() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("newitems");
        // Ctrl-N → 폴더 이름 입력 → Enter.
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert!(
            matches!(&app.modal, Modal::Input(st) if matches!(st.kind, InputKind::Mkdir { .. })),
            "Ctrl-N 은 폴더 이름 입력창"
        );
        for ch in "newdir".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.cwd.join("newdir").is_dir(), "폴더가 만들어져야 한다");
        // Ctrl-T → 파일 이름 입력 → Enter.
        app.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        assert!(
            matches!(&app.modal, Modal::Input(st) if matches!(st.kind, InputKind::NewFile { .. })),
            "Ctrl-T 는 파일 이름 입력창"
        );
        for ch in "notes.txt".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let made = app.cwd.join("notes.txt");
        assert!(made.is_file(), "파일이 만들어져야 한다");
        assert_eq!(std::fs::metadata(&made).unwrap().len(), 0, "빈 파일");
        // 같은 이름을 다시 만들면 덮어쓰지 않고 알린다.
        app.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        for ch in "notes.txt".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.status.contains("Already exists"), "{}", app.status);
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn ctrl_a_selects_all_and_ctrl_u_is_gone() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("selectall");
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert!(
            app.marked.is_empty(),
            "Ctrl-U 는 더 이상 전체 선택이 아니다"
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(!app.marked.is_empty(), "Ctrl-A = 전체 선택");
        // 한 번 더 누르면 해제된다.
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(app.marked.is_empty(), "Ctrl-A 를 다시 누르면 전체 해제");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn ctrl_z_opens_the_zip_name_box() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("zipname");
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        match &app.modal {
            Modal::Input(st) => {
                assert!(matches!(st.kind, InputKind::ZipName { .. }));
                assert_eq!(st.text, "a.zip", "첫 항목 이름에서 딴 기본 이름");
            }
            _ => panic!("Ctrl-Z 는 압축 이름 입력창을 연다"),
        }
        // Esc 로 닫으면 아무 일도 일어나지 않는다.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        assert!(app.task.is_none());
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    /// zip 하나를 만들고 그 경로를 돌려준다.
    fn make_zip(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ndir_zip_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pack.zip");
        let file = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("one.txt", opts).unwrap();
        std::io::Write::write_all(&mut zw, b"hello").unwrap();
        zw.finish().unwrap();
        (dir, path)
    }

    #[test]
    fn zip_viewer_e_picks_a_folder_and_esc_returns() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (dir, path) = make_zip("viewer");
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.modal = Modal::Zip(crate::viewer::ZipState::open(&path).unwrap());
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        match &app.modal {
            Modal::ChooseDir(st) => {
                assert!(
                    matches!(st.mode, ChooseDirMode::ExtractZip { .. }),
                    "e 는 zip 풀기용 폴더 선택창을 연다"
                );
            }
            _ => panic!("e 는 폴더 선택창을 연다"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            matches!(app.modal, Modal::Zip(_)),
            "Esc 는 압축 내용 화면으로 돌아간다"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 풀 자리에 같은 이름이 있으면 복사와 같은 충돌 창이 뜬다.
    #[test]
    fn extracting_over_an_existing_file_opens_the_conflict_window() {
        let (dir, path) = make_zip("extractask");
        std::fs::write(dir.join("one.txt"), "mine").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.start_extract(path, Vec::new(), None);
        match &mut app.modal {
            Modal::ChooseDir(st) => {
                st.focus = DirFocus::Input;
                st.input = dir.display().to_string();
            }
            _ => panic!("폴더 고르기 창이 열려야 한다"),
        }
        app.choose_dir_accept();
        let pump = |app: &mut App, done: fn(&App) -> bool| {
            for _ in 0..500 {
                app.poll_task();
                if done(app) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("작업이 끝나지 않는다: {}", app.status);
        };
        pump(&mut app, |a| matches!(a.modal, Modal::Conflict(_)));
        if let Modal::Conflict(st) = &app.modal {
            st.reply.send(crate::task::ConflictChoice::Skip).unwrap();
        }
        app.modal = Modal::None;
        pump(&mut app, |a| a.task.is_none());
        assert_eq!(std::fs::read(dir.join("one.txt")).unwrap(), b"mine");
        assert!(app.status.starts_with("Extract"), "{}", app.status);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_e_on_a_zip_picks_a_folder_and_esc_returns_to_the_list() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let (dir, _path) = make_zip("extract");
        std::fs::write(dir.join("note.txt"), "x").unwrap();
        let mut app = App::new(Config::default(), Some(dir.clone()));
        let idx = app
            .view
            .iter()
            .position(|i| app.all[*i].name == "pack.zip")
            .expect("pack.zip 이 목록에 있다");
        app.sel = idx;
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert!(
            matches!(&app.modal, Modal::ChooseDir(st) if matches!(st.mode, ChooseDirMode::ExtractZip { .. })),
            "Ctrl-E 는 그 zip 의 풀기 폴더를 묻는다"
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            matches!(app.modal, Modal::None),
            "Esc 는 파일 목록으로 돌아온다"
        );
        // zip 이 아닌 항목에서는 안내만 한다.
        let idx = app
            .view
            .iter()
            .position(|i| !app.all[*i].is_parent && app.all[*i].ext != "zip")
            .expect("다른 파일이 있다");
        app.sel = idx;
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, Modal::None));
        assert!(
            app.status.contains(".zip"),
            "zip 이 아니면 안내: {}",
            app.status
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 두 폴더(first, second)를 만들고 first 에서 시작하는 App 을 준비한다.
    fn two_folder_app(tag: &str) -> (App, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("ndir_toggle_{tag}_{}", std::process::id()));
        let first = base.join("first");
        let second = base.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let first = std::fs::canonicalize(&first).unwrap();
        let second = std::fs::canonicalize(&second).unwrap();
        (
            App::new(Config::default(), Some(first.clone())),
            first,
            second,
        )
    }

    /// Ghostty(kitty 플래그 8)에서 Shift+8 이 `Char('8')+SHIFT` 로 와도 이름 칸에 `*` 가 들어간다.
    #[test]
    fn list_shift_slash_opens_the_filter() {
        let dir = std::env::temp_dir().join(format!("ndir_shiftfilter_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('/'),
            crossterm::event::KeyModifiers::SHIFT,
        ));
        match &app.modal {
            Modal::Input(st) => assert_eq!(st.title, "Filter (ESC to cancel)", "필터 창이 열린다"),
            _ => panic!("입력 창이 열려 있어야 한다"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_plain_slash_opens_the_command() {
        let dir = std::env::temp_dir().join(format!("ndir_plainslash_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('/'),
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.modal {
            Modal::Input(st) => assert_eq!(st.title, "Command", "명령 창이 열린다"),
            _ => panic!("입력 창이 열려 있어야 한다"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_name_field_accepts_a_star_typed_with_shift() {
        let dir = std::env::temp_dir().join(format!("ndir_findstar_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::new(Config::default(), Some(dir.clone()));
        app.open_find();
        assert!(app.is_text_entry(), "찾기 창은 글자 입력 창이다");
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('8'),
            crossterm::event::KeyModifiers::SHIFT,
        ));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('.'),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('l'),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('o'),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('g'),
            crossterm::event::KeyModifiers::NONE,
        ));
        match &app.modal {
            Modal::Find(st) => assert_eq!(st.pattern, "*.log", "Shift+8 이 * 로 들어간다"),
            _ => panic!("찾기 창이 열려 있어야 한다"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_folder_is_remembered_in_the_settings() {
        let dir = std::env::temp_dir().join(format!("ndir_tabdir_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        // 설정 파일에 남는지(직렬화) 확인한다 — 실제 파일은 건드리지 않는다.
        let mut cfg = Config::default();
        cfg.tab_dir = Some(dir.join("b"));
        let text = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back.tab_dir.as_deref(), Some(dir.join("b").as_path()));
        // 다음 실행에서 복원되어 Tab 이 바로 그 폴더로 간다.
        let mut app = App::new(back, Some(dir.join("a")));
        assert_eq!(app.alt_dir.as_deref(), Some(dir.join("b").as_path()));
        app.toggle_dir();
        assert_eq!(app.cwd, dir.join("b"), "복원된 짝으로 이동");
        assert_eq!(
            app.alt_dir.as_deref(),
            Some(dir.join("a").as_path()),
            "되돌아올 짝도 유지"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn toggle_dir_alternates_between_two_folders() {
        let (mut app, first, second) = two_folder_app("swap");
        app.chdir(second.clone());
        app.alt_dir = Some(first.clone());
        app.toggle_dir();
        assert_eq!(app.cwd, first, "첫 Tab 은 짝 폴더로 이동");
        assert_eq!(
            app.alt_dir.as_ref(),
            Some(&second),
            "원래 폴더가 새 짝이 된다"
        );
        app.toggle_dir();
        assert_eq!(app.cwd, second, "다시 Tab 하면 원래 폴더로 돌아온다");
        let _ = std::fs::remove_dir_all(app.cwd.parent().unwrap());
    }

    #[test]
    fn chdir_to_pick_remembers_the_previous_folder() {
        let (mut app, first, second) = two_folder_app("pick");
        app.chdir_to_pick(second.clone());
        assert_eq!(app.cwd, second);
        assert_eq!(app.alt_dir.as_ref(), Some(&first));
        assert!(
            app.status.contains("Folder:"),
            "상태 표시줄에 이동 결과를 남긴다"
        );
        let _ = std::fs::remove_dir_all(app.cwd.parent().unwrap());
    }

    #[test]
    fn first_tab_opens_the_folder_picker() {
        let (mut app, _first, _second) = two_folder_app("open");
        app.toggle_dir();
        match &app.modal {
            Modal::Mcd(st) => assert!(st.pick, "짝 폴더가 없으면 선택 모드로 연다"),
            _ => panic!("짝 폴더가 없으면 NCD 가 열려야 한다"),
        }
        let _ = std::fs::remove_dir_all(app.cwd.parent().unwrap());
    }

    #[test]
    fn hotkey_and_qcd_are_saved_at_once_and_reread_when_opened() {
        let mut app = demo_app("reloadcfg");
        app.apply_input(&crate::app::InputKind::Hotkey(2), "notepad %F");
        assert_eq!(
            Config::load().hotkeys[2],
            "notepad %F",
            "펑션키는 입력하는 그 시점에 저장된다"
        );
        // 다른 인스턴스가 디스크의 펑션키·QCD 를 바꾼 뒤 창을 열면 최신 값을 읽는다.
        let mut disk = Config::load();
        disk.hotkeys[2] = "code %D".to_string();
        disk.qcd[0] = Some(app.cwd.clone());
        let _ = disk.save();
        app.cfg.hotkeys[2].clear();
        app.cfg.qcd = vec![None; 10];
        app.open_settings();
        assert_eq!(
            app.cfg.hotkeys[2], "code %D",
            "설정 창을 열 때 디스크에서 다시 읽는다"
        );
        app.open_qcd();
        assert_eq!(
            app.cfg.qcd[0].as_ref(),
            Some(&app.cwd),
            "QCD 창을 열 때 디스크에서 다시 읽는다"
        );
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn quit_while_a_task_runs_asks_for_confirmation() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let mut app = demo_app("quittask");
        let (_tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        app.task = Some(TaskHandle {
            title: "Upload".to_string(),
            rx,
            cancel: Arc::clone(&cancel),
            done: 0,
            total: 10,
            done_bytes: 5,
            total_bytes: 10,
            current: String::new(),
            file_bytes: (0, 0),
        });

        // Ctrl-X → 바로 종료하지 않고 진행 중인 작업을 알리는 확인창을 띄운다.
        // (main 의 handle_quit_key 가 Ctrl-X 를 받아 request_quit 을 부른다.)
        assert!(!app.request_quit());
        assert!(!app.should_quit, "작업 중에는 확인 없이 종료하지 않는다");
        match &app.modal {
            Modal::Confirm(st) => {
                assert!(st.message.contains("Upload"), "{}", st.message);
                assert!(st.message.contains("50%"), "{}", st.message);
                assert!(st.message.contains("Task in progress"), "{}", st.message);
            }
            _ => panic!("종료 확인창이어야 한다"),
        }

        // Esc → 확인창만 닫히고 작업은 계속된다.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        assert!(!app.should_quit);
        assert!(!cancel.load(Ordering::Relaxed), "취소는 아직 하지 않는다");

        // 다시 Ctrl-X → Enter → 작업을 취소하고 종료한다.
        assert!(!app.request_quit());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.should_quit, "확인하면 종료한다");
        assert!(cancel.load(Ordering::Relaxed), "진행 중인 작업을 취소한다");
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    #[test]
    fn ctrl_x_quits_at_once_when_nothing_is_running() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = demo_app("quickquit");
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        assert!(app.should_quit, "진행 중인 작업이 없으면 바로 종료");
        assert!(matches!(app.modal, Modal::None));
        let _ = std::fs::remove_dir_all(app.cwd);
    }

    /// 실행 비트가 붙은 글 파일은 Enter 로 실행되지 않고 내용이 보인다. 스크립트는 실행된다.
    #[test]
    #[cfg(unix)]
    fn enter_shows_text_files_with_the_execute_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ndir_enterexec_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, content, runs) in [
            ("notes.txt", "touch INJECTED", false),
            ("noext", "touch INJECTED", false),
            ("tool", "#!/bin/sh\n", true),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, content).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            let mut app = App::new(Config::default(), Some(dir.clone()));
            app.sel = (0..app.view.len())
                .find(|i| {
                    app.sel = *i;
                    app.current_entry().is_some_and(|e| e.name == name)
                })
                .unwrap();
            app.open_current();
            assert_eq!(app.run_request.is_some(), runs, "{name}");
            assert_eq!(matches!(app.modal, Modal::View(_)), !runs, "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
