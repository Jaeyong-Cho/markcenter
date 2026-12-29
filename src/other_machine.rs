//! Vaults on other Machines: adding one, and what the user is told of the connection.

use std::io;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::Button,
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markcenter::heading::Fragment;
use markcenter::language::tr;
use markcenter::ssh_config;
use markcenter::vault::Address;

use crate::navigate::Position;
use crate::problem::problem;
use crate::{Markcenter, media, vault_at};

pub fn add_label() -> &'static str {
    tr("Add a vault over SSH…", "SSH로 Vault 추가…")
}

/// Asks where the Vault is.
struct AddressForm {
    app: WeakEntity<Markcenter>,
    /// Those that the user can choose from.
    hosts: Vec<SharedString>,
    host: Option<SharedString>,
    path: Entity<InputState>,
    problem: Option<String>,
}

impl AddressForm {
    /// Returns whether the Vault was added.
    fn add(&mut self, cx: &mut Context<Self>) -> bool {
        self.problem = None;
        let path = self.path.read(cx).value().trim().to_owned();
        let added = match &self.host {
            None => Err(tr("Choose a host.", "호스트를 고르세요.").to_owned()),
            Some(_) if !(path.starts_with(['/', '~'])) => Err(tr(
                "Type a path that starts with / or ~/.",
                "/ 또는 ~/로 시작하는 경로를 입력하세요.",
            )
            .to_owned()),
            Some(host) => {
                let vault = Address {
                    host: Some(host.to_string()),
                    path: path.into(),
                };
                let added = self.app.update(cx, |app, cx| {
                    let added = app.vault_list.add(&vault)?;
                    app.open_vault(vault_at(added), None, cx);
                    app.reload_vaults(cx);
                    io::Result::Ok(())
                });
                // Fails only once the window is gone.
                added.unwrap_or(Ok(())).map_err(|error| error.to_string())
            }
        };
        self.problem = added.err();
        cx.notify();
        self.problem.is_none()
    }
}

impl Render for AddressForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let name = self.host.clone();
        let choose = tr("Choose a host", "호스트 고르기");
        let (form, hosts) = (cx.entity(), self.hosts.clone());
        let host = Button::new("ssh-host")
            .small()
            .w_full()
            .icon(IconName::Server)
            .dropdown_caret(true)
            .label(name.unwrap_or_else(|| choose.into()))
            .dropdown_menu(move |menu, window, cx| {
                let chosen = form.read(cx).host.clone();
                hosts.iter().fold(menu.scrollable(true), |menu, host| {
                    let name = host.clone();
                    menu.item(
                        PopupMenuItem::new(host.clone())
                            .checked(Some(host) == chosen.as_ref())
                            .on_click(window.listener_for(&form, move |form, _, _, cx| {
                                form.host = Some(name.clone());
                                cx.notify();
                            })),
                    )
                })
            });
        v_flex()
            .gap_2()
            .text_sm()
            .when(!self.hosts.is_empty(), |form| form.child(host))
            .when(self.hosts.is_empty(), |form| {
                form.child(tr(
                    "Your SSH configuration (~/.ssh/config) names no host. Add one there first.",
                    "SSH 설정(~/.ssh/config)에 호스트가 없습니다. 먼저 거기에 추가하세요.",
                ))
            })
            .child(Input::new(&self.path).aria_label(tr("Folder", "폴더")))
            .child(div().text_xs().text_color(muted).child(tr(
                "The app signs in with your SSH key and never asks for a password.",
                "앱은 SSH 키로 로그인하고 비밀번호를 묻지 않습니다.",
            )))
            .children(
                self.problem
                    .clone()
                    .map(|problem| div().text_color(cx.theme().danger).child(problem)),
            )
    }
}

/// Connects at once, not only when it is time to.
pub fn try_again(cx: &Context<Markcenter>) -> Button {
    Button::new("connect-again")
        .small()
        .icon(IconName::RefreshCw)
        .label(tr("Try again", "다시 시도"))
        .on_click(cx.listener(|app, _, _, _| app.outside.check()))
}

impl Markcenter {
    /// Asks for a folder on another Machine, and adds it as a Vault.
    pub fn ask_for_other_machine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let home = self.vault_list.home.as_deref();
        let hosts = home.map(ssh_config::hosts).unwrap_or_default();
        let hosts: Vec<_> = hosts.into_iter().map(SharedString::from).collect();
        let form = AddressForm {
            app: cx.weak_entity(),
            host: hosts.first().filter(|_| hosts.len() == 1).cloned(),
            hosts,
            path: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr("Folder, such as ~/notes", "폴더, 예: ~/notes"))
            }),
            problem: None,
        };
        let form = cx.new(|_| form);
        window.close_all_dialogs(cx);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let form = form.clone();
            dialog
                .confirm()
                .title(tr("Add a vault over SSH", "SSH로 Vault 추가"))
                .child(form.clone())
                .ok_text(tr("Add", "추가"))
                .cancel_text(tr("Cancel", "취소"))
                .on_ok(move |_, _, cx| form.update(cx, AddressForm::add))
        });
    }

    /// Says beside the open Document that it cannot be changed now.
    pub fn read_only_note(&self, cx: &Context<Self>) -> Option<Div> {
        self.open_editor().filter(|_| !self.can_edit(cx))?;
        let note = div()
            .mr_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground);
        Some(note.child(if self.is_being_repaired(cx) {
            tr(
                "Read only while links are repaired",
                "링크를 고치는 동안 읽기 전용",
            )
        } else {
            tr("Read only until connected", "연결될 때까지 읽기 전용")
        }))
    }

    /// Says that what is shown of the open Vault may be old.
    pub fn connection_problem(&self, cx: &Context<Self>) -> Option<Div> {
        let error = self.outside.problem.as_ref()?;
        Some(
            problem(
                tr(
                    "This vault cannot be read from its machine now.",
                    "지금은 이 Vault를 그 컴퓨터에서 읽을 수 없습니다.",
                ),
                tr(
                    "You see the copies on this computer. The app keeps trying to connect. Until \
                     then, you can only edit documents with changes of yours, and a save waits \
                     for the connection.",
                    "이 컴퓨터의 사본을 보고 있습니다. 앱이 계속 다시 연결합니다. 그때까지 내 변경이 \
                     있는 문서만 편집할 수 있고, 저장은 연결된 뒤에 됩니다.",
                )
                .into(),
                error.to_string(),
                cx,
            )
            .child(h_flex().child(try_again(cx))),
        )
    }

    /// Says that the open Vault can be read again, and loads what was missing.
    pub fn connected_again(&mut self, cx: &mut Context<Self>) {
        media::refresh_images(cx);
        let window = self.window;
        cx.defer(move |cx| {
            // Fails only once the window is gone.
            let _ = window.update(cx, |_, window, cx| {
                let message = tr(
                    "The vault is connected again.",
                    "Vault에 다시 연결되었습니다.",
                );
                window.push_notification(Notification::success(message), cx);
            });
        });
    }

    /// Opens the Document at `path`, which the Vault does not list, if the other Machine has it.
    pub fn look_for(
        &mut self,
        path: String,
        heading: Option<Fragment>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(vault) = self.opened_vault().cloned() else {
            return;
        };
        let found = smol::unblock({
            let path = path.clone();
            move || vault.fetch(&path)
        });
        // Another Link or Vault takes its place.
        self.outside.looking = Some(cx.spawn_in(window, async move |app, cx| {
            let found = found.await;
            // Fails only once the window is gone.
            let _ = app.update_in(cx, |app, window, cx| match found {
                Ok(_) => {
                    let position = heading.map_or(Position::Top, Position::Heading);
                    app.visit(path, position, cx);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    app.offer_document(path, window, cx);
                }
                Err(error) => media::not_opened(&error, window, cx),
            });
        }));
    }
}
