//! The notification-area icon on Windows (`Shell_NotifyIcon`): a click shows Ferry; the right-click menu shows Ferry,
//! pauses, resumes or quits. A hidden window of our own receives the icon's messages; GTK's main loop dispatches them
//! as it does every message of the main thread. Same interface as the StatusNotifierItem icon on Linux (`tray.rs`),
//! plus [`Tray::notify`]: GLib has no notifications on Windows, so the icon shows them.

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::rc::Rc;

use gettextrs::gettext;
use gtk::glib;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    GetCursorPos, GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LR_LOADFROMFILE, LoadImageW, MF_SEPARATOR,
    MF_STRING, PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CONTEXTMENU, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};

use crate::win32::wide;

/// The message the icon sends to our window.
const ICON_MESSAGE: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;
/// The icon resource in ferry.exe (build.rs).
const ICON_RESOURCE: usize = 1;

/// Menu entries: command id and the action it runs; 0 is a separator.
const MENU: [(usize, &str); 6] = [(1, "show"), (0, ""), (2, "pause-all"), (3, "resume-all"), (0, ""), (4, "quit-now")];

/// Runs an application action by name.
type Act = Rc<dyn Fn(&str)>;

thread_local! {
    static ACT: RefCell<Option<Act>> = const { RefCell::new(None) };
    /// What a click on the last notification does.
    static CLICK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    /// The icon as last given to the shell, to put it back when Explorer restarts.
    static ICON: Cell<Option<NOTIFYICONDATAW>> = const { Cell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

fn label(action: &str) -> String {
    match action {
        "show" => gettext("Show Ferry"),
        "pause-all" => gettext("Pause All"),
        "resume-all" => gettext("Resume All"),
        _ => gettext("Quit"),
    }
}

/// Runs an action after the current message is handled, outside the shell's call into us.
fn run(action: &'static str) {
    let Some(act) = ACT.with(|a| a.borrow().clone()) else { return };
    glib::idle_add_local_once(move || act(action));
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == ICON_MESSAGE {
        match (lparam & 0xffff) as u32 {
            WM_LBUTTONUP => {
                // SAFETY: our own window; lets the window we show come to the front.
                unsafe { SetForegroundWindow(hwnd) };
                run("show");
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
            NIN_BALLOONUSERCLICK => {
                if let Some(click) = CLICK.take() {
                    // SAFETY: as above.
                    unsafe { SetForegroundWindow(hwnd) };
                    glib::idle_add_local_once(click);
                }
            }
            _ => {}
        }
        return 0;
    }
    let taskbar_created = TASKBAR_CREATED.get();
    if taskbar_created != 0 && msg == taskbar_created {
        // Explorer started again and forgot every icon.
        if let Some(data) = ICON.get() {
            // SAFETY: `data` is a complete icon description.
            unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
        }
        return 0;
    }
    // SAFETY: every other message goes to the default handling.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn show_menu(hwnd: HWND) {
    // SAFETY: the menu is ours and destroyed here; the strings live until the menu is gone.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let labels: Vec<Vec<u16>> = MENU.iter().map(|(_, action)| wide(&label(action))).collect();
        for ((id, _), text) in MENU.iter().zip(&labels) {
            if *id == 0 {
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
            } else {
                AppendMenuW(menu, MF_STRING, *id, text.as_ptr());
            }
        }
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // Without this the menu does not close when clicking elsewhere.
        SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, at.x, at.y, 0, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        if let Some((_, action)) = MENU.iter().find(|(id, _)| *id != 0 && *id == chosen as usize) {
            run(action);
        }
    }
}

/// Ferry's icon at the small size: from the program's resources, or from ferry.ico next to the bin folder.
fn load_icon() -> HICON {
    // SAFETY: plain loads; the icon is destroyed with the tray.
    unsafe {
        let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let module = GetModuleHandleW(null());
        let icon = LoadImageW(module, ICON_RESOURCE as *const u16, IMAGE_ICON, w, h, LR_DEFAULTCOLOR);
        if !icon.is_null() {
            return icon;
        }
        let Some(file) = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.parent()?.join("ferry.ico")))
        else {
            return null_mut();
        };
        LoadImageW(null_mut(), wide(&file.to_string_lossy()).as_ptr(), IMAGE_ICON, w, h, LR_LOADFROMFILE)
    }
}

/// Copies `text` into a fixed, zero-ended UTF-16 field, cut to fit.
fn fill(field: &mut [u16], text: &str) {
    let units: Vec<u16> = text.encode_utf16().take(field.len() - 1).collect();
    field[..units.len()].copy_from_slice(&units);
    field[units.len()..].fill(0);
}

/// The icon: dropping it removes it.
pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    tooltip: RefCell<String>,
}

impl Tray {
    /// Puts the icon up. `act(name)` runs an application action by name ("show" means present the window).
    pub fn start(_app: &gtk::Application, act: impl Fn(&str) + 'static) -> Option<Tray> {
        let class = wide("FerryNotificationIcon");
        // SAFETY: the class name lives until the window exists (Windows copies it); a second registration fails
        // harmlessly when the icon comes back after being turned off.
        let hwnd = unsafe {
            let module = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: module,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            TASKBAR_CREATED.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        let icon = load_icon();
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ICON_MESSAGE,
            hIcon: icon,
            ..Default::default()
        };
        fill(&mut data.szTip, "Ferry");
        // SAFETY: `data` is complete; on failure the window and icon are given back.
        if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
            unsafe {
                DestroyWindow(hwnd);
                if !icon.is_null() {
                    DestroyIcon(icon);
                }
            }
            return None;
        }
        ICON.set(Some(data));
        ACT.with(|a| *a.borrow_mut() = Some(Rc::new(act)));
        Some(Tray { hwnd, icon, tooltip: RefCell::new(String::new()) })
    }

    /// The hover text (running downloads and speed), under the name.
    pub fn set_tooltip(&self, text: &str) {
        if *self.tooltip.borrow() == text {
            return;
        }
        *self.tooltip.borrow_mut() = text.to_string();
        let Some(mut data) = ICON.get() else { return };
        fill(&mut data.szTip, &format!("Ferry\n{text}"));
        data.uFlags = NIF_TIP;
        // SAFETY: `data` names our icon.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        ICON.set(Some(data));
    }

    /// A Windows notification from the icon; `click` runs when it is clicked.
    pub fn notify(&self, title: &str, body: &str, click: Option<Box<dyn Fn()>>) {
        let Some(mut data) = ICON.get() else { return };
        data.uFlags = NIF_INFO;
        fill(&mut data.szInfoTitle, title);
        // An empty text would take the notification away instead of showing it.
        fill(&mut data.szInfo, if body.is_empty() { " " } else { body });
        data.dwInfoFlags = NIIF_USER;
        CLICK.set(click);
        // SAFETY: `data` names our icon; the stored copy keeps no notification.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(data) = ICON.take() {
            // SAFETY: removes our own icon, then the window and the icon image.
            unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
        }
        ACT.with(|a| a.borrow_mut().take());
        CLICK.take();
        // SAFETY: both are ours.
        unsafe {
            DestroyWindow(self.hwnd);
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
        }
    }
}
