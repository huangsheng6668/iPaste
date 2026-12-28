//! GPUI 0.2.2 may use the DPI of the monitor on which the HWND was
//! initially created. Fit the *client area* to the frozen physical frame.
#[cfg(test)]
mod desktop_test;

use super::*;
use gpui::{AsyncApp, WindowHandle};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL,
    },
    UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE,
    },
};

fn window_handle(window: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    Some(raw.hwnd.get() as HWND)
}

fn client_area(hwnd: HWND) -> Option<RECT> {
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: Both out parameters are initialized, owned by this call.
    if unsafe { GetClientRect(hwnd, &mut client) == 0 || ClientToScreen(hwnd, &mut origin) == 0 } {
        return None;
    }
    Some(RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x.checked_add(client.right)?,
        bottom: origin.y.checked_add(client.bottom)?,
    })
}

fn matches(frame: OverlayGeometry, rect: RECT) -> bool {
    (rect.left, rect.top) == frame.origin
        && i64::from(rect.right) - i64::from(rect.left) == i64::from(frame.size.0)
        && i64::from(rect.bottom) - i64::from(rect.top) == i64::from(frame.size.1)
}

fn aligned(hwnd: HWND, frame: OverlayGeometry) -> bool {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The handle comes from the current GPUI window. Re-read the
    // monitor rect so an unplugged or rearranged display cannot be selected.
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        !monitor.is_null()
            && GetMonitorInfoW(monitor, &mut info) != 0
            && matches(frame, info.rcMonitor)
            && client_area(hwnd).is_some_and(|client| matches(frame, client))
    }
}

fn placement(frame: OverlayGeometry, outer: RECT, client: RECT) -> Option<[i32; 4]> {
    let x = i64::from(frame.origin.0) + i64::from(outer.left) - i64::from(client.left);
    let y = i64::from(frame.origin.1) + i64::from(outer.top) - i64::from(client.top);
    let width = i64::from(frame.size.0) + i64::from(outer.right)
        - i64::from(outer.left)
        - (i64::from(client.right) - i64::from(client.left));
    let height = i64::from(frame.size.1) + i64::from(outer.bottom)
        - i64::from(outer.top)
        - (i64::from(client.bottom) - i64::from(client.top));
    if width <= 0 || height <= 0 {
        return None;
    }
    Some([
        x.try_into().ok()?,
        y.try_into().ok()?,
        width.try_into().ok()?,
        height.try_into().ok()?,
    ])
}

impl OcrOverlayWindow {
    pub(crate) fn present(
        handle: WindowHandle<Self>,
        frame: OverlayGeometry,
        image: Arc<RenderImage>,
        cx: &mut AsyncApp,
    ) -> bool {
        // WM_DPICHANGED can alter the requested size during the first move.
        // Reacquire a live handle for each pass and never hold an App borrow
        // across SetWindowPos, which synchronously dispatches resize events.
        for _ in 0..2 {
            let Ok(Some(hwnd)) = handle.update(cx, |_, window, _| window_handle(window)) else {
                return false;
            };
            let mut outer = RECT::default();
            let Some(client) = client_area(hwnd) else {
                return false;
            };
            // SAFETY: The HWND belongs to this thread and there is no yield
            // between acquiring the window, reading bounds and positioning.
            if unsafe { GetWindowRect(hwnd, &mut outer) } == 0 {
                return false;
            }
            let Some([x, y, width, height]) = placement(frame, outer, client) else {
                return false;
            };
            if unsafe { SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE) } == 0
            {
                return false;
            }
            if aligned(hwnd, frame) {
                return handle
                    .update(cx, |view, window, cx| {
                        view.native_placed = true;
                        if !view.layout_matches(window) {
                            return false;
                        }
                        view.frame = Some(image);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
            }
        }
        false
    }

    pub(super) fn still_aligned(&self, window: &Window) -> bool {
        !self.native_placed
            || self
                .geometry
                .is_some_and(|frame| window_handle(window).is_some_and(|hwnd| aligned(hwnd, frame)))
    }
}

#[test]
fn secondary_monitor_placement_accounts_for_negative_origin_and_changed_borders() {
    let frame = OverlayGeometry {
        origin: (-2560, -240),
        size: (2560, 1440),
        scale: 1.5,
    };
    let outer = RECT {
        left: 100,
        top: 200,
        right: 1116,
        bottom: 1024,
    };
    let client = RECT {
        left: 108,
        top: 216,
        right: 1108,
        bottom: 1016,
    };
    assert_eq!(
        placement(frame, outer, client),
        Some([-2568, -256, 2576, 1464])
    );
    assert_eq!(
        placement(frame, client, client),
        Some([-2560, -240, 2560, 1440])
    );
    let expected = RECT {
        left: -2560,
        top: -240,
        right: 0,
        bottom: 1200,
    };
    assert!(matches(frame, expected));
    assert!(!matches(
        frame,
        RECT {
            left: -2559,
            ..expected
        }
    ));
}
