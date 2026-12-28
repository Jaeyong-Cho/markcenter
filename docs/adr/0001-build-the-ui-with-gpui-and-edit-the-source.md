# Build the UI with GPUI and edit the source

The app must run on macOS, Linux and Windows and be written entirely in Rust, with the look of taskfactory, so we build it on GPUI with the same pinned `gpui-kit`. A document is edited as Markdown source, with a rendered view that can stand beside it, and not in the rendered text as in Obsidian's Live Preview. `gpui-kit` has a complete source editor, but for editing rendered text it offers only the geometry of the text (`editor_host`): cursor movement, selection, undo and input methods such as Korean would be ours to write.

## Considered Options

- **Live Preview on `editor_host`**: closest to Obsidian, but a large project of its own. It can be added later, since the files stay plain Markdown.
- **Tauri with a web editor**: mature editors exist, but the UI would be written in TypeScript.

## Consequences

Scrolling to a heading relies on a part of `gpui-kit` hidden from its documentation, so raising its version can break it.
