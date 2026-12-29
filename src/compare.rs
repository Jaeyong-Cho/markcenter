//! How two versions of a text differ. Independent of GPUI.

use std::iter;
use std::ops::Range;
use std::time::Duration;

use similar::TextDiff;

use crate::document::plain;

/// After this long the rest of a comparison is less exact.
const TIMEOUT: Duration = Duration::from_millis(500);

/// What turns one text into another.
#[derive(Debug, Default)]
pub struct Edits(Vec<(Range<usize>, Range<usize>)>);

impl Edits {
    pub fn between(old: &str, new: &str) -> Self {
        let (old_lines, new_lines): (Vec<_>, Vec<_>) = (
            old.split_inclusive('\n').collect(),
            new.split_inclusive('\n').collect(),
        );
        let (old_starts, new_starts) = (starts(&old_lines), starts(&new_lines));
        let diff = TextDiff::configure()
            .timeout(TIMEOUT)
            .diff_slices(&old_lines, &new_lines);
        let changed = diff.ops().iter().filter(|op| {
            // Equal ones are what `moved` finds between the others.
            op.tag() != similar::DiffTag::Equal
        });
        Self(
            changed
                .map(|op| {
                    let range = |starts: &[usize], lines: Range<usize>| {
                        starts[lines.start]..starts[lines.end]
                    };
                    trimmed(
                        (old, range(&old_starts, op.old_range())),
                        (new, range(&new_starts, op.new_range())),
                    )
                })
                .collect(),
        )
    }

    /// Where the text at `offset` of the old text is in the new one. For what is no longer there,
    /// where it was.
    pub fn moved(&self, offset: usize) -> usize {
        let before = self.0.partition_point(|(old, _)| old.end <= offset);
        if let Some((old, new)) = self.0.get(before)
            && old.start <= offset
        {
            return new.start;
        }
        match self.0[..before].last() {
            Some((old, new)) => new.end + (offset - old.end),
            None => offset,
        }
    }

    /// The part of the old text that holds all edits, and what stands there in the new one. `None`
    /// when the texts are the same.
    pub fn span(&self) -> Option<(Range<usize>, Range<usize>)> {
        let ((old_first, new_first), (old_last, new_last)) = (self.0.first()?, self.0.last()?);
        Some((old_first.start..old_last.end, new_first.start..new_last.end))
    }
}

/// Where each of the `lines` starts, and where the last one ends.
fn starts(lines: &[&str]) -> Vec<usize> {
    let ends = lines.iter().scan(0, |end, line| {
        *end += line.len();
        Some(*end)
    });
    iter::once(0).chain(ends).collect()
}

/// The two ranges without the letters that both start or end with.
fn trimmed(
    (old, old_range): (&str, Range<usize>),
    (new, new_range): (&str, Range<usize>),
) -> (Range<usize>, Range<usize>) {
    let same = |(old, new): &(char, char)| old == new;
    let length = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
        pairs
            .take_while(same)
            .map(|(letter, _)| letter.len_utf8())
            .sum()
    };
    let (a, b) = (&old[old_range.clone()], &new[new_range.clone()]);
    let start = length(&mut iter::zip(a.chars(), b.chars()));
    let (a, b) = (&a[start..], &b[start..]);
    let end = length(&mut iter::zip(a.chars().rev(), b.chars().rev()));
    (
        old_range.start + start..old_range.end - end,
        new_range.start + start..new_range.end - end,
    )
}

/// What leads from `theirs` to `mine`, in the format of `diff -u`. `None` when they differ in line
/// breaks at most.
pub fn patch(theirs: &str, mine: &str) -> Option<String> {
    // Another line break within a line would end it in the patch.
    let [theirs, mine] = [theirs, mine].map(|text| plain(text).replace('\r', "\n"));
    if theirs == mine {
        return None;
    }
    let diff = TextDiff::configure()
        .timeout(TIMEOUT)
        .diff_lines(&*theirs, &*mine);
    Some(diff.unified_diff().header("theirs", "mine").to_string())
}
