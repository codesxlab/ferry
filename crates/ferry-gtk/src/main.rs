// A window program on Windows: no console window opens next to it.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod add_dialog;
mod application;
mod browser;
mod categories;
mod checksum_dialog;
mod classic;
mod config;
mod details;
mod dock;
mod download_object;
mod format;
mod language;
mod link_grabber;
mod native_host;
mod preferences;
mod queue_dialog;
mod queues;
mod relink;
mod renderer;
mod secrets;
mod segment_bar;
mod sidebar;
mod site_rules;
mod store;
mod table;
mod tray;
mod video_tools;
mod window;
mod xapp;

use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale, textdomain};
use gtk::glib;

fn main() -> glib::ExitCode {
    // A browser starts us as its native messaging host: answer on stdin/stdout, no window.
    let args: Vec<String> = std::env::args().collect();
    if native_host::is_native_host_call(&args) {
        return native_host::run();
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

    let code = application::run();
    if application::restart_requested() {
        application::start_again();
    }
    code
}
