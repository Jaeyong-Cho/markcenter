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
pub fn heading(level: usize) -> Hsla {
    rgb(HEADINGS[level - 1]).into()
}

/// Of a heading in the Rendered pane, from level 1 to 6.
pub fn heading_style(level: u8) -> StyleRefinement {
    StyleRefinement::default().text_color(heading(level.into()))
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
    use super::{TOKEN_LIGHT, heading_style};
    use gpui_kit::{Hsla, rgb};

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
                if key == "color" {
                    assert!(try_parse_color(value.as_str().unwrap()).is_ok(), "{name}");
                }
            }
        }
    }
}
