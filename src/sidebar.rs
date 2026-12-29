//! What the left panel holds: the choice of the Vault and the tree of the open one.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    tree::{TreeEntry, tree},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::language::tr;

use crate::open::Listing;
use crate::{Markcenter, files};

/// Width of one level of indent, which is also where its guide line runs.
const INDENT: f32 = 16.;

pub fn content(this: &Markcenter, cx: &Context<Markcenter>) -> Div {
    let listing = match &this.listing {
        _ if this.opened_vault().is_none() => None,
        Listing::Loading => None,
        Listing::Failed(error) => Some(problem(
            tr("The folder cannot be read.", "폴더를 읽을 수 없습니다."),
            error,
            cx,
        )),
        Listing::Listed if this.tree.read(cx).entry(0).is_none() => Some(note(cx).child(tr(
            "There are no documents here.",
            "여기에는 문서가 없습니다.",
        ))),
        Listing::Listed => {
            let open = this.opened_document().map(SharedString::new);
            let app = cx.entity();
            Some(
                div().flex_1().min_h_0().px_1().child(
                    tree(&this.tree, move |ix, entry, _, _, cx| {
                        let path = &entry.item().id;
                        let draft = !entry.is_folder() && app.read(cx).is_marked(path);
                        row(ix, entry, open.as_ref() == Some(path), draft, cx)
                    })
                    .context_menu({
                        let app = cx.entity();
                        move |_, entry, menu, window, _| files::menu(menu, &app, entry, window)
                    }),
                ),
            )
        }
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .pt_1()
        .gap_1()
        .child(
            h_flex()
                .px_1()
                .child(div().flex_1().min_w_0().child(switcher(this, cx)))
                .children(matches!(this.listing, Listing::Listed).then(|| files::buttons(cx))),
        )
        .children(this.list_problem.as_ref().map(|error| {
            let file = this.vault_list.file.display();
            problem(
                tr(
                    format!("The list of vaults cannot be read: {file}"),
                    format!("Vault 목록을 읽을 수 없습니다: {file}"),
                ),
                error,
                cx,
            )
        }))
        .children(listing)
}

fn note(cx: &App) -> Div {
    v_flex()
        .px_3()
        .gap_1()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
}

fn problem(what: impl Into<SharedString>, error: &std::io::Error, cx: &App) -> Div {
    note(cx)
        .child(div().text_color(cx.theme().danger).child(what.into()))
        .child(error.to_string())
}

/// The name of the open Vault, which opens a menu with the others.
fn switcher(this: &Markcenter, cx: &Context<Markcenter>) -> impl IntoElement {
    let name = this.opened_vault().map(vault_name);
    let app = cx.entity();
    Button::new("vault")
        .ghost()
        .small()
        .w_full()
        .child(
            h_flex()
                .w_full()
                .gap_1()
                .child(Icon::new(IconName::BookOpen).size_4())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(name.unwrap_or_else(|| tr("No vault", "Vault 없음").into())),
                )
                .child(Icon::new(IconName::ChevronsUpDown).size_3()),
        )
        .accessibility_label(tr("Switch the vault", "Vault 전환"))
        .dropdown_menu(move |menu, window, cx| vault_menu(menu, &app, window, cx))
}

fn vault_menu(menu: PopupMenu, app: &Entity<Markcenter>, window: &Window, cx: &App) -> PopupMenu {
    let this = app.read(cx);
    let open = this.opened_vault();
    let menu = this.vaults.iter().fold(menu, |menu, folder| {
        let (name, path) = (vault_name(folder), folder.display().to_string());
        let label = format!("{name}, {path}");
        let folder = folder.clone();
        menu.item(
            PopupMenuItem::element({
                move |_, cx| {
                    v_flex().child(name.clone()).child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(path.clone()),
                    )
                }
            })
            .accessibility_label(label)
            .checked(Some(&*folder) == open)
            .on_click(window.listener_for(app, move |this, _, _, cx| {
                if this.opened_vault() != Some(&*folder) {
                    this.open_vault(folder.clone(), None, cx);
                }
            })),
        )
    });
    menu.when(!this.vaults.is_empty(), |menu| menu.separator())
        .item(
            PopupMenuItem::new(tr("Add a vault…", "Vault 추가…"))
                .icon(IconName::FolderPlus)
                .on_click(window.listener_for(app, |this, _, window, cx| {
                    this.add_vault(window, cx);
                })),
        )
        .when_some(open.map(vault_name), |menu, name| {
            menu.item(
                PopupMenuItem::new(tr(
                    format!("Remove “{name}” from the list"),
                    format!("“{name}” 목록에서 빼기"),
                ))
                .icon(IconName::FolderMinus)
                .on_click(window.listener_for(app, |this, _, window, cx| {
                    this.remove_vault(window, cx);
                })),
            )
        })
}

/// What a Vault is called: the name of its folder.
fn vault_name(folder: &Path) -> SharedString {
    // The root of a disk has none.
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    name.to_string_lossy().into_owned().into()
}

/// One line of the tree: guides for each level of depth, a chevron when it is a folder, an icon
/// the name, and a dot when it has a Draft.
fn row(ix: usize, entry: &TreeEntry, open: bool, draft: bool, cx: &App) -> ListItem {
    let theme = cx.theme();
    let guides = (0..entry.depth()).map(|level| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(6. + INDENT * level as f32 + 6.))
            .w_px()
            .bg(theme.sidebar_border)
    });
    let (chevron, icon) = match (entry.is_folder(), entry.is_expanded()) {
        (false, _) => (None, IconName::FileText),
        (true, true) => (Some(IconName::ChevronDown), IconName::FolderOpen),
        (true, false) => (Some(IconName::ChevronRight), IconName::Folder),
    };
    let muted = |icon| Icon::new(icon).text_color(theme.muted_foreground);
    ListItem::new(ix).p_0().rounded_sm().text_sm().child(
        h_flex()
            .rounded_sm()
            .when(open, |row| row.bg(theme.sidebar_accent))
            .relative()
            .h_6()
            .pl(px(6. + INDENT * entry.depth() as f32))
            .pr_2()
            .gap_1()
            .children(guides)
            // Documents keep the chevron's width, so that icons line up with those of folders.
            .child(
                div()
                    .w_3()
                    .children(chevron.map(|icon| muted(icon).size_3())),
            )
            .child(muted(icon).size_4())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry.item().label.clone()),
            )
            .when(draft, |row| {
                let dot = div().size(px(6.)).flex_none().rounded_full();
                row.child(dot.bg(theme.foreground))
            }),
    )
}
