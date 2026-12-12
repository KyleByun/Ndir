use std::fs;
use std::path::{Path, PathBuf};

use crate::app::{
    App, ChooseDirState, ConfirmAction, ConfirmState, DirChoice, InputKind, InputState, MenuAction,
    Modal, ChoiceKind,
};
use crate::fsutil::{self, SortKey};
use crate::mcd::McdState;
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
        let mut choices = Vec::new();
        for p in self.cfg.recent_dest.iter().take(15) {
            if p.is_dir() {
                choices.push(DirChoice {
                    path: p.clone(),
                    kind: ChoiceKind::Recent,
                });
            }
        }
        for d in fsutil::drives() {
            if !choices.iter().any(|c| c.path == d) {
                choices.push(DirChoice {
                    path: d,
                    kind: ChoiceKind::Drive,
                });
            }
        }
        self.modal = Modal::ChooseDir(ChooseDirState {
            move_mode,
            sources,
            choices,
            sel: 0,
            input: String::new(),
            cursor: 0,
        });
    }

    /// 선택한 대상으로 실제 복사/이동 작업을 시작한다.
    pub fn choose_dir_accept(&mut self) {
        let Modal::ChooseDir(st) = &mut self.modal else {
            return;
        };
        let dest = if st.input.trim().is_empty() {
            st.choices.get(st.sel).map(|c| c.path.clone())
        } else {
            Some(fsutil::resolve_path(&self.cwd, &st.input))
        };
        let Some(dest) = dest else {
            self.status = "Select a target".to_string();
            return;
        };
        if !dest.is_dir() {
            self.status = format!("Not a directory: {}", dest.display());
            return;
        }
        let move_mode = st.move_mode;
        // 같은 폴더로의 복사는 허용하고 _1, _2 이름을 자동으로 붙인다.
        // 이동은 자기 자신을 옮길 수 없으므로 제외하고, 디렉토리를 자기 하위로 옮기는 것도 막는다.
        let sources: Vec<PathBuf> = st
            .sources
            .iter()
            .filter(|src| {
                if st.move_mode {
                    let name = src.file_name().map(PathBuf::from).unwrap_or_default();
                    dest.join(&name) != **src && !(src.is_dir() && dest.starts_with(src))
                } else {
                    !(src.is_dir() && dest.starts_with(src))
                }
            })
            .cloned()
            .collect();
        if sources.is_empty() {
            self.status = if st.move_mode {
                "Cannot move a folder into itself or onto itself".to_string()
            } else {
                "Cannot copy a folder into itself".to_string()
            };
            return;
        }
        self.cfg.push_recent(&dest);
        let _ = self.cfg.save();
        self.task = Some(task::spawn_transfer(sources, dest.clone(), move_mode));
        self.marked.clear();
        self.status = format!(
            "{} started: {}",
            if move_mode { "Move" } else { "Copy" },
            dest.display()
        );
        self.modal = Modal::None;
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
            for p in &paths {
                if p.is_dir() {
                    let _ = fs::remove_dir_all(p);
                } else {
                    let _ = fs::remove_file(p);
                }
            }
            self.status = format!("Permanently deleted {} item(s)", paths.len());
            self.mcd_rebuild_after(paths.first());
            return;
        }
        self.do_delete(paths, true);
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
            self.do_delete(paths, permanent);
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
            message.push_str("\nItems go to the system Trash and can be restored. (Shift-Del = permanent)");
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
                if mcd && permanent {
                    for p in &paths {
                        if p.is_dir() {
                            let _ = fs::remove_dir_all(p);
                        } else {
                            let _ = fs::remove_file(p);
                        }
                    }
                    self.mcd_rebuild_after(paths.first());
                } else if mcd {
                    let moved = paths.iter().filter(|p| trash::delete(p).is_ok()).count();
                    self.status = format!("Moved to Trash: {moved} item(s)");
                    self.mcd_rebuild_after(paths.first());
                } else {
                    self.do_delete(paths, permanent);
                }
            }
            ConfirmAction::ZipExtract { path, selected } => {
                match ZipState::open(&path) {
                    Ok(mut z) => {
                        z.marked = selected.into_iter().collect();
                        match z.extract_marked(&self.cwd) {
                            Ok(n) => {
                                self.status =
                                    format!("Extracted {n} file(s) from {}", path.display());
                                self.modal = Modal::None;
                                self.refresh();
                            }
                            Err(e) => self.open_message("Extract failed", &e),
                        }
                    }
                    Err(e) => self.open_message("Cannot open archive", &e),
                }
            }
        }
    }

    /// MCD 안에서 작업한 뒤 트리를 다시 만든다.
    fn mcd_rebuild_after(&mut self, focus: Option<&PathBuf>) {
        let focus_path = focus
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| match self.return_modal.as_deref() {
                Some(Modal::Mcd(st)) => st.selected_path(),
                _ => None,
            })
            .unwrap_or_else(|| self.cwd.clone());
        self.return_modal = None;
        self.modal = Modal::Mcd(McdState::new(&focus_path));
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
            InputKind::PathMask => {
                let target = fsutil::resolve_path(&self.cwd, &text);
                if target.is_dir() {
                    self.chdir(target);
                    self.modal = Modal::None;
                } else {
                    self.filter = if text.is_empty() { None } else { Some(text) };
                    self.sel = 0;
                    self.rebuild_view();
                    self.modal = Modal::None;
                }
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
            InputKind::Hotkey(idx) => {
                if let Some(slot) = self.cfg.hotkeys.get_mut(*idx) {
                    *slot = text.clone();
                }
                let _ = self.cfg.save();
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
                Ok(v) => self.modal = Modal::View(v),
                Err(e) => self.open_message("Cannot view", &e.to_string()),
            }
            return;
        }
        let cmd = fsutil::open_command(&entry.path);
        self.run_request = Some(crate::app::RunRequest {
            cmd,
            capture: false,
        });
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
            Ok(v) => self.modal = Modal::View(v),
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
            MenuAction::Mkdir => self.begin_mkdir(self.cwd.clone(), false),
            MenuAction::Sort(k) => self.set_sort(k),
            MenuAction::CycleSort => self.cycle_sort(),
            MenuAction::ToggleDesc => {
                self.cfg.descending = !self.cfg.descending;
                self.refresh();
            }
            MenuAction::ToggleHidden => {
                self.cfg.show_hidden = !self.cfg.show_hidden;
                self.refresh();
            }
            MenuAction::ToggleAttrs => {
                self.cfg.show_hidden = true;
                self.cfg.show_attrs = !self.cfg.show_attrs;
                self.refresh();
            }
            MenuAction::ToggleExes => {
                self.cfg.exes_only = !self.cfg.exes_only;
                self.rebuild_view();
            }
            MenuAction::ToggleLower => {
                self.cfg.lowercase = !self.cfg.lowercase;
            }
            MenuAction::Columns(n) => self.set_columns(n),
            MenuAction::Filter => {
                let text = self.filter.clone().unwrap_or_default();
                self.open_input(InputKind::Filter, "Filter (ESC to cancel)", &text);
            }
            MenuAction::Mask => {
                let text = self.filter.clone().unwrap_or_else(|| "*".to_string());
                self.open_input(InputKind::PathMask, "Path/mask", &text);
            }
            MenuAction::Mcd => self.open_mcd(),
            MenuAction::Qcd => self.open_qcd(),
            MenuAction::Drives => self.open_drives(),
            MenuAction::Parent => self.go_parent(),
            MenuAction::Root => self.go_root(),
            MenuAction::PrevDir => self.go_prev(),
            MenuAction::Refresh => self.refresh(),
            MenuAction::Command => self.open_input(InputKind::Command, "Command", ""),
            MenuAction::Settings => self.open_settings(),
            MenuAction::Help => self.open_help(),
            MenuAction::About => self.open_message(
                "About",
                &crate::settings::about_help(self.keyboard_enhanced, self.cfg.bar_modifier_switch)
                    .join("\n"),
            ),
            MenuAction::Quit => self.should_quit = true,
        }
    }

    /// QCD 슬롯 이동/지정/삭제.
    pub fn qcd_accept(&mut self) {
        let Modal::Qcd(st) = &self.modal else { return };
        let idx = st.sel.min(9);
        let Some(Some(dir)) = self.cfg.qcd.get(idx).cloned() else {
            self.status = format!("QCD slot {idx} is empty");
            return;
        };
        if dir.is_dir() {
            self.chdir(dir);
        } else {
            self.status = format!("Path not found: {}", dir.display());
        }
        self.modal = Modal::None;
    }

    pub fn qcd_assign(&mut self) {
        let Modal::Qcd(st) = &self.modal else { return };
        let idx = st.sel.min(9);
        if self.cfg.qcd.len() < 10 {
            self.cfg.qcd.resize(10, None);
        }
        self.cfg.qcd[idx] = Some(self.cwd.clone());
        let _ = self.cfg.save();
        self.status = format!("QCD slot {idx} set to: {}", self.cwd.display());
    }

    pub fn qcd_clear(&mut self) {
        let Modal::Qcd(st) = &self.modal else { return };
        let idx = st.sel.min(9);
        if let Some(slot) = self.cfg.qcd.get_mut(idx) {
            *slot = None;
        }
        let _ = self.cfg.save();
        self.status = format!("QCD slot {idx} cleared");
    }

    /// 정렬 키 단축 실행.
    pub fn sort_quick(&mut self, key: SortKey) {
        self.cfg.sort = key;
        self.refresh();
    }

    /// Ctrl-S: Name → Ext → Size → Date 순서로 정렬 기준을 돌린다.
    pub fn cycle_sort(&mut self) {
        self.cfg.sort = match self.cfg.sort {
            SortKey::Name => SortKey::Ext,
            SortKey::Ext => SortKey::Size,
            SortKey::Size => SortKey::Time,
            _ => SortKey::Name,
        };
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
