//! Progress in the window list of Cinnamon (Linux Mint) and other desktops that read XApp window hints: the
//! `_NET_WM_XAPP_PROGRESS` (0–100) and `_NET_WM_XAPP_PROGRESS_PULSE` properties on the window, set the way libxapp
//! sets them (a property of 0 is removed). Only under X11; elsewhere nothing happens.
//!
//! libX11 is opened at run time (x11-dl), through the display connection GTK already has, so Ferry neither links
//! nor needs it on Wayland. On other systems than Linux this does nothing.

use std::cell::Cell;
#[cfg(target_os = "linux")]
use std::ffi::CStr;
use std::ffi::c_ulong;
#[cfg(target_os = "linux")]
use std::sync::OnceLock;

#[cfg(target_os = "linux")]
use gdk_x11::x11::xlib;
#[cfg(target_os = "linux")]
use gtk::prelude::*;

use crate::dock::DockState;

#[cfg(target_os = "linux")]
const PROGRESS: &CStr = c"_NET_WM_XAPP_PROGRESS";
#[cfg(target_os = "linux")]
const PULSE: &CStr = c"_NET_WM_XAPP_PROGRESS_PULSE";

/// What the window shows: (percent, pulse); (0, false) shows nothing.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn hints(state: DockState) -> (u32, bool) {
    if state.running == 0 {
        return (0, false);
    }
    match state.progress {
        Some(p) => ((p.clamp(0.0, 1.0) * 100.0).round() as u32, false),
        // No running download knows its size: a moving bar instead of a share.
        None => (0, true),
    }
}

/// Sets the hints when they or the window changed (a hidden window is a new X window when it comes back).
#[derive(Default)]
pub struct XAppProgress {
    last: Cell<Option<(c_ulong, u32, bool)>>,
}

#[cfg(not(target_os = "linux"))]
impl XAppProgress {
    pub fn update(&self, _window: Option<&gtk::Window>, _state: DockState) {
        let _ = &self.last;
    }
}

#[cfg(target_os = "linux")]
impl XAppProgress {
    pub fn update(&self, window: Option<&gtk::Window>, state: DockState) {
        let Some(window) = window.filter(|w| w.is_visible()) else {
            self.last.set(None);
            return;
        };
        let Some(surface) = window.surface().and_then(|s| s.downcast::<gdk_x11::X11Surface>().ok()) else { return };
        let Ok(display) = surface.display().downcast::<gdk_x11::X11Display>() else { return };
        let (percent, pulse) = hints(state);
        let xid = surface.xid();
        if self.last.get() == Some((xid, percent, pulse)) {
            return;
        }
        let Some(lib) = xlib() else { return };
        // SAFETY: the Display pointer is GTK's own connection, alive as long as `display`; the window is GTK's
        // mapped surface; each call gets valid NUL-terminated names and a one-item buffer of the 32-bit format.
        unsafe {
            let dpy = display.xdisplay();
            set_cardinal(lib, dpy, xid, PULSE, u32::from(pulse));
            set_cardinal(lib, dpy, xid, PROGRESS, percent);
            (lib.XFlush)(dpy);
        }
        self.last.set(Some((xid, percent, pulse)));
    }
}

#[cfg(target_os = "linux")]
/// libX11, opened once; `None` when it is not installed (then there is no X11 session either).
fn xlib() -> Option<&'static xlib::Xlib> {
    static LIB: OnceLock<Option<xlib::Xlib>> = OnceLock::new();
    LIB.get_or_init(|| xlib::Xlib::open().ok()).as_ref()
}

#[cfg(target_os = "linux")]
/// A CARDINAL property of 32-bit format, or its removal for 0, as libxapp does.
///
/// # Safety
/// `dpy` must be an open display and `window` a window on it.
unsafe fn set_cardinal(lib: &xlib::Xlib, dpy: *mut xlib::Display, window: c_ulong, name: &CStr, value: u32) {
    unsafe {
        let atom = (lib.XInternAtom)(dpy, name.as_ptr(), xlib::False);
        if value > 0 {
            // Format 32 means C longs in Xlib's buffer, whatever their size.
            let data: [c_ulong; 1] = [c_ulong::from(value)];
            (lib.XChangeProperty)(
                dpy,
                window,
                atom,
                xlib::XA_CARDINAL,
                32,
                xlib::PropModeReplace,
                data.as_ptr().cast(),
                1,
            );
        } else {
            (lib.XDeleteProperty)(dpy, window, atom);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_follow_the_dock_state() {
        assert_eq!(hints(DockState { running: 0, progress: None }), (0, false));
        assert_eq!(hints(DockState { running: 2, progress: Some(0.426) }), (43, false));
        assert_eq!(hints(DockState { running: 1, progress: None }), (0, true));
    }
}
