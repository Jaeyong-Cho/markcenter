//! The Markdown that the rendered view is given for a Document. Independent of GPUI.
//!
//! The view draws only a callout whose marker is alone on its line and names a kind it knows, and
//! shows math within a line like any text. So the source is rewritten for it, with a way back from
//! each place in the result. Everything else stays as it is.

use std::ops::Range;
use std::panic;

use markdown::mdast::Node;
use markdown::{Constructs, ParseOptions};

/// Ends the name of a callout that starts with its own title, as a heading. The title of any other
/// is that of its kind.
pub const TITLED: &str = "-titled";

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
pub struct ViewText {
    pub text: String,
    /// What was rewritten: where it is in the source, and in `text`. In order.
    rewritten: Vec<(Range<usize>, Range<usize>)>,
}

impl ViewText {
    pub fn of(source: &str) -> Self {
        let mut text = String::with_capacity(source.len());
        let mut rewritten = Vec::new();
        let mut copied = 0;
        for edit in edits(source) {
            text += &source[copied..edit.range.start];
            let start = text.len();
            text += &edit.with;
            copied = edit.range.end;
            rewritten.push((edit.range, start..text.len()));
        }
        text += &source[copied..];
        Self { text, rewritten }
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
fn edits(source: &str) -> Vec<Edit> {
    let mut edits = Vec::new();
    // The parser panics on some texts (https://github.com/wooorm/markdown-rs/issues/275). The view
    // shows those as plain text.
    let Ok(Some(root)) = panic::catch_unwind(|| parse(source)) else {
        return edits;
    };
    let quotes = "`".repeat(longest_run(source, '`') + 1);
    math_edits(source, &root, &quotes, &mut edits);
    for block in root.children().into_iter().flatten() {
        callout_edits(source, block, &mut edits);
    }
    // Stable: math at the end of a title ends before the title does.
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

/// Reads `source` as the view does.
fn parse(source: &str) -> Option<Node> {
    let options = ParseOptions {
        constructs: Constructs {
            math_flow: true,
            math_text: true,
            html_flow: false,
            html_text: false,
            ..Constructs::gfm()
        },
        ..ParseOptions::gfm()
    };
    markdown::to_mdast(source, &options).ok()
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
