//! The Token Light colors and the app's icon.

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeConfig, ThemeMode};
use gpui_kit::*;

/// The palette is Token's light one: <https://github.com/ThorstenRhau/token>.
const TOKEN_LIGHT: &str = include_str!("token-light.json");

pub fn init(cx: &mut App) {
    let config: ThemeConfig =
        serde_json::from_str(TOKEN_LIGHT).expect("token-light.json is a theme");
    Theme::global_mut(cx).light_theme = Rc::new(config);
    Theme::change(ThemeMode::Light, None, cx);
}

/// The color of a heading at each level, from 1: Token's `@markup.heading.1` to `.6`, which the
/// syntax theme cannot hold. The Source and the Rendered pane share them.
const HEADINGS: [u32; 6] = [0x863716, 0x6d4717, 0x465509, 0x315270, 0x365a33, 0x61457c];

/// From 1 to 6.
fn heading(level: u8) -> Hsla {
    rgb(HEADINGS[usize::from(level) - 1]).into()
}

/// Of a heading in the Rendered pane, from level 1 to 6.
pub fn heading_style(level: u8) -> StyleRefinement {
    StyleRefinement::default().text_color(heading(level))
}

/// Of inline code in the Rendered pane: Token's green, as `text.literal` has in the syntax theme,
/// which the component library does not apply there.
pub fn inline_code_style() -> StyleRefinement {
    StyleRefinement::default().text_color(rgb(0x365a33))
}

/// Of a span of the Source: the `name` that `highlight::spans` gave it and the `style` of that name
/// in the syntax theme, with what the theme cannot say.
pub fn source_style(name: &str, mut style: HighlightStyle) -> HighlightStyle {
    if let Some(level) = name
        .strip_prefix("title.")
        .and_then(|level| level.parse().ok())
    {
        style.color = Some(heading(level));
    }
    if name == "link_uri" {
        style.underline = Some(UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        });
    }
    style
}

pub fn app_icon(cx: &App) -> impl IntoElement {
    svg()
        .data(include_bytes!("../assets/mark.svg"))
        .flex_shrink_0()
        .size_5()
        .text_color(cx.theme().foreground)
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::{ThemeConfig, try_parse_color};
    use serde_json::Value;

    // Not `super::*`: GPUI's own `test` attribute would come with it.
    use super::{TOKEN_LIGHT, heading_style, inline_code_style, source_style};
    use gpui_kit::{HighlightStyle, Hsla, rgb};

    #[test]
    fn rendered_inline_code_is_tokens_green() {
        assert_eq!(
            inline_code_style().text.color,
            Some(Hsla::from(rgb(0x365a33)))
        );
    }

    #[test]
    fn a_link_url_in_the_source_is_underlined() {
        let style = source_style("link_uri", HighlightStyle::default());
        assert!(style.underline.is_some());
    }

    #[test]
    fn a_rendered_heading_takes_tokens_color_for_its_level() {
        let tokens = [0x863716, 0x6d4717, 0x465509, 0x315270, 0x365a33, 0x61457c];
        for (level, color) in (1..).zip(tokens) {
            assert_eq!(
                heading_style(level).text.color,
                Some(Hsla::from(rgb(color)))
            );
        }
    }

    /// The component library drops a key it does not know, or a color it cannot read, in silence.
    #[test]
    fn every_color_of_the_theme_is_read() {
        let file: Value = serde_json::from_str(TOKEN_LIGHT).unwrap();
        let config: ThemeConfig = serde_json::from_str(TOKEN_LIGHT).unwrap();
        let read = serde_json::to_value(config).unwrap();
        for (key, color) in file["colors"].as_object().unwrap() {
            assert_eq!(&read["colors"][key], color, "{key}");
            assert!(try_parse_color(color.as_str().unwrap()).is_ok(), "{key}");
        }
        let highlight = file["highlight"].as_object().unwrap();
        for (key, value) in highlight.iter().filter(|(key, _)| *key != "syntax") {
            assert!(!read["highlight"][key].is_null(), "{key}");
            assert!(try_parse_color(value.as_str().unwrap()).is_ok(), "{key}");
        }
        for (name, style) in highlight["syntax"].as_object().unwrap() {
            let style_read = &read["highlight"]["syntax"][name];
            for (key, value) in style.as_object().unwrap() {
                assert!(!style_read[key].is_null(), "{name}.{key}");
                // The component library reads "underline" as upright text, with no line.
                assert_ne!(value, "underline", "{name}.{key}");
                if key == "color" {
                    assert!(try_parse_color(value.as_str().unwrap()).is_ok(), "{name}");
                }
            }
        }
    }
}
