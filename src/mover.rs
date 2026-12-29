//! Renaming and moving Documents and folders, and following that in the window.

use std::cell::Cell;
use std::io;
use std::mem;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::document::Document;
use markcenter::language::tr;
use markcenter::remote::Problem;
use markcenter::rename::{NotRepaired, Plan, Why};
use markcenter::vault::{CreateError, Vault, document_path, is_document};

use crate::editor::OpenDocument;
use crate::files::{explain, why_not_created};
use crate::open::Content;
use crate::outside::Newer;
use crate::{Markcenter, drafts, moves};

/// How many Documents a dialog names. They would leave no room for its buttons.
const NAMED: usize = 10;

/// Asks for the new path of a Document or folder, and then whether to change the Links to it.
struct MoveForm {
    app: WeakEntity<Markcenter>,
    vault: Vault,
    from: String,
    folder: bool,
    input: Entity<InputState>,
    /// Has the focus while there is no input.
    focus: FocusHandle,
    problem: Option<String>,
    step: Step,
}

enum Step {
    Path,
    /// Looks for what changes.
    Planning,
    /// Waits for the user to agree.
    Planned(Plan),
    Moving,
}

impl MoveForm {
    /// Takes the next step. The dialog closes with the last one.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match mem::replace(&mut self.step, Step::Planning) {
            Step::Path => self.plan(window, cx),
            Step::Planned(plan) => self.carry_out(plan, window, cx),
            busy => self.step = busy,
        }
        cx.notify();
    }

    fn plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        let typed = self.input.read(cx).value();
        let typed = typed.trim();
        let to = if self.folder {
            typed.to_owned()
        } else {
            document_path(typed)
        };
        if to == self.from {
            window.close_dialog(cx);
            return;
        }
        window.focus(&self.focus, cx);
        let (vault, from) = (self.vault.clone(), self.from.clone());
        let planned = self
            .app
            .update(cx, |app, cx| app.plan_move(vault, from, to, cx))
            .unwrap_or_else(|_| Task::ready(Err(String::new())));
        cx.spawn_in(window, async move |form, cx| {
            let planned = planned.await;
            // Fails only once the dialog is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                // The user may have cancelled it: the dialog takes a moment to go.
                if !matches!(form.step, Step::Planning) {
                    return;
                }
                match planned {
                    Ok(plan) if plan.links.is_empty() && plan.unchecked.is_empty() => {
                        form.carry_out(plan, window, cx);
                    }
                    Ok(plan) => form.step = Step::Planned(plan),
                    Err(problem) => form.fail(problem, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn carry_out(&mut self, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Moving;
        let vault = self.vault.clone();
        let moved = self
            .app
            .update(cx, |app, cx| app.carry_out(vault, plan, window, cx))
            .unwrap_or_else(|_| Task::ready(Err(String::new())));
        cx.spawn_in(window, async move |form, cx| {
            let moved = moved.await;
            // Fails only once the dialog is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                match moved {
                    Ok(not_repaired) => {
                        window.close_dialog(cx);
                        if !not_repaired.is_empty() {
                            tell_not_repaired(&not_repaired, window, cx);
                        }
                    }
                    Err(problem) => form.fail(problem, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Lets the user try another path.
    fn fail(&mut self, problem: String, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        self.step = Step::Path;
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }
}

impl Render for MoveForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let form = v_flex().gap_2().text_sm().track_focus(&self.focus);
        let muted = |text: String| div().text_color(theme.muted_foreground).child(text);
        match &self.step {
            Step::Path => form
                .child(Input::new(&self.input).aria_label(tr("Path", "경로")))
                .child(
                    muted(
                        tr(
                            "The path starts at the top of the vault. Change its folders to move.",
                            "Vault 맨 위부터의 경로입니다. 폴더 부분을 바꾸면 옮겨집니다.",
                        )
                        .into(),
                    )
                    .text_xs(),
                )
                .children(
                    self.problem
                        .clone()
                        .map(|problem| div().text_color(theme.danger).child(problem)),
                ),
            Step::Planning => form.child(muted(
                tr("Looking for links to it…", "여기로 오는 링크를 찾는 중…").into(),
            )),
            Step::Planned(plan) => form
                .child(tr(
                    format!("“{}” becomes “{}”.", self.from, plan.to()),
                    format!("“{}”의 새 경로는 “{}”입니다.", self.from, plan.to()),
                ))
                .children((!plan.links.is_empty()).then(|| {
                    let links: usize = plan.links.iter().map(|(_, links)| links).sum();
                    let documents = plan.links.len();
                    v_flex()
                        .gap_1()
                        .child(tr(
                            format!(
                                "So that all still lead to the same place, the app rewrites {} \
                                 in {}, images included.",
                                counted(links, "link"),
                                counted(documents, "document")
                            ),
                            format!(
                                "같은 곳으로 가도록 문서 {documents}개에서 링크 {links}개를 \
                                 고칩니다(이미지 포함)."
                            ),
                        ))
                        .child(tr(
                            "This saves their files at once, without the save key. Your unsaved \
                             changes stay unsaved.",
                            "저장 키를 누르지 않아도 그 파일들이 바로 저장됩니다. 저장하지 않은 \
                             내 변경은 저장하지 않은 채로 남습니다.",
                        ))
                        .children(
                            names(
                                plan.links
                                    .iter()
                                    .map(|(path, links)| format!("{path} ({links})")),
                            )
                            .map(muted),
                        )
                }))
                .children((!plan.unchecked.is_empty()).then(|| {
                    v_flex()
                        .gap_1()
                        .child(div().text_color(theme.danger).child(tr(
                            "The links in these documents cannot be checked, and stay as they are:",
                            "다음 문서의 링크는 확인할 수 없어 그대로 둡니다:",
                        )))
                        .children(names(plan.unchecked.iter().cloned()).map(muted))
                })),
            Step::Moving => form.child(muted(tr("Moving…", "옮기는 중…").into())),
        }
    }
}

fn counted(count: usize, thing: &str) -> String {
    format!("{count} {thing}{}", if count == 1 { "" } else { "s" })
}

/// The first of the `lines`, and how many more there are.
fn names(lines: impl ExactSizeIterator<Item = String>) -> impl Iterator<Item = String> {
    let more = lines.len().saturating_sub(NAMED);
    let more = (more > 0).then(|| tr(format!("and {more} more"), format!("그 밖에 {more}개")));
    lines.take(NAMED).chain(more)
}

/// Names the Documents whose Links still are as before a move.
fn tell_not_repaired(not_repaired: &[NotRepaired], window: &mut Window, cx: &mut App) {
    let lines: Vec<String> = names(not_repaired.iter().map(|it| {
        let why = match &it.why {
            Why::Changed => tr("changed meanwhile", "그사이 바뀜").to_owned(),
            Why::Waiting => tr("waits for the connection", "연결을 기다림").to_owned(),
            Why::Failed(error) => error.to_string(),
        };
        format!("{}: {why}", it.document)
    }))
    .collect();
    let waits = not_repaired.iter().any(|it| matches!(it.why, Why::Waiting));
    window.open_alert_dialog(cx, move |dialog, _, _| {
        dialog
            .title(tr(
                "Some links were not repaired",
                "고치지 못한 링크가 있습니다",
            ))
            .description(tr(
                "The move is done, but these documents still have their old links:",
                "옮기기는 끝났지만 다음 문서에는 예전 링크가 남아 있습니다:",
            ))
            .child(v_flex().gap_1().text_sm().children(lines.clone()))
            .when(waits, |dialog| {
                dialog.child(div().text_sm().child(tr(
                    "Those that wait are repaired once the vault is connected, also after a \
                     restart of the app.",
                    "기다리는 문서는 Vault가 연결되면 고칩니다. 앱을 다시 켜도 마찬가지입니다.",
                )))
            })
            .ok_text(tr("Close", "닫기"))
    });
}

fn not_kept() -> String {
    tr(
        "Some unsaved changes cannot be kept on this computer, so nothing was moved.",
        "저장하지 않은 변경 중에 이 컴퓨터에 보관할 수 없는 것이 있어 옮기지 않았습니다.",
    )
    .into()
}

impl Markcenter {
    /// Asks for the new path of the Document or folder at `path`.
    pub fn ask_to_move(
        &mut self,
        path: String,
        folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_change_items(window, cx) {
            return;
        }
        let Some(vault) = self.opened_vault().cloned() else {
            return;
        };
        let name = path.rfind('/').map_or(0, |slash| slash + 1);
        let end = path[name..].rfind('.').filter(|_| !folder);
        let end = end.map_or(path.len(), |dot| name + dot);
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).default_value(path.clone());
            input.set_selected_range(name..end, cx);
            input
        });
        let app = cx.weak_entity();
        let form = cx.new(|cx| MoveForm {
            app,
            vault,
            from: path,
            folder,
            input,
            focus: cx.focus_handle(),
            problem: None,
            step: Step::Path,
        });
        let unfocused = Cell::new(true);
        window.close_all_dialogs(cx);
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            if unfocused.replace(false) {
                let input = form.read(cx).input.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            let moving = matches!(form.read(cx).step, Step::Moving);
            let form = form.clone();
            let cancelled = form.clone();
            dialog
                .confirm()
                .title(tr("Rename or move", "이름 바꾸기 또는 옮기기"))
                .child(form.clone())
                .ok_text(match form.read(cx).step {
                    Step::Planned(_) => tr("Move and repair links", "옮기고 링크 고치기"),
                    _ => tr("Move", "옮기기"),
                })
                .cancel_text(tr("Cancel", "취소"))
                // What was begun is not left half done.
                .when(moving, |dialog| dialog.footer(div()).keyboard(false))
                .on_cancel(move |_, _, cx| {
                    cancelled.update(cx, |form, _| form.step = Step::Path);
                    true
                })
                .on_ok(move |_, window, cx| {
                    form.update(cx, |form, cx| form.go_on(window, cx));
                    false
                })
        });
    }

    /// Finds out what the move of the item at `from` in the `vault` to `to` changes. Else tells why it
    /// cannot move.
    fn plan_move(
        &mut self,
        vault: Vault,
        from: String,
        to: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<Plan, String>> {
        if let Err(error) = self.check_open(&vault) {
            return Task::ready(Err(error.to_string()));
        }
        // The plan is made of the files and of what is kept.
        if !self.keep_all(cx) {
            return Task::ready(Err(not_kept()));
        }
        // Another Machine can take long.
        cx.background_spawn(smol::unblock(move || {
            Plan::new(&vault, &drafts(), &from, &to).map_err(|error| why_not_moved(&error))
        }))
    }

    /// Carries out the `plan` in the `vault`, if that is still open, and has the window follow. Returns
    /// the Documents that were not repaired, or why nothing was moved.
    fn carry_out(
        &mut self,
        vault: Vault,
        mut plan: Plan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<NotRepaired>, String>> {
        if let Err(error) = self.check_open(&vault) {
            return Task::ready(Err(error.to_string()));
        }
        if !self.keep_all(cx) {
            return Task::ready(Err(not_kept()));
        }
        self.moving = true;
        let concerned = self
            .opened_document()
            .is_some_and(|open| plan.concerns(open));
        let open = self.open_editor().filter(|_| concerned).cloned();
        if let Some(open) = &open {
            // Else its Draft comes back at the old path.
            open.update(cx, |open, _| open.stop_keeping());
        }
        let old = open.as_ref().map(|open| open.read(cx).document.clone());
        let moved = smol::unblock({
            let vault = vault.clone();
            move || {
                let not_repaired = plan.carry_out(&vault, &drafts(), &moves())?;
                let newer = old.and_then(|old| after_move(&plan, &vault, &old));
                Ok((plan, not_repaired, newer))
            }
        });
        cx.spawn_in(window, async move |app, cx| {
            let moved: Result<_, CreateError> = moved.await;
            let followed = app.update_in(cx, |app, window, cx| {
                app.moving = false;
                // The list of Vaults may have changed meanwhile.
                let still_open = app.opened_vault() == Some(&vault);
                let (plan, not_repaired, newer) = match moved {
                    Ok(moved) => moved,
                    Err(error) => {
                        if let Some(open) = &open {
                            open.update(cx, |open, cx| open.keep(cx));
                        }
                        app.refresh(None, cx);
                        app.outside.check();
                        app.look_at_file(cx);
                        return Err(why_not_moved(&error));
                    }
                };
                if !still_open {
                    return Ok(not_repaired);
                }
                app.go_on_after_move(plan, open.zip(newer), concerned, window, cx);
                Ok(not_repaired)
            });
            // Fails only once the window is gone.
            followed.unwrap_or(Ok(Vec::new()))
        })
    }

    /// Has the window follow the move of the `plan`. When that `concerned` the open Document, `open` is
    /// what it became, if it was read.
    fn go_on_after_move(
        &mut self,
        plan: Plan,
        open: Option<(Entity<OpenDocument>, Newer)>,
        concerned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_move(Arc::new(plan), cx);
        // The system does not tell of it on another Machine.
        self.outside.check();
        if let Some((open, newer)) = open {
            self.show_moved(&open, newer, window, cx);
        } else if concerned && let Some(path) = self.opened_document().map(str::to_owned) {
            // It is still being read, or cannot be shown.
            if !self.navigation.is_going() {
                self.navigation.start_at_top();
            }
            self.read_document(path, cx);
        } else {
            self.look_at_file(cx);
        }
    }

    /// Looks for a change of the open Document that was reported during a move.
    fn look_at_file(&self, cx: &mut Context<Self>) {
        if let Some(open) = self.open_editor().cloned() {
            open.update(cx, |open, cx| open.file_changed(cx));
        }
    }

    /// Goes on with the paths after the move.
    fn follow_move(&mut self, plan: Arc<Plan>, cx: &mut Context<Self>) {
        if let Some(opened) = &mut self.layout.opened
            && let Some(document) = &mut opened.document
        {
            *document = plan.path(document);
            self.outline.follow_document(document);
        }
        self.navigation.follow_move(&plan);
        self.outside.follow_move(plan.clone());
        // Else the tree opens the Document at the old path again.
        self.tree
            .update(cx, |tree, cx| tree.set_selected_index(None, cx));
        // To select another Document than the open one would open it.
        let show = self.opened_document() == Some(plan.to()) || !is_document(Path::new(plan.to()));
        self.refresh(show.then(|| plan.to().into()), cx);
    }

    /// Goes on with the `open` Document as it is after the move, at the same place.
    fn show_moved(
        &mut self,
        open: &Entity<OpenDocument>,
        newer: Newer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Content::Document { path, .. } = &mut self.content {
            *path = newer.document.path().into();
        }
        open.update(cx, |open, cx| {
            open.follow_move(newer.document, &newer.source_edits, window, cx);
        });
        self.show_edits(newer.view, newer.edits, cx);
    }

    /// Opens the `document` in the open Vault, where a move that is not finished put it.
    pub fn open_after_move(&mut self, document: String, cx: &mut Context<Self>) {
        let (Some(opened), Some(vault)) = (&mut self.layout.opened, self.vault.clone()) else {
            return;
        };
        opened.document = Some(document.clone());
        let path = smol::unblock({
            let (vault, document) = (vault.clone(), document.clone());
            move || moves().path(&vault, &document)
        });
        cx.spawn(async move |app, cx| {
            let path = path.await.unwrap_or_else(|_| document.clone());
            // Fails only once the window is gone.
            let _ = app.update(cx, |app, cx| {
                // Else the move is finished already, or the user went elsewhere.
                if app.opened_vault() == Some(&vault) && app.opened_document() == Some(&document) {
                    app.navigation.start_at_top();
                    app.read_document(path, cx);
                }
            });
        })
        .detach();
    }

    fn finishing(&self) -> Option<&Finishing> {
        let vault = self.opened_vault()?;
        self.finishing.iter().find(|it| it.vault == *vault)
    }

    /// Whether a move in the open Vault is being finished.
    pub fn is_finishing(&self) -> bool {
        self.finishing().is_some()
    }

    /// Whether the open Document must stay as it is until that is done. One with a Draft is ready for
    /// what becomes of its file.
    pub fn is_being_repaired(&self, cx: &App) -> bool {
        let Some(finishing) = self.finishing() else {
            return false;
        };
        let Some(files) = &finishing.files else {
            return true;
        };
        let listed = |open: &str| files.iter().any(|file| file == open);
        self.opened_document().is_some_and(listed)
            && !self
                .open_editor()
                .is_some_and(|open| open.read(cx).has_draft())
    }

    /// Finishes a move in the open Vault during which the app stopped or the connection was lost, in
    /// the background, once the Vault is connected.
    pub fn finish_move(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.opened_vault().cloned() else {
            return;
        };
        if self.moving
            || self.is_finishing()
            || self.outside.move_failed
            || !vault.is_connected()
            || !moves().has(&vault)
            || !self.keep_all(cx)
        {
            return;
        }
        self.finishing.push(Finishing {
            vault: vault.clone(),
            files: None,
        });
        let open = self.open_editor().cloned();
        if let Some(open) = &open {
            // Else its Draft comes back at the old path.
            open.update(cx, |open, _| open.stop_keeping());
        }
        let old = open.as_ref().map(|open| open.read(cx).document.clone());
        let resumed = smol::unblock({
            let vault = vault.clone();
            move || {
                let resumed = moves().resume(&vault, &drafts())?;
                io::Result::Ok(resumed.map(|(plan, not_repaired)| {
                    let newer = old.and_then(|old| after_move(&plan, &vault, &old));
                    (plan, not_repaired, newer)
                }))
            }
        });
        let window = self.window;
        cx.spawn(async move |app, cx| {
            let resumed = resumed.await;
            // Each of these fails only once the window is gone.
            let plan = window.update(cx, |_, window, cx| {
                app.update(cx, |app, cx| app.resumed(&vault, open, resumed, window, cx))
            });
            let Ok(Ok(Some((mut plan, mut not_repaired)))) = plan else {
                return;
            };
            let repaired = smol::unblock({
                let vault = vault.clone();
                move || plan.repair(&vault, &moves())
            });
            not_repaired.extend(repaired.await);
            // The user was told when the connection was lost first.
            not_repaired.retain(|it| !matches!(it.why, Why::Waiting));
            let _ = window.update(cx, |_, window, cx| {
                let _ = app.update(cx, |app, cx| app.end_finishing(&vault, cx));
                if !not_repaired.is_empty() {
                    tell_not_repaired(&not_repaired, window, cx);
                }
            });
        })
        .detach();
    }

    /// The Drafts of the move to finish are moved. Returns the move, whose files are still to be
    /// repaired, and the Documents whose Drafts were not.
    fn resumed(
        &mut self,
        vault: &Vault,
        open: Option<Entity<OpenDocument>>,
        resumed: io::Result<Option<Resumed>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Plan, Vec<NotRepaired>)> {
        let still_open = self.opened_vault() == Some(vault);
        let resumed = resumed.unwrap_or_else(|error| {
            eprintln!("A move cannot be finished: {error}");
            // It is tried again once connected.
            self.outside.move_failed |= still_open && Problem::of(&error).is_none();
            None
        });
        let Some((plan, not_repaired, newer)) = resumed else {
            if let Some(open) = &open {
                open.update(cx, |open, cx| open.keep(cx));
            }
            self.end_finishing(vault, cx);
            return None;
        };
        for finishing in &mut self.finishing {
            if finishing.vault == *vault {
                finishing.files = Some(plan.unrepaired());
            }
        }
        if still_open {
            // The user may have opened another Document meanwhile.
            let open = open.filter(|open| self.open_editor() == Some(open));
            let concerned = self.opened_document().is_some();
            self.go_on_after_move(plan.clone(), open.zip(newer), concerned, window, cx);
        }
        Some((plan, not_repaired))
    }

    fn end_finishing(&mut self, vault: &Vault, cx: &mut Context<Self>) {
        self.finishing.retain(|it| it.vault != *vault);
        if self.opened_vault() == Some(vault) {
            self.outside.check();
            self.look_at_file(cx);
            self.save_waiting(cx);
        }
        cx.notify();
    }
}

/// The move to finish, the Documents whose Drafts were not repaired, and what the open one became.
type Resumed = (Plan, Vec<NotRepaired>, Option<Newer>);

/// A move that is being finished in the background.
pub struct Finishing {
    vault: Vault,
    /// The Documents whose files were still to be repaired when it went on. `None` while the Drafts are
    /// moved.
    files: Option<Vec<String>>,
}

/// What the `old` Document became by the move of the `plan`.
fn after_move(plan: &Plan, vault: &Vault, old: &Document) -> Option<Newer> {
    let path = plan.path(old.path());
    let new = Document::open(vault.clone(), path, drafts()).ok()??;
    let newer = Newer::between(old, new);
    if old.path() != newer.document.path()
        // It may have been kept again meanwhile.
        && let Err(error) = old.discard_draft()
    {
        eprintln!("{}: {error}", old.path());
    }
    Some(newer)
}

fn why_not_moved(error: &CreateError) -> String {
    match error {
        CreateError::Failed(error) if Problem::of(error).is_some() => tr(
            format!(
                "{} Should the move have begun, the app finishes it once connected again.",
                explain(error)
            ),
            format!(
                "{} 이미 옮기기 시작했다면 다시 연결된 뒤에 앱이 마무리합니다.",
                explain(error)
            ),
        ),
        CreateError::Failed(error) if error.kind() == io::ErrorKind::NotFound => tr(
            "Its file is no longer there. It was moved or deleted outside the app.",
            "파일이 더 이상 없습니다. 앱 밖에서 옮겨졌거나 지워졌습니다.",
        )
        .into(),
        CreateError::Failed(error)
            if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied =>
        {
            tr(
                format!("You may lack the permission, or a program has a file in it open. {error}"),
                format!("권한이 없거나, 다른 프로그램이 그 안의 파일을 열어 두었습니다. {error}"),
            )
        }
        error => why_not_created(error),
    }
}
