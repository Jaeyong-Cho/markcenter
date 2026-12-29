//! Writing and following Links in the editor.

use std::rc::Rc;

use gpui_kit::component::input::{CompletionProvider, EditorState, Rope, RopeExt as _};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, Range, TextEdit,
};
use markcenter::link::link_at;
use markcenter::suggest::{Suggestion, suggestions};

use crate::Markcenter;
use crate::editor::OpenDocument;

/// Suggests Documents and headings in the `editor` of the `document`.
pub fn suggest_links(
    editor: &mut EditorState,
    app: WeakEntity<Markcenter>,
    document: WeakEntity<OpenDocument>,
) {
    let lsp = editor.lsp_mut();
    lsp.completion_provider = Some(Rc::new(LinkCompletion { app, document }));
    // The menu cannot tell which part of a name an incomplete syllable matches.
    lsp.set_completion_highlighter(Rc::new(|_, _| Vec::new()));
}

struct LinkCompletion {
    app: WeakEntity<Markcenter>,
    document: WeakEntity<OpenDocument>,
}

impl CompletionProvider for LinkCompletion {
    fn completions(
        &self,
        text: &Rope,
        caret: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let line_start = caret - text.offset_to_point(caret).column;
        // To copy and parse the whole text is only worth it for a Link.
        if !text.slice(line_start..caret).to_string().contains("[[") {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        }
        let (text, app, document) = (text.clone(), self.app.clone(), self.document.clone());
        cx.spawn(async move |cx| {
            // Not before: the app may be what changes the text.
            let documents = app.read_with(cx, |app, _| app.navigation.documents())?;
            let document = document.read_with(cx, |open, _| open.document.clone())?;
            let items = cx.background_spawn(async move {
                let read = |path: &str| document.vault().read(path).ok().flatten();
                suggestions(&text.to_string(), caret, document.path(), &documents, read)
                    .into_iter()
                    .map(|suggestion| item(suggestion, &text))
                    .collect()
            });
            Ok(CompletionResponse::Array(items.await))
        })
    }

    /// Also when a letter is deleted. `completions` sees the text, which this does not.
    fn is_completion_trigger(&self, _: usize, _: &str, _: &mut App) -> bool {
        true
    }
}

fn item(suggestion: Suggestion, text: &Rope) -> CompletionItem {
    let Suggestion {
        label,
        detail,
        range,
        text: new_text,
    } = suggestion;
    let [start, end] = [range.start, range.end].map(|at| text.offset_to_position(at));
    CompletionItem {
        label,
        detail: (!detail.is_empty()).then_some(detail),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
            range: Range { start, end },
            new_text,
        })),
        ..CompletionItem::default()
    }
}

impl OpenDocument {
    /// Whether the editor shows suggestions, of which Enter accepts one.
    pub fn is_suggesting(&self, cx: &App) -> bool {
        let editor = self.open_editor();
        editor.is_some_and(|editor| editor.read(cx).completion_menu_state().open)
    }
}

impl Markcenter {
    /// Goes where the Link leads that the editor shows at `position` in the window.
    pub fn follow_link_in_source(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open_editor().cloned() else {
            return;
        };
        let Some(editor) = open.read(cx).open_editor() else {
            return;
        };
        let editor = editor.read(cx);
        let (offset, _) = editor.index_for_mouse_position(position);
        let source = editor.value();
        let to = cx.background_spawn(async move { link_at(&source, offset) });
        cx.spawn_in(window, async move |this, cx| {
            let Some(to) = to.await else {
                return;
            };
            // Fails only once the window is gone.
            let _ = this.update_in(cx, |this, window, cx| {
                if this.open_editor() == Some(&open) {
                    // The click did not reach the editor.
                    this.focus_source(window, cx);
                    this.follow_link(&to.to_url(), window, cx);
                }
            });
        })
        .detach();
    }
}
