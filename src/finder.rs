//! The dialog that finds a Document of the open Vault by its name or by its text.

use std::cell::Cell;
use std::future::poll_fn;
use std::io;
use std::sync::Arc;
use std::task::Poll;

use gpui_kit::component::{
    ActiveTheme as _, IndexPath, WindowExt as _, h_flex,
    list::{List, ListDelegate, ListItem, ListState},
    v_flex,
};
use gpui_kit::*;
use markcenter::language::tr;
use markcenter::search::{self, Line, Query};
use markcenter::vault::Vault;

use crate::Markcenter;

/// How many lines a search by text shows.
const MAX_LINES: usize = 1000;

#[derive(Clone, Copy, PartialEq)]
pub enum FindBy {
    Name,
    Text,
}

enum Found {
    Document(String),
    Line(Line),
}

struct Finder {
    app: WeakEntity<Markcenter>,
    by: FindBy,
    vault: Vault,
    /// `None` until they are listed.
    documents: Option<io::Result<Arc<[String]>>>,
    query: Arc<Query>,
    found: Vec<Found>,
    selected: Option<IndexPath>,
    /// Lists the Documents, then searches their text. Replacing it stops it.
    work: Task<()>,
    /// Whether `found` is still that of an earlier query.
    searching: bool,
}

/// Opens the dialog, in place of one that is open.
pub fn open(app: &Entity<Markcenter>, by: FindBy, window: &mut Window, cx: &mut App) {
    let Some(folder) = app.read(cx).opened_vault() else {
        return;
    };
    let finder = Finder {
        app: app.downgrade(),
        by,
        vault: Vault::local(folder),
        documents: None,
        query: Arc::new(Query::new("")),
        found: Vec::new(),
        selected: None,
        work: Task::ready(()),
        searching: false,
    };
    let list = cx.new(|cx| {
        let mut list = ListState::new(finder, window, cx).searchable(true);
        list.delegate_mut().list_documents(window, cx);
        list
    });
    let unfocused = Cell::new(true);
    window.close_all_dialogs(cx);
    window.open_dialog(cx, move |dialog, window, cx| {
        if unfocused.replace(false) {
            list.update(cx, |list, cx| list.focus(window, cx));
        }
        dialog
            .close_button(false)
            .w(px(640.))
            .p_0()
            .child(
                div()
                    .h(px(420.))
                    .child(List::new(&list).p_1().search_placeholder(match by {
                        FindBy::Name => tr("Open a document by name", "이름으로 문서 열기"),
                        FindBy::Text => tr("Search the text of the vault", "Vault 본문 검색"),
                    })),
            )
    });
}

impl Finder {
    fn list_documents(&mut self, window: &Window, cx: &mut Context<ListState<Self>>) {
        let vault = self.vault.clone();
        let documents = cx.background_spawn(async move { vault.documents() });
        self.work = cx.spawn_in(window, async move |list, cx| {
            let documents = documents.await;
            // Fails only once the window is gone.
            let _ = list.update_in(cx, |list, window, cx| {
                let finder = list.delegate_mut();
                finder.documents = Some(documents.map(Arc::from));
                // For what was typed meanwhile.
                finder.search(window, cx);
                select_first(list, window, cx);
            });
        });
    }

    fn search(&mut self, window: &Window, cx: &mut Context<ListState<Self>>) {
        let Some(Ok(documents)) = &self.documents else {
            return;
        };
        if self.by == FindBy::Name {
            self.found = search::by_name(documents, &self.query)
                .into_iter()
                .map(|document| Found::Document(document.to_owned()))
                .collect();
            return;
        }
        let lines = lines(self.vault.clone(), documents.clone(), self.query.clone());
        let lines = cx.background_spawn(lines);
        self.searching = true;
        self.work = cx.spawn_in(window, async move |list, cx| {
            let lines = lines.await;
            // Fails only once the window is gone.
            let _ = list.update_in(cx, |list, window, cx| {
                let finder = list.delegate_mut();
                finder.found = lines.into_iter().map(Found::Line).collect();
                finder.searching = false;
                select_first(list, window, cx);
            });
        });
    }
}

fn select_first(
    list: &mut ListState<Finder>,
    window: &mut Window,
    cx: &mut Context<ListState<Finder>>,
) {
    let first = (!list.delegate().found.is_empty()).then(IndexPath::default);
    list.set_selected_index(first, window, cx);
    cx.notify();
}

/// The first lines of the `documents` that hold the `query`.
async fn lines(vault: Vault, documents: Arc<[String]>, query: Arc<Query>) -> Vec<Line> {
    let mut lines = Vec::new();
    for found in search::by_text(&vault, &documents, &query) {
        lines.extend(found);
        if lines.len() >= MAX_LINES {
            lines.truncate(MAX_LINES);
            break;
        }
        // Where the search stops once the next letter is typed.
        yield_now().await;
    }
    lines
}

async fn yield_now() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            return Poll::Ready(());
        }
        yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

impl ListDelegate for Finder {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = Arc::new(Query::new(query));
        self.search(window, cx);
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.found.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let muted = cx.theme().muted_foreground;
        let row = match self.found.get(ix.row)? {
            Found::Document(document) => {
                let (folder, name) = document.rsplit_once('/').unwrap_or(("", document));
                h_flex()
                    .gap_2()
                    .child(div().flex_shrink_0().child(name.to_owned()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(folder.to_owned()),
                    )
            }
            Found::Line(line) => {
                let found = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    background_color: Some(cx.theme().selection),
                    ..Default::default()
                };
                let text = StyledText::new(line.text.clone())
                    .with_highlights([(line.found.clone(), found)]);
                v_flex().child(div().truncate().child(text)).child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(line.document.clone()),
                )
            }
        };
        Some(
            ListItem::new(ix)
                .px_2()
                .py_1()
                .rounded_sm()
                .text_sm()
                .child(row.w_full().min_w_0()),
        )
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        Some(match self.found.get(ix.row)? {
            Found::Document(document) => document.into(),
            Found::Line(line) => format!("{}, {}", line.text, line.document).into(),
        })
    }

    fn render_section_footer(
        &mut self,
        _: usize,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<impl IntoElement> {
        (self.by == FindBy::Text && self.found.len() == MAX_LINES).then(|| {
            message(
                tr(
                    format!("Only the first {MAX_LINES} lines are shown."),
                    format!("처음 {MAX_LINES}줄만 표시합니다."),
                ),
                cx,
            )
        })
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        let text = match &self.documents {
            Some(Err(error)) => tr(
                format!("The folder cannot be read: {error}"),
                format!("폴더를 읽을 수 없습니다: {error}"),
            ),
            Some(Ok(_)) if !self.searching && !self.query.is_empty() => {
                tr("Nothing was found.", "찾은 것이 없습니다.").into()
            }
            _ => String::new(),
        };
        message(text, cx)
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if self.searching {
            return;
        }
        let Some(found) = self.selected.and_then(|ix| self.found.get(ix.row)) else {
            return;
        };
        let (document, at) = match found {
            Found::Document(document) => (document.clone(), None),
            Found::Line(line) => (line.document.clone(), Some(line.at)),
        };
        window.close_dialog(cx);
        // Fails only once the window is gone.
        let _ = self
            .app
            .update(cx, |app, cx| app.open_found(document, at, cx));
    }
}

fn message(text: String, cx: &App) -> Div {
    div()
        .p_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
