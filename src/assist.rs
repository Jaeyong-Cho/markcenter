//! What keys do for whoever writes a Document. Independent of GPUI.

use std::iter;
use std::ops::Range;

use crate::highlight;

/// A change of the source, and what is selected after it.
#[derive(Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub with: String,
    pub selected: Range<usize>,
}

/// What Enter does in a list. `None` where it only starts a new line.
pub fn enter(source: &str, selected: Range<usize>) -> Option<Edit> {
    let line_start = start_of_line(source, selected.start);
    let line = source[line_start..].lines().next()?;
    let item = Item::of(line)?;
    if selected.start < line_start + item.text_at || in_code(source, line_start) {
        return None;
    }
    let (range, with) = if selected.is_empty() && line[item.text_at..].trim().is_empty() {
        let quote_end = line_start + quote(line).len();
        (quote_end..line_start + line.len(), String::new())
    } else {
        (selected, format!("\n{}", item.next))
    };
    let caret = range.start + with.len();
    Some(Edit {
        range,
        with,
        selected: caret..caret,
    })
}

/// Makes what is selected bold, or no longer.
pub fn bold(source: &str, selected: Range<usize>) -> Edit {
    emphasize(source, selected, "**")
}

/// Makes what is selected italic, or no longer.
pub fn italic(source: &str, selected: Range<usize>) -> Edit {
    emphasize(source, selected, "*")
}

/// Puts `stars` around what is selected in each line, or takes them away when all have them.
fn emphasize(source: &str, selected: Range<usize>, stars: &str) -> Edit {
    let mut parts = parts(source, &selected);
    if parts.is_empty() {
        parts.push(selected.end..selected.end);
    }
    let has_stars = |part: &Range<usize>| {
        let before = source[..part.start].bytes().rev();
        let after = source[part.end..].bytes();
        // Three are both bold and italic.
        match iter::zip(before, after)
            .take_while(|pair| *pair == (b'*', b'*'))
            .count()
        {
            around if stars.len() == 1 => around % 2 == 1,
            around => around >= 2,
        }
    };
    let removed = if parts.iter().all(has_stars) {
        stars.len()
    } else {
        0
    };
    let range = parts[0].start - removed..parts[parts.len() - 1].end + removed;
    let mut with = String::new();
    let mut texts = Vec::new();
    let mut copied = range.start;
    for part in parts {
        let added = if has_stars(&part) { "" } else { stars };
        with += &source[copied..part.start - removed];
        with += added;
        texts.push(with.len());
        with += &source[part.clone()];
        texts.push(with.len());
        with += added;
        copied = part.end + removed;
    }
    let selected = range.start + texts[0]..range.start + texts[texts.len() - 1];
    Edit {
        range,
        with,
        selected,
    }
}

/// What is `selected` of the text in each line: without the marks that the line starts with, the
/// space around it, and the stars at its ends.
fn parts(source: &str, selected: &Range<usize>) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut line_start = start_of_line(source, selected.start);
    for line in source[line_start..selected.end].split_inclusive('\n') {
        let start = selected.start.max(line_start + text_at(line));
        line_start += line.len();
        let part = trimmed(source, start.min(line_start)..line_start);
        let text = &source[part.clone()];
        let inner = text.trim_matches('*');
        if text.is_empty() {
            continue;
        }
        parts.push(if inner.is_empty() || inner.contains('*') {
            part
        } else {
            let start = part.end - text.trim_start_matches('*').len();
            start..start + inner.len()
        });
    }
    parts
}

/// Makes a Link of what is selected: of an address its target, of other text what it shows.
pub fn link(source: &str, selected: Range<usize>) -> Edit {
    let range = trimmed(source, selected);
    let text = &source[range.clone()];
    let is_address = ["https://", "http://"]
        .iter()
        .any(|scheme| text.starts_with(scheme))
        && !text.contains(char::is_whitespace);
    let (with, caret) = if is_address || text.is_empty() {
        (format!("[]({text})"), "[".len())
    } else {
        (format!("[{text}]()"), "[](".len() + text.len())
    };
    let caret = range.start + caret;
    Edit {
        range,
        with,
        selected: caret..caret,
    }
}

/// The `range` without the space at both ends. At its end when there is nothing else.
fn trimmed(source: &str, range: Range<usize>) -> Range<usize> {
    let text = source[range.clone()].trim_start();
    let start = range.end - text.len();
    start..start + text.trim_end().len()
}

/// Where the text of the `line` starts, after the marks of quotes, a list item or a heading.
fn text_at(line: &str) -> usize {
    if let Some(item) = Item::of(line) {
        return item.text_at;
    }
    let quote = quote(line).len();
    let text = line[quote..].trim_start_matches('#');
    let is_heading = text.starts_with([' ', '\t']);
    if is_heading {
        line.len() - text.len()
    } else {
        quote
    }
}

fn start_of_line(source: &str, at: usize) -> usize {
    source[..at].rfind('\n').map_or(0, |at| at + 1)
}

/// Whether the line at `line_start` is in a block of code.
fn in_code(source: &str, line_start: usize) -> bool {
    let spans = highlight::spans(source);
    let at = spans.partition_point(|(span, _)| span.start < line_start);
    matches!(spans.get(at), Some((span, "text.literal")) if span.start == line_start)
}

/// The marks of the quotes that the `line` is in, with the space after them.
fn quote(line: &str) -> &str {
    let text = line.trim_start_matches([' ', '\t', '>']);
    let Some(mark) = line[..line.len() - text.len()].rfind('>') else {
        return "";
    };
    let end = mark + 1;
    &line[..end + usize::from(line[end..].starts_with(' '))]
}

/// A line that starts an item of a list.
struct Item {
    /// Where its text starts in the line.
    text_at: usize,
    /// What the item after it starts with.
    next: String,
}

impl Item {
    fn of(line: &str) -> Option<Self> {
        let item = line.trim_start_matches([' ', '\t', '>']);
        let lead = &line[..line.len() - item.len()];
        let digits = item.len() - item.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (number, rest) = item.split_at(digits);
        let marks: &[char] = if number.is_empty() {
            &['-', '*', '+']
        } else {
            &['.', ')']
        };
        let mark = rest.chars().next().filter(|mark| marks.contains(mark))?;
        let (space, text) = split_space(&rest[1..]);
        // Markdown takes nine digits at most.
        if space.is_empty() || digits > 9 || is_rule(item, mark) {
            return None;
        }
        let number = match number.parse::<u32>() {
            Ok(number) => (number + 1).min(999_999_999).to_string(),
            Err(_) => String::new(),
        };
        let mut next = format!("{lead}{number}{mark}{space}");
        let mut text_at = line.len() - text.len();
        if let Some(rest) = ["[ ]", "[x]", "[X]"]
            .iter()
            .find_map(|task| text.strip_prefix(task))
        {
            let (space, text) = split_space(rest);
            if !space.is_empty() || text.is_empty() {
                next += &format!("[ ]{space}");
                text_at = line.len() - text.len();
            }
        }
        Some(Self { text_at, next })
    }
}

/// The space that `text` starts with, and the rest.
fn split_space(text: &str) -> (&str, &str) {
    text.split_at(text.len() - text.trim_start_matches([' ', '\t']).len())
}

/// Whether the line is a rule across the page, as `* * *` is.
fn is_rule(line: &str, mark: char) -> bool {
    line.matches(mark).count() >= 3 && line.chars().all(|c| c == mark || c.is_whitespace())
}
