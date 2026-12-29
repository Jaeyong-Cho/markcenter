//! What to suggest while the user writes a `[[name]]`. Independent of GPUI.

use std::ops::Range;

use crate::heading::{Heading, headings};
use crate::link::{Destination, Documents, Lead, file_name, links, standard};
use crate::search::{by_typed_name, keystrokes};

/// The most Documents, and headings, that are suggested. Typing on narrows them down.
const MOST: usize = 50;

/// A Link that the user may mean.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    /// Tells it from others with the same label.
    pub detail: String,
    /// What of the source `text` is to replace.
    pub range: Range<usize>,
    pub text: String,
}

/// What a Link at the `caret` in the `source` of the Document at `from` may be. `read` gives the
/// text of another Document.
pub fn suggestions(
    source: &str,
    caret: usize,
    from: &str,
    documents: &Documents,
    read: impl Fn(&str) -> Option<String>,
) -> Vec<Suggestion> {
    let Some(open) = Open::at(source, caret) else {
        return Vec::new();
    };
    let to = Suggester {
        open: &open,
        from,
        documents,
    };
    // A name may hold a `#` too, though not within the brackets.
    let named = by_typed_name(documents.paths(), open.typed.trim());
    let named = named.into_iter().filter_map(|path| to.document(path));
    let mut suggested = match open.typed.split_once('#') {
        Some((name, typed)) => to.headings(name.trim(), typed.trim(), source, read),
        None => Vec::new(),
    };
    suggested.extend(named.take(MOST));
    suggested
}

struct Suggester<'a> {
    open: &'a Open<'a>,
    from: &'a str,
    documents: &'a Documents,
}

impl Suggester<'_> {
    /// The headings that match what was `typed`, of the Document with the `name`.
    fn headings(
        &self,
        name: &str,
        typed: &str,
        source: &str,
        read: impl Fn(&str) -> Option<String>,
    ) -> Vec<Suggestion> {
        let Some((path, name)) = self.named(name) else {
            return Vec::new();
        };
        let text = if path == self.from {
            Some(source.into())
        } else {
            read(&path)
        };
        let headings = headings(&text.unwrap_or_default());
        let typed = keystrokes(typed);
        (0..headings.len())
            .filter(|ix| keystrokes(&headings[*ix].text).contains(&typed))
            .filter_map(|ix| self.heading(&path, name.as_deref(), &headings, ix))
            .take(MOST)
            .collect()
    }

    /// The Document that `name` leads to, or else the first that is suggested for it. With the name
    /// to write for that, if there is one.
    fn named(&self, name: &str) -> Option<(String, Option<String>)> {
        let to = Destination::Name {
            name: name.into(),
            heading: None,
        };
        if let Lead::Document(place) = self.documents.lead(self.from, &to) {
            return Some((place.document, Some(name.into())));
        }
        let path = *by_typed_name(self.documents.paths(), name).first()?;
        Some((path.into(), self.documents.name_of(path)))
    }

    fn document(&self, path: &str) -> Option<Suggestion> {
        let label = shown_name(path);
        let folder = &path[..path.len() - file_name(path).len()];
        Some(Suggestion {
            label: label.into(),
            detail: folder.trim_end_matches('/').into(),
            range: self.open.range.clone(),
            text: self.link(path, self.documents.name_of(path), label, None)?,
        })
    }

    /// The one at `ix` of the `headings` of the Document at `path`, for which `name` can be written.
    fn heading(
        &self,
        path: &str,
        name: Option<&str>,
        headings: &[Heading],
        ix: usize,
    ) -> Option<Suggestion> {
        let label = &headings[ix].text;
        let target = name
            .zip(Heading::link_text(headings, ix))
            .map(|(name, heading)| format!("{name}#{heading}"));
        Some(Suggestion {
            label: label.clone(),
            detail: shown_name(path).into(),
            range: self.open.range.clone(),
            text: self.link(path, target, label, Some((headings, ix)))?,
        })
    }

    /// `[[target]]`, or a standard Link that shows `text` where that would not lead to the Document
    /// at `path` and the heading in it. `None` when neither does.
    fn link(
        &self,
        path: &str,
        target: Option<String>,
        text: &str,
        heading: Option<(&[Heading], usize)>,
    ) -> Option<String> {
        let label = self.open.label;
        // One of these may pair with another in the text around the Link.
        let named = target
            .filter(|target| !target.contains(['`', '$']))
            .map(|target| format!("[[{target}{label}]]"));
        let anchor = heading.map(|(headings, ix)| &*headings[ix].anchor);
        let label = label
            .trim_start_matches('\\')
            .trim_start_matches('|')
            .trim();
        let label = (!label.is_empty()).then_some(label);
        let standard = standard(self.from, path, label.ok_or(text), anchor);
        let leads = |link: &String| {
            let [link] = &*links(link) else {
                return false;
            };
            let Lead::Document(place) = self.documents.lead(self.from, &link.to) else {
                return false;
            };
            let same_heading = match (heading, place.heading) {
                (None, None) => true,
                (Some((headings, ix)), Some(led)) => led.find(headings) == headings.get(ix),
                _ => false,
            };
            place.document == path && same_heading
        };
        named.into_iter().chain([standard]).find(leads)
    }
}

/// What the user knows the Document at `path` by.
fn shown_name(path: &str) -> &str {
    file_name(path.strip_suffix(".md").unwrap_or(path))
}

/// A `[[name]]` that the user is writing.
struct Open<'a> {
    /// All of it. Without its end while that is missing.
    range: Range<usize>,
    /// What is before the caret.
    typed: &'a str,
    /// What the user wants it to show, from the bar on. Empty when there is none.
    label: &'a str,
}

impl<'a> Open<'a> {
    fn at(source: &'a str, caret: usize) -> Option<Self> {
        let (before, after) = source.split_at(caret);
        let start = before.rfind("[[")?;
        let typed = &before[start + 2..];
        if typed.contains(['[', ']', '|', '\n']) {
            return None;
        }
        let rest = after
            .find(['[', ']', '\n'])
            .filter(|end| after[*end..].starts_with("]]"))
            .map(|end| &after[..end]);
        let range = start..caret + rest.map_or(0, |rest| rest.len() + "]]".len());
        let label = rest.and_then(|rest| {
            let bar = rest.find('|')?;
            // In a table the bar is escaped.
            Some(&rest[rest[..bar].trim_end_matches('\\').len()..])
        });
        // Only a parser tells whether it would be a Link here, and not code.
        let probe = "[[x]]";
        let probed = [&source[..start], probe, &source[range.end..]].concat();
        let probe = start..start + probe.len();
        links(&probed)
            .iter()
            .any(|link| link.range == probe)
            .then(|| Self {
                range,
                typed,
                label: label.unwrap_or_default(),
            })
    }
}
