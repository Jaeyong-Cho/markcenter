//! Which part of the source of a Document stands beside which part of its rendered view.
//! Independent of GPUI.
//!
//! A line of the source is a number with a fraction, which tells how far down in it. The view is a
//! list of rows, one for each block.

/// About how many letters fit in a line of the editor. Long lines wrap there.
const COLUMNS: f64 = 70.;

/// Places in both, measured in lines of the source as the editor would wrap them.
#[derive(Default)]
pub struct Alignment {
    /// Where each line starts, and where the last one ends.
    lines: Vec<f64>,
    /// Where each row starts, the first one at the top.
    rows: Vec<f64>,
}

impl Alignment {
    /// `rows` tells where the block of each row starts in the `source`, past its end for one without.
    pub fn new(source: &str, rows: &[usize]) -> Self {
        let mut lines = vec![0.];
        let mut starts = vec![0];
        let (mut height, mut at) = (0., 0);
        for line in source.split('\n') {
            let width: usize = line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
            height += (width as f64 / COLUMNS).max(1.);
            at += line.len() + 1;
            lines.push(height);
            starts.push(at);
        }
        let line_of = |offset| starts.partition_point(|start| *start <= offset) - 1;
        let mut rows: Vec<f64> = rows.iter().map(|offset| lines[line_of(*offset)]).collect();
        if let Some(first) = rows.first_mut() {
            *first = 0.;
        }
        Self { lines, rows }
    }

    /// The row that shows the `line`, and which part of it from 0 to 1. `None` without rows.
    pub fn row_at(&self, line: f64) -> Option<(usize, f64)> {
        let last = self.lines.len().checked_sub(2)?;
        let whole = (line.max(0.) as usize).min(last);
        let within = (line - whole as f64).clamp(0., 1.);
        let at = self.lines[whole] + within * (self.lines[whole + 1] - self.lines[whole]);
        let row = self.rows.partition_point(|start| *start <= at);
        let row = row.checked_sub(1)?;
        let (start, end) = self.row(row);
        let within = if end > start {
            (at - start) / (end - start)
        } else {
            1.
        };
        Some((row, within))
    }

    /// The line that stands beside the part `within` of the `row`.
    pub fn line_at(&self, row: usize, within: f64) -> f64 {
        let (start, end) = self.row(row);
        let at = start + within * (end - start);
        let line = self.lines.partition_point(|start| *start <= at);
        // Past the last line, or without any.
        let Some(next) = self.lines.get(line) else {
            return self.lines.len().saturating_sub(1) as f64;
        };
        let start = self.lines[line - 1];
        (line - 1) as f64 + (at - start) / (next - start)
    }

    fn row(&self, row: usize) -> (f64, f64) {
        let end = self.lines.last().copied().unwrap_or_default();
        let start = |row| self.rows.get(row).copied().unwrap_or(end);
        (start(row), start(row + 1))
    }
}
