//! Opening Vaults and Documents.

use std::collections::HashSet;
use std::io;
use std::iter::Peekable;
use std::sync::Arc;

use gpui_kit::component::{
    WindowExt as _,
    button::ButtonVariant,
    notification::Notification,
    text::TextViewState,
    tree::{TreeItem, TreeState},
};
use gpui_kit::*;
use markcenter::document::Document;
use markcenter::language::tr;
use markcenter::layout::Opened;
use markcenter::remote;
use markcenter::vault::{Address, Entry, Vault};
use markcenter::view_text::ViewText;

use crate::editor::OpenDocument;
use crate::navigate::{Navigation, Position};
use crate::outline::Outline;
use crate::outside::Outside;
use crate::view_mode::ViewUpdate;
use crate::{Markcenter, copies, drafts, media, moves, vault_at};

/// How far the tree of the open Vault is.
pub enum Listing {
    Loading,
    Listed,
    Failed(io::Error),
}

/// What the middle of the window shows.
pub enum Content {
    Nothing,
    Document {
        text: Entity<TextViewState>,
        /// As `Entry::path` is.
        path: String,
        /// What `text` was given.
        view: Box<ViewText>,
        document: Entity<OpenDocument>,
        /// The `changes` of the `document` that the `view` was made of.
        changes: usize,
        /// The next `view`.
        update: ViewUpdate,
    },
    /// No UTF-8 or too long.
    NoText,
    Failed(io::Error),
}

impl Markcenter {
    /// Reads the list of Vaults again. When the open one is not in it, opens the first.
    pub fn reload_vaults(&mut self, cx: &mut Context<Self>) {
        match self.vault_list.load() {
            Ok(vaults) => {
                self.vaults = vaults;
                self.list_problem = None;
                let open = self.opened_vault().map(Vault::address);
                if !self.vaults.iter().any(|vault| Some(vault) == open.as_ref()) {
                    match self.vaults.first().cloned() {
                        Some(vault) => self.open_vault(vault_at(vault), None, cx),
                        None => self.close_vault(cx),
                    }
                }
                self.forget_copies(cx);
            }
            Err(error) => self.list_problem = Some(error),
        }
        cx.notify();
    }

    /// Deletes the copies of the Vaults that are no longer on the list.
    fn forget_copies(&self, cx: &mut Context<Self>) {
        let listed = self.vaults.clone();
        cx.background_spawn(async move {
            let listed = listed
                .iter()
                .filter_map(|vault| Some((vault.host.as_deref()?, vault.path.to_str()?)));
            if let Err(error) = remote::forget_others(&copies(), listed) {
                eprintln!("{}: {error}", copies().display());
            }
        })
        .detach();
    }

    pub fn opened_vault(&self) -> Option<&Vault> {
        self.vault.as_ref()
    }

    /// Whether the `vault` that the user agreed to change is still the open one. The list of Vaults can
    /// change while a dialog is open.
    pub fn check_open(&self, vault: &Vault) -> io::Result<()> {
        if self.opened_vault() == Some(vault) {
            return Ok(());
        }
        Err(io::Error::other(tr(
            "This vault is no longer open, so nothing was changed.",
            "이 Vault가 더 이상 열려 있지 않아 아무것도 바꾸지 않았습니다.",
        )))
    }

    /// Whether the open Vault is on another Machine.
    pub fn is_elsewhere(&self) -> bool {
        self.vault.as_ref().is_some_and(Vault::is_elsewhere)
    }

    pub fn opened_document(&self) -> Option<&str> {
        self.layout.opened.as_ref()?.document.as_deref()
    }

    fn close_vault(&mut self, cx: &mut Context<Self>) {
        self.layout.opened = None;
        self.vault = None;
        self.set_content(Content::Nothing, cx);
        self.navigation = Navigation::default();
        self.outline = Outline::default();
        self.reading = Task::ready(());
        self.listing = Listing::Loading;
        self.outside = Outside::default();
        self.tree.update(cx, |tree, cx| tree.set_items([], cx));
        cx.notify();
    }

    /// Opens the `vault`, and the `document` in it.
    pub fn open_vault(&mut self, vault: Vault, document: Option<String>, cx: &mut Context<Self>) {
        self.close_vault(cx);
        if !vault.is_elsewhere()
            && let Err(error) = drafts().adopt(&vault.id())
        {
            eprintln!("Some drafts cannot be moved: {error}");
        }
        let Address { host, path } = vault.address();
        self.layout.opened = Some(Opened {
            host,
            vault: path,
            document: None,
        });
        self.vault = Some(vault.clone());
        match document {
            Some(document) if moves().has(&vault) => self.open_after_move(document, cx),
            Some(document) => self.open_document(document, cx),
            None => {}
        }
        self.watch_vault(vault, cx);
    }

    /// Lists the open Vault again, and shows the item at the path `show` in the tree.
    pub fn refresh(&mut self, show: Option<String>, cx: &mut Context<Self>) {
        let Some(vault) = self.opened_vault().cloned() else {
            return;
        };
        let entries = cx.background_spawn(smol::unblock(move || vault.entries()));
        self.list(entries, show, cx);
    }

    /// Shows the `entries`, with the same folders unfolded as before. Selects the item at the path
    /// `show`, or else the folder that was selected, or else the open Document.
    pub fn fill_tree(&mut self, entries: Vec<Entry>, show: Option<String>, cx: &mut Context<Self>) {
        let open = self.opened_document().map(SharedString::new);
        let moved = self.outside.take_move();
        self.tree.update(cx, |tree, cx| {
            // Where the user scrolled to stays, unless there is something to show.
            let first = tree.entry(0).is_none();
            let show = show.map(SharedString::from);
            let selected = tree.selected_item().filter(|item| item.is_folder());
            let selected = selected.map(|item| item.id.clone()).or(open);
            let mut unfolded = HashSet::new();
            for entry in (0..).map_while(|ix| tree.entry(ix)) {
                add_unfolded(entry.item(), &mut unfolded);
            }
            if let Some(moved) = moved {
                let paths = unfolded.iter().map(|path| moved.path(path).into());
                unfolded = paths.collect();
            }
            let entries = &mut entries.into_iter().peekable();
            tree.set_items(tree_items(entries, "", &unfolded), cx);
            if let Some(show) = show.or_else(|| selected.clone().filter(|_| first)) {
                select(tree, &show, cx);
            } else if let Some(selected) = selected {
                tree.set_selected_index(tree.index_of(&selected), cx);
            }
        });
    }

    /// Opens the Document at `path`, selects it in the tree, and scrolls to the offset `at` of its
    /// file.
    pub fn open_found(&mut self, path: String, at: Option<usize>, cx: &mut Context<Self>) {
        let item = SharedString::new(&*path);
        self.visit(path, at.map_or(Position::Top, Position::InFile), cx);
        self.tree.update(cx, |tree, cx| select(tree, &item, cx));
    }

    /// Opens the Document at `path` in the open Vault. The one before stays until it is read.
    pub fn open_document(&mut self, path: String, cx: &mut Context<Self>) {
        self.visit(path, Position::Top, cx);
    }

    /// Reads the Document at `path`. Where to go in it is set before, in `navigation`.
    pub fn read_document(&mut self, path: String, cx: &mut Context<Self>) {
        let (Some(opened), Some(vault)) = (&mut self.layout.opened, self.vault.clone()) else {
            return;
        };
        opened.document = Some(path.clone());
        self.navigation.start_reading();
        // The file may not have its changes yet.
        let edited = self.left.iter().chain(self.open_editor()).find(|open| {
            let open = open.read(cx);
            !open.untouched() && *open.document.vault() == vault && open.document.path() == path
        });
        let edited = edited.cloned();
        let (known, changes) = match &edited {
            Some(open) => {
                let open = open.read(cx);
                open.take_source(cx);
                (Some(open.document.clone()), open.changes)
            }
            None => (None, 0),
        };
        let drafts = drafts();
        let place = self.navigation.place_in_file();
        let text = cx.background_spawn({
            let path = path.clone();
            async move {
                let document = match known {
                    Some(document) => document,
                    // It may have to come from another Machine.
                    None => match smol::unblock(move || Document::open(vault, path, drafts)).await?
                    {
                        Some(document) => Arc::new(document),
                        None => return Ok(None),
                    },
                };
                let view = ViewText::of(&document.text());
                let draft = document.has_draft();
                let at = place.map(|at| document.from_file(at));
                Ok(Some((view, document, draft, at)))
            }
        });
        self.reading = cx.spawn(async move |this, cx| {
            let text = text.await;
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| {
                let content = match text {
                    Ok(Some((view, document, draft, at))) => {
                        if let Some(at) = at {
                            this.navigation.start_at(at);
                        }
                        media::refresh_images(cx);
                        let text = this.navigation.end_reading(&view.text, cx);
                        let document = edited.unwrap_or_else(|| {
                            Self::follow(OpenDocument::new(document, draft), cx)
                        });
                        this.left.retain(|left| *left != document);
                        if draft {
                            // Whatever became of the file since.
                            document.update(cx, |document, cx| document.file_changed(cx));
                        }
                        if this.can_save() {
                            document.update(cx, |document, cx| document.save_waiting(cx));
                        }
                        Content::Document {
                            text,
                            path,
                            view: Box::new(view),
                            document,
                            changes,
                            update: ViewUpdate::default(),
                        }
                    }
                    Ok(None) => Content::NoText,
                    Err(error) => Content::Failed(error),
                };
                this.set_content(content, cx);
                if !matches!(this.content, Content::Document { .. }) {
                    this.navigation.fail_reading();
                }
                this.place_caret(cx);
                this.settle(cx);
                this.catch_up(cx);
                // Typed while it was read.
                this.follow_changes(cx);
                this.edit_new_document(cx);
            });
        });
        cx.notify();
    }

    pub fn follow(document: OpenDocument, cx: &mut Context<Self>) -> Entity<OpenDocument> {
        let document = cx.new(|_| document);
        cx.observe(&document, |this, document, cx| {
            this.document_changed(&document, cx);
        })
        .detach();
        document
    }

    /// Asks for a folder, and adds it as a Vault.
    pub fn add_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Add", "추가").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let folder = match picked.await {
                Ok(Ok(Some(folders))) => folders.into_iter().next().map(Ok),
                Ok(Err(error)) => Some(Err(io::Error::other(error))),
                // Cancelled.
                _ => None,
            };
            let Some(folder) = folder else {
                return;
            };
            // Fails only once the window is gone.
            let _ = this.update_in(cx, |this, window, cx| {
                let added = folder.and_then(|folder| this.vault_list.add(&folder.into()));
                match added {
                    Ok(added) => {
                        this.open_vault(vault_at(added), None, cx);
                        this.reload_vaults(cx);
                    }
                    Err(error) => notify(
                        tr("The vault was not added.", "Vault를 추가하지 못했습니다."),
                        &error,
                        window,
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    /// Takes the open Vault off the list. Its files stay. Asks before when Drafts of it are kept.
    pub fn ask_to_remove_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // What was just typed is kept only after a pause.
        self.keep_all(cx);
        let Some(vault) = self.opened_vault() else {
            return;
        };
        let documents = match drafts().documents(&vault.id()) {
            Ok(documents) => documents,
            Err(error) => {
                notify(not_removed(), &error, window, cx);
                return;
            }
        };
        let address = vault.address();
        if documents.is_empty() {
            self.remove_vault(&address, window, cx);
            return;
        }
        let documents = documents.join(", ");
        let app = cx.entity();
        window.close_all_dialogs(cx);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (app, address) = (app.clone(), address.clone());
            dialog
                .confirm()
                .title(tr(
                    "Remove a vault with unsaved changes?",
                    "저장하지 않은 변경이 있는 Vault를 뺄까요?",
                ))
                .description(tr(
                    format!(
                        "These documents have changes that are not in the vault: {documents}. The \
                         changes stay on this computer, and are there again once you add the \
                         vault again."
                    ),
                    format!(
                        "Vault에 저장하지 않은 변경이 있는 문서: {documents}. 변경은 이 컴퓨터에 \
                         남아 있고, Vault를 다시 추가하면 다시 보입니다."
                    ),
                ))
                .ok_text(tr("Remove", "빼기"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr("Cancel", "취소"))
                .on_ok(move |_, window, cx| {
                    app.update(cx, |app, cx| app.remove_vault(&address, window, cx));
                    true
                })
        });
    }

    fn remove_vault(&mut self, vault: &Address, window: &mut Window, cx: &mut Context<Self>) {
        match self.vault_list.remove(vault) {
            Ok(()) => self.reload_vaults(cx),
            Err(error) => notify(not_removed(), &error, window, cx),
        }
    }
}

fn not_removed() -> &'static str {
    tr("The vault was not removed.", "Vault를 빼지 못했습니다.")
}

/// Selects the Document at `path` in the tree, and shows it there.
pub fn select(tree: &mut TreeState, path: &SharedString, cx: &mut Context<TreeState>) {
    tree.reveal_item(path, ScrollStrategy::Center, cx);
    tree.set_selected_index(tree.index_of(path), cx);
}

pub fn notify(title: &'static str, error: impl ToString, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::error(error.to_string()).title(title), cx);
}

/// Adds the paths of the unfolded folders in `item`, itself included.
fn add_unfolded(item: &TreeItem, unfolded: &mut HashSet<SharedString>) {
    if item.is_expanded() {
        unfolded.insert(item.id.clone());
    }
    for child in &item.children {
        add_unfolded(child, unfolded);
    }
}

/// The items of the folder at `parent`, which ends in `/` unless it is the Vault itself. `entries`
/// lists each folder right before what it holds.
fn tree_items(
    entries: &mut Peekable<impl Iterator<Item = Entry>>,
    parent: &str,
    unfolded: &HashSet<SharedString>,
) -> Vec<TreeItem> {
    let mut items = Vec::new();
    while let Some(entry) = entries.next_if(|entry| entry.path.starts_with(parent)) {
        let name = entry.path[parent.len()..].to_owned();
        let children = if entry.folder {
            tree_items(entries, &format!("{}/", entry.path), unfolded)
        } else {
            Vec::new()
        };
        let path = SharedString::from(entry.path);
        items.push(
            TreeItem::new(path.clone(), name)
                .folder(entry.folder)
                .expanded(unfolded.contains(&path))
                .children(children),
        );
    }
    items
}
