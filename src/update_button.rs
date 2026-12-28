//! The button that installs a newer release and restarts into it, and what is said when that fails.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::*;
use markcenter::language::tr;
use markcenter::update::{Repository, Version};

use crate::Markcenter;
use crate::problem::problem;

const INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Where the update to a newer release stands.
pub enum Update {
    None,
    /// With why the last install of it failed.
    Available(Version, Option<String>),
    Installing,
    /// With the path to restart from.
    Installed(PathBuf),
}

/// Checks now and then at every interval, until dropped.
pub fn check(cx: &Context<Markcenter>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            let found = cx
                .background_spawn(async { Repository::default().check() })
                .await;
            if this.update(cx, |this, cx| this.checked(found, cx)).is_err() {
                break;
            }
            cx.background_executor().timer(INTERVAL).await;
        }
    })
}

impl Markcenter {
    /// Offers the release that a check found, keeping why it failed to install.
    fn checked(&mut self, found: io::Result<Option<Version>>, cx: &mut Context<Self>) {
        match found {
            Ok(Some(version))
                if matches!(self.update, Update::None)
                    || matches!(self.update, Update::Available(old, _) if old != version) =>
            {
                self.update = Update::Available(version, None);
                cx.notify();
            }
            Ok(_) => {}
            Err(error) => eprintln!("{}: {error}", tr("Update check", "업데이트 확인")),
        }
    }

    fn install_update(&mut self, version: Version, cx: &mut Context<Self>) {
        self.update = Update::Installing;
        cx.notify();
        let work = cx.background_spawn(async move { Repository::default().install(version) });
        cx.spawn(async move |this, cx| {
            let installed = work.await;
            // Fails only once the window is gone.
            let _ = this.update(cx, |this, cx| {
                this.update = match installed {
                    Ok(path) => Update::Installed(path),
                    Err(error) => Update::Available(version, Some(error.to_string())),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub fn update_button(&self, cx: &Context<Self>) -> Option<Div> {
        let button = Button::new("update").primary().small();
        let button = match &self.update {
            Update::None => return None,
            &Update::Available(version, _) => button
                .icon(IconName::Download)
                .label(tr("Update", "업데이트"))
                .tooltip(tr(
                    format!("Install v{version}"),
                    format!("v{version} 설치"),
                ))
                .on_click(cx.listener(move |this, _, _, cx| this.install_update(version, cx))),
            Update::Installing => button
                .label(tr("Installing…", "설치 중…"))
                .loading(true)
                .disabled(true),
            Update::Installed(path) => {
                let path = path.clone();
                button
                    .label(tr("Restart", "다시 시작"))
                    .tooltip(tr("Restart into the new version", "새 버전으로 다시 시작"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let path = path.clone();
                        let restart = move |cx: &mut App| {
                            cx.set_restart_path(path.clone());
                            // Quits as `Quit` does, so what `on_app_quit` saves is saved here too.
                            cx.restart();
                        };
                        this.save_and_quit(restart, window, cx);
                    }))
            }
        };
        Some(div().mr_2().occlude().child(button))
    }

    /// Why the newer release could not be installed.
    pub fn update_problem(&self, cx: &Context<Self>) -> Option<Div> {
        let Update::Available(_, Some(error)) = &self.update else {
            return None;
        };
        Some(problem(
            tr(
                "The update could not be installed.",
                "업데이트를 설치하지 못했습니다.",
            ),
            tr(
                "Check the network connection, then press the update button again.",
                "네트워크 연결을 확인한 뒤 업데이트 버튼을 다시 누르세요.",
            )
            .into(),
            error.clone(),
            cx,
        ))
    }
}
