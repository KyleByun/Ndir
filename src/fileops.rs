use std::fs;
use std::path::{Path, PathBuf};

use crate::app::{
    App, ChooseDirMode, ChooseDirState, ConfirmAction, ConfirmState, DirFocus, InputKind,
    InputState, MenuAction, Modal, QcdState,
};
use crate::fsutil::{self, SortKey};
use crate::task;
use crate::viewer::{ViewState, ZipState};

impl App {
    /// 복사/이동 대상을 고르는 창을 연다.
    pub fn start_transfer(&mut self, move_mode: bool) {
        let sources = self.sources();
        if sources.is_empty() {
            self.status = "Nothing selected".to_string();
            return;
        }
        let mode = if move_mode {
            ChooseDirMode::Move
        } else {
            ChooseDirMode::Copy
        };
        self.modal = Modal::ChooseDir(self.new_choose_dir(mode, sources, None));
        self.return_modal = None;
    }

    /// zip 을 풀 대상 폴더를 고르는 창을 연다.
    /// `back` 이 있으면 Esc 로 그 화면(압축 내용 보기 등)에 돌아간다.
    pub fn start_extract(&mut self, archive: PathBuf, selected: Vec<String>, back: Option<Modal>) {
        let mode = ChooseDirMode::ExtractZip { archive, selected };
        self.modal = Modal::ChooseDir(self.new_choose_dir(mode, Vec::new(), back.map(Box::new)));
        self.return_modal = None;
    }

    /// 폴더 고르기 창의 처음 상태 — 현재 폴더에서 시작하는 트리, 포커스는 트리.
    /// 현재 폴더를 펼쳐 두어 그 아래 폴더가 바로 보이게 한다.
    pub fn new_choose_dir(
        &self,
        mode: ChooseDirMode,
        sources: Vec<PathBuf>,
        back: Option<Box<Modal>>,
    ) -> ChooseDirState {
        let mut tree = self.mcd_state(&self.cwd.clone());
        tree.expand_here();
        ChooseDirState {
            anchored: true,
            mode,
            sources,
            tree,
            focus: DirFocus::Tree,
            input: String::new(),
            cursor: 0,
            back,
        }
    }

    /// 고르기 창을 닫고 원래 화면(압축 보기 등)으로 돌아간다.
    pub fn close_choose_dir(&mut self, back: Option<Box<Modal>>) {
        self.return_modal = None;
        self.modal = match back {
            Some(m) => *m,
            None => Modal::None,
        };
    }

    /// Ctrl-Z: 지금 고른 항목을 zip 하나로 묶는다. 이름 입력창을 띄운다.
    pub fn begin_zip_create(&mut self) {
        let sources = self.sources();
        if sources.is_empty() {
            self.status = "Nothing selected".to_string();
            return;
        }
        let name = default_zip_name(&sources);
        self.return_modal = None;
        self.open_input(InputKind::ZipName { sources }, "Archive name", &name);
    }

    /// Ctrl-E: 목록에서 고른 zip 파일의 압축을 풀 폴더를 고른다.
    pub fn begin_zip_extract_current(&mut self) {
        let Some(entry) = self.current_entry().cloned() else {
            return;
        };
        if entry.is_dir || entry.ext != "zip" {
            self.status = "Ctrl-E extracts a .zip file".to_string();
            return;
        }
        self.start_extract(entry.path, Vec::new(), None);
    }

    /// 선택한 대상으로 실제 작업(복사/이동/압축 풀기)을 시작한다.
    /// 지금 포커스가 있는 쪽을 쓴다 — 트리면 그 폴더, Target 이면 입력한 경로.
    pub fn choose_dir_accept(&mut self) {
        let Modal::ChooseDir(st) = &mut self.modal else {
            return;
        };
        let typed = st.input.trim().to_string();
        let dest = if st.focus == DirFocus::Input && !typed.is_empty() {
            Some(fsutil::resolve_path(&self.cwd, &typed))
        } else {
            st.tree.selected_path()
        };
        let Some(dest) = dest else {
            self.status = "Select a target folder".to_string();
            return;
        };
        if !dest.is_dir() {
            self.status = format!("Not a directory: {}", dest.display());
            return;
        }
        let mode = st.mode.clone();
        if let ChooseDirMode::ExtractZip { archive, selected } = mode {
            self.extract_zip_to(&archive, &selected, &dest);
            return;
        }
        if let ChooseDirMode::CompareFolder { source } = mode {
            self.modal = Modal::None;
            self.local_compare_folders(source, dest);
            return;
        }
        if let ChooseDirMode::ComparePickFile { source } = mode {
            // 고른 폴더의 파일 목록에서 비교 대상을 고르게 한다(그 폴더를 연다).
            self.open_file_compare_pick(&source, &dest);
            return;
        }
        let move_mode = matches!(mode, ChooseDirMode::Move);
        // 같은 폴더로의 복사는 허용하고 _1, _2 이름을 자동으로 붙인다.
        // 이동은 자기 자신을 옮길 수 없으므로 제외하고, 디렉토리를 자기 하위로 옮기는 것도 막는다.
        let sources: Vec<PathBuf> = st
            .sources
            .iter()
            .filter(|src| {
                if move_mode {
                    let name = src.file_name().map(PathBuf::from).unwrap_or_default();
                    dest.join(&name) != **src && !(src.is_dir() && dest.starts_with(src))
                } else {
                    !(src.is_dir() && dest.starts_with(src))
                }
            })
            .cloned()
            .collect();
        if sources.is_empty() {
            self.status = if move_mode {
                "Cannot move a folder into itself or onto itself".to_string()
            } else {
                "Cannot copy a folder into itself".to_string()
            };
            return;
        }
        self.cfg.push_recent(&dest);
        self.save_recent_dest();
        self.task = Some(task::spawn_transfer(sources, dest.clone(), move_mode));
        self.marked.clear();
        self.status = format!(
            "{} started: {}",
            if move_mode { "Move" } else { "Copy" },
            dest.display()
        );
        self.modal = Modal::None;
    }

    /// zip 을 지정한 폴더에 푼다(선택이 비면 전체).
    fn extract_zip_to(&mut self, archive: &Path, selected: &[String], dest: &Path) {
        let Ok(zip) = ZipState::open(archive) else {
            self.open_message("Cannot open archive", &archive.display().to_string());
            return;
        };
        let mut zip = zip;
        zip.marked = selected.iter().cloned().collect();
        match zip.extract_marked(dest) {
            Ok(n) => {
                self.status = format!(
                    "Extracted {n} file(s) from {} into {}",
                    archive.display(),
                    dest.display()
                );
                self.return_modal = None;
                self.modal = Modal::None;
                self.refresh();
            }
            Err(e) => {
                self.status = format!("Extract failed: {e}");
                self.return_modal = None;
                self.modal = Modal::None;
            }
        }
    }
    /// 삭제 확인 후 백그라운드 작업을 시작한다.
    /// permanent=false 면 휴지통으로 이동한다(설정으로 기본값 결정).
    pub fn confirm_and_delete(&mut self, paths: Vec<PathBuf>, mcd: bool) {
        self.confirm_and_delete_impl(paths, mcd, false);
    }

    /// Shift-Del: 확인 창 없이 즉시 영구 삭제한다.
    pub fn delete_now(&mut self, paths: Vec<PathBuf>, mcd: bool) {
        if paths.is_empty() {
            self.status = "Nothing selected".to_string();
            return;
        }
        if paths.iter().any(|p| self.cwd.starts_with(p)) {
            self.status = "Cannot delete the current directory or its parents".to_string();
            return;
        }
        if mcd {
            self.delete_in_tree(paths, true);
            return;
        }
        self.do_delete(paths, true);
    }

    /// 트리(NCD·목적지 고르기) 안에서 지운다.
    ///
    /// 삭제는 **워커 스레드**가 한다(큰 폴더에서도 화면이 멈추지 않고 Esc 로 취소할 수 있다).
    /// 끝나면 `tree_after_task` 표시를 보고 `restore_tree_after_task` 가 같은 트리로 돌아간다.
    fn delete_in_tree(&mut self, paths: Vec<PathBuf>, permanent: bool) {
        if paths.is_empty() {
            return;
        }
        self.marked.clear();
        // 확인창이 떠 있었다면 닫고 작업 표시로 넘어간다(트리는 return_modal 에 있다).
        if matches!(self.modal, Modal::Confirm(_)) {
            self.modal = Modal::None;
        }
        self.tree_after_task = true;
        self.task = Some(if permanent {
            task::spawn_delete(paths)
        } else {
            task::spawn_trash(paths)
        });
        self.status = if permanent {
            "Deleting...".to_string()
        } else {
            "Moving to Trash...".to_string()
        };
    }

    /// 작업이 끝난 뒤 그 작업을 시작한 트리(NCD·고르기 창)로 돌아간다.
    /// 오류가 있으면 트리 위에 결과 창을 띄우고, 닫으면 트리로 돌아간다.
    pub fn restore_tree_after_task(&mut self, details: &str) {
        self.mcd_rebuild_after(None);
        if !details.is_empty() {
            // 트리 위에 결과 창을 띄우고, 닫으면 트리로 돌아간다.
            let tree = std::mem::replace(&mut self.modal, Modal::None);
            self.open_message_over("Task result", details, tree);
        }
    }

    fn confirm_and_delete_impl(&mut self, paths: Vec<PathBuf>, mcd: bool, permanent: bool) {
        if paths.is_empty() {
            self.status = "Nothing selected".to_string();
            return;
        }
        let permanent = permanent || !self.cfg.delete_to_trash;
        if paths.iter().any(|p| self.cwd.starts_with(p)) {
            self.status = "Cannot delete the current directory or its parents".to_string();
            return;
        }
        if !self.cfg.confirm_delete {
            // 확인창을 끄면 바로 지운다. 트리 안이면 비동기 대신 즉시 지우고
            // 같은 트리를 다시 만들어 돌아온다(고르기 창이 사라지지 않게).
            if mcd {
                self.delete_in_tree(paths, permanent);
            } else {
                self.do_delete(paths, permanent);
            }
            return;
        }
        let names: Vec<String> = paths
            .iter()
            .take(8)
            .map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.display().to_string())
            })
            .collect();
        let mut message = if permanent {
            format!("Permanently delete {} item(s)?", paths.len())
        } else {
            format!("Move {} item(s) to Trash?", paths.len())
        };
        message.push_str("\n\n");
        for n in &names {
            message.push_str("  ");
            message.push_str(n);
            message.push('\n');
        }
        if paths.len() > names.len() {
            message.push_str("  ...\n");
        }
        if permanent {
            message.push_str("\nThis cannot be undone. Directories are removed with all contents.");
        } else {
            message.push_str(
                "\nItems go to the system Trash and can be restored. (Shift-Del = permanent)",
            );
        }
        self.modal = Modal::Confirm(ConfirmState {
            title: if permanent {
                "Confirm permanent delete".to_string()
            } else {
                "Confirm move to Trash".to_string()
            },
            message,
            action: ConfirmAction::Delete {
                paths,
                mcd,
                permanent,
            },
        });
    }

    pub fn do_delete(&mut self, paths: Vec<PathBuf>, permanent: bool) {
        if permanent {
            self.task = Some(task::spawn_delete(paths));
            self.status = "Deleting...".to_string();
        } else {
            self.task = Some(task::spawn_trash(paths));
            self.status = "Moving to Trash...".to_string();
        }
        self.marked.clear();
        self.modal = Modal::None;
    }

    /// 삭제 확인창에서 예를 선택했을 때 실행한다.
    pub fn confirm_accept(&mut self) {
        let action = match &self.modal {
            Modal::Confirm(st) => st.action.clone(),
            _ => return,
        };
        match action {
            ConfirmAction::Delete {
                paths,
                mcd,
                permanent,
            } => {
                if paths.iter().any(|p| self.cwd.starts_with(p)) {
                    self.status = "Cannot delete the current directory or its parents".to_string();
                    self.restore_return_modal();
                    return;
                }
                if mcd {
                    self.delete_in_tree(paths, permanent);
                } else {
                    self.do_delete(paths, permanent);
                }
            }
            ConfirmAction::DeleteServer { name } => {
                let mut list = crate::servers::load();
                list.retain(|s| s.name != name);
                if let Err(e) = crate::servers::save(&list) {
                    self.status = format!("Delete failed: {e}");
                }
                if let Some(back) = self.return_modal.take() {
                    let mut back = *back;
                    if let Modal::Settings(settings) = &mut back {
                        settings.reload_servers();
                        settings.set_status(format!("Deleted: {name}"));
                    }
                    self.modal = back;
                } else {
                    self.modal = Modal::None;
                    self.status = format!("Deleted: {name}");
                }
            }
            ConfirmAction::TrustHostKey { name, fingerprint } => {
                // 사용자가 지문을 확인했다 — 서버에 지문을 저장하고 같은 서버로 다시 연결한다.
                let mut list = crate::servers::load();
                if let Some(slot) = list.iter_mut().find(|s| s.name == name) {
                    slot.host_key = Some(fingerprint.clone());
                    let _ = crate::servers::save(&list);
                }
                self.return_modal = None;
                self.modal = Modal::None;
                if let Some(conn) = self.net_conn.as_mut() {
                    conn.server.host_key = Some(fingerprint);
                }
                self.retry_remote_connect();
            }
            ConfirmAction::NetUpload => {
                self.start_pending_net_upload();
            }
            ConfirmAction::RemoteDelete { paths } => {
                self.modal = Modal::None;
                self.remote_delete_confirmed(paths);
            }
            ConfirmAction::CompareCopy => {
                // 확인했으면 비교 화면으로 돌아가 복사를 시작한다(화면은 그대로 두고 결과만 새로).
                self.restore_return_modal();
                if let Some(req) = self.compare_copy.take() {
                    self.start_compare_copy(req);
                }
            }
            ConfirmAction::DiffSave { side } => {
                self.diff_save_answer(side, true);
            }
            ConfirmAction::Quit => {
                self.cancel_work_for_quit();
                self.should_quit = true;
            }
        }
    }

    /// NCD·폴더 고르기 트리 안에서 작업(이름 변경·생성·삭제)한 뒤 트리를 다시 만든다.
    ///
    /// 돌아갈 화면(`return_modal`)이 무엇이었는지에 따라 그 모양 그대로 다시 연다 —
    /// 폴더 고르기 창이었으면 고르기 창(모드·대상·Target 입력)을 유지한 채 트리만 새로 읽는다.
    fn mcd_rebuild_after(&mut self, focus: Option<&PathBuf>) {
        let focus_path = focus
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| match self.return_modal.as_deref() {
                Some(Modal::Mcd(st)) => st.selected_path(),
                Some(Modal::ChooseDir(st)) => st.tree.selected_path(),
                _ => None,
            })
            .unwrap_or_else(|| self.cwd.clone());
        let previous = self.return_modal.take();
        match previous.map(|m| *m) {
            Some(Modal::ChooseDir(mut st)) => {
                // 트리만 새로 읽는다. 부모를 펼쳐 방금 만진 항목이 보이게 하고, 있으면 골라 둔다.
                let mut tree = self.mcd_state(&focus_path.clone());
                tree.expand_here();
                if let Some(target) = focus {
                    if let Some(idx) = tree.visible().iter().position(|r| &r.path == target) {
                        tree.sel = idx;
                    }
                }
                st.tree = tree;
                st.focus = DirFocus::Tree;
                if !self.status.is_empty() {
                    st.tree.set_status(self.status.clone());
                }
                self.modal = Modal::ChooseDir(st);
            }
            _ => {
                let mut st = self.mcd_state(&focus_path.clone());
                if !self.status.is_empty() {
                    st.set_status(self.status.clone());
                }
                self.modal = Modal::Mcd(st);
            }
        }
        self.refresh();
    }

    pub fn restore_return_modal(&mut self) {
        if let Some(m) = self.return_modal.take() {
            self.modal = *m;
        } else {
            self.modal = Modal::None;
        }
    }

    /// 문자 입력 상자를 연다.
    pub fn open_input(&mut self, kind: InputKind, title: &str, text: &str) {
        self.modal = Modal::Input(InputState::new(kind, title, text));
    }

    /// MCD 화면 위에 입력 상자를 연다.
    pub fn open_input_over_mcd(&mut self, kind: InputKind, title: &str, text: &str) {
        if let Modal::Mcd(st) = std::mem::replace(&mut self.modal, Modal::None) {
            self.return_modal = Some(Box::new(Modal::Mcd(st)));
        }
        self.modal = Modal::Input(InputState::new(kind, title, text));
    }

    pub fn begin_rename(&mut self, path: PathBuf, mcd: bool) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let kind = InputKind::Rename { path, mcd };
        if mcd {
            self.open_input_over_mcd(kind, "Rename", &name);
        } else {
            self.open_input(kind, "Rename", &name);
        }
    }

    /// Ctrl-T: 빈 파일을 만든다. 이름을 입력받아 Enter 로 만든다.
    pub fn begin_new_file(&mut self) {
        let parent = self.cwd.clone();
        self.return_modal = None;
        self.open_input(InputKind::NewFile { parent }, "New file name", "");
    }

    pub fn begin_mkdir(&mut self, parent: PathBuf, mcd: bool) {
        let kind = InputKind::Mkdir { parent, mcd };
        if mcd {
            self.open_input_over_mcd(kind, "New directory", "");
        } else {
            self.open_input(kind, "New directory", "");
        }
    }

    /// 입력 상자의 확인 동작.
    pub fn apply_input(&mut self, kind: &InputKind, raw: &str) {
        let text = raw.trim().to_string();
        match kind {
            InputKind::Command => {
                self.execute_command_line(&text);
                if text.is_empty() {
                    self.modal = Modal::None;
                }
            }
            InputKind::Filter => {
                self.filter = if text.is_empty() { None } else { Some(text) };
                self.sel = 0;
                self.rebuild_view();
                self.modal = Modal::None;
            }
            InputKind::Rename { path, mcd } => {
                let Some(parent) = path.parent() else { return };
                let target = parent.join(&text);
                if text.is_empty() || target == *path {
                    self.restore_return_modal();
                    return;
                }
                if target.exists() {
                    self.status = format!("Already exists: {}", text);
                    return;
                }
                match fs::rename(&path, &target) {
                    Ok(_) => {
                        self.status = format!("Renamed: {text}");
                        if *mcd {
                            self.mcd_rebuild_after(Some(&target));
                        } else {
                            self.modal = Modal::None;
                            self.refresh();
                        }
                    }
                    Err(e) => self.status = format!("Rename failed: {e}"),
                }
            }
            InputKind::NewFile { parent } => {
                if text.is_empty() {
                    self.modal = Modal::None;
                    return;
                }
                let target = parent.join(&text);
                if target.exists() {
                    self.status = format!("Already exists: {text}");
                    return;
                }
                if let Some(dir) = target.parent() {
                    let _ = fs::create_dir_all(dir);
                }
                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                {
                    Ok(_) => {
                        self.status = format!("File created: {text}");
                        self.modal = Modal::None;
                        self.refresh();
                        self.select_name(&text);
                    }
                    Err(e) => self.status = format!("Create failed: {e}"),
                }
            }
            InputKind::Mkdir { parent, mcd } => {
                if text.is_empty() {
                    self.restore_return_modal();
                    return;
                }
                let target = parent.join(&text);
                match fs::create_dir(&target) {
                    Ok(_) => {
                        self.status = format!("Directory created: {text}");
                        if *mcd {
                            self.mcd_rebuild_after(Some(&target));
                        } else {
                            self.modal = Modal::None;
                            self.refresh();
                        }
                    }
                    Err(e) => self.status = format!("Create failed: {e}"),
                }
            }
            InputKind::ViewSearch { pane } => {
                // 뷰어로 돌아가 검색어를 적용하고 첫 결과로 이동한다.
                let pane = *pane;
                let height = match pane {
                    crate::app::ViewPane::Local => self.hits.view_h_local.max(1) as usize,
                    crate::app::ViewPane::Net => self.hits.view_h_net.max(1) as usize,
                    crate::app::ViewPane::Modal => self.hits.list_height.max(1) as usize,
                };
                // 창 영역 뷰어면 그 창의 뷰어 상태에 바로 적용하고 끝낸다.
                if pane != crate::app::ViewPane::Modal {
                    let target: &mut Option<ViewState> = if pane == crate::app::ViewPane::Local {
                        &mut self.local_view
                    } else {
                        match self.net.as_mut() {
                            Some(st) => &mut st.view,
                            None => return,
                        }
                    };
                    if let Some(st) = target.as_mut() {
                        st.set_query(&text);
                        if text.is_empty() {
                            self.status = "Search cleared".to_string();
                        } else if !st.find_from_view(height) {
                            self.status = format!("Not found: {text}");
                        }
                    }
                    self.modal = Modal::None;
                    return;
                }
                let restored = self.return_modal.take().map(|m| *m);
                match restored {
                    Some(Modal::View(mut st)) => {
                        st.set_query(&text);
                        if text.is_empty() {
                            self.status = "Search cleared".to_string();
                        } else if !st.find_from_view(height) {
                            self.status = format!("Not found: {text}");
                        }
                        self.modal = Modal::View(st);
                    }
                    Some(other) => self.modal = other,
                    None => self.modal = Modal::None,
                }
            }
            InputKind::ZipName { sources } => {
                // 이름을 비우거나 취소하면 아무것도 하지 않는다.
                if text.is_empty() {
                    self.modal = Modal::None;
                    return;
                }
                let name = if text.to_lowercase().ends_with(".zip") {
                    text.clone()
                } else {
                    format!("{text}.zip")
                };
                let target = task::unique_target(&self.cwd, Path::new(&name), false);
                self.task = Some(task::spawn_zip(sources.clone(), target.clone()));
                self.marked.clear();
                self.modal = Modal::None;
                self.status = format!("Compressing into {}", target.display());
            }
            InputKind::Hotkey(idx) => {
                // 고정 슬롯(F2, Shift-F1)은 저장하지 않는다.
                if crate::config::fixed_hotkey(*idx).is_some() {
                    self.restore_return_modal();
                    self.status = "This key is fixed".to_string();
                    return;
                }
                if let Some(slot) = self.cfg.hotkeys.get_mut(*idx) {
                    *slot = text.clone();
                }
                self.save_hotkeys();
                self.restore_return_modal();
                self.status = "Hotkey saved".to_string();
            }
        }
    }

    /// 현재 항목을 연다(디렉토리/실행/압축/보기).
    pub fn open_current(&mut self) {
        let Some(entry) = self.current_entry().cloned() else {
            return;
        };
        if entry.is_parent {
            self.go_parent();
            return;
        }
        if entry.is_dir {
            self.chdir(entry.path.clone());
            return;
        }
        if entry.ext == "zip" {
            self.open_zip(&entry.path);
            return;
        }
        // 실행 비트가 붙은 문서(PDF 등)는 프로그램이 아니므로 셸로 돌리지 않는다.
        let viewer = fsutil::opens_with_viewer(&entry.ext);
        if entry.is_exec && !viewer {
            let cmd = fsutil::quote_arg(&entry.path);
            self.run_request = Some(crate::app::RunRequest {
                cmd,
                capture: false,
            });
            return;
        }
        if !viewer && fsutil::looks_text(&entry.path) {
            match ViewState::from_file(&entry.path) {
                Ok(v) => self.show_local_view(v),
                Err(e) => self.open_message("Cannot view", &e.to_string()),
            }
            return;
        }
        // 이미지·미디어·문서는 운영체제 앱으로 넘기고, 그 밖의 이진 파일은 hex 로 보여 준다.
        let handed_to_app = matches!(
            entry.category(),
            fsutil::Category::Image | fsutil::Category::Media | fsutil::Category::Doc
        );
        if handed_to_app {
            let cmd = fsutil::open_command(&entry.path);
            self.run_request = Some(crate::app::RunRequest {
                cmd,
                capture: false,
            });
            return;
        }
        match ViewState::from_file(&entry.path) {
            Ok(v) => self.show_local_view(v),
            Err(e) => self.open_message("Cannot view", &e.to_string()),
        }
    }

    /// 로컬 파일 뷰어를 연다 — 네트워크 창이 열려 있으면 로컬 창 영역에만, 아니면 모달로.
    pub fn show_local_view(&mut self, v: ViewState) {
        if self.net.is_some() {
            self.local_view = Some(v);
        } else {
            self.modal = Modal::View(v);
        }
    }

    pub fn open_zip(&mut self, path: &Path) {
        match ZipState::open(path) {
            Ok(z) => self.modal = Modal::Zip(z),
            Err(e) => self.open_message("Cannot open archive", &e),
        }
    }

    pub fn view_current(&mut self) {
        let Some(entry) = self.current_entry().cloned() else {
            return;
        };
        if entry.is_dir {
            self.status = "Cannot view a directory".to_string();
            return;
        }
        if entry.ext == "zip" {
            self.open_zip(&entry.path);
            return;
        }
        match ViewState::from_file(&entry.path) {
            Ok(v) => self.show_local_view(v),
            Err(e) => self.open_message("Cannot view", &e.to_string()),
        }
    }

    /// F12 메뉴 항목 실행.
    pub fn execute_menu_action(&mut self, action: MenuAction) {
        self.modal = Modal::None;
        match action {
            MenuAction::Copy => self.start_transfer(false),
            MenuAction::Move => self.start_transfer(true),
            MenuAction::Rename => {
                if let Some(p) = self.current_path() {
                    self.begin_rename(p, false);
                }
            }
            MenuAction::Delete => {
                let paths = self.sources();
                self.confirm_and_delete(paths, false);
            }
            MenuAction::View => self.view_current(),
            MenuAction::Compress => self.begin_zip_create(),
            MenuAction::Extract => self.begin_zip_extract_current(),
            MenuAction::Mkdir => self.begin_mkdir(self.cwd.clone(), false),
            MenuAction::NewFile => self.begin_new_file(),
            MenuAction::Sort(k) => self.set_sort(k),
            MenuAction::CycleSort => self.cycle_sort(),
            MenuAction::ToggleDesc => self.toggle_desc(),
            MenuAction::ToggleHidden => self.toggle_hidden(),
            MenuAction::ToggleAttrs => self.toggle_attrs(),
            MenuAction::ToggleExes => self.toggle_exes(),
            MenuAction::ToggleLower => self.toggle_lowercase(),
            MenuAction::Columns(n) => self.set_columns(n),
            MenuAction::Find => self.open_find(),
            MenuAction::FindHistory => self.open_find_history(),
            MenuAction::Filter => {
                let text = self.filter.clone().unwrap_or_default();
                self.open_input(InputKind::Filter, "Filter (ESC to cancel)", &text);
            }
            MenuAction::Mcd => self.open_mcd(),
            MenuAction::Qcd => self.open_qcd(),
            MenuAction::Drives => self.open_drives(),
            MenuAction::Root => self.go_root(),
            MenuAction::PrevDir => self.go_prev(),
            MenuAction::Refresh => self.refresh(),
            MenuAction::Command => self.open_input(InputKind::Command, "Command", ""),
            MenuAction::Settings => self.open_settings(),
            // Alt-N(맥은 Ctrl-L)과 같은 동작 — 서버 목록이 아니라 네트워크 창을 연다.
            // 서버 등록은 F12 > Tools > Settings > Network 탭에서 한다.
            MenuAction::NetworkServers => self.open_net_window(),
            MenuAction::Help => self.open_help(),
            MenuAction::About => self.open_about(),
            MenuAction::Quit => {
                self.return_modal = None;
                let work = self.work_in_progress();
                self.open_quit_confirm(work);
            }
        }
    }

    /// QCD 슬롯 이동/지정/삭제.
    /// Enter: 칸에 폴더가 있으면 그리로 이동, 비어 있으면 NCD 로 폴더를 골라 저장한다.
    pub fn qcd_accept(&mut self) {
        let Modal::Qcd(st) = &self.modal else { return };
        let idx = st.sel.min(9);
        match self.cfg.qcd.get(idx).cloned().flatten() {
            Some(dir) if dir.is_dir() => {
                self.chdir(dir);
                self.modal = Modal::None;
            }
            Some(dir) => {
                self.status = format!("Path not found: {}", dir.display());
                // 사라진 경로는 비어 있는 칸으로 되돌리고 바로 고르게 한다.
                if let Some(slot) = self.cfg.qcd.get_mut(idx) {
                    *slot = None;
                }
                self.save_qcd();
                self.modal = Modal::Qcd(QcdState {
                    sel: idx,
                    picking: false,
                });
            }
            None => self.qcd_pick_for(idx),
        }
    }

    /// 빈 칸에 넣을 폴더를 NCD 로 고른다(현재 폴더에서 시작, Enter 로 확정).
    fn qcd_pick_for(&mut self, idx: usize) {
        let mut tree = self.mcd_state(&self.cwd.clone());
        tree.pick = true;
        tree.anchored = true;
        tree.expand_here();
        self.return_modal = Some(Box::new(Modal::Qcd(QcdState {
            sel: idx,
            picking: true,
        })));
        self.modal = Modal::Mcd(tree);
        self.status = format!(
            "Pick a folder for QCD {} (Enter saves, Esc cancels)",
            idx + 1
        );
    }

    /// NCD 에서 고른 폴더를 QCD 칸에 저장하고 QCD 창으로 돌아간다.
    pub fn qcd_store(&mut self, idx: usize, path: PathBuf) {
        if self.cfg.qcd.len() < 10 {
            self.cfg.qcd.resize(10, None);
        }
        self.cfg.qcd[idx.min(9)] = Some(path.clone());
        self.save_qcd();
        self.status = format!("QCD {} set to: {}", idx.min(9) + 1, path.display());
        self.return_modal = None;
        self.modal = Modal::Qcd(QcdState {
            sel: idx.min(9),
            picking: false,
        });
    }

    /// 'a': 지금 보고 있는 폴더를 선택한 칸에 지정한다.
    pub fn qcd_assign(&mut self) {
        let Modal::Qcd(st) = &self.modal else { return };
        let idx = st.sel.min(9);
        if self.cfg.qcd.len() < 10 {
            self.cfg.qcd.resize(10, None);
        }
        self.cfg.qcd[idx] = Some(self.cwd.clone());
        self.save_qcd();
        self.status = format!("QCD {} set to: {}", idx + 1, self.cwd.display());
    }

    pub fn qcd_clear(&mut self) {
        let Modal::Qcd(st) = &self.modal else { return };
        let idx = st.sel.min(9);
        if let Some(slot) = self.cfg.qcd.get_mut(idx) {
            *slot = None;
        }
        self.save_qcd();
        self.status = format!("QCD {} cleared", idx + 1);
    }

    /// 정렬 키 단축 실행.
    pub fn sort_quick(&mut self, key: SortKey) {
        self.cfg.sort = key;
        self.save_view_prefs();
        self.refresh();
    }

    /// 오름/내림차순을 뒤집는다(Shift--).
    pub fn toggle_desc(&mut self) {
        self.cfg.descending = !self.cfg.descending;
        self.save_view_prefs();
        self.refresh();
    }

    /// 숨김 파일 표시를 뒤집는다(Shift-Z).
    pub fn toggle_hidden(&mut self) {
        self.cfg.show_hidden = !self.cfg.show_hidden;
        self.save_view_prefs();
        self.refresh();
    }

    /// 숨김 + 속성 표시를 뒤집는다(Shift-A).
    pub fn toggle_attrs(&mut self) {
        self.cfg.show_hidden = true;
        self.cfg.show_attrs = !self.cfg.show_attrs;
        self.save_view_prefs();
        self.refresh();
    }

    /// 실행 파일만 보기를 뒤집는다(Shift-G).
    pub fn toggle_exes(&mut self) {
        self.cfg.exes_only = !self.cfg.exes_only;
        self.save_view_prefs();
        self.rebuild_view();
    }

    /// 소문자 표시를 뒤집는다(Shift-L).
    pub fn toggle_lowercase(&mut self) {
        self.cfg.lowercase = !self.cfg.lowercase;
        self.save_view_prefs();
    }

    /// Alt-R / Ctrl-Shift-R: 지금 폴더를 다시 읽는다(외부에서 바뀐 목록 반영).
    pub fn reload_view(&mut self) {
        self.refresh();
        self.status = format!("Refreshed: {}", self.cwd.display());
    }

    /// Ctrl-S: Name → Ext → Size → Date 순서로 정렬 기준을 돌린다.
    pub fn cycle_sort(&mut self) {
        self.cfg.sort = match self.cfg.sort {
            SortKey::Name => SortKey::Ext,
            SortKey::Ext => SortKey::Size,
            SortKey::Size => SortKey::Time,
            _ => SortKey::Name,
        };
        self.save_view_prefs();
        self.refresh();
    }

    /// View 메뉴에 표시할 현재 보기 상태 요약.
    pub fn view_state_line(&self) -> String {
        format!(
            "Sort:{}  Hidden:{}  Exec:{}",
            self.cfg.sort.label(),
            crate::settings::on_off(self.cfg.show_hidden),
            crate::settings::on_off(self.cfg.exes_only)
        )
    }
}

/// 압축 파일의 기본 이름 — 첫 항목의 확장자를 뗀 이름에 .zip 을 붙인다.
fn default_zip_name(sources: &[PathBuf]) -> String {
    let first = sources
        .first()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "archive".to_string());
    let stem = Path::new(&first)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(first);
    format!("{stem}.zip")
}

#[cfg(test)]
mod tests {
    use super::default_zip_name;

    #[test]
    fn zip_default_name_uses_first_item_stem() {
        let paths = vec!["/tmp/보고서_최종본.txt".into(), "/tmp/other.doc".into()];
        assert_eq!(default_zip_name(&paths), "보고서_최종본.zip");
        assert_eq!(default_zip_name(&["/tmp/photos".into()]), "photos.zip");
    }
}
