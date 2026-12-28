//! Reading Markdown as the rendered view does. Independent of GPUI.

use std::ops::Range;
use std::panic;

use markdown::mdast::Node;
use markdown::{Constructs, ParseOptions};

/// The tree of `source`. `None` for a text that the view shows as plain text.
pub fn parse(source: &str) -> Option<Node> {
    // The parser panics on some texts (https://github.com/wooorm/markdown-rs/issues/275).
    panic::catch_unwind(|| read(source)).ok()?
}

fn read(source: &str) -> Option<Node> {
    let options = ParseOptions {
        constructs: Constructs {
            math_flow: true,
            math_text: true,
            html_flow: false,
            html_text: false,
            ..Constructs::gfm()
        },
        ..ParseOptions::gfm()
    };
    markdown::to_mdast(source, &options).ok()
}

/// Where `node` is in the source.
pub fn range(node: &Node) -> Option<Range<usize>> {
    let position = node.position()?;
    Some(position.start.offset..position.end.offset)
}
