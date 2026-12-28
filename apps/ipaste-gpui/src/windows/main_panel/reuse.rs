//! Windows 托盘只暂留一个空窗口。关闭面板时立即撤下整个视图树，
//! 下次通过同一窗口重新创建面板、输入会话和快照请求。
use std::time::{Duration, Instant};

use gpui::{div, App, Context, Global, IntoElement, Render, Task, Window, WindowHandle};
use ipaste_core::model::PanelLayout;

use super::{MainPanelWindow, PanelBenchmark, PanelStartup};
use crate::services::AppCommands;
use crate::windows::update_dialog::BeforeInstallHook;

const MAX_IDLE: Duration = Duration::from_secs(60);
// Give the in-flight query up to half a 60 Hz frame. Never block the UI thread.
const REVEAL_DELAY: Duration = Duration::from_millis(8);

struct IdlePanel {
    _expiry: Option<Task<()>>,
}

impl Render for IdlePanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct TrayPanelCache {
    idle: Option<WindowHandle<IdlePanel>>,
    hide: fn(&Window) -> bool,
    show: fn(&mut Window, &mut App),
}

impl Global for TrayPanelCache {}

#[cfg(windows)]
pub fn enable_tray_panel_reuse(cx: &mut App) {
    cx.set_global(TrayPanelCache {
        idle: None,
        hide: native::hide,
        show: native::show,
    });
}

fn park(window: &mut Window, cx: &mut App, expire: bool) -> WindowHandle<IdlePanel> {
    let handle = WindowHandle::new(window.window_handle().window_id());
    window.blur();
    window.replace_root(cx, |window, cx: &mut Context<IdlePanel>| {
        let expiry = expire.then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(MAX_IDLE).await;
                // A handle alone is insufficient: the same HWND may already be on
                // its next visit to the cache. Only this empty root can expire.
                let _ = this.update_in(cx, |_, window, cx| {
                    if window
                        .root::<IdlePanel>()
                        .flatten()
                        .is_some_and(|root| root.entity_id() == cx.entity_id())
                    {
                        cx.global_mut::<TrayPanelCache>().idle = None;
                        window.remove_window();
                    }
                });
            })
        });
        IdlePanel { _expiry: expiry }
    });
    // Finish the current input dispatch before clearing the previous scene and
    // the platform IME handler. Hidden windows may not receive a paint event.
    window.defer(cx, |window, cx| {
        if window.root::<IdlePanel>().flatten().is_some() {
            window.draw(cx).clear();
        }
    });
    handle
}

impl MainPanelWindow {
    pub(crate) fn waiting_to_show(&self) -> bool {
        self.pending_reveal.is_some()
    }

    fn wait_for_snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_reveal = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(REVEAL_DELAY).await;
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.reveal_if_pending(window, cx);
            });
        }));
    }

    pub(super) fn reveal_if_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_reveal.take().is_none() {
            return;
        }
        let id = cx.entity_id();
        let production = self.is_production;
        window.defer(cx, move |window, cx| {
            if window
                .root::<Self>()
                .flatten()
                .is_some_and(|panel| panel.entity_id() == id)
            {
                reveal(window, cx, production);
            }
        });
    }

    pub(crate) fn dismiss(&self, window: &mut Window, cx: &mut App) {
        if self.is_production {
            if let Some(cache) = cx.try_global::<TrayPanelCache>() {
                if cache.idle.is_none() && (cache.hide)(window) {
                    let idle = park(window, cx, true);
                    cx.global_mut::<TrayPanelCache>().idle = Some(idle);
                    return;
                }
            }
        }
        window.remove_window();
    }
}

fn reveal(window: &mut Window, cx: &mut App, production: bool) {
    window.draw(cx).clear();
    if production {
        (cx.global::<TrayPanelCache>().show)(window, cx);
    }
}

fn restore(
    idle: WindowHandle<IdlePanel>,
    commands: &AppCommands,
    hook: Option<BeforeInstallHook>,
    layout: Option<PanelLayout>,
    benchmark: Option<PanelBenchmark>,
    cx: &mut App,
) -> Option<WindowHandle<MainPanelWindow>> {
    // A title bar close, shutdown or idle expiry invalidates this typed handle.
    idle.update(cx, |_, window, cx| {
        let startup = PanelStartup::start(commands.for_panel());
        let panel = window.replace_root(cx, |window, cx| {
            MainPanelWindow::from_startup(
                Some(startup),
                benchmark.is_none(),
                hook,
                layout,
                benchmark,
                window,
                cx,
            )
        });
        if panel.read(cx).state.loading {
            panel.update(cx, |panel, cx| panel.wait_for_snapshot(window, cx));
        } else {
            reveal(window, cx, benchmark.is_none());
        }
        WindowHandle::new(window.window_handle().window_id())
    })
    .ok()
}

pub(crate) fn try_restore(
    cx: &mut App,
    commands: &AppCommands,
    hook: Option<BeforeInstallHook>,
    layout: Option<PanelLayout>,
) -> Option<WindowHandle<MainPanelWindow>> {
    let idle = cx.try_global::<TrayPanelCache>()?.idle?;
    cx.global_mut::<TrayPanelCache>().idle = None;
    restore(idle, commands, hook, layout, None, cx)
}

pub(super) fn repeat_offscreen(window: &mut Window, cx: &mut App, remaining: u32) {
    let root = window
        .root::<MainPanelWindow>()
        .flatten()
        .expect("benchmark panel");
    let panel = root.read(cx);
    let layout = panel.layout_override;
    let commands = panel.commands.clone().expect("isolated benchmark");
    let idle = park(window, cx, false);
    // Let GPUI release the old root and its handlers before measuring the next open.
    cx.defer(move |cx| {
        cx.spawn(async move |cx| {
            let _ = cx.update(|cx| {
                let start = Instant::now();
                let benchmark = PanelBenchmark::Offscreen {
                    started: start,
                    context_ready: start,
                    gpui_ready: start,
                    reopened: true,
                    reused: true,
                    reuse_left: remaining - 1,
                };
                if restore(idle, &commands, None, layout, Some(benchmark), cx).is_none() {
                    eprintln!("离屏复用窗口已意外关闭");
                    cx.quit();
                }
            });
        })
        .detach();
    });
}

#[cfg(windows)]
mod native {
    use super::*;
    use raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE,
    };

    fn hwnd(window: &Window) -> Option<HWND> {
        let RawWindowHandle::Win32(handle) =
            raw_window_handle::HasWindowHandle::window_handle(window)
                .ok()?
                .as_raw()
        else {
            return None;
        };
        Some(handle.hwnd.get() as HWND)
    }

    pub(super) fn hide(window: &Window) -> bool {
        let Some(handle) = hwnd(window) else {
            return false;
        };
        // SAFETY: On the owning UI thread, for this live GPUI window only.
        // SW_HIDE hands focus back before a paste is queued.
        unsafe {
            ShowWindow(handle, SW_HIDE);
            IsWindowVisible(handle) == 0
        }
    }

    pub(super) fn show(window: &mut Window, cx: &mut App) {
        let handle = WindowHandle::<MainPanelWindow>::new(window.window_handle().window_id());
        let Some(root) = window.root::<MainPanelWindow>().flatten() else {
            return;
        };
        let id = root.entity_id();
        // WM_SHOWWINDOW synchronously asks GPUI to present the new scene.
        // Do not retain the App or Window borrow across ShowWindow.
        cx.spawn(async move |cx| {
            let Ok(Some(raw)) = handle.update(cx, |_, window, cx| {
                if cx.entity_id() != id {
                    return None;
                }
                let raw = hwnd(window);
                if raw.is_none() {
                    window.remove_window();
                }
                raw
            }) else {
                return;
            };
            // SAFETY: No await or message pump between validating the current
            // root on its owner thread and showing its native window.
            let visible = unsafe {
                ShowWindow(raw, SW_SHOWNOACTIVATE);
                IsWindowVisible(raw) != 0
            };
            let _ = handle.update(cx, |_, window, cx| {
                if cx.entity_id() != id {
                    return;
                }
                if visible {
                    window.activate_window();
                } else {
                    window.remove_window();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{start_preview_context, toggle_main_panel, LaunchOptions};
    use gpui::{Focusable, TestAppContext, VisualTestContext};

    fn setup(cx: &mut TestAppContext) {
        cx.update(|app| {
            crate::bind_keys(app);
            app.set_global(TrayPanelCache {
                idle: None,
                hide: |_| true,
                show: |w, _| w.activate_window(),
            });
        });
    }

    fn toggle(
        cx: &mut TestAppContext,
        commands: &AppCommands,
        current: Option<WindowHandle<MainPanelWindow>>,
    ) -> Option<WindowHandle<MainPanelWindow>> {
        let result = cx.update(|app| {
            toggle_main_panel(app, current, commands, None, &LaunchOptions::default())
        });
        cx.run_until_parked();
        result
    }

    fn wait_for_data(cx: &mut TestAppContext, handle: WindowHandle<MainPanelWindow>) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while cx.update(|app| handle.read(app).unwrap().state.loading) {
            assert!(Instant::now() < deadline);
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[gpui::test]
    fn reuse_drops_old_views_and_reads_fresh_data_after_escape_and_paste(cx: &mut TestAppContext) {
        setup(cx);
        let dir = tempfile::tempdir().unwrap();
        let app = start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        commands.seed_demo_if_empty().recv().unwrap();
        let first = toggle(cx, &commands, None).unwrap();
        wait_for_data(cx, first);
        let (prior, input, id) = first
            .update(cx, |p, _, cx| {
                (
                    cx.entity().downgrade(),
                    p.search_input.downgrade(),
                    p.state.page.clips[0].id.clone(),
                )
            })
            .unwrap();
        let mut win = VisualTestContext::from_window(first.into(), cx);
        win.simulate_input("临时搜索");
        win.simulate_keystrokes("escape");
        assert!(cx.update(|a| first.read(a).unwrap().state.search_text.is_empty()));
        win.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(prior.upgrade().is_none() && input.upgrade().is_none());
        assert!(first.update(cx, |_, _, _| ()).is_err());
        assert!(commands.delete_clip(id.clone()).recv().unwrap());
        let next = toggle(cx, &commands, Some(first)).unwrap();
        assert_eq!(first.window_id(), next.window_id());
        wait_for_data(cx, next);
        next.update(cx, |p, w, cx| {
            assert!(p.search_input.read(cx).focus_handle(cx).is_focused(w));
            assert!(p.search_input.read(cx).text().is_empty());
            assert_eq!(p.state.row_count(), 7);
            assert!(p.state.page.clips.iter().all(|c| c.id != id));
        })
        .unwrap();
        let events = app.subscribe();
        win.simulate_keystrokes("enter");
        cx.run_until_parked();
        commands.settings().recv().unwrap();
        assert_eq!(
            events
                .drain()
                .iter()
                .filter(|e| matches!(e, ipaste_core::events::AppEvent::PasteCompleted { .. }))
                .count(),
            1
        );
        assert!(next.update(cx, |_, _, _| ()).is_err());
        assert_eq!(
            toggle(cx, &commands, None).unwrap().window_id(),
            first.window_id()
        );
        app.shutdown();
    }

    #[gpui::test]
    fn slow_snapshot_reveals_once_and_never_reopens_a_dismissed_panel(cx: &mut TestAppContext) {
        use crate::services::UiTask;
        struct Reveals(usize);
        impl Global for Reveals {}
        setup(cx);
        cx.update(|a| {
            a.set_global(Reveals(0));
            a.global_mut::<TrayPanelCache>().show = |_, cx| cx.global_mut::<Reveals>().0 += 1;
        });
        let dir = tempfile::tempdir().unwrap();
        let app = start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        for cancel in [false, true] {
            let (release, wait) = std::sync::mpsc::channel::<()>();
            let snap = commands.panel_snapshot().recv().unwrap();
            let startup = PanelStartup {
                commands: commands.clone(),
                requested: Instant::now(),
                snapshot: UiTask::spawn_blocking(move || {
                    wait.recv_timeout(Duration::from_secs(5))
                        .map_err(|err| err.to_string())?;
                    Ok(snap)
                }),
            };
            let handle = cx.update(|app| {
                use gpui::AppContext;
                app.open_window(Default::default(), |w, app| {
                    app.new(|cx| {
                        let mut panel = MainPanelWindow::from_startup(
                            Some(startup),
                            true,
                            None,
                            None,
                            None,
                            w,
                            cx,
                        );
                        panel.wait_for_snapshot(w, cx);
                        panel
                    })
                })
                .unwrap()
            });
            cx.run_until_parked();
            assert!(cx.update(|a| handle.read(a).unwrap().waiting_to_show()));
            if cancel {
                assert!(toggle(cx, &commands, Some(handle)).is_none());
            }
            cx.executor()
                .advance_clock(REVEAL_DELAY + Duration::from_millis(1));
            cx.run_until_parked();
            assert_eq!(cx.update(|a| a.global::<Reveals>().0), 1);
            release.send(()).unwrap();
            if !cancel {
                wait_for_data(cx, handle);
                assert!(cx.update(|a| !handle.read(a).unwrap().waiting_to_show()));
                handle.update(cx, |_, w, _| w.remove_window()).unwrap();
            } else {
                assert!(handle.update(cx, |_, _, _| ()).is_err());
            }
            cx.run_until_parked();
            assert_eq!(cx.update(|a| a.global::<Reveals>().0), 1);
        }
        app.shutdown();
    }

    #[gpui::test]
    fn only_the_latest_parked_root_can_expire(cx: &mut TestAppContext) {
        setup(cx);
        let dir = tempfile::tempdir().unwrap();
        let app = start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        let first = toggle(cx, &commands, None).unwrap();
        first.update(cx, |_, w, _| w.activate_window()).unwrap();
        cx.run_until_parked();
        assert!(toggle(cx, &commands, Some(first)).is_none());
        cx.executor()
            .advance_clock(MAX_IDLE - Duration::from_secs(1));
        let next = toggle(cx, &commands, None).unwrap();
        assert_eq!(next.window_id(), first.window_id());
        assert!(toggle(cx, &commands, Some(next)).is_none());
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        let idle = cx.update(|a| a.global::<TrayPanelCache>().idle.unwrap());
        idle.update(cx, |_, w, cx| assert!(w.focused(cx).is_none()))
            .unwrap();
        cx.executor().advance_clock(MAX_IDLE);
        cx.run_until_parked();
        assert!(idle.update(cx, |_, _, _| ()).is_err());
        assert!(cx.update(|a| a.global::<TrayPanelCache>().idle.is_none()));
        assert_ne!(
            toggle(cx, &commands, Some(next)).unwrap().window_id(),
            first.window_id()
        );
        app.shutdown();
    }

    #[gpui::test]
    fn repeated_reuse_does_not_keep_inputs_or_stale_handles(cx: &mut TestAppContext) {
        setup(cx);
        let dir = tempfile::tempdir().unwrap();
        let app = start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        let current = toggle(cx, &commands, None).unwrap();
        for _ in 0..100 {
            let (old, input) = current
                .update(cx, |panel, w, cx| {
                    panel.dismiss(w, cx);
                    (cx.entity().downgrade(), panel.search_input.downgrade())
                })
                .unwrap();
            cx.run_until_parked();
            assert!(old.upgrade().is_none() && input.upgrade().is_none());
            assert_eq!(
                toggle(cx, &commands, None).unwrap().window_id(),
                current.window_id()
            );
        }
        current
            .update(cx, |panel, w, cx| panel.dismiss(w, cx))
            .unwrap();
        let idle = cx.update(|a| a.global::<TrayPanelCache>().idle.unwrap());
        idle.update(cx, |_, w, _| w.remove_window()).unwrap();
        let new = toggle(cx, &commands, Some(current)).unwrap();
        assert_ne!(new.window_id(), current.window_id());
        cx.update(|a| a.global_mut::<TrayPanelCache>().hide = |_| false);
        new.update(cx, |p, w, cx| p.dismiss(w, cx)).unwrap();
        assert!(new.update(cx, |_, _, _| ()).is_err());
        assert!(cx.update(|a| a.global::<TrayPanelCache>().idle.is_none()));
        app.shutdown();
    }
}
