//! macOS: match both the system focused application and its AX window.
use super::{Focus, PasteTarget};
use crate::permissions::{NativePermissionPort, PermissionKind, PermissionPort};
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use objc2_foundation::NSString;
use std::ffi::c_void;
use std::ptr;

type Ref = *const c_void;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> Ref;
    fn AXUIElementCopyAttributeValue(element: Ref, name: Ref, value: *mut Ref) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Ref, timeout: f32) -> i32;
    fn AXUIElementGetPid(element: Ref, pid: *mut i32) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: Ref);
    fn CFEqual(a: Ref, b: Ref) -> u8;
}

/// Owns a single Create/Copy reference. The saved window is only compared and released.
pub(super) struct Window(Ref);
// SAFETY: the immutable AX reference travels from the UI to the worker. No mutation or
// Cocoa window objects cross threads. CFEqual borrows it and Drop releases it exactly once.
unsafe impl Send for Window {}
unsafe impl Sync for Window {}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

impl Window {
    fn attribute(&self, name: &str) -> Option<Self> {
        let name = NSString::from_str(name);
        let mut value = ptr::null();
        let status = unsafe {
            AXUIElementSetMessagingTimeout(self.0, 0.04);
            AXUIElementCopyAttributeValue(self.0, (&*name as *const NSString).cast(), &mut value)
        };
        if status == 0 && !value.is_null() {
            Some(Self(value))
        } else {
            None
        }
    }
}

fn focused_window(pid: u32) -> Option<Window> {
    let raw = unsafe { AXUIElementCreateSystemWide() };
    if raw.is_null() {
        return None;
    }
    let app = Window(raw).attribute("AXFocusedApplication")?;
    let mut focused = 0;
    if unsafe { AXUIElementGetPid(app.0, &mut focused) } != 0 || focused as u32 != pid {
        return None;
    }
    app.attribute("AXFocusedWindow")
}

fn front_pid() -> Option<u32> {
    let pid = NSWorkspace::sharedWorkspace()
        .frontmostApplication()?
        .processIdentifier();
    (pid > 0).then_some(pid as u32)
}

pub(super) fn capture() -> Option<PasteTarget> {
    let pid = front_pid()?;
    if pid == std::process::id()
        || !NativePermissionPort
            .status(PermissionKind::Accessibility)
            .is_granted()
    {
        return None;
    }
    Some(PasteTarget {
        pid,
        window: focused_window(pid)?,
    })
}

pub(super) fn focus(target: &PasteTarget) -> Focus {
    match front_pid() {
        None => Focus::Transition,
        Some(pid) if pid == std::process::id() => Focus::Ours,
        Some(pid) if pid == target.pid => match focused_window(pid) {
            None => Focus::Transition,
            Some(w) if unsafe { CFEqual(target.window.0, w.0) } != 0 => Focus::Target,
            _ => Focus::Other,
        },
        _ => Focus::Other,
    }
}

pub(super) fn restore(target: &PasteTarget) {
    if let Some(app) =
        NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid as i32)
    {
        if !app.isTerminated() && focus(target) == Focus::Ours {
            #[allow(deprecated)]
            let _ = app.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }
}
