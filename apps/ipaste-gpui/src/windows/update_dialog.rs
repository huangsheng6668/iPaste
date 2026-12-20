//! 原生 GPUI 更新对话框窗口壳（驱动真实后台检查、下载、minisign 验签与安装交接）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use gpui::{div, prelude::*, Context, IntoElement, Render, Window};
use ipaste_updater::manifest::AvailableUpdate;

use crate::theme::ThemeMode;
use crate::updater::{
    reduce_update_dialog, UpdateDialogEffect, UpdateDialogEvent, UpdateDialogState,
};
use crate::updater_runtime::{
    check_for_updates, default_update_staging_dir, download_and_verify_update,
    launch_verified_update_installer,
};
use crate::views::update_dialog::{render_update_dialog, UpdateDialogAction};

pub type BeforeInstallHook = Arc<dyn Fn() + Send + Sync>;

pub struct UpdateDialogWindow {
    pub state: UpdateDialogState,
    pub theme_mode: ThemeMode,
    up_to_date_notice: bool,
    pending_update: Option<AvailableUpdate>,
    cancel_flag: Arc<AtomicBool>,
    before_install_hook: Option<BeforeInstallHook>,
}

impl UpdateDialogWindow {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self::new_with_hook(None)
    }

    pub fn new_with_hook(before_install_hook: Option<BeforeInstallHook>) -> Self {
        Self {
            state: UpdateDialogState {
                visible: true,
                ..UpdateDialogState::default()
            },
            theme_mode: ThemeMode::System,
            up_to_date_notice: false,
            pending_update: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            before_install_hook,
        }
    }

    pub fn dispatch(
        &mut self,
        event: UpdateDialogEvent,
        cx: &mut Context<Self>,
    ) -> Vec<UpdateDialogEffect> {
        let effects = reduce_update_dialog(&mut self.state, event);
        cx.notify();
        effects
    }

    fn start_live_check(&mut self, cx: &mut Context<Self>) {
        self.up_to_date_notice = false;
        self.pending_update = None;
        let effects = self.dispatch(UpdateDialogEvent::StartCheck, cx);
        let Some(UpdateDialogEffect::CheckForUpdates { generation }) = effects.first().cloned()
        else {
            return;
        };

        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("ipaste-update-check".to_string())
            .spawn(move || {
                let res = check_for_updates(env!("CARGO_PKG_VERSION"));
                let _ = tx.send(res);
            })
            .ok();

        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            match rx.try_recv() {
                Ok(Ok(Some(avail))) => {
                    let _ = this.update(cx, |win, cx| {
                        if win.state.generation != generation {
                            return;
                        }
                        let version = avail.version.clone();
                        let notes = avail.notes.clone();
                        win.pending_update = Some(avail);
                        win.dispatch(UpdateDialogEvent::UpdateAvailable { version, notes }, cx);
                    });
                    break;
                }
                Ok(Ok(None)) => {
                    let _ = this.update(cx, |win, cx| {
                        if win.state.generation != generation {
                            return;
                        }
                        win.up_to_date_notice = true;
                        win.dispatch(UpdateDialogEvent::Cancel, cx);
                    });
                    break;
                }
                Ok(Err(err)) => {
                    let _ = this.update(cx, |win, cx| {
                        win.dispatch(
                            UpdateDialogEvent::Failed {
                                generation,
                                safe_code: err,
                            },
                            cx,
                        );
                    });
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        })
        .detach();
    }

    fn start_live_install(&mut self, cx: &mut Context<Self>) {
        let Some(update) = self.pending_update.clone() else {
            return;
        };
        let effects = self.dispatch(UpdateDialogEvent::RequestInstall, cx);
        let Some(UpdateDialogEffect::StartDownloadAndInstall {
            generation,
            version,
        }) = effects.first().cloned()
        else {
            return;
        };

        self.cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_flag = Arc::clone(&self.cancel_flag);
        let before_install = self.before_install_hook.clone();

        enum ProgressMsg {
            Progress(u64, Option<u64>),
            Verifying,
            Installing,
            Done,
            Failed(String),
        }

        let (tx, rx) = mpsc::channel::<ProgressMsg>();
        std::thread::Builder::new()
            .name("ipaste-update-install".to_string())
            .spawn(move || {
                let staging = default_update_staging_dir();
                let mut last_sent = 0u64;
                let tx_prog = tx.clone();
                let verified = match download_and_verify_update(
                    &update,
                    &staging,
                    &cancel_flag,
                    move |dl, total| {
                        if dl.saturating_sub(last_sent) >= 64 * 1024 || total == Some(dl) {
                            last_sent = dl;
                            let _ = tx_prog.send(ProgressMsg::Progress(dl, total));
                        }
                    },
                ) {
                    Ok(v) => v,
                    Err(err) => {
                        let _ = tx.send(ProgressMsg::Failed(err));
                        return;
                    }
                };
                let _ = tx.send(ProgressMsg::Verifying);
                let _ = tx.send(ProgressMsg::Installing);

                // 先释放 SQLite 与单实例锁，再拉起已验签安装包
                if let Some(hook) = before_install {
                    hook();
                }
                match launch_verified_update_installer(&verified) {
                    Ok(()) => {
                        let _ = tx.send(ProgressMsg::Done);
                    }
                    Err(err) => {
                        let _ = tx.send(ProgressMsg::Failed(err));
                    }
                }
            })
            .ok();

        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            let mut finished = false;
            let mut should_quit = false;
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    ProgressMsg::Progress(downloaded_bytes, total_bytes) => {
                        let ver = version.clone();
                        let _ = this.update(cx, |win, cx| {
                            win.dispatch(
                                UpdateDialogEvent::DownloadProgress {
                                    generation,
                                    version: ver,
                                    downloaded_bytes,
                                    total_bytes,
                                },
                                cx,
                            );
                        });
                    }
                    ProgressMsg::Verifying => {
                        let ver = version.clone();
                        let _ = this.update(cx, |win, cx| {
                            win.dispatch(
                                UpdateDialogEvent::BeginVerifying {
                                    generation,
                                    version: ver,
                                },
                                cx,
                            );
                        });
                    }
                    ProgressMsg::Installing => {
                        let ver = version.clone();
                        let _ = this.update(cx, |win, cx| {
                            win.dispatch(
                                UpdateDialogEvent::BeginInstalling {
                                    generation,
                                    version: ver,
                                },
                                cx,
                            );
                        });
                    }
                    ProgressMsg::Done => {
                        let ver = version.clone();
                        let _ = this.update(cx, |win, cx| {
                            win.dispatch(
                                UpdateDialogEvent::RestartRequired {
                                    generation,
                                    version: ver,
                                },
                                cx,
                            );
                        });
                        finished = true;
                        should_quit = true;
                    }
                    ProgressMsg::Failed(err) => {
                        let _ = this.update(cx, |win, cx| {
                            win.dispatch(
                                UpdateDialogEvent::Failed {
                                    generation,
                                    safe_code: err,
                                },
                                cx,
                            );
                        });
                        finished = true;
                    }
                }
            }
            if should_quit {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let _ = cx.update(|app| app.quit());
                break;
            }
            if finished {
                break;
            }
        })
        .detach();
    }
}

impl Render for UpdateDialogWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);
        let entity = cx.entity().downgrade();

        div().size_full().child(render_update_dialog(
            &self.state,
            self.up_to_date_notice,
            theme,
            move |action, window, cx| {
                let _ = entity.update(cx, |win, cx| match action {
                    UpdateDialogAction::CheckNow => {
                        win.start_live_check(cx);
                    }
                    UpdateDialogAction::DownloadAndInstall => {
                        win.start_live_install(cx);
                    }
                    UpdateDialogAction::CancelOrClose => {
                        if win.state.install_in_flight {
                            win.cancel_flag.store(true, Ordering::SeqCst);
                            win.dispatch(UpdateDialogEvent::Cancel, cx);
                        } else {
                            window.remove_window();
                        }
                    }
                });
            },
        ))
    }
}
