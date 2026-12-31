// Release builds on Windows open no console window behind the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod callout;
mod editor;
mod editor_link;
mod files;
mod find_bar;
mod finder;
mod media;
mod mover;
mod navigate;
mod open;
mod other_machine;
mod outline;
mod outside;
mod panel;
mod problem;
mod sidebar;
mod theme;
mod typing;
mod update_button;
mod view_mode;
mod waiting;

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    text::{MarkdownExtensions, TextView},
    tree::TreeState,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::draft::Drafts;
use markcenter::language::{Language, tr};
use markcenter::layout::{Layout, Mode, WindowSize};
use markcenter::remote::Place;
use markcenter::rename::Journal;
use markcenter::vault::{Address, Vault};
use markcenter::vault_list::VaultList;

use editor::OpenDocument;
use find_bar::FindBar;
use finder::FindBy;
use mover::Finishing;
use navigate::{HeadingLink, Navigation};
use open::{Content, Listing};
use outline::Outline;
use outside::Outside;
use panel::ResizeDrag;
use update_button::Update;
use view_mode::Scrolling;

actions!(
    markcenter,
    [Quit, FindByName, FindByText, Save, ReadOrEdit, ShowBoth]
);

/// The size of the window once it is no longer maximized.
const WINDOW_SIZE: Size<Pixels> = size(px(1400.), px(720.));

struct Markcenter {
    /// Also names what is open.
    layout: Layout,
    vault_list: VaultList,
    /// Where the Vaults are, as last read.
    vaults: Vec<Address>,
    /// The one that `layout` names as open.
    vault: Option<Vault>,
    /// Why the list could not be read again.
    list_problem: Option<io::Error>,
    tree: Entity<TreeState>,
    listing: Listing,
    content: Content,
    scrolling: Scrolling,
    /// Documents that are no longer open, until their changes are safe.
    left: Vec<Entity<OpenDocument>>,
    /// To tell the user what happens in the background.
    window: AnyWindowHandle,
    navigation: Navigation,
    /// Whether the app moves something in the open Vault. Nothing else happens to it meanwhile.
    moving: bool,
    /// The moves from before that are finished in the background, one for each Vault at most.
    finishing: Vec<Finishing>,
    /// The path of a Document that was just created, until it is open.
    new_document: Option<String>,
    find_bar: Option<FindBar>,
    outside: Outside,
    outline: Outline,
    /// Replacing it stops it.
    reading: Task<()>,
    update: Update,
    /// Replacing it checks at once.
    update_check: Task<()>,
}

impl Markcenter {
    fn new(mut layout: Layout, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        cx.on_app_quit(|this, cx| {
            this.save_layout();
            // Here and not in the future, which gets only a fraction of a second.
            this.keep_all(cx);
            std::future::ready(())
        })
        .detach();
        // The user may have edited the list meanwhile.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.reload_vaults(cx);
                this.outside.check();
                this.update_check = update_button::check(cx);
            }
        })
        .detach();
        let tree = cx.new(|cx| TreeState::new(cx));
        cx.observe(&tree, |this, tree, cx| {
            let selected = tree.read(cx).selected_item();
            if let Some(document) = selected.filter(|item| !item.is_folder())
                && this.opened_document() != Some(&document.id)
            {
                this.open_document(document.id.to_string(), cx);
            }
        })
        .detach();
        let opened = layout.opened.take();
        let mut this = Self {
            layout,
            vault_list: vault_list(),
            vaults: Vec::new(),
            vault: None,
            list_problem: None,
            tree,
            listing: Listing::Loading,
            content: Content::Nothing,
            scrolling: Scrolling::default(),
            left: Vec::new(),
            window: window.window_handle(),
            navigation: Navigation::default(),
            moving: false,
            finishing: Vec::new(),
            new_document: None,
            find_bar: None,
            outside: Outside::default(),
            outline: Outline::default(),
            reading: Task::ready(()),
            update: Update::None,
            update_check: update_button::check(cx),
        };
        if let Some(opened) = opened {
            let address = Address {
                host: opened.host,
                path: opened.vault,
            };
            this.open_vault(vault_at(address), opened.document, cx);
        }
        this.reload_vaults(cx);
        this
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

    /// The open Document, or why there is none.
    fn content(&self, cx: &Context<Self>) -> Div {
        let message = match &self.content {
            Content::Document { text, path, .. } => {
                let place = (self.opened_vault().cloned(), path.clone());
                let can_edit = self.can_edit(cx);
                let app = cx.weak_entity();
                let tasks = app.clone();
                return div().flex_1().min_h_0().child(
                    TextView::new(text)
                        .scrollable(true)
                        .heading_style(theme::heading_style)
                        .inline_code_style(theme::inline_code_style())
                        // Keeps text such as `<name>` visible.
                        .markdown_extensions(
                            callout::surfaces(MarkdownExtensions::default().raw_html(false))
                                .plugin(HeadingLink(app.clone())),
                        )
                        .image_source(move |url| media::image(place.0.as_ref(), &place.1, url))
                        .on_link_click(move |url, event, window, cx| {
                            if !event.is_right_click() {
                                // Fails only once the window is gone.
                                let _ = app.update(cx, |app, cx| app.follow_link(url, window, cx));
                            }
                        })
                        .when(can_edit, |view| {
                            view.on_task_toggle(move |task, window, cx| {
                                // Fails only once the window is gone.
                                let _ =
                                    tasks.update(cx, |app, cx| app.check_task(task, window, cx));
                            })
                        })
                        .px_8()
                        .py_4(),
                );
            }
            Content::Nothing => tr("No document is open.", "열린 문서가 없습니다.").into(),
            Content::NoText => tr(
                "This document is too long, or is not UTF-8 text.",
                "이 문서는 너무 길거나 UTF-8 텍스트가 아닙니다.",
            )
            .into(),
            Content::Failed(error) if error.kind() == io::ErrorKind::NotFound => {
                tr("This document was deleted.", "지워진 문서입니다.").into()
            }
            Content::Failed(error) => tr(
                format!("This document cannot be read: {error}"),
                format!("이 문서를 읽을 수 없습니다: {error}"),
            ),
        };
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::FileText).size_8())
            .child(message)
            .when(matches!(self.content, Content::NoText), |message| {
                message.child(
                    Button::new("open-with-default-app")
                        .small()
                        .icon(IconName::ExternalLink)
                        .label(tr("Open in the default app", "기본 앱으로 열기"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some((vault, document)) =
                                this.opened_vault().zip(this.opened_document())
                            {
                                media::open_file(vault.clone(), document.into(), window, cx);
                            }
                        })),
                )
            })
            .when(
                self.vaults.is_empty() && self.list_problem.is_none(),
                |message| {
                    message
                        .child(
                            Button::new("add-vault")
                                .small()
                                .icon(IconName::FolderPlus)
                                .label(tr("Add a vault…", "Vault 추가…"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.add_vault(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("add-vault-ssh")
                                .small()
                                .icon(IconName::Server)
                                .label(other_machine::add_label())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.ask_for_other_machine(window, cx);
                                })),
                        )
                },
            )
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

/// Where the app keeps the Drafts.
fn drafts() -> Drafts {
    let folder = dirs::data_local_dir().unwrap_or_default();
    Drafts::new(folder.join("markcenter").join("drafts"))
}

/// Where the app keeps the moves that are under way.
fn moves() -> Journal {
    let folder = dirs::data_local_dir().unwrap_or_default();
    Journal::new(folder.join("markcenter").join("moves"))
}

/// Where the app keeps the copies of what is on other Machines.
fn copies() -> PathBuf {
    let folder = dirs::data_local_dir().unwrap_or_default();
    folder.join("markcenter").join("copies")
}

fn vault_at(address: Address) -> Vault {
    match address.host {
        None => Vault::local(address.path),
        Some(host) => Vault::remote(Place {
            host,
            path: address.path.to_string_lossy().into_owned(),
            ssh: "ssh".into(),
            timeout: Duration::from_secs(30),
            copies: copies(),
        }),
    }
}

/// Where the user finds the list of Vaults: `markcenter/config.toml` in `~/Library/Application
/// Support` on macOS, `~/.config` on Linux and `%APPDATA%` on Windows.
fn vault_list() -> VaultList {
    VaultList {
        file: dirs::config_dir()
            .unwrap_or_default()
            .join("markcenter")
            .join("config.toml"),
        home: dirs::home_dir(),
    }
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            .child(self.history_buttons(cx))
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
            .children(self.read_only_note(cx))
            .children(self.save_status(cx))
            .children(self.mode_buttons(cx))
            .children(self.update_button(cx))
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
        let shown = self.shown(window, cx);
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
            .children(panel::left(
                self.layout.left,
                sidebar::content(self, cx),
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(toolbar)
                    .children(self.update_problem(cx))
                    .children(self.connection_problem(cx))
                    .children(self.save_problem(cx))
                    .children(self.find_bar(cx))
                    .child(self.compared(cx).unwrap_or(shown)),
            )
            .children(panel::right(self.layout.right, self.outline(cx), cx))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_http_client(Arc::new(media::Curl))
        .run(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            let keys = if cfg!(target_os = "macos") {
                [
                    "cmd-q",
                    "cmd-p",
                    "cmd-shift-f",
                    "cmd-s",
                    "cmd-e",
                    "cmd-shift-e",
                ]
            } else {
                [
                    "ctrl-q",
                    "ctrl-p",
                    "ctrl-shift-f",
                    "ctrl-s",
                    "ctrl-e",
                    "ctrl-shift-e",
                ]
            };
            let [quit, find_by_name, find_by_text, save, read_or_edit, both] = keys;
            cx.bind_keys([
                KeyBinding::new(quit, Quit, None),
                KeyBinding::new(find_by_name, FindByName, None),
                KeyBinding::new(find_by_text, FindByText, None),
                KeyBinding::new(save, Save, None),
                KeyBinding::new(read_or_edit, ReadOrEdit, None),
                KeyBinding::new(both, ShowBoth, None),
            ]);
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
                let app = cx.new(|cx| Markcenter::new(layout, window, cx));
                // Global, so that the keys work wherever the focus is, or with none.
                on_key::<FindByName>(&app, window, cx, |app, window, cx| {
                    finder::open(app, FindBy::Name, window, cx);
                });
                on_key::<FindByText>(&app, window, cx, |app, window, cx| {
                    finder::open(app, FindBy::Text, window, cx);
                });
                on_key::<Save>(&app, window, cx, |app, _, cx| {
                    app.update(cx, |app, cx| app.save(cx));
                });
                on_key::<ReadOrEdit>(&app, window, cx, |app, window, cx| {
                    app.update(cx, |app, cx| {
                        let mode = match app.mode(cx) {
                            Mode::Read => Mode::Edit,
                            Mode::Edit | Mode::Both => Mode::Read,
                        };
                        app.set_mode(mode, window, cx);
                    });
                });
                on_key::<ShowBoth>(&app, window, cx, |app, window, cx| {
                    app.update(cx, |app, cx| {
                        let mode = match app.mode(cx) {
                            Mode::Read | Mode::Edit => Mode::Both,
                            Mode::Both => Mode::Edit,
                        };
                        app.set_mode(mode, window, cx);
                    });
                });
                on_key::<Quit>(&app, window, cx, |app, window, cx| {
                    app.update(cx, |app, cx| app.keep_and_quit(|cx| cx.quit(), window, cx));
                });
                window.on_window_should_close(cx, {
                    let app = app.clone();
                    move |window, cx| {
                        app.update(cx, |app, cx| app.keep_and_quit(|cx| cx.quit(), window, cx));
                        // Quitting closes it.
                        false
                    }
                });
                navigate::bind_keys(&app, cx);
                find_bar::bind_keys(&app, window, cx);
                typing::bind_keys(cx);
                app
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

/// Has `act` answer the action `A`.
fn on_key<A: Action>(
    app: &Entity<Markcenter>,
    window: &Window,
    cx: &mut App,
    act: fn(&Entity<Markcenter>, &mut Window, &mut App),
) {
    let (app, window) = (app.clone(), window.window_handle());
    cx.on_action(move |_: &A, cx| {
        let app = app.clone();
        // Once the window has handled the key.
        cx.defer(move |cx| {
            // Fails only once the window is gone.
            let _ = window.update(cx, |_, window, cx| {
                if !app.read(cx).moving {
                    act(&app, window, cx);
                }
            });
        });
    });
}
