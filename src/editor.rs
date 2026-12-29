//! Editing the source of a Document, and the moments at which it is saved.

use std::mem;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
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
use markcenter::view_text::ViewText;

use crate::Markcenter;
use crate::editor_link::suggest_links;
use crate::navigate::Position;
use crate::open::{Content, notify};
use crate::problem::problem;
use crate::typing;

/// How long the user stops typing before a save.
const PAUSE: Duration = Duration::from_secs(1);

/// How the open Document is shown.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Read,
    Edit,
}

/// A Document that is open, or that was left and is not saved yet.
pub struct OpenDocument {
    pub document: Arc<Document>,
    /// `None` until it is first edited.
    editor: Option<Entity<EditorState>>,
    /// Where the editor starts, as an offset of its text.
    caret: usize,
    /// How often it was changed. Tells whether what was made of it is still up to date.
    pub changes: usize,
    progress: Progress,
    /// Why the last save failed. It stays until one succeeds.
    problem: Option<Unsaved>,
    /// Whether the file may hold something new.
    file_new: bool,
    /// Whether the tree lists it as deleted.
    known_deleted: bool,
    /// Whether the app itself changes the text of the editor.
    replacing: bool,
    /// Finds out whether another program changed the file. Replacing it stops it.
    looking: Task<()>,
    /// Saves after a pause. Replacing it starts the pause anew.
    pause: Task<()>,
    /// Replacing it only drops the result: a save that began ends, and the next one waits for it.
    saving: Task<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum Progress {
    /// Nothing was changed since the last save.
    Rest,
    Changed,
    Saving,
}

impl OpenDocument {
    /// With whether the `document` came with a Draft.
    pub fn new(document: Arc<Document>, draft: bool) -> Self {
        Self {
            document,
            editor: None,
            caret: 0,
            changes: 0,
            progress: if draft {
                Progress::Changed
            } else {
                Progress::Rest
            },
            problem: None,
            file_new: false,
            known_deleted: false,
            replacing: false,
            looking: Task::ready(()),
            pause: Task::ready(()),
            saving: Task::ready(()),
        }
    }

    /// Whether there never was anything to save.
    pub fn untouched(&self) -> bool {
        self.editor.is_none() && self.progress == Progress::Rest && self.problem.is_none()
    }

    /// Whether the last save failed.
    pub fn is_unsaved(&self) -> bool {
        self.problem.is_some()
    }

    /// Whether the last save came to an end, and all is in the file or kept as a Draft.
    fn safe(&self) -> bool {
        let kept = |problem: &Unsaved| problem.not_kept.is_none();
        self.progress == Progress::Rest && self.problem.as_ref().is_none_or(kept)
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
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("markdown")
                .soft_wrap(true)
                .line_number(false)
                .folding(false)
                .default_value(source);
            let colors = |_: &str| Some(Box::<Colors>::default() as Box<dyn InputHighlighter>);
            editor.set_highlighter_factory(Rc::new(colors), cx);
            suggest_links(&mut editor, app, self.document.clone());
            editor.set_selected_range(self.caret..self.caret, cx);
            editor
        });
        // Nothing here may change the text or the caret: the Korean input method of macOS replaces
        // the last letter over and over, and loses track.
        cx.subscribe(&editor, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) && !this.replacing {
                this.changes += 1;
                this.progress = Progress::Changed;
                this.pause = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PAUSE).await;
                    // Fails only once the Document is closed.
                    let _ = this.update(cx, |this, cx| this.save(cx));
                });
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
        self.progress == Progress::Rest && self.problem.is_none()
    }

    /// Whether the input method is in the middle of a letter. Never on macOS, where every step of it
    /// is a change.
    pub fn is_composing(&self, cx: &App) -> bool {
        let editor = self.editor.as_ref();
        editor.is_some_and(|editor| editor.read(cx).is_composing())
    }

    /// What the file holds, in a Conflict.
    pub fn conflict(&self) -> Option<&Theirs> {
        match &self.problem.as_ref()?.why {
            Why::Conflict(theirs) => Some(theirs),
            Why::Failed(_) => None,
        }
    }

    /// Something happened to the file.
    pub fn file_changed(&mut self, cx: &mut Context<Self>) {
        self.file_new = true;
        if self.problem.is_some() {
            // The Conflict may be another one now, or over.
            self.save(cx);
        } else if self.progress == Progress::Changed {
            // Mostly it was the app itself, and the user is still typing.
            let document = self.document.clone();
            let changed = cx.background_spawn(async move { document.is_changed_outside() });
            self.looking = cx.spawn(async move |this, cx| {
                if changed.await {
                    // Runs into the Conflict. Fails only once the Document is closed.
                    let _ = this.update(cx, |this, cx| this.save(cx));
                }
            });
        } else {
            cx.notify();
        }
    }

    /// Whether to look at the file now. Asked once for each change.
    pub fn is_file_new(&mut self) -> bool {
        self.is_saved() && mem::take(&mut self.file_new)
    }

    /// Leaves the file for after the next save.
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
        self.settle_as_saved();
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

    /// Lets go of the Draft.
    pub fn forget(&mut self) {
        self.editor = None;
        self.settle_as_saved();
    }

    fn settle_as_saved(&mut self) {
        self.progress = Progress::Rest;
        self.problem = None;
        self.looking = Task::ready(());
        self.pause = Task::ready(());
        self.saving = Task::ready(());
    }

    /// Settles a Conflict with what is in the editor.
    pub fn keep_mine(&mut self, cx: &mut Context<Self>) {
        if let Some(theirs) = self.conflict().cloned() {
            self.save_by(move |document| document.keep_mine(&theirs), cx);
        }
    }

    /// Saves in the background.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !self.untouched() {
            self.save_by(Document::save, cx);
        }
    }

    fn save_by(
        &mut self,
        save: impl FnOnce(&Document) -> Result<(), Unsaved> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.take_source(cx);
        self.pause = Task::ready(());
        self.progress = Progress::Saving;
        let document = self.document.clone();
        let saved = cx.background_spawn(async move { save(&document) });
        self.saving = cx.spawn(async move |this, cx| {
            let saved = saved.await;
            // Fails only once the Document is closed.
            let _ = this.update(cx, |this, cx| {
                this.problem = saved.err();
                // Undoing the changes ends a Conflict too, and the file is still another.
                this.file_new |= this.conflict().is_some();
                // Unless it was changed meanwhile.
                if this.progress == Progress::Saving {
                    this.progress = Progress::Rest;
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Saves before it returns, for when the app quits or the file goes.
    pub fn save_now(&mut self, cx: &App) {
        if self.untouched() {
            return;
        }
        self.take_source(cx);
        self.pause = Task::ready(());
        self.saving = Task::ready(());
        self.problem = self.document.save().err();
        self.progress = Progress::Rest;
    }
}

impl Markcenter {
    pub fn open_editor(&self) -> Option<&Entity<OpenDocument>> {
        match &self.content {
            Content::Document { document, .. } => Some(document),
            _ => None,
        }
    }

    /// Shows the `content` in place of the Document that is open, which is saved.
    pub fn set_content(&mut self, content: Content, cx: &mut Context<Self>) {
        let left = self.open_editor().cloned();
        self.content = content;
        if let Some(left) = left
            && self.open_editor() != Some(&left)
            && !left.read(cx).untouched()
        {
            left.update(cx, |left, cx| left.save(cx));
            self.left.push(left);
        }
        cx.notify();
    }

    /// Lets go of a Document that was left, once it is saved or kept as a Draft. Says so when it
    /// was not saved.
    pub fn document_changed(&mut self, document: &Entity<OpenDocument>, cx: &mut Context<Self>) {
        cx.notify();
        self.follow_file(document, cx);
        let state = document.read(cx);
        if !self.left.contains(document) || state.progress != Progress::Rest {
            return;
        }
        let safe = state.safe();
        if let Some(unsaved) = &state.problem {
            let message = format!("{}: {}", state.document.path(), cause(unsaved));
            let window = self.window;
            cx.defer(move |cx| {
                // Fails only once the window is gone.
                let _ = window.update(cx, |_, window, cx| {
                    notify(not_saved(), message, window, cx);
                });
            });
        }
        if safe {
            self.left.retain(|left| left != document);
        }
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(document) = self.open_editor().cloned() {
            document.update(cx, |document, cx| document.save(cx));
        }
    }

    /// Saves everything before it returns. Whether all is in the files or kept as Drafts.
    pub fn save_all(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.open_editor().cloned();
        let documents: Vec<_> = self.left.iter().cloned().chain(open).collect();
        for document in &documents {
            document.update(cx, |document, cx| document.save_now(cx));
        }
        self.left.retain(|left| !left.read(cx).safe());
        cx.notify();
        documents.iter().all(|document| document.read(cx).safe())
    }

    /// Saves everything, then has the app `quit`. When that would lose a Draft, asks before.
    pub fn save_and_quit(
        &mut self,
        quit: impl Fn(&mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.save_all(cx) {
            // Once this is no longer borrowed, since quitting saves again.
            cx.defer(quit);
            return;
        }
        let quit = Rc::new(quit);
        window.close_all_dialogs(cx);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let quit = quit.clone();
            dialog
                .confirm()
                .title(tr("Quit and lose changes?", "종료하고 변경을 버릴까요?"))
                .description(tr(
                    "Some changes can be neither saved nor kept on this computer. They are lost \
                     when the app quits.",
                    "저장할 수도, 이 컴퓨터에 보관할 수도 없는 변경이 있습니다. 앱을 종료하면 \
                     사라집니다.",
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

    /// Switches between the rendered text and the source.
    pub fn switch_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Content::Document {
            document, changes, ..
        } = &self.content
        else {
            return;
        };
        if self.mode == Mode::Read {
            self.mode = Mode::Edit;
            let app = cx.weak_entity();
            let editor = document.update(cx, |document, cx| document.editor(app, window, cx));
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else {
            window.blur(cx);
            // A Document that is still being read is rendered anyway.
            if document.read(cx).changes == *changes || self.navigation.is_reading() {
                self.mode = Mode::Read;
                self.settle(cx);
            } else {
                self.render_source(cx);
            }
        }
        cx.notify();
    }

    /// Renders the source as it was edited, then shows that at the caret.
    fn render_source(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open_editor() else {
            return;
        };
        let open = open.read(cx);
        open.take_source(cx);
        let caret = open.caret(cx).unwrap_or_default();
        let (document, made_of) = (open.document.clone(), open.changes);
        self.navigation.go_next(Position::Source(caret));
        self.navigation.start_reading();
        let rendered = cx.background_spawn(async move { ViewText::of(&document.text()) });
        self.reading = cx.spawn(async move |this, cx| {
            let rendered = rendered.await;
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| {
                this.navigation.end_reading(&rendered.text, cx);
                if let Content::Document { view, changes, .. } = &mut this.content {
                    **view = rendered;
                    *changes = made_of;
                }
                this.mode = Mode::Read;
                this.settle(cx);
                cx.notify();
            });
        });
    }

    /// The source of the open Document, when that is what to show.
    pub fn source(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.mode == Mode::Read {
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

    pub fn mode_button(&self, cx: &Context<Self>) -> Option<Div> {
        self.open_editor()?;
        let key = if cfg!(target_os = "macos") {
            "⌘E"
        } else {
            "Ctrl+E"
        };
        let (icon, tooltip) = match self.mode {
            Mode::Read => (IconName::Pencil, tr("Edit", "편집")),
            Mode::Edit => (IconName::BookOpen, tr("Read", "읽기")),
        };
        Some(
            div().mr_2().occlude().child(
                Button::new("mode")
                    .ghost()
                    .small()
                    .icon(icon)
                    .tooltip(format!("{tooltip} ({key})"))
                    .on_click(cx.listener(|this, _, window, cx| this.switch_mode(window, cx))),
            ),
        )
    }

    /// How far the saving of the open Document is.
    pub fn save_status(&self, cx: &Context<Self>) -> Option<Div> {
        let document = self.open_editor()?.read(cx);
        if self.mode == Mode::Read && document.untouched() {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let (text, color) = match (&document.problem, document.progress) {
            (Some(_), _) if document.conflict().is_some() => {
                (tr("Conflict", "충돌"), cx.theme().danger)
            }
            (Some(_), _) => (tr("Not saved", "저장 안 됨"), cx.theme().danger),
            (None, Progress::Rest) => (tr("Saved", "저장됨"), muted),
            (None, Progress::Changed) => (tr("Edited", "수정됨"), muted),
            (None, Progress::Saving) => (tr("Saving…", "저장 중…"), muted),
        };
        Some(div().mr_2().text_xs().text_color(color).child(text))
    }

    /// Why the open Document is not saved.
    pub fn save_problem(&self, cx: &Context<Self>) -> Option<Div> {
        let unsaved = self.open_editor()?.read(cx).problem.as_ref()?;
        if let Some(conflict) = self.conflict_problem(unsaved, cx) {
            return Some(conflict);
        }
        let key = if cfg!(target_os = "macos") {
            "⌘S"
        } else {
            "Ctrl+S"
        };
        let now = if unsaved.not_kept.is_none() {
            tr(
                format!(
                    "Your changes are kept on this computer, also after a restart. Press {key} to \
                     try again."
                ),
                format!(
                    "변경은 이 컴퓨터에 보관되어 앱을 다시 켜도 남아 있습니다. 다시 저장하려면 \
                     {key}를 누르세요."
                ),
            )
        } else {
            tr(
                format!(
                    "Your changes could not be kept on this computer either. Leave the app open, \
                     and press {key} to try again."
                ),
                format!(
                    "변경을 이 컴퓨터에 보관하지도 못했습니다. 앱을 끄지 말고 {key}를 눌러 다시 \
                     저장하세요."
                ),
            )
        };
        Some(problem(not_saved(), now, cause(unsaved), cx))
    }
}

fn not_saved() -> &'static str {
    tr("The document was not saved.", "문서를 저장하지 못했습니다.")
}

fn cause(unsaved: &Unsaved) -> String {
    let why = match &unsaved.why {
        Why::Conflict(_) => tr(
            "The file was changed or deleted outside the app, so it was left as it is.",
            "파일이 앱 밖에서 바뀌거나 지워져 그대로 두었습니다.",
        )
        .to_owned(),
        Why::Failed(error) => error.to_string(),
    };
    match &unsaved.not_kept {
        Some(error) => format!("{why} / {error}"),
        None => why,
    }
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
            styles.push((start..end, resolver.style(name).unwrap_or_default()));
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
