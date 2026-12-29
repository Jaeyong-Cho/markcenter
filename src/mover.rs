//! Renaming and moving Documents and folders, and following that in the window.

use std::cell::Cell;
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
use markcenter::rename::{NotRepaired, Plan, Why};
use markcenter::vault::{CreateError, Vault, document_path, is_document};

use crate::editor::OpenDocument;
use crate::files::why_not_created;
use crate::open::Content;
use crate::outside::Newer;
use crate::{Markcenter, drafts, moves};

/// How many Documents a dialog names. They would leave no room for its buttons.
const NAMED: usize = 10;

/// Asks for the new path of a Document or folder, and then whether to change the Links to it.
struct MoveForm {
    app: WeakEntity<Markcenter>,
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
        let from = self.from.clone();
        let planned = self
            .app
            .update(cx, |app, cx| app.plan_move(from, to, cx))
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
        let moved = self
            .app
            .update(cx, |app, cx| app.carry_out(plan, window, cx))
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
            Why::Failed(error) => error.to_string(),
        };
        format!("{}: {why}", it.document)
    }))
    .collect();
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

    /// Finds out what the move of the item at `from` to `to` changes. Else tells why it cannot move.
    fn plan_move(
        &mut self,
        from: String,
        to: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<Plan, String>> {
        let Some(vault) = self.opened_vault().cloned() else {
            return Task::ready(Err(String::new()));
        };
        // The plan is made of the files and of what is kept.
        if !self.keep_all(cx) {
            return Task::ready(Err(not_kept()));
        }
        cx.background_spawn(async move {
            Plan::new(&vault, &drafts(), &from, &to).map_err(|error| why_not_moved(&error))
        })
    }

    /// Carries out the `plan`, and has the window follow. Returns the Documents that were not
    /// repaired, or why nothing was moved.
    fn carry_out(
        &mut self,
        mut plan: Plan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<NotRepaired>, String>> {
        let Some(vault) = self.opened_vault().cloned() else {
            return Task::ready(Err(String::new()));
        };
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
        let moved = cx.background_spawn({
            let vault = vault.clone();
            async move {
                let not_repaired = plan.carry_out(&vault, &drafts(), &moves())?;
                let newer = old.and_then(|old| {
                    let path = plan.path(old.path());
                    let new = Document::open(vault, path, drafts()).ok()??;
                    let newer = Newer::between(&old, new);
                    if old.path() != newer.document.path()
                        // It may have been kept again meanwhile.
                        && let Err(error) = old.discard_draft()
                    {
                        eprintln!("{}: {error}", old.path());
                    }
                    Some(newer)
                });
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
                        app.look_at_file(cx);
                        return Err(why_not_moved(&error));
                    }
                };
                if !still_open {
                    return Ok(not_repaired);
                }
                app.follow_move(Arc::new(plan), cx);
                if let Some((open, newer)) = open.zip(newer) {
                    app.show_moved(&open, newer, window, cx);
                } else if concerned && let Some(path) = app.opened_document().map(str::to_owned) {
                    // It is still being read, or cannot be shown.
                    if !app.navigation.is_going() {
                        app.navigation.start_at_top();
                    }
                    app.read_document(path, cx);
                } else {
                    app.look_at_file(cx);
                }
                Ok(not_repaired)
            });
            // Fails only once the window is gone.
            followed.unwrap_or(Ok(Vec::new()))
        })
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

    /// Finishes a move in the `vault` during which the app stopped. Returns where the `document` is
    /// now.
    pub fn finish_move(
        &self,
        vault: &Vault,
        document: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.moving {
            return document;
        }
        match moves().finish(vault, &drafts()) {
            Ok(None) => document,
            Ok(Some((plan, not_repaired))) => {
                if !not_repaired.is_empty() {
                    let window = self.window;
                    cx.defer(move |cx| {
                        // Fails only once the window is gone.
                        let _ = window.update(cx, |_, window, cx| {
                            tell_not_repaired(&not_repaired, window, cx);
                        });
                    });
                }
                document.map(|document| plan.path(&document))
            }
            Err(error) => {
                // The next time the Vault is opened it is tried again.
                eprintln!("A move cannot be finished: {error}");
                document
            }
        }
    }
}

fn why_not_moved(error: &CreateError) -> String {
    match error {
        CreateError::Failed(error) if error.kind() == std::io::ErrorKind::NotFound => tr(
            "Its file is no longer there. It was moved or deleted outside the app.",
            "파일이 더 이상 없습니다. 앱 밖에서 옮겨졌거나 지워졌습니다.",
        )
        .into(),
        CreateError::Failed(error)
            if cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied =>
        {
            tr(
                format!("You may lack the permission, or a program has a file in it open. {error}"),
                format!("권한이 없거나, 다른 프로그램이 그 안의 파일을 열어 두었습니다. {error}"),
            )
        }
        error => why_not_created(error),
    }
}
