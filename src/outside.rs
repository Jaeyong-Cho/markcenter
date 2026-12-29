//! Following what other programs change in the open Vault, and the choices in a Conflict.

use std::collections::HashSet;
use std::io;
use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    diff::{Diff, DiffFile, DiffMode, DiffState},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::compare::{Edits, patch};
use markcenter::document::{Document, Theirs};
use markcenter::language::tr;
use markcenter::link::Documents;
use markcenter::rename::Plan;
use markcenter::vault::{Entry, Vault, add_documents, is_document, is_within};
use markcenter::view_text::ViewText;
use markcenter::watch::{Changes, Watch, watch};

use crate::editor::OpenDocument;
use crate::open::{Content, Listing, notify};
use crate::problem::problem;
use crate::{Markcenter, drafts, media};

/// What the app knows of the open Vault from its reports.
#[derive(Default)]
pub struct Outside {
    watch: Option<Watch>,
    /// The path of the item to show in the tree, once it is listed.
    show: Option<String>,
    /// Whether the open Document changed while it was read.
    missed: bool,
    /// Whether the Vault was ever listed.
    listed: bool,
    /// Why what is shown of a Vault on another Machine may be old.
    pub problem: Option<io::Error>,
    /// Looks for a Document that is not listed. Replacing it stops it.
    pub looking: Option<Task<()>>,
    /// Opens the Documents with a save that waited. Replacing it stops it.
    pub opening: Option<Task<()>>,
    comparison: Option<Comparison>,
    /// The paths of the Documents that have a Draft. `None` until the Vault is listed.
    drafts: Option<HashSet<String>>,
    /// The move that the tree still has to follow.
    moved: Option<Arc<Plan>>,
    /// Whether an earlier move cannot be finished. The next time the Vault is opened it is tried again.
    pub move_failed: bool,
    /// Replacing one of these stops it.
    _reports: Option<Task<()>>,
    listing: Option<Task<()>>,
    reading: Option<Task<()>>,
}

/// The two sides of a Conflict.
struct Comparison {
    document: EntityId,
    theirs: String,
    /// `None` until they are compared.
    result: Option<Compared>,
    _work: Task<()>,
}

enum Compared {
    Differ(Entity<DiffState>),
    /// They differ in line breaks at most.
    Same,
}

/// A Document as its file has it now.
pub struct Newer {
    pub document: Arc<Document>,
    pub view: ViewText,
    /// What changed in its text, and in the source that the editor shows.
    pub edits: Edits,
    pub source_edits: Edits,
}

impl Newer {
    /// `None` when the app cannot show it.
    fn than(old: &Document) -> io::Result<Option<Self>> {
        Ok(old.read_again()?.map(|new| Self::between(old, new)))
    }

    pub fn between(old: &Document, new: Document) -> Self {
        Self {
            view: ViewText::of(&new.text()),
            edits: Edits::between(&old.text(), &new.text()),
            source_edits: Edits::between(&old.source(), &new.source()),
            document: Arc::new(new),
        }
    }
}

impl Outside {
    /// Looks for changes that the system did not tell of.
    pub fn check(&self) {
        if let Some(watch) = &self.watch {
            watch.check();
        }
    }

    /// The Drafts are now at the paths after the move, and so are the folders in the tree once it is
    /// filled again.
    pub fn follow_move(&mut self, plan: Arc<Plan>) {
        if let Some(drafts) = &mut self.drafts {
            *drafts = drafts.iter().map(|path| plan.path(path)).collect();
        }
        self.moved = Some(plan);
    }

    pub fn take_move(&mut self) -> Option<Arc<Plan>> {
        self.moved.take()
    }
}

impl Markcenter {
    /// Lists the `vault`, and follows it from then on.
    pub fn watch_vault(&mut self, vault: Vault, cx: &mut Context<Self>) {
        let (send, reports) = smol::channel::unbounded();
        let watch = watch(vault, move |report| {
            // Fails only once the Vault is closed.
            let _ = send.try_send(report);
        });
        let reports = cx.spawn(async move |this, cx| {
            while let Ok(report) = reports.recv().await {
                // Fails only once the window is gone.
                let _ = this.update(cx, |this, cx| this.vault_changed(report, cx));
            }
        });
        self.outside = Outside {
            watch: Some(watch),
            _reports: Some(reports),
            ..Outside::default()
        };
    }

    /// Everything that follows the files of the Vault starts here.
    fn vault_changed(&mut self, report: io::Result<Changes>, cx: &mut Context<Self>) {
        cx.notify();
        let changes = match report {
            Ok(changes) => changes,
            // The copies are still there.
            Err(error) if self.outside.listed && self.is_elsewhere() => {
                self.outside.problem = Some(error);
                return;
            }
            Err(error) => {
                self.outside.listing = None;
                self.outline.forget_vault();
                self.listing = Listing::Failed(error);
                return;
            }
        };
        let mended = self.outside.problem.take().is_some();
        if mended {
            self.connected_again(cx);
        }
        self.finish_move(cx);
        self.save_waiting(cx);
        if let Some(entries) = changes.entries {
            self.outside.listed = true;
            // After a move by the app all is listed anew.
            if !self.moving {
                self.list(Task::ready(Ok(entries)), None, cx);
            }
        }
        self.read_links(&changes.files, cx);
        let Some(vault) = self.opened_vault() else {
            return;
        };
        let others = changes.files.iter().map(|file| vault.file(file));
        let others: HashSet<_> = others.filter(|file| !is_document(file)).collect();
        media::refresh_files(&others, cx);
        if self.moving {
            return;
        }
        let Some(path) = self.opened_document().map(str::to_owned) else {
            return;
        };
        // It may have been missing for lack of a connection.
        let retry = mended && matches!(self.content, Content::Failed(_));
        let changed = changes.files.contains(&path) || changes.unlisted.contains(&path);
        if !changed && !retry {
            return;
        }
        if self.navigation.is_reading() {
            self.outside.missed = true;
        } else if let Some(open) = self.open_editor().cloned() {
            open.update(cx, |open, cx| open.file_changed(cx));
        } else {
            // It could not be shown before.
            self.navigation.start_at_top();
            self.read_document(path, cx);
        }
    }

    /// Shows the `entries` of the open Vault, and the item at the path `show` in the tree. Also shows
    /// the Documents that are gone but have a Draft.
    pub fn list(
        &mut self,
        entries: Task<io::Result<Vec<Entry>>>,
        show: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.opened_vault().cloned() else {
            return;
        };
        if show.is_some() {
            self.outside.show = show;
        }
        let listed = cx.background_spawn(async move {
            let mut shown = entries.await?;
            let documents = shown.iter().filter(|entry| !entry.folder);
            let documents = Documents::new(documents.map(|entry| entry.path.clone()).collect());
            let drafts = drafts().documents(&vault.id()).unwrap_or_else(|error| {
                eprintln!("The drafts cannot be listed: {error}");
                Vec::new()
            });
            add_documents(&mut shown, drafts.clone());
            Ok((documents, shown, drafts))
        });
        self.outside.listing = Some(cx.spawn(async move |this, cx| {
            let listed = listed.await;
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| {
                this.listing = match listed {
                    Ok((documents, shown, drafts)) => {
                        // From then on, the open Documents tell.
                        if this.outside.drafts.is_none() {
                            this.outside.drafts = Some(drafts.into_iter().collect());
                            let open = this.left.iter().chain(this.open_editor());
                            for document in open.cloned().collect::<Vec<_>>() {
                                this.mark_draft(&document, cx);
                            }
                        }
                        this.navigation.set_documents(documents);
                        this.find_backlinks(cx);
                        let is_listed = |show: &mut String| shown.iter().any(|it| it.path == *show);
                        let show = this.outside.show.take_if(is_listed);
                        this.fill_tree(shown, show, cx);
                        Listing::Listed
                    }
                    Err(error) => Listing::Failed(error),
                };
                this.settle(cx);
                cx.notify();
            });
        }));
    }

    /// The open Document is read. It may have changed meanwhile.
    pub fn catch_up(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.outside.missed)
            && let Some(open) = self.open_editor().cloned()
        {
            open.update(cx, |open, cx| open.file_changed(cx));
        }
    }

    /// Has the tree show whether the `document` has a Draft.
    pub fn mark_draft(&mut self, document: &Entity<OpenDocument>, cx: &App) {
        let open = document.read(cx);
        if self.opened_vault() != Some(open.document.vault()) {
            return;
        }
        if let Some(drafts) = &mut self.outside.drafts {
            let path = open.document.path();
            if open.has_draft() {
                drafts.insert(path.to_owned());
            } else {
                drafts.remove(path);
            }
        }
    }

    /// Whether the tree shows that the Document at `path` has a Draft.
    pub fn is_marked(&self, path: &str) -> bool {
        let drafts = self.outside.drafts.as_ref();
        drafts.is_some_and(|drafts| drafts.contains(path))
    }

    /// No Draft is left of what was at `path` or in that folder.
    pub fn unmark_within(&mut self, path: &str) {
        if let Some(drafts) = &mut self.outside.drafts {
            drafts.retain(|document| !is_within(document, path));
        }
    }

    /// Something about the `document`, open or left, is new.
    pub fn follow_file(&mut self, document: &Entity<OpenDocument>, cx: &mut Context<Self>) {
        if document.update(cx, |document, _| document.is_deletion_new()) {
            self.refresh(None, cx);
        }
        if self.open_editor() != Some(document) {
            return;
        }
        let compared = |comparison: &Comparison| comparison.document == document.entity_id();
        if let Some(comparison) = self.outside.comparison.take_if(|it| compared(it)) {
            match document.read(cx).conflict() {
                Some(Theirs::Text(theirs)) if *theirs == comparison.theirs => {
                    self.outside.comparison = Some(comparison);
                }
                Some(Theirs::Text(_)) => self.compare(cx),
                _ => {}
            }
        }
        if document.update(cx, |document, _| document.is_file_new()) {
            self.read_theirs(false, cx);
        }
    }

    /// Shows the open Document as its file has it now, at the same place. When it has a Draft, the
    /// user has to have chosen to `discard` it.
    fn read_theirs(&mut self, discard: bool, cx: &mut Context<Self>) {
        let Some(open) = self.open_editor().cloned() else {
            return;
        };
        let state = open.read(cx);
        state.take_source(cx);
        let (document, changes) = (state.document.clone(), state.changes);
        let newer = cx.background_spawn(async move {
            // Not after a save by the app.
            (discard || document.is_changed_outside()).then(|| Newer::than(&document))
        });
        let window = self.window;
        self.outside.reading = Some(cx.spawn(async move |this, cx| {
            let Some(newer) = newer.await else {
                return;
            };
            // Both fail only once the window is gone.
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.open_editor() != Some(&open) || this.navigation.is_reading() {
                        return;
                    }
                    let state = open.read(cx);
                    // What the user typed in the meantime is a Draft.
                    if state.changes != changes || !(discard || state.is_saved()) {
                        open.update(cx, |open, cx| open.file_changed(cx));
                        return;
                    }
                    if state.is_composing(cx) {
                        open.update(cx, |open, _| open.look_later());
                        return;
                    }
                    this.show_theirs(&open, newer, discard, window, cx);
                });
            });
        }));
    }

    fn show_theirs(
        &mut self,
        open: &Entity<OpenDocument>,
        newer: io::Result<Option<Newer>>,
        discard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if discard {
            let gone = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
            let discarded = match &newer {
                // The Draft may be all there is.
                Err(error) if !gone(error) => Err(io::Error::other(error.to_string())),
                _ => open.read(cx).document.discard_draft(),
            };
            if let Err(error) = discarded {
                let title = tr(
                    "Your changes were not discarded.",
                    "내 변경을 버리지 못했습니다.",
                );
                notify(title, error, window, cx);
                return;
            }
        }
        self.outside.comparison = None;
        let newer = match newer {
            Ok(Some(newer)) => newer,
            other => {
                open.update(cx, |open, _| open.forget());
                self.mark_draft(open, cx);
                self.set_content(other.map_or_else(Content::Failed, |_| Content::NoText), cx);
                self.refresh(None, cx);
                return;
            }
        };
        open.update(cx, |open, cx| {
            open.replace(newer.document, &newer.source_edits, window, cx);
        });
        self.show_edits(newer.view, newer.edits, cx);
    }

    /// Shows both sides of the Conflict of the open Document.
    fn compare(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open_editor() else {
            return;
        };
        let state = open.read(cx);
        let Some(Theirs::Text(theirs)) = state.conflict().cloned() else {
            return;
        };
        state.take_source(cx);
        let document = open.entity_id();
        let patch = cx.background_spawn({
            let (theirs, mine) = (theirs.clone(), state.document.text());
            async move { patch(&theirs, &mine).map(|patch| DiffFile::parse(&patch)) }
        });
        let work = cx.spawn(async move |this, cx| {
            let patch = patch.await;
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| {
                let result = match patch {
                    None => Compared::Same,
                    // The app wrote the patch itself, so it can be read.
                    Some(files) => Compared::Differ(cx.new(|cx| {
                        let files = files.unwrap_or_default().into_iter();
                        let files = files.map(|file| file.with_language("markdown"));
                        DiffState::new(files, cx).with_mode(DiffMode::Split)
                    })),
                };
                if let Some(comparison) = &mut this.outside.comparison {
                    comparison.result = Some(result);
                }
                cx.notify();
            });
        });
        self.outside.comparison = Some(Comparison {
            document,
            theirs,
            result: None,
            _work: work,
        });
        cx.notify();
    }

    fn comparison(&self) -> Option<&Comparison> {
        let open = self.open_editor()?.entity_id();
        let comparison = self.outside.comparison.as_ref();
        comparison.filter(|comparison| comparison.document == open)
    }

    /// Both sides of the Conflict, when that is what to show.
    pub fn compared(&self, cx: &App) -> Option<Div> {
        let theme = cx.theme();
        let side = |name: &'static str| div().flex_1().px_3().child(name);
        let result = match &self.comparison()?.result {
            None => div().into_any_element(),
            Some(Compared::Same) => div()
                .p_3()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(tr(
                    "Only the line breaks differ.",
                    "줄바꿈 형식만 다릅니다.",
                ))
                .into_any_element(),
            Some(Compared::Differ(diff)) => Diff::new(diff)
                .header_visible(false)
                .soft_wrap(true)
                .size_full()
                .into_any_element(),
        };
        Some(
            v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    h_flex()
                        .py_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(side(tr("On disk", "디스크 것")))
                        .child(side(tr("Mine", "내 것"))),
                )
                .child(div().flex_1().min_h_0().child(result)),
        )
    }

    /// Says that the open Document is in a Conflict, and lets the user settle it.
    pub fn conflict_problem(
        &self,
        theirs: &Theirs,
        not_kept: Option<&io::Error>,
        cx: &Context<Self>,
    ) -> Div {
        let deleted = *theirs == Theirs::Deleted;
        let what = if deleted {
            tr(
                "This document has changes of yours, and was deleted outside the app.",
                "내 변경이 있는 문서가 앱 밖에서 지워졌습니다.",
            )
        } else {
            tr(
                "This document has changes of yours, and was also changed outside the app.",
                "내 변경이 있는 문서가 앱 밖에서도 바뀌었습니다.",
            )
        };
        let now = if *theirs == Theirs::NoText {
            tr(
                "The file is now too long or no UTF-8 text, so the app cannot replace it. To keep \
                 your changes, move the file away first. Nothing is saved until then.",
                "파일이 이제 너무 길거나 UTF-8 텍스트가 아니어서 앱이 바꿀 수 없습니다. 내 변경을 \
                 유지하려면 먼저 그 파일을 옮기세요. 그때까지 저장하지 않습니다.",
            )
        } else {
            tr(
                "Nothing is saved to the file until you choose. If you keep yours, save it \
                 afterwards.",
                "고를 때까지 파일에 저장하지 않습니다. 내 것을 유지한 뒤에는 직접 저장하세요.",
            )
        };
        let kept = match not_kept {
            None => tr(
                "Your changes are kept on this computer, also after a restart.",
                "내 변경은 이 컴퓨터에 보관되어 앱을 다시 켜도 남아 있습니다.",
            )
            .to_owned(),
            Some(error) => tr(
                format!(
                    "Your changes could not be kept on this computer. Leave the app open. {error}"
                ),
                format!("내 변경을 이 컴퓨터에 보관하지 못했습니다. 앱을 끄지 마세요. {error}"),
            ),
        };
        let comparing = self.comparison().is_some();
        let buttons =
            h_flex()
                .gap_2()
                .when(*theirs != Theirs::NoText, |buttons| {
                    let label = tr("Keep mine", "내 것 유지");
                    buttons.child(Button::new("keep-mine").small().label(label).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(open) = this.open_editor().cloned() {
                                open.update(cx, |open, cx| open.keep_mine(cx));
                            }
                        }),
                    ))
                })
                .child(
                    Button::new("read-theirs")
                        .small()
                        .label(if deleted {
                            tr("Discard mine", "내 것 버리기")
                        } else {
                            tr("Read the one on disk", "디스크 것 읽기")
                        })
                        .tooltip(tr("Discards your changes", "내 변경을 버립니다"))
                        .on_click(cx.listener(|this, _, _, cx| this.read_theirs(true, cx))),
                )
                .when(matches!(theirs, Theirs::Text(_)), |buttons| {
                    buttons.child(
                        Button::new("compare")
                            .small()
                            .ghost()
                            .label(if comparing {
                                tr("Close the comparison", "비교 닫기")
                            } else {
                                tr("Compare", "비교")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if comparing {
                                    this.outside.comparison = None;
                                    cx.notify();
                                } else {
                                    this.compare(cx);
                                }
                            })),
                    )
                });
        problem(what, now.into(), kept, cx).child(buttons)
    }
}
