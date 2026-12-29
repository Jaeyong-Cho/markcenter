//! What becomes of the Links of a Vault when a Document or folder moves. Independent of GPUI.

use std::iter;
use std::ops::Range;
use std::path::Path;

use markdown::mdast::Node;
use percent_encoding::{percent_decode_str, utf8_percent_encode};

use crate::heading::{NOT_IN_LINK, anchor};
use crate::link::{
    Destination, Documents, NOT_IN_ADDRESS, escaped, file_name, links_in, standard,
    target_and_label, without_extension,
};
use crate::parse::{parse, range};
use crate::target;
use crate::vault::{is_document, is_within};

/// A Document or folder that moves within its Vault.
pub struct Move {
    from: String,
    to: String,
    /// The Documents of the Vault before the move and after it.
    before: Documents,
    after: Documents,
}

/// A text whose Links lead where they led before the move.
#[derive(Debug)]
pub struct Repaired {
    pub text: String,
    /// How many of them changed.
    pub links: usize,
}

/// The Links of a text cannot be found, or not be written so that they lead where they led.
#[derive(Debug)]
pub struct Unrepairable;

/// A Link, or an image.
struct Reference {
    range: Range<usize>,
    to: Destination,
    /// What tells where it leads: a name, or the address of a standard one as it is written.
    written: Range<usize>,
}

impl Move {
    /// That of the item at `from` to `to`, in the Vault with these `documents`.
    pub fn new(documents: Vec<String>, from: String, to: String) -> Self {
        let after = documents.iter().map(|path| moved(path, &from, &to));
        Self {
            after: Documents::new(after.collect()),
            before: Documents::new(documents),
            from,
            to,
        }
    }

    /// The `text` of the Document that was at `document` before the move. `None` when it stays the
    /// same.
    pub fn repair(&self, document: &str, text: &str) -> Result<Option<Repaired>, Unrepairable> {
        let here = moved(document, &self.from, &self.to);
        let references = references(text).ok_or(Unrepairable)?;
        let targets: Vec<Option<String>> = references
            .iter()
            .map(|reference| self.target(document, &here, &reference.to))
            .collect();
        let mut repaired = text.to_owned();
        let mut links = 0;
        // From the end, so that what is before stays in its place.
        for (reference, target) in iter::zip(&references, &targets).rev() {
            if let Some(target) = target {
                let (range, new) = self
                    .rewrite(text, reference, &here, target)
                    .ok_or(Unrepairable)?;
                repaired.replace_range(range, &new);
                links += 1;
            }
        }
        if links == 0 {
            return Ok(None);
        }
        self.check(&repaired, &here, iter::zip(references, targets))
            .then_some(Some(Repaired {
                text: repaired,
                links,
            }))
            .ok_or(Unrepairable)
    }

    /// What a Link in the Document that was at `document` and is now `here` led to, where that is
    /// now. `None` when it still leads there, or never led anywhere.
    fn target(&self, document: &str, here: &str, to: &Destination) -> Option<String> {
        let old = self.before.path_to(document, to)?;
        let target = moved(&old, &self.from, &self.to);
        // Not every disk and program takes upper for lower case, as the app does.
        let exact = |from, path: &str| match to {
            Destination::Name { .. } => true,
            Destination::Url(url) => target::path_to(from, url).as_deref() == Some(path),
        };
        let leads = self.after.path_to(here, to).as_ref() == Some(&target)
            && (exact(here, &target) || !exact(document, &old));
        (!leads).then_some(target)
    }

    /// What to replace in the `text`, and with what, for the `reference` in it to lead to `target`.
    fn rewrite(
        &self,
        text: &str,
        reference: &Reference,
        here: &str,
        target: &str,
    ) -> Option<(Range<usize>, String)> {
        let written = &text[reference.written.clone()];
        match &reference.to {
            Destination::Url(url) => {
                let new = address(written, url, here, target);
                Some((reference.written.clone(), new))
            }
            Destination::Name { heading, .. } => {
                if let Some(name) = self.name_for(here, written, target) {
                    return Some((reference.written.clone(), name));
                }
                let brackets = &text[reference.range.clone()];
                let inner = brackets.strip_prefix("[[")?.strip_suffix("]]")?;
                let label = target_and_label(inner).1.map_or_else(
                    || {
                        let name = file_name(without_extension(target));
                        let heading = heading.as_deref();
                        let parts: Vec<&str> = iter::once(name).chain(heading).collect();
                        escaped(&parts.join(" > "))
                    },
                    str::to_owned,
                );
                let anchor = heading.as_deref().map(anchor);
                let link = standard(here, target, Ok(&label), anchor.as_deref());
                Some((reference.range.clone(), link))
            }
        }
    }

    /// What to write in the brackets in the Document at `here` for the one at `target`, as much like
    /// what was `written` as it can be. `None` when no name leads there.
    fn name_for(&self, here: &str, written: &str, target: &str) -> Option<String> {
        let path = if is_document(Path::new(written)) {
            target
        } else {
            without_extension(target)
        };
        let from_top = |path: &str| format!("/{path}");
        let mut names = vec![path.to_owned(), from_top(path)];
        if written.starts_with('/') {
            names.reverse();
        } else if !written.contains('/') {
            names.insert(0, file_name(path).to_owned());
        }
        names.extend([target.to_owned(), from_top(target)]);
        names.into_iter().find(|name| {
            let to = Destination::Name {
                name: name.clone(),
                heading: None,
            };
            !name.contains(NOT_IN_LINK)
                && name.trim() == name
                && self.after.path_to(here, &to).as_deref() == Some(target)
        })
    }

    /// Whether the `text` of the Document that is now `here` has the same Links as `before`, each of
    /// them leading to its new target if it has one.
    fn check(
        &self,
        text: &str,
        here: &str,
        before: impl ExactSizeIterator<Item = (Reference, Option<String>)>,
    ) -> bool {
        let Some(now) = references(text) else {
            return false;
        };
        now.len() == before.len()
            && iter::zip(now, before).all(|(now, (before, target))| match target {
                Some(target) => self.after.path_to(here, &now.to) == Some(target),
                None => now.to == before.to,
            })
    }
}

/// Where the item at `path` is once the one at `from` is at `to`.
pub(crate) fn moved(path: &str, from: &str, to: &str) -> String {
    if is_within(path, from) {
        to.to_owned() + &path[from.len()..]
    } else {
        path.into()
    }
}

/// The Links and images of a Document, in their order. `None` when they cannot be found.
fn references(text: &str) -> Option<Vec<Reference>> {
    let root = parse(text)?;
    let mut references = Vec::new();
    for link in links_in(text, &root) {
        if matches!(link.to, Destination::Name { .. }) {
            references.push(Reference {
                written: name_within(text, &link.range),
                range: link.range,
                to: link.to,
            });
        }
    }
    addresses(text, &root, &mut references)?;
    references.sort_by_key(|reference| reference.written.start);
    Some(references)
}

/// Where the name is in the `[[name#heading|label]]` at `link`.
fn name_within(text: &str, link: &Range<usize>) -> Range<usize> {
    let start = link.start + "[[".len();
    let (target, _) = target_and_label(&text[start..link.end - "]]".len()]);
    let name = target.split('#').next().unwrap_or(target);
    let start = start + (name.len() - name.trim_start().len());
    start..start + name.trim().len()
}

/// Adds what has an address. `None` when one that depends on the place of the Document is not found
/// in the `text`.
fn addresses(text: &str, node: &Node, found: &mut Vec<Reference>) -> Option<()> {
    let url = match node {
        Node::Link(link) => Some(&link.url),
        Node::Image(image) => Some(&image.url),
        Node::Definition(definition) => Some(&definition.url),
        _ => None,
    };
    if let Some(url) = url
        && target::path_to("", url).is_some()
    {
        let range = range(node)?;
        found.push(Reference {
            written: address_within(text, node, &range)?,
            range,
            to: Destination::Url(url.clone()),
        });
    }
    for child in node.children().into_iter().flatten() {
        addresses(text, child, found)?;
    }
    Some(())
}

/// Where the address is in the `node` at `all`.
fn address_within(text: &str, node: &Node, all: &Range<usize>) -> Option<Range<usize>> {
    let children = node.children().into_iter().flatten();
    let label = children.last().and_then(range);
    let label = match (node, label) {
        (Node::Image(_), _) => all.start + "![".len(),
        (_, Some(last)) => last.end,
        (_, None) => all.start + "[".len(),
    };
    let label_end = label + end_of(&text[label..all.end], b'[', b']')?;
    let before = if matches!(node, Node::Definition(_)) {
        "]:"
    } else {
        "]("
    };
    let rest = text[label_end..all.end].strip_prefix(before)?;
    // In a quote, a definition may go on in the next line, after its mark.
    let address = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '>');
    let start = all.end - address.len();
    if let Some(inner) = address.strip_prefix('<') {
        let end = end_of(inner, b'<', b'>')?;
        return Some(start + 1..start + 1 + end);
    }
    let end = address.find(|c: char| c.is_ascii_whitespace() || c.is_ascii_control());
    let address = &address[..end.unwrap_or(address.len())];
    let end = match node {
        Node::Definition(_) => address.len(),
        _ => end_of(address, b'(', b')').unwrap_or(address.len()),
    };
    Some(start..start + end)
}

/// Where the `text`, which is within a pair of `open` and `close`, has the end of that.
fn end_of(text: &str, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0;
    let mut bytes = text.bytes().enumerate();
    while let Some((at, byte)) = bytes.next() {
        if byte == b'\\' {
            bytes.next();
        } else if byte == open {
            depth += 1;
        } else if byte == close {
            if depth == 0 {
                return Some(at);
            }
            depth -= 1;
        }
    }
    None
}

/// The address of `target` in the Document at `here`, as much like the `written` one of `url` as it
/// can be.
fn address(written: &str, url: &str, here: &str, target: &str) -> String {
    let of_path = |address: &str| address.find(['?', '#']).unwrap_or(address.len());
    let (path, rest) = written.split_at(of_path(written));
    let (old, _) = url.split_at(of_path(url));
    let folders: Vec<&str> = here.split('/').rev().skip(1).collect();
    let folders = folders.into_iter().rev();
    let parts: Vec<&str> = target.split('/').filter(|part| !part.is_empty()).collect();
    let up = folders.clone().count();
    let common = iter::zip(folders, &parts[..parts.len().saturating_sub(1)])
        .take_while(|(folder, part)| folder == *part)
        .count();
    let up = up - common;

    // What stays is also written the same, each part of the path with the one it was.
    let trimmed = |path: &'_ str| path.trim_end_matches('/').to_owned();
    let (path_parts, old_parts) = (trimmed(path), trimmed(old));
    let same_count = path_parts.matches('/').count() == old_parts.matches('/').count();
    let mut known = iter::zip(path_parts.rsplit('/'), old_parts.rsplit('/'));
    let encode_all = path.is_ascii() && path.contains('%');
    let mut new: Vec<String> = parts[common..]
        .iter()
        .rev()
        .map(|part| {
            let known = known.next().filter(|_| same_count);
            let same =
                known.filter(|(_, old)| percent_decode_str(old).decode_utf8_lossy() == *part);
            same.map_or_else(|| encoded(part, encode_all), |(written, _)| written.into())
        })
        .collect();
    new.extend(iter::repeat_n("..".to_owned(), up));
    if new.is_empty() || up == 0 && path.starts_with("./") {
        new.push(".".into());
    }
    new.reverse();
    let end = if path.ends_with('/') { "/" } else { "" };
    new.join("/") + end + rest
}

/// `part` of a path as it can stand in an address. What is not ASCII needs no encoding.
fn encoded(part: &str, all: bool) -> String {
    if all {
        return utf8_percent_encode(part, NOT_IN_ADDRESS).to_string();
    }
    let mut encoded = String::new();
    for c in part.chars() {
        if c.is_ascii() {
            encoded.extend(utf8_percent_encode(
                c.encode_utf8(&mut [0; 4]),
                NOT_IN_ADDRESS,
            ));
        } else {
            encoded.push(c);
        }
    }
    encoded
}
