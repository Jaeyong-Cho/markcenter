//! Finding Documents of a Vault by name and by text. Independent of GPUI.

use std::ops::Range;

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

use crate::link::{file_name, without_extension};
use crate::vault::Vault;

const NFC: ComposingNormalizerBorrowed = ComposingNormalizerBorrowed::new_nfc();
const NFD: DecomposingNormalizerBorrowed = DecomposingNormalizerBorrowed::new_nfd();

/// How many letters of a line are shown before the match, and from it on.
const SHOWN_BEFORE: usize = 40;
const SHOWN_FROM: usize = 200;

/// The Hangul letters, as they are typed alone, in the order of their parts of a syllable in Unicode.
const FIRST_LETTERS: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
const VOWELS: &str = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ";
const LAST_LETTERS: &str = "ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ";

/// The letters that take two keys.
const TWO_KEYS: [(char, &str); 18] = [
    ('ㄳ', "ㄱㅅ"),
    ('ㄵ', "ㄴㅈ"),
    ('ㄶ', "ㄴㅎ"),
    ('ㄺ', "ㄹㄱ"),
    ('ㄻ', "ㄹㅁ"),
    ('ㄼ', "ㄹㅂ"),
    ('ㄽ', "ㄹㅅ"),
    ('ㄾ', "ㄹㅌ"),
    ('ㄿ', "ㄹㅍ"),
    ('ㅀ', "ㄹㅎ"),
    ('ㅄ', "ㅂㅅ"),
    ('ㅘ', "ㅗㅏ"),
    ('ㅙ', "ㅗㅐ"),
    ('ㅚ', "ㅗㅣ"),
    ('ㅝ', "ㅜㅓ"),
    ('ㅞ', "ㅜㅔ"),
    ('ㅟ', "ㅜㅣ"),
    ('ㅢ', "ㅡㅣ"),
];

/// What the user looks for, in the form that it is compared in.
pub struct Query(String);

impl Query {
    pub fn new(text: &str) -> Self {
        Self(comparable(text.trim()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Where its matches are in the `text`, none within another.
    pub fn within(&self, text: &str) -> Vec<Range<usize>> {
        if self.is_empty() {
            return Vec::new();
        }
        let mut compared = String::with_capacity(text.len());
        // Where the letter that each byte of `compared` is made of starts in the `text`.
        let mut starts = Vec::with_capacity(text.len());
        let mut letters = text.char_indices().peekable();
        while let Some((start, _)) = letters.next() {
            while letters.next_if(|(_, part)| joins(*part)).is_some() {}
            let end = letters.peek().map_or(text.len(), |(at, _)| *at);
            compared += &comparable(&text[start..end]);
            starts.resize(compared.len(), start);
        }
        let matches = compared.match_indices(&self.0);
        matches
            .map(|(at, found)| {
                let last = starts[at + found.len() - 1];
                let after = starts[at + found.len()..].iter();
                let end = after.copied().find(|start| *start > last);
                starts[at]..end.unwrap_or(text.len())
            })
            .collect()
    }

    /// What there is to show of the `line` that starts at `line_start` in the text of the
    /// `document`.
    fn line(&self, document: &str, line: &str, line_start: usize) -> Option<Line> {
        let trimmed = line.trim();
        let whole = NFC.normalize(trimmed);
        let lowered = whole.to_lowercase().find(&self.0)?;
        let start = before_lowering(&whole, lowered);
        let end = before_lowering(&whole, lowered + self.0.len());

        let shown_start = whole[..start]
            .char_indices()
            .nth_back(SHOWN_BEFORE - 1)
            .map_or(0, |(offset, _)| offset);
        let shown_end = whole[start..]
            .char_indices()
            .nth(SHOWN_FROM)
            .map_or(whole.len(), |(offset, _)| start + offset)
            .max(end);
        let cut = if shown_start > 0 { "…" } else { "" };
        let moved = |offset| offset - shown_start + cut.len();
        Some(Line {
            document: document.to_owned(),
            text: format!("{cut}{}", &whole[shown_start..shown_end]),
            found: moved(start)..moved(end),
            at: line_start
                + (line.len() - line.trim_start().len())
                + before_composing(trimmed, &whole[..start]),
        })
    }
}

/// `text` without the difference between upper and lower case, nor that between a composed letter
/// and its parts, as in the Hangul of file names on macOS.
pub(crate) fn comparable(text: &str) -> String {
    NFC.normalize(text).to_lowercase()
}

/// Whether `letter` may be a part of the one before it: an accent, or a vowel or end of a Hangul
/// syllable.
fn joins(letter: char) -> bool {
    matches!(letter, '\u{300}'..='\u{36f}' | '\u{1160}'..='\u{11ff}' | '\u{3099}' | '\u{309a}')
}

/// `text` in a form that starts with that of the same text while it is still being typed. A Hangul
/// syllable changes with each letter, so it is taken for the keys that write it.
pub(crate) fn keystrokes(text: &str) -> String {
    let mut keys = String::with_capacity(text.len());
    for c in NFD.normalize(&text.to_lowercase()).chars() {
        let nth = |letters: &str, first: char| {
            letters
                .chars()
                .nth((u32::from(c).checked_sub(u32::from(first))?) as usize)
        };
        let letter = nth(FIRST_LETTERS, '\u{1100}')
            .or_else(|| nth(VOWELS, '\u{1161}'))
            .or_else(|| nth(LAST_LETTERS, '\u{11a8}'))
            .unwrap_or(c);
        match TWO_KEYS.iter().find(|(both, _)| *both == letter) {
            Some((_, two)) => keys += two,
            None => keys.push(letter),
        }
    }
    keys
}

/// Those of the `documents` whose path holds the `query`: first those whose name starts with it,
/// then those whose name holds it.
pub fn by_name<'a>(documents: &'a [String], query: &Query) -> Vec<&'a str> {
    ranked(documents, &query.0, comparable)
}

/// As `by_name`, for a name without its extension that is still being typed.
pub(crate) fn by_typed_name<'a>(documents: &'a [String], typed: &str) -> Vec<&'a str> {
    ranked(documents, &keystrokes(typed), |path| {
        keystrokes(without_extension(path))
    })
}

fn ranked<'a>(documents: &'a [String], query: &str, form: fn(&str) -> String) -> Vec<&'a str> {
    let mut found: Vec<(usize, &str)> = documents
        .iter()
        .filter_map(|document| {
            let path = form(document);
            let rank = [
                file_name(&path).starts_with(query),
                file_name(&path).contains(query),
                path.contains(query),
            ];
            Some((rank.iter().position(|fits| *fits)?, &**document))
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, document)| document).collect()
}

/// A line of a Document that holds what the user looks for.
#[derive(Debug)]
pub struct Line {
    pub document: String,
    /// The line without the space around it. What is far from the match is cut off.
    pub text: String,
    /// Where its first match is in `text`.
    pub found: Range<usize>,
    /// Where the match is in the text of the Document.
    pub at: usize,
}

/// The lines that hold the `query`, for one of the `documents` after the other, so that the caller
/// can stop in between. One that cannot be read has none.
pub fn by_text<'a>(
    vault: &'a Vault,
    documents: &'a [String],
    query: &'a Query,
) -> impl Iterator<Item = Vec<Line>> + 'a {
    documents.iter().map(|document| {
        let text = vault.read(document).ok().flatten().unwrap_or_default();
        // Most Documents hold none, which is quicker to tell for all their lines at once.
        if query.is_empty() || !comparable(&text).contains(&query.0) {
            return Vec::new();
        }
        let mut start = 0;
        text.split_inclusive('\n')
            .filter_map(|line| {
                let line_start = start;
                start += line.len();
                query.line(document, line, line_start)
            })
            .collect()
    })
}

/// The length of the start of `text` that composes to `composed`.
fn before_composing(text: &str, composed: &str) -> usize {
    if text.starts_with(composed) {
        return composed.len();
    }
    let parts = |text: &str| NFD.normalize(text).chars().count();
    let mut left = parts(composed);
    text.char_indices()
        .find(|(_, letter)| {
            let reached = left == 0;
            left = left.saturating_sub(parts(letter.encode_utf8(&mut [0; 4])));
            reached
        })
        .map_or(text.len(), |(offset, _)| offset)
}

/// The offset in `text` of what is at `lowered` in its lower case, where a letter may be longer or
/// shorter.
fn before_lowering(text: &str, lowered: usize) -> usize {
    let mut length = 0;
    text.char_indices()
        .find(|(_, letter)| {
            let reached = length >= lowered;
            length += letter.to_lowercase().map(char::len_utf8).sum::<usize>();
            reached
        })
        .map_or(text.len(), |(offset, _)| offset)
}
