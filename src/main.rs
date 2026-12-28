// Release builds on Windows open no console window behind the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod panel;
mod theme;

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::language::{Language, tr};
use markcenter::layout::{Layout, WindowSize};

use panel::ResizeDrag;

actions!(markcenter, [Quit]);

/// The size of the window once it is no longer maximized.
const WINDOW_SIZE: Size<Pixels> = size(px(1400.), px(720.));

struct Markcenter {
    layout: Layout,
}

impl Markcenter {
    fn new(layout: Layout, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_bounds(window, |this, window, _| {
            this.layout.window = if window.is_fullscreen() {
                WindowSize::Fullscreen
            } else if window.is_maximized() {
                // Asked apart: on macOS `window_bounds` never reports `Maximized`.
                WindowSize::Maximized
            } else {
                let size = window.window_bounds().get_bounds().size;
                WindowSize::Windowed {
                    width: size.width.into(),
                    height: size.height.into(),
                }
            };
        })
        .detach();
        // Not on drop: a drag released outside the window never drops.
        cx.on_app_quit(|this, _| {
            this.save_layout();
            std::future::ready(())
        })
        .detach();
        Self { layout }
    }

    fn switch_language(&mut self, cx: &mut Context<Self>) {
        let language = Language::current().other();
        select_language(language);
        self.layout.language = Some(language);
        cx.notify();
    }

    fn save_layout(&self) {
        let Some(file) = layout_file() else {
            return;
        };
        if let Err(error) = self.layout.save(&file) {
            eprintln!("{}: {error}", file.display());
        }
    }
}

/// Has the app and its UI components speak `language`.
fn select_language(language: Language) {
    language.select();
    gpui_kit::component::set_locale(language.code());
}

/// Where the app keeps its `Layout`. `None` when the OS has no local data directory.
fn layout_file() -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("markcenter")
            .join("layout.toml"),
    )
}

/// The window opens centered, in the state the `Layout` remembers.
fn window_bounds(saved: WindowSize, cx: &App) -> WindowBounds {
    let restored = Bounds::centered(None, WINDOW_SIZE, cx);
    match saved {
        WindowSize::Fullscreen => WindowBounds::Fullscreen(restored),
        WindowSize::Windowed { width, height }
            if [width, height]
                .iter()
                .all(|side| side.is_finite() && *side > 0.) =>
        {
            WindowBounds::centered(None, size(px(width), px(height)), cx)
        }
        _ => WindowBounds::Maximized(restored),
    }
}

impl Render for Markcenter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (left_open, right_open) = (self.layout.left.open, self.layout.right.open);
        // Also the window's title bar. The left panel, when open, holds the traffic lights and the
        // app icon, and the right one the Windows buttons.
        // What can be clicked here occludes the bar: Windows takes a press on the bar itself for
        // the start of a window move, and the click gets lost.
        let toolbar = TitleBar::new()
            .window_controls(!right_open)
            .when(left_open, |bar| bar.pl_2())
            .when(!left_open, |bar| bar.child(theme::app_icon(cx)))
            .child(
                Button::new("left-panel")
                    .occlude()
                    .ghost()
                    .small()
                    .icon(if left_open {
                        IconName::PanelLeftClose
                    } else {
                        IconName::PanelLeftOpen
                    })
                    .tooltip(if left_open {
                        tr("Hide the left panel", "왼쪽 패널 접기")
                    } else {
                        tr("Show the left panel", "왼쪽 패널 펼치기")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.layout.left.open = !this.layout.left.open;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("language")
                    .occlude()
                    .ghost()
                    .small()
                    .icon(IconName::Languages)
                    // In the language a click switches to, for whoever cannot read this one.
                    .tooltip(tr("한국어로 전환", "Switch to English"))
                    .on_click(cx.listener(|this, _, _, cx| this.switch_language(cx))),
            )
            .child(div().flex_1())
            .child(
                div().mr_2().occlude().child(
                    Button::new("right-panel")
                        .ghost()
                        .small()
                        .icon(if right_open {
                            IconName::PanelRightClose
                        } else {
                            IconName::PanelRightOpen
                        })
                        .tooltip(if right_open {
                            tr("Hide the right panel", "오른쪽 패널 접기")
                        } else {
                            tr("Show the right panel", "오른쪽 패널 펼치기")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.layout.right.open = !this.layout.right.open;
                            cx.notify();
                        })),
                ),
            );
        let placeholder = v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::FileText).size_8())
            .child(tr("No document is open.", "열린 문서가 없습니다."));
        h_flex()
            .size_full()
            .items_stretch()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_drag_move(
                cx.listener(|this, e: &DragMoveEvent<ResizeDrag>, window, cx| {
                    let x = e.event.position.x;
                    let (panel, width) = match e.drag(cx) {
                        ResizeDrag::Left => (&mut this.layout.left, x),
                        ResizeDrag::Right => {
                            (&mut this.layout.right, window.viewport_size().width - x)
                        }
                    };
                    panel.width = Some(panel::clamped_width(width).into());
                    cx.notify();
                }),
            )
            .children(panel::left(self.layout.left, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(toolbar)
                    .child(placeholder),
            )
            .children(panel::right(self.layout.right, cx))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            let quit = if cfg!(target_os = "macos") {
                "cmd-q"
            } else {
                "ctrl-q"
            };
            cx.bind_keys([KeyBinding::new(quit, Quit, None)]);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.set_quit_mode(QuitMode::LastWindowClosed);
            let layout = layout_file()
                .map(|file| Layout::load(&file))
                .unwrap_or_default();
            select_language(layout.language.unwrap_or_else(Language::system));
            let options = WindowOptions {
                window_bounds: Some(window_bounds(layout.window, cx)),
                // Ties the window to its desktop entry, and so its icon, on Linux.
                app_id: Some("markcenter".into()),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Markcenter::new(layout, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
