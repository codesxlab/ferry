// A window program on Windows: no console window opens next to it.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod add_dialog;
mod application;
mod browser;
mod categories;
mod checksum_dialog;
mod classic;
mod cli;
mod config;
mod dbus_api;
mod details;
mod dock;
mod download_object;
mod format;
mod language;
mod link_grabber;
mod mcp;
mod native_host;
mod preferences;
mod queue_dialog;
mod queues;
mod relink;
mod renderer;
mod safe_folders;
mod secrets;
mod segment_bar;
mod settings_io;
mod sidebar;
mod site_rules;
mod store;
mod table;
#[cfg(not(windows))]
mod tray;
#[cfg(windows)]
#[path = "tray_windows.rs"]
mod tray;
mod video_tools;
#[cfg(windows)]
mod win32;
mod window;
mod xapp;
mod zip_dialog;

use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale, textdomain};
use gtk::glib;

fn main() -> glib::ExitCode {
    // A browser starts us as its native messaging host: answer on stdin/stdout, no window.
    let args: Vec<String> = std::env::args().collect();
    if native_host::is_native_host_call(&args) {
        return native_host::run();
    }
    // The Windows installer and uninstaller (no window, the exit code tells).
    match args.get(1).map(String::as_str) {
        Some("--register-browsers") => return exit_code(browser::install().map(|_| ())),
        Some("--unregister-browsers") => return exit_code(browser::uninstall()),
        _ => {}
    }
    // A restart on Windows: the instance being replaced must be gone before this one can be the only one.
    #[cfg(windows)]
    if let Some(pid) = std::env::var("FERRY_REPLACES").ok().and_then(|p| p.parse().ok()) {
        // SAFETY: still single-threaded here.
        unsafe { std::env::remove_var("FERRY_REPLACES") };
        win32::wait_for_process(pid, 10_000);
    }
    // Windows draws the title bar of a plain window itself (the classic layout); GTK only lets it when asked.
    #[cfg(windows)]
    if std::env::var_os("GTK_CSD").is_none() {
        // SAFETY: still single-threaded here.
        unsafe { std::env::set_var("GTK_CSD", "0") };
    }

    language::apply_saved();
    renderer::choose();
    // SAFETY: called once at start-up, before any other thread exists.
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }
    let _ = bindtextdomain(config::GETTEXT_PACKAGE, config::locale_dir());
    let _ = bind_textdomain_codeset(config::GETTEXT_PACKAGE, "UTF-8");
    let _ = textdomain(config::GETTEXT_PACKAGE);
    glib::set_application_name("Ferry");

    // `ferry list`, `ferry add …`, `ferry mcp`: talk to the running app and end.
    if cli::is_cli_call(&args) {
        return cli::run(&args);
    }

    let code = application::run();
    if application::restart_requested() {
        application::start_again();
    }
    code
}

fn exit_code(result: std::io::Result<()>) -> glib::ExitCode {
    match result {
        Ok(()) => glib::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            glib::ExitCode::FAILURE
        }
    }
}
