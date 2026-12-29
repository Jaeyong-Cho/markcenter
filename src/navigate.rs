//! Following Links, and going back and forward.

use std::io;
use std::mem;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::text::InlineElement;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    h_flex,
    notification::Notification,
    text::{
        InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin, RangeHighlight,
        RenderedText, TextViewState, markdown_ast,
    },
};
use gpui_kit::*;
use markcenter::heading::{Fragment, headings};
use markcenter::history::History;
use markcenter::language::tr;
use markcenter::layout::Mode;
use markcenter::link::{Destination, Documents, Lead, Place};
use markcenter::rename::Plan;
use markcenter::view_text::heading_marked;

use crate::open::{Content, Listing, select};
use crate::view_mode::{Scrolling, Spot};
use crate::{Markcenter, media};

actions!(markcenter, [Back, Forward]);

/// Where in a Document.
#[derive(Clone)]
pub enum Position {
    Top,
    Heading(Fragment),
    /// An offset of the source.
    Source(usize),
    /// An offset of the file. In the Draft it may be elsewhere, which only reading the Document tells.
    InFile(usize),
    /// Where the user left the view.
    Left(Spot),
}

/// A Document that the user left.
struct Stop {
    document: String,
    position: Position,
}

/// Where the user is in the open Vault, and was before.
#[derive(Default)]
pub struct Navigation {
    documents: Arc<Documents>,
    history: History<Stop>,
    /// Where to go in the open Document, once its text is there.
    going: Option<Position>,
    /// The text that shows which of its Links lead nowhere.
    marked: Option<RenderedText>,
    /// Shows one Document after the other. It gets the extensions of the view only when it is first
    /// drawn, so a new one for each Document would show that without them for a moment.
    text: Option<(Entity<TextViewState>, Subscription)>,
    /// Whether `text` was drawn.
    drawn: bool,
    /// Whether the open Document is still being read. The window shows the one before.
    reading: bool,
    /// Whether the rows of `text` are those of a Document before.
    stale_rows: bool,
    /// What an edit did to the rows of `text`, which is not drawn yet: the rows that go, and how
    /// many come in their place.
    changed_rows: Option<(Range<usize>, usize)>,
    /// The row that then is at the top, when that is known better than from the `changed_rows`.
    top_row: Option<usize>,
    /// Goes to a line within a block. Replacing it stops it.
    scrolling: Option<Task<()>>,
}

impl Navigation {
    pub fn set_documents(&mut self, documents: Documents) {
        self.documents = Arc::new(documents);
        self.marked = None;
    }

    /// Has back and forward lead to what moved.
    pub fn follow_move(&mut self, plan: &Plan) {
        for stop in self.history.places() {
            stop.document = plan.path(&stop.document);
        }
    }

    pub fn documents(&self) -> Arc<Documents> {
        self.documents.clone()
    }

    /// Whether the open Document still has to go somewhere.
    pub fn is_going(&self) -> bool {
        self.going.is_some()
    }

    /// Has the open Document start at its top, once its text is there.
    pub fn start_at_top(&mut self) {
        self.going = Some(Position::Top);
    }

    /// The place in the file of the open Document to go to.
    pub fn place_in_file(&self) -> Option<usize> {
        match self.going {
            Some(Position::InFile(at)) => Some(at),
            _ => None,
        }
    }

    /// Has the open Document start at the offset `at` of its text, once that is there.
    pub fn start_at(&mut self, at: usize) {
        self.going = Some(Position::Source(at));
    }

    pub fn is_reading(&self) -> bool {
        self.reading
    }

    /// Whether the rendered view was ever drawn. Only then it takes a text.
    pub fn is_drawn(&self) -> bool {
        self.drawn
    }

    /// The open Document is being read.
    pub fn start_reading(&mut self) {
        self.reading = true;
        self.scrolling = None;
    }

    /// The open Document cannot be shown.
    pub fn fail_reading(&mut self) {
        self.reading = false;
        self.going = None;
    }

    /// The open Document is read. Returns what draws its `text`.
    pub fn end_reading(
        &mut self,
        text: &str,
        cx: &mut Context<Markcenter>,
    ) -> Entity<TextViewState> {
        self.reading = false;
        self.stale_rows = true;
        self.changed_rows = None;
        let (state, _) = self.text.get_or_insert_with(|| {
            let state = cx.new(|cx| TextViewState::markdown("", cx));
            let changes = cx.observe(&state, |app, _, cx| app.text_changed(cx));
            (state, changes)
        });
        if self.drawn {
            state.update(cx, |state, cx| {
                // The view would take a longer text for more of the same Document.
                if text.starts_with(state.rendered_text().source()) {
                    state.set_text("", cx);
                }
                state.set_text(text, cx);
            });
        }
        state.clone()
    }

    pub fn change_rows(&mut self, changed: (Range<usize>, usize), top: Option<usize>) {
        self.changed_rows = Some(changed);
        self.top_row = top;
    }

    /// Tells the `list` which rows changed, before it is drawn. It would go to the top when it finds
    /// their number changed.
    fn update_rows(&mut self, list: &ListState, count: usize) {
        let (changed, mut row) = (self.changed_rows.take(), self.top_row.take());
        if mem::take(&mut self.stale_rows) {
            list.reset(count);
            return;
        }
        let Some((rows, new)) = changed else {
            return;
        };
        let top = list.logical_scroll_top();
        // The view does it by itself when text was only added at the end.
        if list.item_count() != count {
            if list.item_count() + new == count + rows.len() {
                list.splice(rows.clone(), new);
                if rows.contains(&top.item_ix) {
                    row = row.or(Some(top.item_ix.min(count.saturating_sub(1))));
                }
            } else {
                // It was not drawn with those before.
                list.reset(count);
            }
        }
        if let Some(row) = row {
            list.scroll_to(ListOffset {
                item_ix: row,
                ..top
            });
        }
    }
}

/// Binds the keys for back and forward. Global, so that they work wherever the focus is.
pub fn bind_keys(app: &Entity<Markcenter>, cx: &mut App) {
    let [back, forward] = if cfg!(target_os = "macos") {
        ["cmd-[", "cmd-]"]
    } else {
        ["ctrl-[", "ctrl-]"]
    };
    cx.bind_keys([
        KeyBinding::new(back, Back, None),
        KeyBinding::new(forward, Forward, None),
    ]);
    let (for_back, for_forward) = (app.clone(), app.clone());
    cx.on_action(move |_: &Back, cx| for_back.update(cx, Markcenter::go_back));
    cx.on_action(move |_: &Forward, cx| for_forward.update(cx, Markcenter::go_forward));
}

impl Markcenter {
    /// Opens the Document at `document`, with a way back to where the user is.
    pub fn visit(&mut self, document: String, position: Position, cx: &mut Context<Self>) {
        if let Some(left) = self.stop(cx) {
            self.navigation.history.visit(left);
        }
        self.navigation.going = Some(position);
        self.read_document(document, cx);
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.moving {
            return;
        }
        let stop = self.stop(cx);
        let stop = stop.and_then(|left| self.navigation.history.back(left));
        self.return_to(stop, cx);
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.moving {
            return;
        }
        let stop = self.stop(cx);
        let stop = stop.and_then(|left| self.navigation.history.forward(left));
        self.return_to(stop, cx);
    }

    fn return_to(&mut self, stop: Option<Stop>, cx: &mut Context<Self>) {
        if let Some(Stop { document, position }) = stop {
            self.go(document, position, cx);
        }
    }

    /// Goes to the heading with the `anchor` in the Document that the window shows.
    pub fn go_to_heading(&mut self, anchor: String, cx: &mut Context<Self>) {
        let Some(document) = self.opened_document().map(str::to_owned) else {
            return;
        };
        if !self.shows(&document) {
            return;
        }
        if let Some(left) = self.stop(cx) {
            self.navigation.history.visit(left);
        }
        self.go(document, Position::Heading(Fragment::Anchor(anchor)), cx);
    }

    fn go(&mut self, document: String, position: Position, cx: &mut Context<Self>) {
        self.navigation.going = Some(position);
        if self.shows(&document) {
            self.place_caret(cx);
            self.settle(cx);
            cx.notify();
        } else {
            self.read_document(document.clone(), cx);
            self.select_in_tree(document, cx);
        }
    }

    /// Whether the Document at `path` is open and read.
    fn shows(&self, path: &str) -> bool {
        self.opened_document() == Some(path) && !self.navigation.reading
    }

    fn select_in_tree(&self, document: String, cx: &mut Context<Self>) {
        let document = SharedString::from(document);
        self.tree.update(cx, |tree, cx| select(tree, &document, cx));
    }

    /// Where the user is.
    fn stop(&self, cx: &App) -> Option<Stop> {
        let document = self.opened_document()?.to_owned();
        let position = match &self.navigation.going {
            Some(position) => position.clone(),
            None => self.spot(cx).map_or(Position::Top, Position::Left),
        };
        Some(Stop { document, position })
    }

    /// Goes where the Link with the address `url` in the open Document leads.
    pub fn follow_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Content::Document { path, .. }, Some(vault)) = (&self.content, self.opened_vault())
        else {
            return;
        };
        // The editor may show the Document although the view never did.
        if self.navigation.reading || self.mode(cx) != Mode::Edit && !self.is_settled(cx) {
            return;
        }
        let to = Destination::of_url(url);
        let problem = match self.navigation.documents.lead(path, &to) {
            Lead::Document(Place { document, heading }) => {
                let exists = if self.shows(&document) {
                    Ok(())
                } else {
                    vault.find(&document)
                };
                match exists {
                    Ok(()) => {
                        if let Some(left) = self.stop(cx) {
                            self.navigation.history.visit(left);
                        }
                        let position = heading.map_or(Position::Top, Position::Heading);
                        self.go(document, position, cx);
                        return;
                    }
                    // It may be hidden there.
                    Err(_) if vault.is_elsewhere() => {
                        self.look_for(document, heading, window, cx);
                        return;
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        self.offer_document(document, window, cx);
                        return;
                    }
                    Err(error) => error,
                }
            }
            Lead::Missing(_) if matches!(self.listing, Listing::Loading) => io::Error::other(tr(
                "The documents of this vault are still being listed.",
                "이 Vault의 문서 목록을 아직 읽고 있습니다.",
            )),
            Lead::Missing(name) if matches!(self.listing, Listing::Listed) => {
                let path = self.navigation.documents.path_for(path, &name);
                self.offer_document(path, window, cx);
                return;
            }
            Lead::Missing(name) => io::Error::other(tr(
                format!("No document is named “{name}”."),
                format!("이름이 “{name}”인 문서가 없습니다."),
            )),
            Lead::Other(target) => {
                media::open_target(vault.clone(), target, window, cx);
                return;
            }
        };
        media::not_opened(&problem, window, cx);
    }

    /// Once the rendered view is drawn first, or shows another text.
    pub fn text_changed(&mut self, cx: &mut Context<Self>) {
        if !self.navigation.drawn {
            self.navigation.drawn = true;
            if let Content::Document { text, view, .. } = &self.content {
                text.update(cx, |text, cx| text.set_text(&view.text, cx));
            }
        }
        self.settle(cx);
    }

    /// Whether the window shows the open Document, which takes a while to parse when it is long.
    pub fn is_settled(&self, cx: &App) -> bool {
        let Content::Document { text, view, .. } = &self.content else {
            return false;
        };
        !self.navigation.reading && text.read(cx).rendered_text().source() == view.text
    }

    /// Once the open Document is parsed, and before it is drawn, shows which of its Links lead
    /// nowhere, and goes to where the user wants to be in it.
    pub fn settle(&mut self, cx: &mut Context<Self>) {
        self.take_update(cx);
        if !self.is_settled(cx) {
            return;
        }
        let Content::Document {
            text,
            view,
            document,
            changes,
            ..
        } = &self.content
        else {
            return;
        };
        let list = text.read(cx).list_state().clone();
        self.navigation.update_rows(&list, view.row_count());
        let rendered = text.read(cx).rendered_text();
        // `place_caret` does it while the editor is in the place of the view.
        if self.mode(cx) != Mode::Edit
            // Else the view is of an earlier text.
            && document.read(cx).changes == *changes
            && let Some(position) = self.navigation.going.take()
        {
            self.scroll_to(position, cx);
        }
        let found = self.find_in(&rendered, cx);
        let listed = matches!(self.listing, Listing::Listed);
        if found || listed && self.navigation.marked.as_ref() != Some(&rendered) {
            self.highlight(cx);
            self.navigation.marked = listed.then_some(rendered);
        }
    }

    /// Puts the caret of the editor to where the user wants to be in the open Document.
    pub fn place_caret(&mut self, cx: &mut Context<Self>) {
        let (
            Content::Document {
                view,
                document,
                changes,
                ..
            },
            Some(going),
        ) = (&self.content, self.navigation.going.clone())
        else {
            return;
        };
        let at = match &going {
            Position::Top => Some(0),
            Position::Source(at) | Position::InFile(at) => Some(*at),
            Position::Heading(fragment) => {
                let open = document.read(cx);
                let found = if open.changes == *changes {
                    fragment.find(&view.headings).map(|heading| heading.at)
                } else {
                    // The view is of an earlier text.
                    open.take_source(cx);
                    let headings = headings(&open.document.text());
                    fragment.find(&headings).map(|heading| heading.at)
                };
                if self.mode(cx) == Mode::Edit && found.is_none() {
                    notify_no_heading(fragment, cx);
                }
                Some(found.unwrap_or(0))
            }
            Position::Left(spot) => spot.caret,
        };
        if let Some(at) = at {
            document.update(cx, |document, cx| document.go_to(at, cx));
        }
        self.scrolling = Scrolling::default();
        if self.mode(cx) == Mode::Edit {
            self.navigation.going = None;
            if let Position::Left(spot) = going {
                self.scrolling.place(spot);
            }
        }
    }

    fn scroll_to(&mut self, position: Position, cx: &mut Context<Self>) {
        let Content::Document { text, view, .. } = &self.content else {
            return;
        };
        let text = text.clone();
        let list = text.read(cx).list_state().clone();
        let top = ListOffset::default();
        self.navigation.scrolling = None;
        self.scrolling.follow_rendered();
        let at = match position {
            Position::Left(spot) => {
                self.scrolling.place(spot);
                return;
            }
            Position::Top => None,
            Position::Source(at) | Position::InFile(at) => Some(at),
            Position::Heading(fragment) => {
                let heading = fragment.find(&view.headings);
                if heading.is_none() {
                    notify_no_heading(&fragment, cx);
                }
                heading.map(|heading| heading.at)
            }
        };
        let at = at.map(|at| view.from_source(at));
        let Some((at, (row, row_start))) = at.and_then(|at| Some((at, view.row_at(at)?))) else {
            list.scroll_to(top);
            return;
        };
        list.scroll_to(ListOffset {
            item_ix: row,
            ..top
        });
        if at <= row_start || scroll_within(row, &text, at, cx) {
            return;
        }
        self.navigation.scrolling = Some(cx.spawn(async move |_, cx| {
            // Until the first draw tells the height of the row.
            while !cx.update(|cx| scroll_within(row, &text, at, cx)) {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
            }
        }));
    }

    /// Has the Links to a Document that is not there look faint, and what the user looks for stand out.
    pub fn highlight(&self, cx: &mut Context<Self>) {
        let Content::Document {
            text, path, view, ..
        } = &self.content
        else {
            return;
        };
        let rendered = text.read(cx).rendered_text();
        let theme = cx.theme();
        // Mixed here: the view takes only solid colors.
        let color = theme.background.blend(theme.muted_foreground.opacity(0.6));
        let documents = &self.navigation.documents;
        let listed = matches!(self.listing, Listing::Listed);
        let vault = self.opened_vault();
        let leads_nowhere = |to| match documents.lead(path, to) {
            Lead::Missing(_) => true,
            // It may be there although it is not listed.
            Lead::Document(place) => {
                place.document != *path
                    && !documents.lists(&place.document)
                    && vault.is_some_and(|vault| vault.find(&place.document).is_err())
            }
            Lead::Other(_) => false,
        };
        let missing = view.links.iter();
        let missing = missing.filter(|link| listed && leads_nowhere(&link.to));
        let highlights: Vec<_> = missing
            .filter_map(|link| {
                let [start, end] =
                    [link.range.start, link.range.end].map(|at| view.from_source(at));
                rendered.range_for_source(start..end)
            })
            .map(|range| RangeHighlight::new(range, transparent_black()).with_foreground(color))
            .chain(self.found_highlights(cx))
            .collect();
        // Fails only for what is not in the rendered text.
        let _ = text.update(cx, |text, cx| text.set_range_highlights(highlights, cx));
    }

    /// A Link to the heading at `ix` in the open Document.
    fn link_to_heading(&self, ix: usize, cx: &App) -> Option<String> {
        let Content::Document { path, view, .. } = &self.content else {
            return None;
        };
        if !self.is_settled(cx) {
            return None;
        }
        let documents = &self.navigation.documents;
        Some(documents.link_to(path, &view.headings, ix))
    }

    /// The buttons for back and forward.
    pub fn history_buttons(&self, cx: &Context<Self>) -> Div {
        let history = &self.navigation.history;
        h_flex()
            .occlude()
            .child(
                Button::new("back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .tooltip_with_action(tr("Back", "뒤로"), &Back, None)
                    .disabled(!history.can_go_back())
                    .on_click(cx.listener(|app, _, _, cx| app.go_back(cx))),
            )
            .child(
                Button::new("forward")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowRight)
                    .tooltip_with_action(tr("Forward", "앞으로"), &Forward, None)
                    .disabled(!history.can_go_forward())
                    .on_click(cx.listener(|app, _, _, cx| app.go_forward(cx))),
            )
    }
}

/// Scrolls from the start of the `row` at the top of the `text` to the line in it that shows what is
/// at the offset `at` of the text it was given, or else what follows that. Returns whether the
/// height of the row is known, which it takes.
fn scroll_within(row: usize, text: &Entity<TextViewState>, at: usize, cx: &mut App) -> bool {
    text.update(cx, |text, cx| {
        let Some(bounds) = text.list_state().bounds_for_item(row) else {
            return false;
        };
        let rendered = text.rendered_text();
        let source = rendered.source();
        let line = source.get(at..).and_then(|rest| rest.lines().next());
        let line_end = at + line.map_or(0, str::len);
        let rendered_at = [at..line_end, at..source.len()]
            .into_iter()
            .find_map(|range| Some(rendered.range_for_source(range)?.start))
            // The last lines may render nothing, as the definitions of links do.
            .or_else(|| Some(rendered.range_for_source(0..at)?.end));
        if let Some(at) = rendered_at {
            // The view scrolls no further than to show the line: to the top only from below it.
            text.list_state().scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: (bounds.size.height - px(1.)).max(px(0.)),
            });
            // Fails only for what is not in the rendered text.
            let _ = text.reveal_range(at..at, cx);
        }
        true
    })
}

fn notify_no_heading(fragment: &Fragment, cx: &mut App) {
    let (Fragment::Anchor(heading) | Fragment::Text(heading)) = fragment;
    let message = tr(
        format!("This document has no heading “{heading}”, so its top is shown."),
        format!("이 문서에 “{heading}” 헤더가 없어 맨 위를 보여줍니다."),
    );
    // Once the window has handled the click.
    cx.defer(move |cx| {
        for window in cx.windows() {
            let message = message.clone();
            // Fails only once the window is gone.
            let _ = window.update(cx, |_, window, cx| {
                window.push_notification(Notification::warning(message), cx);
            });
        }
    });
}

/// Draws the button that copies a Link to a heading, where a `ViewText` marks one.
pub struct HeadingLink(pub WeakEntity<Markcenter>);

impl MarkdownPlugin for HeadingLink {
    fn name(&self) -> &str {
        "heading-link"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        _: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::InlineMath(math) = node else {
            return None;
        };
        let heading = heading_marked(&math.value)?;
        // No text, so that it is not copied with the heading.
        Some(MarkdownNode::new(self.name().to_owned(), heading).text(""))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &InlineRenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        let heading = *node.data::<usize>()?;
        let app = self.0.clone();
        let label = tr("Copy a link to this heading", "이 헤더로 가는 링크 복사");
        let copy = Clipboard::new(("heading-link", heading))
            .tooltip(label)
            .accessibility_label(label)
            .value_fn(move |_, cx| {
                let link = app.read_with(cx, |app, cx| app.link_to_heading(heading, cx));
                // Fails only once the window is gone.
                link.ok().flatten().unwrap_or_default().into()
            });
        let button = div().opacity(0.5).hover(|button| button.opacity(1.));
        Some(InlineElement::new(button.child(copy)))
    }
}
