//! What to color in the source of a Document. Independent of GPUI.
//!
//! One pass over the lines, since it runs on every keystroke. `gpui-kit`'s own highlighter takes up
//! to a quarter of a second for that.

use std::ops::Range;

/// The colored parts in the order of the `source`, none within another, each with its name in a
/// syntax theme.
pub fn spans(source: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut spans = Vec::new();
    let mut start = 0;
    // What the code block that is open began with.
    let mut open: Option<&str> = None;
    for line in source.split_inclusive('\n') {
        let end = start + line.len();
        let fence = fence(line);
        if let Some(opening) = open {
            spans.push((start..end, "text.literal"));
            if fence.starts_with(opening) && line.trim() == fence {
                open = None;
            }
        } else if !fence.is_empty() {
            spans.push((start..end, "text.literal"));
            open = Some(fence);
        } else if let Some(level) = heading_level(line) {
            spans.push((start..end, TITLES[level - 1]));
        } else {
            marked(line, start, &mut spans);
        }
        start = end;
    }
    spans
}

/// The backticks or tildes that open or close a code block. Empty when the `line` does neither.
fn fence(line: &str) -> &str {
    let line = line.trim_start();
    let Some(mark) = line.chars().next().filter(|mark| ['`', '~'].contains(mark)) else {
        return "";
    };
    let fence = &line[..line.len() - line.trim_start_matches(mark).len()];
    if fence.len() < 3 { "" } else { fence }
}

/// The name of a heading at each level, which a syntax theme without it reads as `title`.
const TITLES: [&str; 6] = [
    "title.1", "title.2", "title.3", "title.4", "title.5", "title.6",
];

/// From 1 to 6, when the `line` is a heading.
fn heading_level(line: &str) -> Option<usize> {
    let text = line.trim_start_matches('#');
    let level = line.len() - text.len();
    ((1..=6).contains(&level) && text.starts_with(char::is_whitespace)).then_some(level)
}

/// Those within a `line` that begins at `start`: each a pair of marks and what they enclose.
fn marked(line: &str, start: usize, spans: &mut Vec<(Range<usize>, &'static str)>) {
    let mut at = 0;
    while let Some(found) = line[at..].find(['`', '*', '(', '[']) {
        let open = at + found;
        let rest = &line[open..];
        let (mark, close, name) = if rest.starts_with('`') {
            ("`", "`", "text.literal")
        } else if rest.starts_with("**") {
            ("**", "**", "emphasis.strong")
        } else if rest.starts_with('*') {
            ("*", "*", "emphasis")
        } else if rest.starts_with("[[") {
            ("[[", "]]", "link_uri")
        } else if rest.starts_with('[')
            && rest
                .find(']')
                .is_some_and(|end| rest[end..].starts_with("]("))
        {
            ("[", "]", "link_text")
        } else if rest.starts_with('(') && line[..open].ends_with(']') {
            ("(", ")", "link_uri")
        } else {
            at = open + 1;
            continue;
        };
        let inside = &rest[mark.len()..];
        at = open + mark.len();
        // As in "2 * 3".
        if name.starts_with("emphasis") && inside.starts_with(char::is_whitespace) {
            continue;
        }
        if let Some(length) = inside.find(close) {
            at += length + close.len();
            spans.push((start + open..start + at, name));
        }
    }
}
