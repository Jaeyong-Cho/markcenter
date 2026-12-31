//! Editing the source of a Document, keeping its Draft, and saving it when the user asks.

use std::io;
use std::mem;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    button::ButtonVariant,
    input::{
        Editor, EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputEvent,
        InputHighlighter, Rope, RopeExt as _,
    },
};
use gpui_kit::*;
use markcenter::compare::Edits;
use markcenter::document::{Document, Theirs, Unsaved, Why};
use markcenter::highlight;
use markcenter::language::tr;
use markcenter::layout::Mode;

use crate::Markcenter;
use crate::editor_link::suggest_links;
use crate::open::{Content, notify};
use crate::problem::problem;
use crate::theme;
use crate::typing;

/// How long after a change the Draft is kept on this computer. A crash loses no more than that.
const PAUSE: Duration = Duration::from_secs(1);
/// How long a save takes before the status says what it waits for.
const LONG: Duration = Duration::from_secs(5);
/// How long the app waits for another Machine to save before it quits. Else the save waits for the
/// next start.
const LAST_SAVE: Duration = Duration::from_secs(2);

/// A Document that is open, or that was left and whose Draft is not kept yet.
pub struct OpenDocument {
    pub document: Arc<Document>,
    /// `None` until it is first edited.
    editor: Option<Entity<EditorState>>,
    /// Where the editor starts, as an offset of its text.
    caret: usize,
    /// How often it was changed. Tells whether what was made of it is still up to date.
    pub changes: usize,
    /// The `changes` that are saved, or kept on this computer.
    kept: usize,
    /// Whether there are changes that are not in the file.
    draft: bool,
    /// Whether there ever were.
    touched: bool,
    /// Why the last save failed, or a Conflict found since. It stays until it is settled.
    problem: Option<Why>,
    /// The `changes` of the save that waits for a connection, if there is one.
    waiting: Option<usize>,
    /// Whether that is because the connection was just lost.
    lost: bool,
    /// Why the Draft is only in memory.
    not_kept: Option<io::Error>,
    /// Whether the user has yet to be told of a failure, should the Document be left.
    failure_new: bool,
    /// Whether the file may hold something new.
    file_new: bool,
    /// Whether the tree lists it as deleted.
    known_deleted: bool,
    /// Whether the app itself changes the text of the editor.
    replacing: bool,
    /// Looks for a Conflict. Replacing it stops it.
    looking: Task<()>,
    /// Keeps the Draft time and again, until it is kept and the user stops typing. Replacing it
    /// stops it.
    keeping: Option<Task<()>>,
    /// Replacing it only drops the result: a save that began ends, and the next one waits for it.
    saving: Option<Task<()>>,
    /// Has the status say so once that save takes long, and whether it does.
    lasting: Task<()>,
    lasts: bool,
    /// Tells when that save ended, also while the window is busy.
    save_ended: Option<Receiver<()>>,
}

impl OpenDocument {
    /// With whether the `document` came with a Draft.
    pub fn new(document: Arc<Document>, draft: bool) -> Self {
        Self {
            waiting: waiting(&document),
            lost: false,
            document,
            editor: None,
            caret: 0,
            changes: 0,
            kept: 0,
            draft,
            touched: draft,
            problem: None,
            not_kept: None,
            failure_new: false,
            file_new: false,
            known_deleted: false,
            replacing: false,
            looking: Task::ready(()),
            keeping: None,
            saving: None,
            lasting: Task::ready(()),
            lasts: false,
            save_ended: None,
        }
    }

    /// Whether there never was anything to save.
    pub fn untouched(&self) -> bool {
        self.editor.is_none() && !self.touched
    }

    /// Whether there are changes that are not in the file.
    pub fn has_draft(&self) -> bool {
        self.draft
    }

    /// Whether all is in the file or kept as a Draft.
    fn is_kept(&self) -> bool {
        self.kept == self.changes && self.not_kept.is_none()
    }

    /// Whether, besides, no save is under way.
    fn safe(&self) -> bool {
        self.saving.is_none() && self.is_kept()
    }

    /// Whether the connection was lost in a save since this was last asked.
    fn take_lost(&mut self) -> bool {
        mem::take(&mut self.lost)
    }

    /// Puts the caret at the `offset` of the Document's text.
    pub fn go_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.caret = self.document.to_source(offset);
        if let Some(editor) = &self.editor {
            let caret = self.caret;
            editor.update(cx, |editor, cx| editor.set_selected_range(caret..caret, cx));
        }
    }

    /// The offset of the caret in the Document's text. `None` when it was never edited.
    pub fn caret(&self, cx: &App) -> Option<usize> {
        let editor = self.editor.as_ref()?.read(cx);
        Some(self.document.from_source(editor.cursor()))
    }

    /// `None` until it is first edited.
    pub fn open_editor(&self) -> Option<&Entity<EditorState>> {
        self.editor.as_ref()
    }

    pub fn editor(
        &mut self,
        app: WeakEntity<Markcenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        if let Some(editor) = &self.editor {
            return editor.clone();
        }
        let source = self.document.source();
        let document = cx.weak_entity();
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("markdown")
                .soft_wrap(true)
                .line_number(false)
                .folding(false)
                .default_value(source);
            let colors = |_: &str| Some(Box::<Colors>::default() as Box<dyn InputHighlighter>);
            editor.set_highlighter_factory(Rc::new(colors), cx);
            suggest_links(&mut editor, app, document);
            editor.set_selected_range(self.caret..self.caret, cx);
            editor
        });
        // Nothing here may change the text or the caret: the Korean input method of macOS replaces
        // the last letter over and over, and loses track.
        cx.subscribe(&editor, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) && !this.replacing {
                this.changes += 1;
                this.draft = true;
                this.touched = true;
                this.keep_after(PAUSE, cx);
                cx.notify();
            }
        })
        .detach();
        self.editor = Some(editor.clone());
        editor
    }

    /// Hands what is in the editor to the `document`.
    pub fn take_source(&self, cx: &App) {
        if let Some(editor) = &self.editor {
            self.document.set_source(&editor.read(cx).value());
        }
    }

    /// Whether all changes are in the file.
    pub fn is_saved(&self) -> bool {
        !self.draft && self.saving.is_none() && self.problem.is_none()
    }

    /// Whether the input method is in the middle of a letter. Never on macOS, where every step of it
    /// is a change.
    pub fn is_composing(&self, cx: &App) -> bool {
        let editor = self.editor.as_ref();
        editor.is_some_and(|editor| editor.read(cx).is_composing())
    }

    /// What the file holds, in a Conflict.
    pub fn conflict(&self) -> Option<&Theirs> {
        match self.problem.as_ref()? {
            Why::Conflict(theirs) => Some(theirs),
            Why::Waiting | Why::Failed(_) => None,
        }
    }

    /// Something happened to the file.
    pub fn file_changed(&mut self, cx: &mut Context<Self>) {
        self.file_new = true;
        if self.draft {
            self.find_conflict(None, cx);
        } else {
            cx.notify();
        }
    }

    /// Finds out whether the Draft is in a Conflict now, or in one no more. Before, settles the one
    /// with `mine` in favor of the Draft.
    fn find_conflict(&mut self, mine: Option<Theirs>, cx: &mut Context<Self>) {
        self.file_new = false;
        self.take_source(cx);
        let (document, changes) = (self.document.clone(), self.changes);
        let found = cx.background_spawn(smol::unblock(move || {
            if let Some(theirs) = &mine {
                document.keep_mine(theirs);
            }
            // The tree shows a Document that is gone only when its Draft is kept. `keeping` tells
            // when that fails.
            let _ = document.keep();
            let found = document.find_conflict();
            (found, document.has_draft(), document.waiting().is_some())
        }));
        self.looking = cx.spawn(async move |this, cx| {
            let (found, draft, waiting) = found.await;
            // Fails only once the Document is closed.
            let _ = this.update(cx, |this, cx| {
                match found {
                    // Undone meanwhile, and the file is another.
                    Ok(Some(_)) if !this.draft => this.file_new = true,
                    Ok(Some(theirs)) => this.problem = Some(Why::Conflict(theirs)),
                    Ok(None) => {
                        if this.conflict().is_some() {
                            this.problem = None;
                        }
                        if this.changes == changes {
                            this.draft = draft;
                        }
                    }
                    // A save tells of it.
                    Err(_) => {}
                }
                this.waiting.take_if(|_| !waiting);
                cx.notify();
            });
        });
    }

    /// Keeps the Draft on this computer after the `pause`, and again until the user stops typing.
    fn keep_after(&mut self, mut pause: Duration, cx: &mut Context<Self>) {
        if self.keeping.is_some() && !pause.is_zero() {
            return;
        }
        self.keeping = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(before) = this.read_with(cx, |this, _| this.changes) else {
                    return;
                };
                cx.background_executor().timer(pause).await;
                pause = PAUSE;
                let kept = this.update(cx, |this, cx| {
                    this.take_source(cx);
                    let document = this.document.clone();
                    let kept = cx.background_spawn(async move { document.keep() });
                    (this.changes, kept)
                });
                // Each fails only once the Document is closed.
                let Ok((changes, kept)) = kept else {
                    return;
                };
                let kept = kept.await;
                let ended = this.update(cx, |this, cx| {
                    this.end_keep(kept, changes, cx);
                    let ended = this.changes == before && this.not_kept.is_none();
                    if ended && let Some(this_task) = this.keeping.take() {
                        // Not dropped: this runs in it.
                        this_task.detach();
                    }
                    cx.notify();
                    ended
                });
                if ended.unwrap_or(true) {
                    return;
                }
            }
        }));
    }

    /// The Document was kept as it was after the `changes`, with whether that made a Draft.
    fn end_keep(&mut self, kept: io::Result<bool>, changes: usize, cx: &mut Context<Self>) {
        match kept {
            Ok(draft) => {
                self.not_kept = None;
                self.kept = changes;
                if self.changes == changes && self.draft != draft {
                    self.draft = draft;
                    // Undoing the changes ends a Conflict too, and the file is still another.
                    self.problem = None;
                    self.file_new = true;
                }
            }
            Err(error) => {
                self.failure_new |= self.not_kept.is_none();
                self.not_kept = Some(error);
            }
        }
        if self.draft && self.file_new {
            self.find_conflict(None, cx);
        }
    }

    /// Whether to look at the file now. Asked once for each change. Not while the user types, who
    /// may only pass by the text of the file.
    pub fn is_file_new(&mut self) -> bool {
        self.is_saved() && self.keeping.is_none() && mem::take(&mut self.file_new)
    }

    /// Leaves the file for later.
    pub fn look_later(&mut self) {
        self.file_new = true;
    }

    /// Whether the Document was deleted, or came back, since this was last asked.
    pub fn is_deletion_new(&mut self) -> bool {
        let deleted = self.conflict() == Some(&Theirs::Deleted);
        mem::replace(&mut self.known_deleted, deleted) != deleted
    }

    /// Goes on with the `document`, which `edits` lead to from the source in the editor. The caret,
    /// the scroll position and the steps to undo stay.
    pub fn replace(
        &mut self,
        document: Arc<Document>,
        edits: &Edits,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.document = document;
        self.changes += 1;
        self.settle_as_saved();
        cx.notify();
        self.caret = edits.moved(self.caret);
        let (Some(editor), Some((before, after))) = (&self.editor, edits.span()) else {
            return;
        };
        let with = self.document.source()[after].to_owned();
        self.replacing = true;
        editor.update(cx, |editor, cx| {
            let selected = editor.selected_range();
            let selected = edits.moved(selected.start)..edits.moved(selected.end);
            let scroll = editor.scroll_offset();
            // What is at the top of the view, and in which of the lines on the screen it is.
            let height = editor.line_height().unwrap_or(px(1.));
            let top = ((-scroll.y / height) as usize)
                .min(editor.display_map().display_row_count().saturating_sub(1));
            let line = editor.display_map().display_row_to_buffer_line(top);
            let row = editor.display_map().buffer_line_to_display_row(line);
            let start = edits.moved(editor.text().line_start_offset(line));
            editor.begin_undo_group();
            editor.set_selected_range(before, cx);
            editor.replace(with, window, cx);
            editor.end_undo_group();
            editor.set_selected_range(selected, cx);
            let line = editor.text().offset_to_point(start).row;
            let moved = editor.display_map().buffer_line_to_display_row(line);
            let y = scroll.y + height * (row as f32 - moved as f32);
            editor.set_scroll_offset(point(scroll.x, y.min(px(0.))), cx);
        });
        // Once the editor has told of the change.
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            // Fails only once the Document is closed.
            let _ = this.update(cx, |this, _| this.replacing = false);
        });
    }

    /// Goes on with the `document`, which is this one after a move, and which `edits` lead to from the
    /// source in the editor.
    pub fn follow_move(
        &mut self,
        document: Arc<Document>,
        edits: &Edits,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(document, edits, window, cx);
        self.draft = self.document.has_draft();
        let as_it_is = |waits| if waits { self.changes } else { usize::MAX };
        self.waiting = self.document.waiting().map(as_it_is);
        self.touched |= self.draft;
        self.file_changed(cx);
    }

    /// Lets go of the Draft.
    pub fn forget(&mut self) {
        self.editor = None;
        self.touched = false;
        self.settle_as_saved();
    }

    fn settle_as_saved(&mut self) {
        self.draft = false;
        self.problem = None;
        self.waiting = None;
        self.not_kept = None;
        self.kept = self.changes;
        self.looking = Task::ready(());
        self.keeping = None;
        self.saving = None;
        self.save_ended = None;
    }

    /// Settles a Conflict with what is in the editor, for the next save.
    pub fn keep_mine(&mut self, cx: &mut Context<Self>) {
        if let Some(theirs) = self.conflict().cloned() {
            self.find_conflict(Some(theirs), cx);
        }
    }

    /// Saves in the background. Only for when the user asks: nothing else writes to the file. Unless
    /// that can be done `now`, the text as it is waits for `save_waiting`.
    pub fn save(&mut self, now: bool, cx: &mut Context<Self>) {
        if self.untouched() {
            return;
        }
        self.take_source(cx);
        // The save finds a Conflict itself.
        self.looking = Task::ready(());
        self.document.ask_to_save();
        if now || self.document.waiting().is_none() {
            self.start_save(self.changes, cx);
        } else {
            self.problem = None;
            self.waiting = Some(self.changes);
            self.saving = None;
            self.save_ended = None;
            self.keep(cx);
        }
        cx.notify();
    }

    /// Does the save that waits, if there is one.
    pub fn save_waiting(&mut self, cx: &mut Context<Self>) {
        if let Some(changes) = self.waiting.filter(|_| self.saving.is_none()) {
            self.start_save(changes, cx);
            cx.notify();
        }
    }

    /// Does the save that the user asked for after the `changes`.
    fn start_save(&mut self, changes: usize, cx: &mut Context<Self>) {
        let document = self.document.clone();
        let (end, ended) = channel();
        self.save_ended = Some(ended);
        // Not among the other tasks: it may take long.
        let saved = smol::unblock(move || {
            let saved = document.save_asked();
            // Fails when nobody waits for it.
            let _ = end.send(());
            saved
        });
        self.lasts = false;
        self.lasting = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LONG).await;
            // Fails only once the Document is closed.
            let _ = this.update(cx, |this, cx| {
                this.lasts = true;
                cx.notify();
            });
        });
        self.saving = Some(cx.spawn(async move |this, cx| {
            let saved = saved.await;
            // Fails only once the Document is closed.
            let _ = this.update(cx, |this, cx| {
                this.end_save(saved, changes);
                if let Some(this_task) = this.saving.take() {
                    // Not dropped: this runs in it.
                    this_task.detach();
                }
                if !this.safe() || this.changes != changes {
                    this.keep_after(PAUSE, cx);
                }
                cx.notify();
            });
        }));
    }

    /// The Document was saved as it was after the `changes`.
    fn end_save(&mut self, saved: Result<(), Unsaved>, changes: usize) {
        let waited = self.waiting.take().is_some();
        self.problem = None;
        self.not_kept = None;
        match saved {
            Ok(()) => {
                // Unless it was changed meanwhile.
                self.draft &= self.changes != changes;
                // That there is nothing to save ends a Conflict too, and the file is still another.
                self.file_new = true;
            }
            Err(unsaved) => {
                self.not_kept = unsaved.not_kept;
                if matches!(unsaved.why, Why::Waiting) {
                    self.waiting = Some(changes);
                    // Else it is tried again no sooner than the Vault is looked at.
                    self.lost = !waited;
                    self.failure_new |= !waited || self.not_kept.is_some();
                } else {
                    self.problem = Some(unsaved.why);
                    self.failure_new = true;
                }
            }
        }
        if self.not_kept.is_none() && changes <= self.changes {
            self.kept = self.kept.max(changes);
        }
    }

    /// Lets the save that is under way end, and keeps the Draft, before it returns: for when the app
    /// quits or the file goes. Does not wait long for another Machine: then the save is kept too.
    pub fn keep_now(&mut self, cx: &mut Context<Self>) {
        if self.untouched() {
            return;
        }
        if let Some(ended) = self.save_ended.take() {
            // Fails once it ended.
            let _ = if self.document.vault().is_elsewhere() {
                ended.recv_timeout(LAST_SAVE).ok()
            } else {
                ended.recv().ok()
            };
        }
        self.take_source(cx);
        let kept = self.document.keep();
        self.end_keep(kept, self.changes, cx);
        cx.notify();
    }

    /// Stops to keep the Draft, whose Document is being deleted.
    pub fn stop_keeping(&mut self) {
        self.keeping = None;
        self.looking = Task::ready(());
    }

    /// Keeps the Draft at once, and goes on with it.
    pub fn keep(&mut self, cx: &mut Context<Self>) {
        self.keep_after(Duration::ZERO, cx);
    }
}

impl Markcenter {
    pub fn open_editor(&self) -> Option<&Entity<OpenDocument>> {
        match &self.content {
            Content::Document { document, .. } => Some(document),
            _ => None,
        }
    }

    /// Shows the `content` in place of the Document that is open, whose Draft is kept.
    pub fn set_content(&mut self, content: Content, cx: &mut Context<Self>) {
        let left = self.open_editor().cloned();
        let editor = left.as_ref().and_then(|left| left.read(cx).editor.clone());
        self.content = content;
        if let Some(editor) = editor {
            self.go_on_writing(editor, cx);
        }
        if let Some(left) = left
            && self.open_editor() != Some(&left)
            && !left.read(cx).safe()
        {
            left.update(cx, |left, cx| {
                left.failure_new = false;
                left.keep(cx);
            });
            self.left.push(left);
        }
        self.find_backlinks(cx);
        cx.notify();
    }

    /// Has the user write in the open Document, if the `editor` of the one before had the focus.
    fn go_on_writing(&self, editor: Entity<EditorState>, cx: &mut Context<Self>) {
        let (app, window) = (cx.entity(), self.window);
        cx.defer(move |cx| {
            // Fails only once the window is gone.
            let _ = window.update(cx, |_, window, cx| {
                if editor.focus_handle(cx).is_focused(window) && app.read(cx).mode(cx) != Mode::Read
                {
                    app.update(cx, |app, cx| app.focus_source(window, cx));
                }
            });
        });
    }

    /// Lets go of a Document that was left, once it is saved or kept as a Draft. Says so when that
    /// fails.
    pub fn document_changed(&mut self, document: &Entity<OpenDocument>, cx: &mut Context<Self>) {
        cx.notify();
        self.follow_file(document, cx);
        self.follow_changes(cx);
        self.mark_draft(document, cx);
        if document.update(cx, |document, _| document.take_lost()) {
            // Has the window tell of it, and go on once it is back.
            self.outside.check();
        }
        if !self.left.contains(document) {
            return;
        }
        if document.update(cx, |document, _| mem::take(&mut document.failure_new)) {
            let state = document.read(cx);
            let (title, cause) = match (&state.problem, &state.not_kept) {
                (Some(why), not_kept) => (not_saved(), cause(why, not_kept.as_ref())),
                (None, Some(error)) => (not_kept_title(), error.to_string()),
                (None, None) if state.waiting.is_some() => {
                    (not_saved(), cause(&Why::Waiting, None))
                }
                (None, None) => return,
            };
            let message = format!("{}: {cause}", state.document.path());
            let window = self.window;
            cx.defer(move |cx| {
                // Fails only once the window is gone.
                let _ = window.update(cx, |_, window, cx| {
                    notify(title, message, window, cx);
                });
            });
        }
        if document.read(cx).safe() {
            self.left.retain(|left| left != document);
        }
    }

    /// Saves the open Document, as the user asks for.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(document) = self.open_editor().cloned() {
            let now = self.can_save();
            document.update(cx, |document, cx| document.save(now, cx));
        }
    }

    /// Keeps every Draft before it returns. Whether all is in the files or kept.
    pub fn keep_all(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.open_editor().cloned();
        let documents: Vec<_> = self.left.iter().cloned().chain(open).collect();
        for document in &documents {
            document.update(cx, |document, cx| document.keep_now(cx));
        }
        self.left.retain(|left| !left.read(cx).safe());
        cx.notify();
        documents.iter().all(|document| document.read(cx).is_kept())
    }

    /// Keeps every Draft, then has the app `quit`. When that would lose one, asks before.
    pub fn keep_and_quit(
        &mut self,
        quit: impl Fn(&mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // It takes a moment. Should the app be stopped anyway, the next start finishes it.
        if self.moving {
            return;
        }
        if self.keep_all(cx) {
            // Once this is no longer borrowed, since quitting keeps them again.
            cx.defer(quit);
            return;
        }
        let open = self.open_editor().cloned();
        let documents: Vec<_> = self.left.iter().cloned().chain(open).collect();
        let lost = documents.iter().filter_map(|document| {
            document.update(cx, |document, _| {
                // The dialog says it. A notification would cover it.
                document.failure_new = false;
                (!document.is_kept()).then(|| document.document.path().to_owned())
            })
        });
        let lost = Vec::from_iter(lost).join(", ");
        window.clear_notifications(cx);
        let quit = Rc::new(quit);
        window.close_all_dialogs(cx);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let quit = quit.clone();
            dialog
                .confirm()
                .title(tr("Quit and lose changes?", "종료하고 변경을 버릴까요?"))
                .description(tr(
                    format!(
                        "Some unsaved changes cannot be kept on this computer. They are lost when \
                         the app quits: {lost}"
                    ),
                    format!(
                        "저장하지 않은 변경 중에 이 컴퓨터에 보관할 수 없는 것이 있습니다. 앱을 \
                         종료하면 사라집니다: {lost}"
                    ),
                ))
                .ok_text(tr("Quit", "종료"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr("Cancel", "취소"))
                .on_ok(move |_, _, cx| {
                    let quit = quit.clone();
                    cx.defer(move |cx| quit(cx));
                    true
                })
        });
    }

    /// The source of the open Document, when that is what to show.
    pub fn source(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.mode(cx) == Mode::Read {
            return None;
        }
        let document = self.open_editor()?.clone();
        let app = cx.weak_entity();
        let editor = document.update(cx, |document, cx| document.editor(app, window, cx));
        let follow = cx.listener(|this, event: &MouseDownEvent, window, cx| {
            if event.button == MouseButton::Left && event.modifiers == Modifiers::secondary_key(cx)
            {
                cx.stop_propagation();
                this.follow_link_in_source(event.position, window, cx);
            }
        });
        let field = div().flex_1().min_h_0().px_5().py_2();
        Some(
            typing::with_keys(field, &document, &editor)
                .capture_any_mouse_down(follow)
                .child(
                    Editor::new(&editor)
                        // Has the background of the window.
                        .appearance(false)
                        .h(relative(1.))
                        .aria_label(tr("Source", "원문")),
                ),
        )
    }

    /// Whether the open Document has changes that are not saved.
    pub fn save_status(&self, cx: &Context<Self>) -> Option<Div> {
        let document = self.open_editor()?.read(cx);
        if self.mode(cx) == Mode::Read && document.untouched() {
            return None;
        }
        let theme = cx.theme();
        let (text, color) = if document.saving.is_some() {
            (tr("Saving…", "저장 중…"), theme.muted_foreground)
        } else if document.conflict().is_some() {
            (tr("Conflict", "충돌"), theme.danger)
        } else if document.problem.is_some() {
            (tr("Save failed", "저장 실패"), theme.danger)
        } else if let Some(changes) = document.waiting {
            let text = if changes == document.changes {
                tr("Waiting to save", "저장 대기 중")
            } else {
                tr(
                    "Unsaved changes, an earlier save waits",
                    "저장하지 않은 변경, 이전 저장은 대기 중",
                )
            };
            (text, theme.foreground)
        } else if document.draft {
            (
                tr("Unsaved changes", "저장하지 않은 변경"),
                theme.foreground,
            )
        } else {
            (tr("Saved", "저장됨"), theme.muted_foreground)
        };
        let host = document.document.vault().host();
        let host = host.filter(|_| document.saving.is_some() && document.lasts);
        let text = host.map_or(SharedString::from(text), |host| {
            let text = tr(
                format!("Saving… {host} has yet to answer"),
                format!("저장 중… {host}의 응답을 기다립니다"),
            );
            text.into()
        });
        Some(div().mr_2().text_xs().text_color(color).child(text))
    }

    /// Why the open Document is not saved, or its Draft not kept.
    pub fn save_problem(&self, cx: &Context<Self>) -> Option<Div> {
        let document = self.open_editor()?.read(cx);
        let not_kept = document.not_kept.as_ref();
        if let Some(theirs) = document.conflict() {
            return Some(self.conflict_problem(theirs, not_kept, cx));
        }
        let key = if cfg!(target_os = "macos") {
            "⌘S"
        } else {
            "Ctrl+S"
        };
        let (title, now, cause) = match (&document.problem, not_kept) {
            (None, None) => return None,
            (None, Some(error)) => (
                not_kept_title(),
                tr(
                    format!("Press {key} to save them, or leave the app open."),
                    format!("{key}를 눌러 저장하거나, 앱을 끄지 마세요."),
                ),
                error.to_string(),
            ),
            (Some(why), None) => (
                not_saved(),
                tr(
                    format!(
                        "Your changes are kept on this computer, also after a restart. Press \
                         {key} to try again."
                    ),
                    format!(
                        "변경은 이 컴퓨터에 보관되어 앱을 다시 켜도 남아 있습니다. 다시 \
                         저장하려면 {key}를 누르세요."
                    ),
                ),
                cause(why, None),
            ),
            (Some(why), not_kept) => (
                not_saved(),
                tr(
                    format!(
                        "Your changes could not be kept on this computer either. Leave the app \
                         open, and press {key} to try again."
                    ),
                    format!(
                        "변경을 이 컴퓨터에 보관하지도 못했습니다. 앱을 끄지 말고 {key}를 눌러 \
                         다시 저장하세요."
                    ),
                ),
                cause(why, not_kept),
            ),
        };
        Some(problem(title, now, cause, cx))
    }
}

fn not_saved() -> &'static str {
    tr("The document was not saved.", "문서를 저장하지 못했습니다.")
}

fn not_kept_title() -> &'static str {
    tr(
        "Unsaved changes could not be kept on this computer.",
        "저장하지 않은 변경을 이 컴퓨터에 보관하지 못했습니다.",
    )
}

fn cause(why: &Why, not_kept: Option<&io::Error>) -> String {
    let why = match why {
        Why::Conflict(_) => tr(
            "The file was changed or deleted outside the app, so it was left as it is.",
            "파일이 앱 밖에서 바뀌거나 지워져 그대로 두었습니다.",
        )
        .to_owned(),
        Why::Waiting => tr(
            "It is saved once its vault is open and connected.",
            "Vault가 열려 있고 연결되면 저장합니다.",
        )
        .to_owned(),
        Why::Failed(error) => error.to_string(),
    };
    match not_kept {
        Some(error) => format!("{why} / {error}"),
        None => why,
    }
}

/// The `waiting` of a Document that was just opened.
fn waiting(document: &Document) -> Option<usize> {
    let as_it_is = document.waiting()?;
    // An earlier text has no number.
    Some(if as_it_is { 0 } else { usize::MAX })
}

/// Colors the source in the editor.
#[derive(Default)]
struct Colors(Vec<(Range<usize>, &'static str)>);

impl InputHighlighter for Colors {
    fn language(&self) -> SharedString {
        "markdown".into()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        self.0 = highlight::spans(&text.to_string());
    }

    /// Has to cover the whole `range` without gaps.
    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut styles = Vec::new();
        let mut at = range.start;
        let first = self.0.partition_point(|(span, _)| span.end <= range.start);
        for (span, name) in &self.0[first..] {
            if span.start >= range.end {
                break;
            }
            let (start, end) = (span.start.max(at), span.end.min(range.end));
            if at < start {
                styles.push((at..start, HighlightStyle::default()));
            }
            let mut style = resolver.style(name).unwrap_or_default();
            if let Some(level) = name.strip_prefix("title.") {
                style.color = Some(theme::heading(level.parse().expect("from 1 to 6")));
            }
            styles.push((start..end, style));
            at = end;
        }
        if at < range.end {
            styles.push((at..range.end, HighlightStyle::default()));
        }
        styles
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}
