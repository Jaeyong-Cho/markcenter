//! The Links of a Document, and where each leads. Independent of GPUI.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use markdown::mdast::Node;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use crate::heading::{Fragment, Heading, NOT_IN_LINK};
use crate::parse::{parse, range};
use crate::search::comparable;
use crate::target::{self, Target};
use crate::vault::{document_path, is_document};

/// What the address of a `[[name]]` starts with in the rendered view.
const SCHEME: &str = "markcenter:";

/// What is encoded in the address of a standard Link.
pub(crate) const NOT_IN_ADDRESS: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// All of it in the source. For one through a definition, that definition.
    pub range: Range<usize>,
    pub to: Destination,
}

/// What a Link says of where it leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// `[[name#heading]]`. Without a name it is in the same Document.
    Name {
        name: String,
        heading: Option<String>,
    },
    /// The address of a standard Link.
    Url(String),
}

/// The Links of a Document, in their order.
pub fn links(source: &str) -> Vec<Link> {
    parse(source).map_or_else(Vec::new, |root| links_in(source, &root))
}

pub(crate) fn links_in(source: &str, root: &Node) -> Vec<Link> {
    let mut links = Vec::new();
    collect(source, root, &mut links);
    links.sort_by_key(|link| link.range.start);
    links
}

/// The Links of a Document, each with where a reader sees it. For one through a definition that is
/// every reference to it, or the definition itself without any.
pub(crate) fn places(source: &str) -> Vec<(Link, Range<usize>)> {
    let Some(root) = parse(source) else {
        return Vec::new();
    };
    let (mut definitions, mut references) = (HashMap::new(), Vec::new());
    definitions_and_references(&root, &mut definitions, &mut references);
    let mut seen: HashMap<usize, Vec<Range<usize>>> = HashMap::new();
    for (name, place) in references {
        if let Some(definition) = definitions.get(name) {
            seen.entry(*definition).or_default().push(place);
        }
    }
    let mut places = Vec::new();
    for link in links_in(source, &root) {
        let seen = seen.remove(&link.range.start);
        let seen = seen.unwrap_or_else(|| vec![link.range.clone()]);
        places.extend(seen.into_iter().map(|place| (link.clone(), place)));
    }
    places.sort_by_key(|(_, place)| place.start);
    places
}

/// Where the definition of each name starts, and where each reference with its name is.
fn definitions_and_references<'a>(
    node: &'a Node,
    definitions: &mut HashMap<&'a str, usize>,
    references: &mut Vec<(&'a str, Range<usize>)>,
) {
    match (node, range(node)) {
        (Node::Definition(definition), Some(range)) => {
            // Of several with the same name the first holds.
            definitions
                .entry(&definition.identifier)
                .or_insert(range.start);
        }
        (Node::LinkReference(reference), Some(range)) => {
            references.push((&reference.identifier, range));
        }
        _ => {
            for child in node.children().into_iter().flatten() {
                definitions_and_references(child, definitions, references);
            }
        }
    }
}

/// Where the Link at the `offset` of the `source` leads, also when a definition tells that.
pub fn link_at(source: &str, offset: usize) -> Option<Destination> {
    let root = parse(source)?;
    let links = links_in(source, &root);
    if let Some(link) = links.iter().find(|link| link.range.contains(&offset)) {
        return Some(link.to.clone());
    }
    let name = reference_at(&root, offset)?;
    definition(&root, name)
}

fn reference_at(node: &Node, offset: usize) -> Option<&str> {
    if let Node::LinkReference(reference) = node {
        let here = range(node)?.contains(&offset);
        return here.then_some(&reference.identifier);
    }
    let mut children = node.children().into_iter().flatten();
    children.find_map(|child| reference_at(child, offset))
}

/// Of several with the same `name` the first holds.
fn definition(node: &Node, name: &str) -> Option<Destination> {
    if let Node::Definition(found) = node {
        return (found.identifier == name).then(|| Destination::Url(found.url.clone()));
    }
    let mut children = node.children().into_iter().flatten();
    children.find_map(|child| definition(child, name))
}

fn collect(source: &str, node: &Node, links: &mut Vec<Link>) {
    let url = match node {
        Node::Link(link) => Some(&link.url),
        Node::Definition(definition) => Some(&definition.url),
        Node::Paragraph(_) | Node::Heading(_) | Node::TableCell(_) => {
            names(source, node, links);
            None
        }
        _ => None,
    };
    if let Some((url, range)) = url.zip(range(node)) {
        let to = Destination::Url(url.clone());
        links.push(Link { range, to });
        return;
    }
    for child in node.children().into_iter().flatten() {
        collect(source, child, links);
    }
}

/// Finds each `[[name]]` in the `text`, which the parser takes for text.
fn names(source: &str, text: &Node, links: &mut Vec<Link>) {
    let Some(all) = range(text) else {
        return;
    };
    let mut others = Vec::new();
    other_syntax(text, &mut others);
    let mut from = all.start;
    while let Some(found) = source[from..all.end].find("[[") {
        let start = from + found;
        from = start + 1;
        let inner = start + 2;
        let Some(length) = source[inner..all.end].find(['[', ']', '\n']) else {
            return;
        };
        let end = inner + length + 2;
        if source.get(end - 2..end) != Some("]]") {
            continue;
        }
        let before = &source[all.start..start];
        let escaped = (before.len() - before.trim_end_matches('\\').len()) % 2 == 1;
        // One with `!` shows the other Document, which the app does not.
        if escaped || before.ends_with('!') {
            continue;
        }
        let apart = |(other, code): &(Range<usize>, bool)| {
            let within = inner <= other.start && other.end <= end - 2;
            other.end <= start || end <= other.start || (*code && within)
        };
        if others.iter().all(apart)
            && let Some(to) = Destination::of_name(target_and_label(&source[inner..end - 2]).0)
        {
            links.push(Link {
                range: start..end,
                to,
            });
            from = end;
        }
    }
}

/// What within `node` is no text, and whether that is code or math.
fn other_syntax(node: &Node, found: &mut Vec<(Range<usize>, bool)>) {
    let code = match node {
        Node::InlineCode(_) | Node::InlineMath(_) => true,
        Node::Link(_)
        | Node::LinkReference(_)
        | Node::Image(_)
        | Node::ImageReference(_)
        | Node::FootnoteReference(_) => false,
        _ => {
            for child in node.children().into_iter().flatten() {
                other_syntax(child, found);
            }
            return;
        }
    };
    found.extend(range(node).map(|range| (range, code)));
}

/// The parts of what is in the brackets of a `[[name|label]]`. In a table the bar is escaped.
pub(crate) fn target_and_label(inner: &str) -> (&str, Option<&str>) {
    match inner.split_once('|') {
        Some((target, label)) => {
            let label = label.trim();
            let target = target.strip_suffix('\\').unwrap_or(target);
            (target, (!label.is_empty()).then_some(label))
        }
        None => (inner, None),
    }
}

impl Destination {
    /// That of `[[target]]`. `None` when it names nothing.
    fn of_name(target: &str) -> Option<Self> {
        let (name, heading) = match target.split_once('#') {
            Some((name, heading)) => (name, heading.trim()),
            None => (target, ""),
        };
        let name = name.trim();
        if name.is_empty() && heading.is_empty() {
            return None;
        }
        Some(Self::Name {
            name: name.into(),
            heading: (!heading.is_empty()).then(|| heading.into()),
        })
    }

    /// An address for the rendered view, which knows only standard Links.
    pub fn to_url(&self) -> String {
        match self {
            Self::Name { name, heading } => {
                let heading = heading.iter().map(|heading| format!("#{heading}"));
                let target = name.clone() + &heading.collect::<String>();
                format!("{SCHEME}{}", utf8_percent_encode(&target, NON_ALPHANUMERIC))
            }
            Self::Url(url) => url.clone(),
        }
    }

    /// The one that `to_url` gives `url` for.
    pub fn of_url(url: &str) -> Self {
        url.strip_prefix(SCHEME)
            .and_then(|target| Self::of_name(&percent_decode_str(target).decode_utf8_lossy()))
            .unwrap_or_else(|| Self::Url(url.into()))
    }
}

/// The standard Link that stands for the `[[name]]` written as `written` in the rendered view.
pub(crate) fn as_standard(written: &str, to: &Destination) -> String {
    let inner = &written["[[".len()..written.len() - "]]".len()];
    let label = match (target_and_label(inner).1, to) {
        (Some(label), _) => label.into(),
        (None, Destination::Name { name, heading }) => {
            let parts = [Some(name), heading.as_ref()].into_iter().flatten();
            let parts: Vec<&str> = parts.map(|s| &**s).filter(|s| !s.is_empty()).collect();
            escaped(&parts.join(" > "))
        }
        (None, Destination::Url(url)) => escaped(url),
    };
    format!("[{label}]({})", to.to_url())
}

/// `text` as Markdown that shows it.
pub(crate) fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Where a Link leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lead {
    Document(Place),
    /// The name that no Document has.
    Missing(String),
    /// To no Document.
    Other(Target),
}

/// A Document, or a heading in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// A path in the Vault, as `Entry::path` is. From an address, it need not exist.
    pub document: String,
    pub heading: Option<Fragment>,
}

/// The Documents of a Vault, to be found by name.
#[derive(Default)]
pub struct Documents {
    /// By the name of the file, with the extension and without. The shortest path first.
    by_name: HashMap<String, Vec<Document>>,
    /// The shortest first.
    paths: Vec<String>,
}

#[derive(Clone)]
struct Document {
    path: String,
    /// `path` in the form that it is compared in, and that without the extension.
    whole: String,
    bare: String,
}

impl Document {
    fn is_at(&self, path: &str) -> bool {
        self.whole == path || self.bare == path
    }

    fn ends_with(&self, path: &str) -> bool {
        [&self.whole, &self.bare].iter().any(|own| {
            own.strip_suffix(path)
                .is_some_and(|folder| folder.is_empty() || folder.ends_with('/'))
        })
    }
}

impl Documents {
    /// Of the `paths` that `Vault::documents` gives.
    pub fn new(mut paths: Vec<String>) -> Self {
        paths.sort_by_cached_key(|path| {
            let folders = path.matches('/').count();
            // `.md` before `.markdown`.
            (
                folders,
                path.chars().count(),
                Reverse(path.ends_with(".md")),
                path.clone(),
            )
        });
        let mut by_name: HashMap<String, Vec<Document>> = HashMap::new();
        for path in &paths {
            let whole = comparable(path);
            let bare = without_extension(&whole).to_owned();
            for name in [&whole, &bare].map(|path| file_name(path).to_owned()) {
                let document = Document {
                    path: path.clone(),
                    whole: whole.clone(),
                    bare: bare.clone(),
                };
                by_name.entry(name).or_default().push(document);
            }
        }
        Self { by_name, paths }
    }

    pub(crate) fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Whether there is one at `path`.
    pub fn lists(&self, path: &str) -> bool {
        let same = self.by_name.get(&comparable(file_name(path)));
        same.is_some_and(|same| same.iter().any(|document| document.path == path))
    }

    /// Where a Link in the Document at `from` leads.
    pub fn lead(&self, from: &str, to: &Destination) -> Lead {
        match to {
            Destination::Name { name, heading } => {
                let document = if name.is_empty() {
                    from
                } else if let Some(document) = self.named(from, name) {
                    document
                } else {
                    return Lead::Missing(name.clone());
                };
                Lead::Document(Place {
                    document: document.into(),
                    heading: heading.clone().map(Fragment::Text),
                })
            }
            Destination::Url(url) => match Target::of(from, url) {
                Target::InVault(path) if is_document(Path::new(&path)) => {
                    let fragment = url.split_once('#').map_or("", |(_, fragment)| fragment);
                    let fragment = percent_decode_str(fragment).decode_utf8_lossy();
                    Lead::Document(Place {
                        document: self.listed(path),
                        heading: (!fragment.is_empty())
                            .then(|| Fragment::Anchor(fragment.into_owned())),
                    })
                }
                target => Lead::Other(target),
            },
        }
    }

    /// The path that a Link in the Document at `from` leads to, which starts with `../` outside of
    /// the Vault. `None` for one to the web, to nowhere, or within its own Document.
    pub(crate) fn path_to(&self, from: &str, to: &Destination) -> Option<String> {
        match to {
            Destination::Name { name, .. } if name.is_empty() => None,
            Destination::Name { name, .. } => self.named(from, name).map(str::to_owned),
            Destination::Url(url) if url.is_empty() || url.starts_with(['?', '#']) => None,
            Destination::Url(url) => {
                let path = target::path_to(from, url)?;
                Some(if is_document(Path::new(&path)) {
                    self.listed(path)
                } else {
                    path
                })
            }
        }
    }

    /// The path of the Document that `[[name]]` leads to from the one at `from`.
    fn named(&self, from: &str, name: &str) -> Option<&str> {
        let name = comparable(name);
        let (path, from_top) = match name.strip_prefix('/') {
            Some(path) => (path, true),
            None => (&*name, false),
        };
        let candidates = self.by_name.get(file_name(path))?;
        let at = |path: &str| candidates.iter().find(|document| document.is_at(path));
        let found = if from_top {
            at(path)
        } else {
            let from = comparable(from);
            let folder = &from[..from.len() - file_name(&from).len()];
            // A folder is told from the top of the Vault.
            path.contains('/')
                .then(|| at(path))
                .flatten()
                .or_else(|| at(&format!("{folder}{path}")))
                .or_else(|| candidates.iter().find(|document| document.ends_with(path)))
        };
        Some(&found?.path)
    }

    /// The path of the Document to create for a `[[name]]` in the one at `from` that leads nowhere,
    /// so that it leads there: from the top of the Vault when it tells a folder, else beside `from`.
    pub fn path_for(&self, from: &str, name: &str) -> String {
        let path = document_path(name);
        if let Some(path) = path.strip_prefix('/') {
            return self.in_listed_folder(path);
        }
        if path.contains('/') {
            return self.in_listed_folder(&path);
        }
        from[..from.len() - file_name(from).len()].to_owned() + &path
    }

    /// `path` with its folder as the path of another Document has it, which may differ in case.
    fn in_listed_folder(&self, path: &str) -> String {
        let Some((folder, name)) = path.rsplit_once('/') else {
            return path.into();
        };
        let start = comparable(folder) + "/";
        let mut all = self.by_name.values().flatten();
        let Some(other) = all.find(|other| other.whole.starts_with(&start)) else {
            return path.into();
        };
        let folders = folder.split('/').count();
        let mut parts: Vec<&str> = other.path.split('/').take(folders).collect();
        parts.push(name);
        parts.join("/")
    }

    /// `path` as the Vault lists it, which may have its letters in parts.
    fn listed(&self, path: String) -> String {
        let whole = comparable(&path);
        let same = self.by_name.get(file_name(&whole)).into_iter().flatten();
        let mut same = same.filter(|document| document.whole == whole).peekable();
        let first = same.peek().map(|document| document.path.clone());
        if same.any(|document| document.path == path) {
            return path;
        }
        first.unwrap_or(path)
    }

    /// What to write in `[[name]]` for the Document at `path`, so that it leads there from every
    /// Document. `None` when nothing does.
    pub fn name_of(&self, path: &str) -> Option<String> {
        if path.contains(NOT_IN_LINK) {
            return None;
        }
        let bare = without_extension(path);
        let name = file_name(bare);
        if self.by_name.get(&comparable(name))?.len() == 1 {
            return Some(name.into());
        }
        [bare, path]
            .map(|path| match path.contains('/') {
                true => path.to_owned(),
                false => format!("/{path}"),
            })
            .into_iter()
            .find(|name| self.named("", name) == Some(path))
    }

    /// A Link to the one at `ix` of the `headings` of the Document at `path`. It leads there from
    /// every Document, or at least from those in the same folder when no `[[name]]` does.
    pub fn link_to(&self, path: &str, headings: &[Heading], ix: usize) -> String {
        if let Some(name) = self.name_of(path) {
            let heading = Heading::link_text(headings, ix).map(|text| format!("#{text}"));
            return format!("[[{name}{}]]", heading.unwrap_or_default());
        }
        let (text, anchor) = headings.get(ix).map_or((file_name(path), None), |heading| {
            (&heading.text, Some(&*heading.anchor))
        });
        standard(path, path, Err(text), anchor)
    }
}

/// A standard Link in the Document at `from` to the one at `path`, and to the heading in it with the
/// `anchor`. It shows the `label`: Markdown, or else plain text.
pub(crate) fn standard(
    from: &str,
    path: &str,
    label: Result<&str, &str>,
    anchor: Option<&str>,
) -> String {
    let common = from.split_inclusive('/').zip(path.split_inclusive('/'));
    let common = common.take_while(|(a, b)| a == b && a.ends_with('/'));
    let common: usize = common.map(|(folder, _)| folder.len()).sum();
    let encoded = |part| utf8_percent_encode(part, NOT_IN_ADDRESS).to_string();
    let up = "../".repeat(from[common..].matches('/').count());
    let down: Vec<String> = path[common..].split('/').map(encoded).collect();
    let anchor = anchor.map_or_else(String::new, |anchor| format!("#{}", encoded(anchor)));
    let label = label.map_or_else(escaped, str::to_owned);
    format!("[{label}]({up}{}{anchor})", down.join("/"))
}

pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The `path` of a Document without its extension.
pub(crate) fn without_extension(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(bare, _)| bare)
}
