# Use a fork of gpui-kit to color headings

The Rendered pane colors each heading level as Token does, but the `TextView` of `gpui-kit` 1.1.0 passes only a heading's font size to the renderer beneath it, and the syntax theme has no color for a heading. We patch the crates of `gpui-kit` with a [fork](https://github.com/Jaeyong-Cho/gpui-kit/tree/heading-style) of the 1.1.0 release that adds `TextView::heading_style`, pinned to a revision, and offer the change upstream. The fork also colors a code block without highlighting (no language, or an unknown one) as the theme's `text.literal`, which the app has no way to do: the highlighter of those blocks is private to `gpui-component`.

## Considered Options

- **Replace the text view defaults of `gpui-base`**: needs no fork, but the app would copy the private style that `gpui-component` derives from the theme and set it again after every theme change, and a new release could change that style unnoticed.
- **Wait for a release of `gpui-kit`**: nothing to maintain, but headings stay uncolored for an unknown time.

## Consequences

Raising the version of `gpui-kit` means applying the change to the new release, until upstream has it; then `[patch.crates-io]` goes away. A build fetches from the fork, so the fork has to stay public.
