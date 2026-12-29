//! The Markdown that the rendered view is given for a Document. Independent of GPUI.
//!
//! The view draws only a callout whose marker is alone on its line and names a kind it knows, and
//! shows math within a line like any text. It knows no `[[name]]`, and has no place for a button in a
//! heading. So the source is rewritten for it, with a way back from each place in the result.
//! Everything else stays as it is.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::iter;
use std::ops::Range;

use markdown::mdast::Node;

use crate::alignment::Alignment;
use crate::heading::{Heading, headings_in};
use crate::link::{Destination, Link, as_standard, links_in};
use crate::parse::{parse, range};

/// Ends the name of a callout that starts with its own title, as a heading. The title of any other
/// is that of its kind.
pub const TITLED: &str = "-titled";

/// What the math that marks a heading starts with. Its number follows.
const HEADING_MARK: &str = "markcenter-heading:";

/// The place in `ViewText::headings` of the one that the `math` in it marks.
pub fn heading_marked(math: &str) -> Option<usize> {
    math.strip_prefix(HEADING_MARK)?.parse().ok()
}

/// The kind of a callout. Each has a look of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Callout {
    Note,
    Info,
    Abstract,
    Todo,
    Tip,
    Important,
    Success,
    Question,
    Warning,
    Caution,
    Failure,
    Bug,
    Example,
    Quote,
}

impl Callout {
    pub const ALL: [Self; 14] = [
        Self::Note,
        Self::Info,
        Self::Abstract,
        Self::Todo,
        Self::Tip,
        Self::Important,
        Self::Success,
        Self::Question,
        Self::Warning,
        Self::Caution,
        Self::Failure,
        Self::Bug,
        Self::Example,
        Self::Quote,
    ];

    /// What the marker calls it in a `ViewText`.
    pub fn name(self) -> &'static str {
        self.names()[0]
    }

    /// What a Document may call it: the names of GitHub and Obsidian.
    fn names(self) -> &'static [&'static str] {
        match self {
            Self::Note => &["note"],
            Self::Info => &["info"],
            Self::Abstract => &["abstract", "summary", "tldr"],
            Self::Todo => &["todo"],
            Self::Tip => &["tip", "hint"],
            Self::Important => &["important"],
            Self::Success => &["success", "check", "done"],
            Self::Question => &["question", "help", "faq"],
            Self::Warning => &["warning", "attention"],
            Self::Caution => &["caution", "danger", "error"],
            Self::Failure => &["failure", "fail", "missing"],
            Self::Bug => &["bug"],
            Self::Example => &["example"],
            Self::Quote => &["quote", "cite"],
        }
    }

    /// A note when no kind has the `name`.
    fn named(name: &str) -> Self {
        let named = |kind: &Self| kind.names().iter().any(|n| n.eq_ignore_ascii_case(name));
        Self::ALL.into_iter().find(named).unwrap_or(Self::Note)
    }
}

/// A Document as the rendered view is given it, with the places of the source in it.
#[derive(Default)]
pub struct ViewText {
    pub text: String,
    source: String,
    /// What was rewritten: where it is in the source, and in `text`. In order.
    rewritten: Vec<(Range<usize>, Range<usize>)>,
    pub headings: Vec<Heading>,
    pub links: Vec<Link>,
    pub alignment: Alignment,
    /// Where each block starts in `text`, without the footnotes.
    blocks: Vec<usize>,
    /// Where they are in `text`.
    footnotes: Vec<Range<usize>>,
    /// Whether something refers to one. The view puts those together in one last row.
    footnotes_shown: bool,
    /// Tells the content of each row from that of others.
    contents: Vec<u64>,
}

impl ViewText {
    pub fn of(source: &str) -> Self {
        let Some(root) = parse(source) else {
            return Self {
                text: source.into(),
                source: source.into(),
                blocks: vec![0],
                alignment: Alignment::new(source, &[0]),
                contents: vec![hash(source)],
                ..Self::default()
            };
        };
        let (headings, links) = (headings_in(source, &root), links_in(source, &root));
        let mut text = String::with_capacity(source.len());
        let mut rewritten = Vec::new();
        let mut copied = 0;
        for edit in edits(source, &root, &headings, &links) {
            text += &source[copied..edit.range.start];
            let start = text.len();
            text += &edit.with;
            copied = edit.range.end;
            rewritten.push((edit.range, start..text.len()));
        }
        text += &source[copied..];
        let mut view = Self {
            text,
            source: source.into(),
            rewritten,
            headings,
            links,
            ..Self::default()
        };
        view.find_rows(&root, true);
        let mut rows: Vec<usize> = view.blocks.iter().map(|at| view.to_source(*at)).collect();
        if view.footnotes_shown {
            // Most stand at the end. The rest have no lines beside their row.
            let last = rows.last().copied().unwrap_or_default();
            let first = view
                .footnotes
                .first()
                .map(|note| view.to_source(note.start));
            rows.push(first.filter(|at| *at > last).unwrap_or(source.len() + 1));
        }
        view.alignment = Alignment::new(source, &rows);
        let blocks = root.children().into_iter().flatten();
        let blocks = blocks.filter(|block| !matches!(block, Node::FootnoteDefinition(_)));
        // Of the source: in `text`, headings are numbered.
        view.contents = blocks
            .filter_map(range)
            .map(|block| hash(&source[block]))
            .chain(view.footnotes_shown.then_some(0))
            .collect();
        view
    }

    fn find_rows(&mut self, node: &Node, top: bool) {
        for child in node.children().into_iter().flatten() {
            let Some(range) = range(child) else {
                continue;
            };
            let range = self.from_source(range.start)..self.from_source(range.end);
            if matches!(child, Node::FootnoteDefinition(_)) {
                self.footnotes.push(range);
                continue;
            }
            self.footnotes_shown |= matches!(child, Node::FootnoteReference(_));
            if top {
                self.blocks.push(range.start);
            }
            self.find_rows(child, false);
        }
    }

    /// How many rows the view has.
    pub fn row_count(&self) -> usize {
        self.blocks.len() + usize::from(self.footnotes_shown)
    }

    /// Where the `row` of the view starts in `text`. `None` for that of the footnotes.
    pub fn row_start(&self, row: usize) -> Option<usize> {
        self.blocks.get(row).copied()
    }

    /// The rows of this view that are not in the `new` one, and how many are there in their place.
    pub fn changed_rows(&self, new: &Self) -> (Range<usize>, usize) {
        let (old, new) = (&self.contents, &new.contents);
        let same = |(old, new): &(&u64, &u64)| old == new;
        let before = iter::zip(old, new).take_while(same).count();
        let after = iter::zip(old[before..].iter().rev(), new[before..].iter().rev())
            .take_while(same)
            .count();
        (before..old.len() - after, new.len() - after - before)
    }

    /// The row of the view that shows what is at `offset` of `text`, and where that row starts.
    pub fn row_at(&self, offset: usize) -> Option<(usize, usize)> {
        if self.footnotes.iter().any(|note| note.contains(&offset)) {
            return self.footnotes_shown.then_some((self.blocks.len(), 0));
        }
        let row = self.blocks.partition_point(|start| *start <= offset);
        let row = row.checked_sub(1)?;
        Some((row, self.blocks[row]))
    }

    /// Has the box of a task look `checked`, or not, given where its `[ ]` or `[x]` is in `text`.
    /// Returns where the letter between the brackets is in the source, for the same change there.
    pub fn check(&mut self, mark: Range<usize>, checked: bool) -> Option<usize> {
        let at = in_box(mark)?;
        let letter = if checked { "x" } else { " " };
        self.text.replace_range(at..at + 1, letter);
        let at = self.to_source(at);
        self.source.replace_range(at..at + 1, letter);
        Some(at)
    }

    /// Where the letter in the box of a task is in `now`, to which the source was edited since. The
    /// box is given as to `check`. `None` when its line is not among those before or after the edit.
    pub fn box_in(&self, mark: Range<usize>, now: &str) -> Option<usize> {
        let at = self.to_source(in_box(mark)?);
        let start = self.source[..at]
            .rfind('\n')
            .map_or(0, |line_break| line_break + 1);
        let same = |(old, new): &(u8, u8)| old == new;
        let before = iter::zip(self.source.bytes(), now.bytes());
        let before = before.take_while(same).count();
        // With its line break.
        if let Some(end) = self.source[at..].find('\n')
            && at + end < before
        {
            return Some(at);
        }
        let after = iter::zip(self.source.bytes().rev(), now.bytes().rev());
        if self.source.len() - start > after.take_while(same).count() {
            return None;
        }
        let start = now.len() - (self.source.len() - start);
        if start > 0 && !now[..start].ends_with('\n') {
            return None;
        }
        Some(now.len() - (self.source.len() - at))
    }

    /// Where the text at `offset` of the source is in `text`. For what was rewritten, where that
    /// starts.
    pub fn from_source(&self, offset: usize) -> usize {
        translate(offset, &self.rewritten, |(source, view)| (source, view))
    }

    /// Where the text at `offset` of `text` is in the source. For what was rewritten, where that
    /// starts.
    pub fn to_source(&self, offset: usize) -> usize {
        translate(offset, &self.rewritten, |(source, view)| (view, source))
    }
}

/// Where the letter between the brackets of the `mark` of a task is.
fn in_box(mark: Range<usize>) -> Option<usize> {
    // Another blank may be a line break of two letters.
    (mark.len() == "[ ]".len()).then(|| mark.start + "[".len())
}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// `sides` gives where a rewritten piece is in the text that `offset` is of, then in the other.
fn translate(
    offset: usize,
    rewritten: &[(Range<usize>, Range<usize>)],
    sides: impl Fn(&(Range<usize>, Range<usize>)) -> (&Range<usize>, &Range<usize>),
) -> usize {
    let next = rewritten.partition_point(|piece| sides(piece).0.end <= offset);
    if let Some((from, to)) = rewritten.get(next).map(&sides)
        && from.contains(&offset)
    {
        return to.start;
    }
    match rewritten[..next].last().map(&sides) {
        Some((from, to)) => to.end + (offset - from.end),
        None => offset,
    }
}

/// Has `with` stand in the place of `range` of the source.
struct Edit {
    range: Range<usize>,
    with: String,
}

impl Edit {
    fn new(range: Range<usize>, with: impl Into<String>) -> Self {
        let with = with.into();
        Self { range, with }
    }
}

/// In the order of the source, none within another.
fn edits(source: &str, root: &Node, headings: &[Heading], links: &[Link]) -> Vec<Edit> {
    let mut edits = Vec::new();
    let quotes = "`".repeat(longest_run(source, '`') + 1);
    math_edits(source, root, &quotes, &mut edits);
    let names = links
        .iter()
        .filter(|link| matches!(link.to, Destination::Name { .. }));
    for Link { range, to } in names {
        edits.retain(|math| math.range.end <= range.start || range.end <= math.range.start);
        edits.push(Edit::new(
            range.clone(),
            as_standard(&source[range.clone()], to),
        ));
    }
    let signs = "$".repeat(longest_run(source, '$') + 1);
    for (ix, heading) in headings.iter().enumerate() {
        let end = heading.text_end;
        let mark = format!(" {signs}{HEADING_MARK}{ix}{signs}");
        edits.push(Edit::new(end..end, mark));
    }
    for block in root.children().into_iter().flatten() {
        callout_edits(source, block, &mut edits);
    }
    // Stable: math at the end of a title or heading ends before that does.
    edits.sort_by_key(|edit| edit.range.start);
    edits
}

/// How many of `c` stand together at most.
fn longest_run(text: &str, c: char) -> usize {
    let runs = text.split(|other| other != c);
    runs.map(str::len).max().unwrap_or(0)
}

/// Those that put the math within the lines of `node` in `quotes`, which makes it code. The view
/// shows it like any text.
fn math_edits(source: &str, node: &Node, quotes: &str, edits: &mut Vec<Edit>) {
    if let Node::InlineMath(math) = node
        && let Some(position) = &math.position
    {
        let (start, end) = (position.start.offset, position.end.offset);
        // As in "from $5 to $10".
        let money = math.value.ends_with(char::is_whitespace)
            || source[end..].starts_with(|c: char| c.is_ascii_digit());
        let beside_code = source[..start].ends_with('`') || source[end..].starts_with('`');
        if !money && !beside_code {
            edits.push(Edit::new(start..start, quotes));
            edits.push(Edit::new(end..end, quotes));
        }
    }
    for child in node.children().into_iter().flatten() {
        math_edits(source, child, quotes, edits);
    }
}

/// Those of `block` when it is a callout.
fn callout_edits(source: &str, block: &Node, edits: &mut Vec<Edit>) -> Option<()> {
    let Node::Blockquote(quote) = block else {
        return None;
    };
    let Some(Node::Paragraph(paragraph)) = quote.children.first() else {
        return None;
    };
    let paragraph = paragraph.position.as_ref()?;
    let start = paragraph.start.offset;
    let line = source[start..].lines().next()?;
    let (name, rest) = line.strip_prefix("[!")?.split_once(']')?;
    // The view knows no folding.
    let after = rest.trim_start_matches(['-', '+']);
    if name.is_empty() || !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    // Obsidian allows options after the name.
    let kind = Callout::named(name.split('|').next().unwrap_or(name));
    let name_start = start + "[!".len();
    let name_end = name_start + name.len();
    let line_end = start + line.len();
    let title = after.trim();
    if title.is_empty() {
        edits.push(Edit::new(name_start..name_end, kind.name()));
        edits.push(Edit::new(name_end + "]".len()..line_end, ""));
        return Some(());
    }
    let title_end = start + line.trim_end().len();
    edits.push(Edit::new(
        name_start..name_end,
        format!("{}{TITLED}", kind.name()),
    ));
    edits.push(Edit::new(
        name_end + "]".len()..title_end - title.len(),
        "\n> #### ",
    ));
    // Closed, so that a `#` at the end of the title stays in it.
    edits.push(Edit::new(title_end..title_end, " #"));
    // A paragraph goes on in a line without `>`, but not after a heading.
    if paragraph.end.offset > line_end {
        let next = line_end + source[line_end..].find('\n')? + 1;
        if !source[next..].trim_start_matches(' ').starts_with('>') {
            let line_break = &source[line_end..next];
            edits.push(Edit::new(line_end..next, format!("{line_break}> ")));
        }
    }
    Some(())
}
