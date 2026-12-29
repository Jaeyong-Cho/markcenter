//! Which Links of a Vault lead to a Document. Independent of GPUI.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use crate::link::{Documents, Lead, Link, places};
use crate::vault::{Vault, is_document};

/// The Links of every Document of a Vault, by the text of its file. Where they lead is told only by
/// the `Documents`, which can change without the text. A clone is cheap.
#[derive(Clone, Default)]
pub struct Index(BTreeMap<String, Arc<[Backlink]>>);

/// A Link seen from the Document it leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backlink {
    /// The path of the Document that it is in.
    pub document: String,
    /// What to change for it to lead elsewhere. The same for all that go through one definition.
    pub link: Link,
    /// Where a reader sees it in that Document.
    pub at: usize,
    /// The line it is in. What is far from it is cut off.
    pub text: String,
    /// Where it is in `text`.
    pub shown: Range<usize>,
}

impl Index {
    /// Takes over what the `files` of the `vault` hold now. Those that are no Documents have no
    /// Links.
    pub fn read(&mut self, vault: &Vault, files: &[String]) {
        for file in files.iter().filter(|file| is_document(Path::new(file))) {
            // One that cannot be read shows no Links either.
            let text = vault.read(file).ok().flatten();
            self.update(file, text.as_deref());
        }
    }

    /// Takes over the `text` of the file of a `document`, which has none once it is gone.
    pub fn update(&mut self, document: &str, text: Option<&str>) {
        let links = text.map_or_else(Vec::new, |text| links(document, text));
        if links.is_empty() {
            self.0.remove(document);
        } else {
            self.0.insert(document.into(), links.into());
        }
    }

    /// The Links that lead to the Document at the path `to`, except for its own.
    pub fn backlinks(&self, documents: &Documents, to: &str) -> Vec<Backlink> {
        let others = self.0.iter().filter(|(document, _)| *document != to);
        others
            .flat_map(|(_, links)| links.iter())
            .filter(|it| {
                let lead = documents.lead(&it.document, &it.link.to);
                matches!(lead, Lead::Document(place) if place.document == to)
            })
            .cloned()
            .collect()
    }
}

/// The Links in the `source` of the `document`, whichever way they lead.
fn links(document: &str, source: &str) -> Vec<Backlink> {
    let places = places(source).into_iter();
    places
        .map(|(link, place)| {
            let at = place.start;
            let (text, shown) = excerpt(source, place);
            Backlink {
                document: document.into(),
                link,
                at,
                text,
                shown,
            }
        })
        .collect()
}

/// The first line of the `place` with what is around it, and where the place is in that.
fn excerpt(source: &str, place: Range<usize>) -> (String, Range<usize>) {
    /// How many letters are shown before the place, and after it.
    const AROUND: usize = 40;
    let line_start = source[..place.start].rfind('\n').map_or(0, |at| at + 1);
    let line_end = source[place.start..].find('\n');
    let line_end = line_end.map_or(source.len(), |length| place.start + length);
    let end = place.end.min(line_end);
    let before = source[line_start..place.start].trim_start();
    let cut = before.char_indices().rev().nth(AROUND - 1);
    let cut = cut.map_or(0, |(at, _)| at);
    let after = source[end..line_end].trim_end();
    let shown = after.char_indices().nth(AROUND);
    let shown = shown.map_or(after.len(), |(at, _)| at);
    let dots = |cut| if cut { "…" } else { "" };
    let mut text = format!("{}{}", dots(cut > 0), &before[cut..]);
    let start = text.len();
    text += source[place.start..end].trim_end();
    let shown_end = text.len();
    text += &after[..shown];
    text += dots(shown < after.len());
    (text, start..shown_end)
}
