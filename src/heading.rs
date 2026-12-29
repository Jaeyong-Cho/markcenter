//! The headings of a Document, and which one a Link leads to. Independent of GPUI.

use std::collections::HashMap;

use markdown::mdast::Node;

use crate::parse::{parse, range};
use crate::search::comparable;

/// What the text of a heading cannot hold within `[[name#heading]]`.
pub(crate) const NOT_IN_LINK: [char; 5] = ['#', '|', '[', ']', '^'];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    /// Without its marks.
    pub text: String,
    /// As it is written.
    written: String,
    /// What leads to it after the `#` of an address, as on GitHub.
    pub anchor: String,
    /// Where it starts in the source.
    pub at: usize,
    /// Where its text ends in the source.
    pub text_end: usize,
}

/// The headings of a Document in their order, also those within quotes and lists.
pub fn headings(source: &str) -> Vec<Heading> {
    parse(source).map_or_else(Vec::new, |root| headings_in(source, &root))
}

pub(crate) fn headings_in(source: &str, root: &Node) -> Vec<Heading> {
    let mut headings = Vec::new();
    collect(source, root, &mut headings);
    let mut taken: HashMap<String, usize> = HashMap::new();
    for heading in &mut headings {
        let plain = anchor(&heading.text);
        let mut own = plain.clone();
        while taken.contains_key(&own) {
            let times = taken.entry(plain.clone()).or_default();
            *times += 1;
            own = format!("{plain}-{times}");
        }
        taken.insert(own.clone(), 0);
        heading.anchor = own;
    }
    headings
}

fn collect(source: &str, node: &Node, headings: &mut Vec<Heading>) {
    if let Node::Heading(heading) = node {
        // One without text shows nothing to go to.
        if let Some((at, first, last)) = range(node).and_then(|all| {
            let (first, last) = (heading.children.first()?, heading.children.last()?);
            Some((all.start, range(first)?, range(last)?))
        }) {
            let mut text = String::new();
            push_text(node, &mut text);
            headings.push(Heading {
                level: heading.depth,
                text,
                written: source[first.start..last.end].into(),
                anchor: String::new(),
                at,
                text_end: last.end,
            });
        }
        return;
    }
    for child in node.children().into_iter().flatten() {
        collect(source, child, headings);
    }
}

fn push_text(node: &Node, text: &mut String) {
    match node {
        Node::Text(part) => *text += &part.value,
        Node::InlineCode(part) => *text += &part.value,
        Node::InlineMath(part) => *text += &part.value,
        _ => {
            for child in node.children().into_iter().flatten() {
                push_text(child, text);
            }
        }
    }
}

/// What GitHub makes of the `text` of a heading, before it tells those that repeat apart.
pub(crate) fn anchor(text: &str) -> String {
    comparable(text)
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// `text` as it can stand in `[[name#heading]]`.
fn linkable(text: &str) -> String {
    let words = text.split(|c: char| c.is_whitespace() || NOT_IN_LINK.contains(&c));
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// What a Link tells of the heading that it leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fragment {
    /// From an address, as in standard Markdown.
    Anchor(String),
    /// From `[[name#heading]]`. Also takes an anchor, the only way to a heading that repeats.
    Text(String),
}

impl Fragment {
    /// The one of `headings` that it leads to.
    pub fn find<'a>(&self, headings: &'a [Heading]) -> Option<&'a Heading> {
        let (Self::Anchor(written) | Self::Text(written)) = self;
        let wanted = comparable(&linkable(written));
        let has_text = |heading: &&Heading| {
            [&heading.text, &heading.written]
                .iter()
                .any(|text| comparable(&linkable(text)) == wanted)
        };
        let by_text = match self {
            Self::Anchor(_) => None,
            Self::Text(_) => headings.iter().find(has_text),
        };
        let wanted = anchor(written);
        by_text.or_else(|| headings.iter().find(|heading| heading.anchor == wanted))
    }
}

impl Heading {
    /// What to write after the `#` of `[[name#heading]]` to get to the one at `ix` of `headings`.
    pub fn link_text(headings: &[Self], ix: usize) -> Option<String> {
        let heading = headings.get(ix)?;
        [linkable(&heading.text), heading.anchor.clone()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .find(|text| Fragment::Text(text.clone()).find(headings) == Some(heading))
    }
}
