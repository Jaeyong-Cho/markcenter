//! Creating and deleting Documents and folders.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::io;
use std::mem;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    menu::{PopupMenu, PopupMenuItem},
    tree::TreeEntry,
    v_flex,
};
use gpui_kit::*;
use markcenter::document;
use markcenter::language::tr;
use markcenter::layout::Mode;
use markcenter::remote::{Problem, ProblemKind};
use markcenter::vault::{BadName, CreateError, Vault, document_path, is_within};

use crate::editor::OpenDocument;
use crate::open::{Content, notify};
use crate::{Markcenter, drafts};

/// What to create.
#[derive(Clone, Copy, PartialEq)]
enum New {
    Document,
    Folder,
}

impl New {
    const ALL: [Self; 2] = [Self::Document, Self::Folder];

    fn icon(self) -> IconName {
        match self {
            Self::Document => IconName::FilePlus,
            Self::Folder => IconName::FolderPlus,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Document => tr("New document…", "새 문서…"),
            Self::Folder => tr("New folder…", "새 폴더…"),
        }
    }
}

/// The buttons that create something at the top of the Vault.
pub fn buttons(cx: &Context<Markcenter>) -> Div {
    h_flex().children(New::ALL.map(|new| {
        Button::new(new.label())
            .ghost()
            .small()
            .icon(new.icon())
            .tooltip(new.label())
            .on_click(cx.listener(move |app, _, window, cx| {
                app.ask_name(new, String::new(), window, cx);
            }))
    }))
}

/// Fills the `menu` of an item of the tree.
pub fn menu(
    menu: PopupMenu,
    app: &Entity<Markcenter>,
    item: &TreeEntry,
    window: &Window,
    cx: &App,
) -> PopupMenu {
    let (path, folder) = (item.item().id.to_string(), item.is_folder());
    let parent = if folder {
        path.clone()
    } else {
        path.rsplit_once('/')
            .map_or("", |(parent, _)| parent)
            .to_owned()
    };
    let menu =
        New::ALL.into_iter().fold(menu, |menu, new| {
            let parent = parent.clone();
            menu.item(PopupMenuItem::new(new.label()).icon(new.icon()).on_click(
                window.listener_for(app, move |app, _, window, cx| {
                    app.ask_name(new, parent.clone(), window, cx);
                }),
            ))
        });
    let moved = path.clone();
    menu.item(
        PopupMenuItem::new(tr("Rename or move…", "이름 바꾸기 또는 옮기기…"))
            .icon(IconName::Pencil)
            .on_click(window.listener_for(app, move |app, _, window, cx| {
                app.ask_to_move(moved.clone(), folder, window, cx);
            })),
    )
    .separator()
    .item(
        PopupMenuItem::new(if app.read(cx).is_elsewhere() {
            tr("Delete for good…", "완전히 지우기…")
        } else {
            tr("Move to the trash", "휴지통으로 이동")
        })
        .icon(IconName::Trash)
        .danger()
        .on_click(window.listener_for(app, move |app, _, window, cx| {
            app.ask_to_delete(path.clone(), folder, window, cx);
        })),
    )
}

/// Asks for the name of what to create.
struct NameForm {
    app: WeakEntity<Markcenter>,
    vault: Vault,
    new: New,
    /// The path of the folder that gets it. Empty for the Vault itself.
    parent: String,
    input: Entity<InputState>,
    problem: Option<String>,
    creating: bool,
}

impl NameForm {
    /// Closes the dialog once it is created.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if mem::replace(&mut self.creating, true) {
            return;
        }
        let name = self.input.read(cx).value();
        let name = match self.new {
            New::Document => document_path(name.trim()),
            New::Folder => name.trim().to_owned(),
        };
        let path = if self.parent.is_empty() {
            name
        } else {
            format!("{}/{name}", self.parent)
        };
        let new = self.new;
        let vault = self.vault.clone();
        let created = self
            .app
            .update(cx, |app, cx| app.create(new, vault, path, cx));
        cx.spawn_in(window, async move |form, cx| {
            let Ok(created) = created else {
                return;
            };
            let created = created.await;
            // Fails only once the dialog is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                form.creating = false;
                match created {
                    Ok(()) => window.close_dialog(cx),
                    Err(error) => form.problem = Some(why_not_created(&error)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for NameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_2()
            .text_sm()
            .child(Input::new(&self.input).aria_label(tr("Name", "이름")))
            .children(
                self.problem
                    .clone()
                    .map(|problem| div().text_color(cx.theme().danger).child(problem)),
            )
    }
}

impl Markcenter {
    /// Whether something in the open Vault can be created, moved or deleted now. Else says why not.
    pub fn can_change_items(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let why = if self.is_finishing() {
            tr(
                "An earlier move is still being finished. Try again in a moment.",
                "이전에 옮긴 것을 마무리하는 중입니다. 잠시 뒤에 다시 시도하세요.",
            )
            .to_owned()
        } else if let Some(problem) = &self.outside.problem {
            problem.to_string()
        } else if self.opened_vault().is_some_and(Vault::is_connected) {
            return true;
        } else {
            tr(
                "The vault is not connected yet.",
                "Vault가 아직 연결되지 않았습니다.",
            )
            .to_owned()
        };
        let title = tr(
            "Nothing can be created, moved or deleted now.",
            "지금은 만들거나 옮기거나 지울 수 없습니다.",
        );
        notify(title, why, window, cx);
        false
    }

    fn ask_name(&mut self, new: New, parent: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_items(window, cx) {
            return;
        }
        let Some(vault) = self.opened_vault().cloned() else {
            return;
        };
        let place = if parent.is_empty() {
            tr("At the top of the vault", "Vault 맨 위").to_owned()
        } else {
            tr(format!("In “{parent}”"), format!("“{parent}” 안"))
        };
        let form = NameForm {
            app: cx.weak_entity(),
            vault,
            new,
            parent,
            input: cx.new(|cx| InputState::new(window, cx).placeholder(tr("Name", "이름"))),
            problem: None,
            creating: false,
        };
        let form = cx.new(|_| form);
        let unfocused = Cell::new(true);
        window.close_all_dialogs(cx);
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            if unfocused.replace(false) {
                let input = form.read(cx).input.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            let form = form.clone();
            dialog
                .confirm()
                .title(match new {
                    New::Document => tr("New document", "새 문서"),
                    New::Folder => tr("New folder", "새 폴더"),
                })
                .description(place.clone())
                .child(form.clone())
                .ok_text(tr("Create", "만들기"))
                .cancel_text(tr("Cancel", "취소"))
                .on_ok(move |_, window, cx| {
                    form.update(cx, |form, cx| form.create(window, cx));
                    false
                })
        });
    }

    /// Offers to create the Document at `path`, where a Link leads.
    pub fn offer_document(&self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_items(window, cx) {
            return;
        }
        let Some(vault) = self.opened_vault().cloned() else {
            return;
        };
        let app = cx.entity();
        // Once the click is handled, or the text takes the focus from the dialog.
        window.defer(cx, move |window, cx| {
            window.close_all_dialogs(cx);
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let (app, vault, new) = (app.clone(), vault.clone(), path.clone());
                dialog
                    .confirm()
                    .title(tr("Create this document?", "이 문서를 만들까요?"))
                    .description(tr(
                        format!("This link leads to no document yet. “{path}” would be created."),
                        format!("이 링크가 가리키는 문서가 아직 없습니다. “{path}”를 만듭니다."),
                    ))
                    .ok_text(tr("Create", "만들기"))
                    .cancel_text(tr("Cancel", "취소"))
                    .on_ok(move |_, window, cx| {
                        app.update(cx, |app, cx| {
                            app.create_linked(vault.clone(), new.clone(), window, cx);
                        });
                        true
                    })
            });
        });
    }

    fn create_linked(
        &mut self,
        vault: Vault,
        path: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let created = self.create(New::Document, vault, path, cx);
        cx.spawn_in(window, async move |app, cx| {
            if let Err(error) = created.await {
                // Fails only once the window is gone.
                let _ = app.update_in(cx, |app, window, cx| {
                    let title = tr("The document was not created.", "문서를 만들지 못했습니다.");
                    notify(title, why_not_created(&error), window, cx);
                    // What has the name may be missing in the tree.
                    app.refresh(None, cx);
                });
            }
        })
        .detach();
    }

    /// Creates what belongs at `path` in the `vault`, if that is still open, and shows it.
    fn create(
        &mut self,
        new: New,
        vault: Vault,
        path: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), CreateError>> {
        if let Err(error) = self.check_open(&vault) {
            return Task::ready(Err(error.into()));
        }
        // Another Machine can take long.
        let created = smol::unblock({
            let vault = vault.clone();
            move || match new {
                New::Document => vault.create_document(&path),
                New::Folder => vault.create_folder(&path),
            }
        });
        cx.spawn(async move |app, cx| {
            let path = created.await?;
            // Fails only once the window is gone.
            let _ = app.update(cx, |app, cx| {
                // The user may have taken it off the list meanwhile.
                if app.opened_vault() != Some(&vault) {
                    return;
                }
                if new == New::Document {
                    app.new_document = Some(path.clone());
                    app.open_document(path.clone(), cx);
                }
                app.refresh(Some(path), cx);
                // The system does not tell of it on another Machine.
                app.outside.check();
            });
            Ok(())
        })
    }

    /// Has the user write in the open Document, if it was just created.
    pub fn edit_new_document(&mut self, cx: &mut Context<Self>) {
        let Some(new) = self.new_document.take() else {
            return;
        };
        if self.opened_document() != Some(&new) {
            return;
        }
        let (app, window) = (cx.entity(), self.window);
        cx.defer(move |cx| {
            // Fails only once the window is gone.
            let _ = window.update(cx, |_, window, cx| {
                app.update(cx, |app, cx| {
                    if app.mode(cx) == Mode::Read {
                        app.set_mode(Mode::Edit, window, cx);
                    } else {
                        app.focus_source(window, cx);
                    }
                });
            });
        });
    }

    /// Moves the Document or folder at `path` to the trash. Asks before when that loses a Draft, which
    /// may be all that is left, or takes along what the tree does not show, and always on another
    /// Machine, which has no trash.
    fn ask_to_delete(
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
        let mut unsaved = BTreeSet::new();
        for document in self.edited_within(&path, cx) {
            document.update(cx, |document, cx| document.keep_now(cx));
            let document = document.read(cx);
            if document.has_draft() {
                unsaved.insert(document.document.path().to_owned());
            }
        }
        cx.notify();
        let kept = drafts().within(&vault.id(), &path);
        let waiting = kept.and_then(|kept| {
            unsaved.extend(kept);
            drafts().waiting(&vault.id())
        });
        let mut waiting = match waiting {
            Ok(waiting) => waiting,
            Err(error) => {
                notify(self.not_deleted(), &error, window, cx);
                return;
            }
        };
        waiting.retain(|document| is_within(document, &path));
        if unsaved.is_empty() && !folder && !vault.is_elsewhere() {
            self.delete(vault, path, window, cx);
            return;
        }
        // The tree shows it for its Draft.
        let gone = !folder
            && !unsaved.is_empty()
            && matches!(vault.find(&path), Err(error) if error.kind() == io::ErrorKind::NotFound);
        let mut description = if gone {
            tr(
                format!("“{path}” was already deleted outside the app."),
                format!("“{path}”는 이미 앱 밖에서 지워졌습니다."),
            )
        } else if let Some(host) = vault.host() {
            let what = if folder {
                tr(
                    format!("“{path}” and all that is in it, also files not shown here,"),
                    format!("“{path}”와 여기에 보이지 않는 파일까지 그 안의 모든 것을"),
                )
            } else {
                tr(format!("“{path}”"), format!("“{path}”를"))
            };
            tr(
                format!(
                    "This deletes {what} from {host}. There is no trash on another machine: it \
                     cannot be brought back."
                ),
                format!(
                    "{what} {host}에서 지웁니다. 다른 컴퓨터에는 휴지통이 없어 되돌릴 수 없습니다."
                ),
            )
        } else if folder {
            tr(
                format!("“{path}” is moved with all that is in it, also files not shown here."),
                format!("“{path}”를 여기에 보이지 않는 파일까지 모두 함께 옮깁니다."),
            )
        } else {
            tr(
                format!("“{path}” is moved."),
                format!("“{path}”를 옮깁니다."),
            )
        };
        if !unsaved.is_empty() {
            let documents = Vec::from_iter(unsaved).join(", ");
            description += &tr(
                format!("\nUnsaved changes are lost: {documents}"),
                format!("\n저장하지 않은 변경은 사라집니다: {documents}"),
            );
        }
        if !waiting.is_empty() {
            let documents = waiting.join(", ");
            description += &tr(
                format!("\nSaves that still wait are dropped: {documents}"),
                format!("\n아직 기다리는 저장은 취소됩니다: {documents}"),
            );
        }
        if vault.is_elsewhere() && !gone {
            self.ask_to_delete_for_good(vault, path, description, window, cx);
            return;
        }
        let (title, ok) = if gone {
            (
                tr("Discard your changes?", "내 변경을 버릴까요?"),
                tr("Discard", "버리기"),
            )
        } else {
            (
                tr("Move to the trash?", "휴지통으로 옮길까요?"),
                tr("Move", "옮기기"),
            )
        };
        let app = cx.entity();
        window.close_all_dialogs(cx);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (app, vault, path) = (app.clone(), vault.clone(), path.clone());
            dialog
                .confirm()
                .title(title)
                .description(description.clone())
                .ok_text(ok)
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr("Cancel", "취소"))
                .on_ok(move |_, window, cx| {
                    app.update(cx, |app, cx| {
                        app.delete(vault.clone(), path.clone(), window, cx);
                    });
                    true
                })
        });
    }

    /// Asks to delete the item at `path` with nothing to bring it back. Only the button does it, never
    /// the Enter key by itself.
    fn ask_to_delete_for_good(
        &self,
        vault: Vault,
        path: String,
        description: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.entity();
        window.close_all_dialogs(cx);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (app, vault, path) = (app.clone(), vault.clone(), path.clone());
            // The first one has the focus.
            let cancel = Button::new("cancel")
                .label(tr("Cancel", "취소"))
                .on_click(|_, window, cx| window.close_dialog(cx));
            let delete = Button::new("delete")
                .danger()
                .label(tr("Delete for good", "완전히 지우기"))
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    app.update(cx, |app, cx| {
                        app.delete(vault.clone(), path.clone(), window, cx);
                    });
                });
            dialog
                .confirm()
                .title(tr("Delete for good?", "완전히 지울까요?"))
                .description(description.clone())
                .footer(h_flex().justify_end().gap_2().child(cancel).child(delete))
                // What the Enter key does when no button has the focus.
                .on_ok(|_, _, _| false)
        });
    }

    fn not_deleted(&self) -> &'static str {
        if self.is_elsewhere() {
            tr("It was not deleted.", "지우지 못했습니다.")
        } else {
            tr(
                "Nothing was moved to the trash.",
                "휴지통으로 옮기지 못했습니다.",
            )
        }
    }

    fn delete(&mut self, vault: Vault, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.check_open(&vault) {
            notify(self.not_deleted(), error, window, cx);
            return;
        }
        let taken = self.take_within(&path, cx);
        let edited = taken.edited.iter();
        let edited: Vec<_> = edited.map(|open| open.read(cx).document.clone()).collect();
        // Another Machine can take long.
        let deleted = smol::unblock({
            let (vault, path) = (vault.clone(), path.clone());
            move || {
                document::delete(&vault, &path, &drafts())?;
                for document in edited {
                    // It may have been kept again meanwhile.
                    if let Err(error) = document.discard_draft() {
                        eprintln!("{}: {error}", document.path());
                    }
                }
                io::Result::Ok(())
            }
        });
        cx.spawn_in(window, async move |app, cx| {
            let deleted = deleted.await;
            // Fails only once the window is gone.
            let _ = app.update_in(cx, |app, window, cx| {
                let still_open = app.opened_vault() == Some(&vault);
                match deleted {
                    Ok(()) if still_open => app.unmark_within(&path),
                    Ok(()) => {}
                    Err(error) => {
                        app.put_back(taken, cx);
                        notify(app.not_deleted(), explain(&error), window, cx);
                    }
                }
                if still_open {
                    app.refresh(None, cx);
                    app.outside.check();
                }
            });
        })
        .detach();
    }

    /// Those of the open Vault that were edited, at `path` or in that folder.
    fn edited_within(&self, path: &str, cx: &App) -> Vec<Entity<OpenDocument>> {
        let vault = self.opened_vault();
        let edited = self.left.iter().chain(self.open_editor()).filter(|open| {
            let open = open.read(cx);
            !open.untouched()
                && Some(open.document.vault()) == vault
                && is_within(open.document.path(), path)
        });
        edited.cloned().collect()
    }

    /// Closes what is at `path` or in that folder, and stops to keep its Drafts, so that none comes
    /// back while it is deleted.
    fn take_within(&mut self, path: &str, cx: &mut Context<Self>) -> Taken {
        let edited = self.edited_within(path, cx);
        for document in &edited {
            document.update(cx, |document, _| document.stop_keeping());
        }
        self.left.retain(|left| !edited.contains(left));
        let shown = matches!(&self.content, Content::Document { path: shown, .. } if is_within(shown, path));
        let content = shown.then(|| mem::replace(&mut self.content, Content::Nothing));
        let mut opened = None;
        if self
            .opened_document()
            .is_some_and(|open| is_within(open, path))
        {
            opened = self
                .layout
                .opened
                .as_mut()
                .and_then(|opened| opened.document.take());
            self.reading = Task::ready(());
            self.navigation.fail_reading();
            // Else the tree opens it again.
            self.tree
                .update(cx, |tree, cx| tree.set_selected_index(None, cx));
            self.set_content(Content::Nothing, cx);
        }
        cx.notify();
        Taken {
            edited,
            content,
            opened,
        }
    }

    /// Opens again what `take_within` closed.
    fn put_back(&mut self, taken: Taken, cx: &mut Context<Self>) {
        let nothing_open = self.opened_document().is_none();
        if let (Some(content), Some(document)) = (taken.content, taken.opened)
            && let Some(opened) = self.layout.opened.as_mut().filter(|_| nothing_open)
        {
            opened.document = Some(document);
            self.content = content;
            self.resume_update(cx);
        }
        for document in &taken.edited {
            document.update(cx, |document, cx| document.keep(cx));
        }
        let open = self.open_editor().cloned();
        let left = taken.edited.into_iter();
        self.left
            .extend(left.filter(|edited| Some(edited) != open.as_ref()));
        cx.notify();
    }
}

/// What was closed for a deletion.
struct Taken {
    edited: Vec<Entity<OpenDocument>>,
    content: Option<Content>,
    /// The path of the open Document.
    opened: Option<String>,
}

/// What the `error` says. When the connection was lost, the change may have been made all the same.
pub fn explain(error: &io::Error) -> String {
    let problem = Problem::of(error).map(|problem| problem.kind);
    if !matches!(problem, Some(ProblemKind::Lost | ProblemKind::Silent)) {
        return error.to_string();
    }
    tr(
        format!("{error} The change may have been made. You see it once connected again."),
        format!("{error} 이미 바뀌었을 수도 있습니다. 다시 연결되면 보입니다."),
    )
}

pub fn why_not_created(error: &CreateError) -> String {
    let why = match error {
        CreateError::Name(BadName::Empty) => tr("Type a name.", "이름을 입력하세요."),
        CreateError::Name(BadName::Hidden) => tr(
            "A name that starts with a dot is hidden, so the vault would not show it.",
            "점으로 시작하는 이름은 숨김 항목이라 Vault에 보이지 않습니다.",
        ),
        CreateError::Name(BadName::Character(c)) if c.is_control() => tr(
            "A name cannot hold a tab or another control character.",
            "이름에 탭 같은 제어 문자를 쓸 수 없습니다.",
        ),
        CreateError::Name(BadName::Character(c)) => {
            return tr(
                format!("A name cannot hold “{c}”, which not every system allows."),
                format!("모든 운영체제가 허용하지는 않는 “{c}”는 이름에 쓸 수 없습니다."),
            );
        }
        CreateError::Name(BadName::End) => tr(
            "A name cannot end in a dot or a space, which Windows does not allow.",
            "Windows가 허용하지 않아 이름을 점이나 공백으로 끝낼 수 없습니다.",
        ),
        CreateError::Name(BadName::Reserved) => tr(
            "Windows keeps this name for itself.",
            "Windows가 따로 쓰는 이름이라 쓸 수 없습니다.",
        ),
        CreateError::Name(BadName::TooLong) => tr("The name is too long.", "이름이 너무 깁니다."),
        CreateError::Exists => tr("This name is already taken.", "이미 있는 이름입니다."),
        CreateError::Ignored => tr(
            "Git ignores this name here, so the vault would not show it.",
            "여기서는 git이 무시하는 이름이라 Vault에 보이지 않습니다.",
        ),
        CreateError::Inside => tr(
            "A folder cannot be moved into itself.",
            "폴더를 그 폴더 안으로 옮길 수 없습니다.",
        ),
        CreateError::Failed(error) => return explain(error),
    };
    why.into()
}
