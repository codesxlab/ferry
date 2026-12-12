//! The application: owns the engine, the download list and the actions the UI triggers.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use ferry_core::engine::{ExistsPolicy, Proxy, ProxyKind};
use ferry_core::{
    Category, Command, DestDirs, DownloadSpec, EngineHandle, ErrorKind, Event, MAIN_QUEUE, QueueId, Settings, Status,
};
use gettextrs::{gettext, ngettext};
use gtk::{gdk, gio, glib};

use crate::browser::in_flatpak;
use crate::classic::dialogs::Confirmation;
use crate::config::{self, APP_ID};
use crate::download_object::{DownloadObject, DownloadState};
use crate::format::fill;
use crate::native_host::Request;
use crate::queues::{self, Queue, WhenDone};
use crate::secrets;
use crate::store::{self, StoredDownload, StoredState};
use crate::window::FerryWindow;
use crate::{add_dialog, preferences, queue_dialog};
use crate::{categories, format};

/// A download to add, from the dialog, the command line or the browser.
#[derive(Default, Clone)]
pub struct NewDownload {
    pub url: String,
    pub filename: Option<String>,
    pub dir: Option<PathBuf>,
    pub connections: Option<usize>,
    pub headers: Vec<(String, String)>,
    /// None: the main queue.
    pub queue: Option<QueueId>,
    /// Added paused instead of waiting to start.
    pub paused: bool,
    /// A video page to fetch with yt-dlp.
    pub video: Option<ferry_core::VideoRequest>,
    /// What the finished file must match.
    pub checksum: Option<ferry_core::Checksum>,
    /// Other links to the same file.
    pub mirrors: Vec<String>,
}

/// Set by "Restart Now" (a new language): `main` starts Ferry again once this run has ended.
static RESTART: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn restart_requested() -> bool {
    RESTART.load(std::sync::atomic::Ordering::SeqCst)
}

/// Starts a new Ferry a moment after this process ends, when the old one has given up its D-Bus name.
pub fn start_again() {
    let Ok(program) = config::launcher() else { return };
    #[cfg(unix)]
    let _ = std::process::Command::new("sh")
        .arg("-c")
        .arg("sleep 1; exec \"$0\"")
        .arg(program)
        .stdin(std::process::Stdio::null())
        .spawn();
    // The new one waits for this process to end, then takes its place as the only instance.
    #[cfg(not(unix))]
    let _ = std::process::Command::new(program)
        .env("FERRY_REPLACES", std::process::id().to_string())
        .stdin(std::process::Stdio::null())
        .spawn();
}

/// What a notification says, for the notification-area icon on Windows; `action` is an application action with its
/// target, run on a click.
// Read on Windows only.
#[cfg_attr(not(windows), allow(dead_code))]
struct Shown<'a> {
    title: &'a str,
    body: &'a str,
    action: Option<(&'static str, Option<glib::Variant>)>,
}

#[derive(Clone)]
pub struct Ferry(Rc<Inner>);

/// See [`Ferry::downgrade`].
pub struct WeakFerry(Weak<Inner>);

impl WeakFerry {
    pub fn upgrade(&self) -> Option<Ferry> {
        self.0.upgrade().map(Ferry)
    }
}

pub struct Inner {
    app: adw::Application,
    settings: gio::Settings,
    model: gio::ListStore,
    engine: RefCell<Option<EngineHandle>>,
    by_id: RefCell<HashMap<u64, DownloadObject>>,
    next_id: Cell<u64>,
    window: RefCell<Option<FerryWindow>>,
    save_pending: Cell<bool>,
    /// From the keyring, loaded at start-up: the manual proxy's password and the site logins (host -> user, password).
    proxy_password: RefCell<Option<String>>,
    site_logins: RefCell<HashMap<String, (String, String)>>,
    /// Passwords of ftp(s) links, by `user@host:port`: kept in the keyring, never in the download list.
    ftp_passwords: RefCell<HashMap<String, String>>,
    /// Downloads restored from the list that wait for their FTP password from the keyring: (id, paused).
    waiting_for_password: RefCell<Vec<(u64, bool)>>,
    /// Failed downloads restored from the list: the engine reports them as paused once, which must not hide the
    /// failure.
    restored_failed: RefCell<std::collections::HashSet<u64>>,
    /// The queues, the main one first, and which of the others run.
    queues: RefCell<Vec<Queue>>,
    queue_running: RefCell<HashMap<QueueId, bool>>,
    /// Whether each scheduled queue's window was open at the last look at the clock.
    queue_open: RefCell<HashMap<QueueId, bool>>,
    /// Keeps the computer awake while downloads run (0: not asked).
    inhibit_cookie: Cell<u32>,
    /// A "shut down in a minute" question is on screen.
    power_pending: Cell<bool>,
    /// The panel icon, when the desktop shows one and the preference is on.
    tray: RefCell<Option<crate::tray::Tray>>,
    /// Keeps the application running while its window is hidden.
    background: RefCell<Option<gio::ApplicationHoldGuard>>,
    /// The "still running in the background" notification was shown this session.
    background_told: Cell<bool>,
    /// Clipboard watching: the text last looked at, and the links offered from it.
    clipboard_seen: RefCell<String>,
    clipboard_links: RefCell<Vec<String>>,
    /// In Flatpak: whether Ferry may start programs on the system (the user allowed it), found out at start-up.
    host_spawn: Cell<bool>,
    dock: crate::dock::Dock,
    xapp: crate::xapp::XAppProgress,
}

pub fn run() -> glib::ExitCode {
    let app =
        adw::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    let ferry = Ferry(Rc::new(Inner {
        settings: gio::Settings::new(APP_ID),
        model: gio::ListStore::new::<DownloadObject>(),
        engine: RefCell::new(None),
        by_id: RefCell::new(HashMap::new()),
        next_id: Cell::new(1),
        window: RefCell::new(None),
        save_pending: Cell::new(false),
        proxy_password: RefCell::new(None),
        site_logins: RefCell::new(HashMap::new()),
        ftp_passwords: RefCell::new(HashMap::new()),
        waiting_for_password: RefCell::new(Vec::new()),
        restored_failed: RefCell::new(std::collections::HashSet::new()),
        queues: RefCell::new(Vec::new()),
        queue_running: RefCell::new(HashMap::new()),
        queue_open: RefCell::new(HashMap::new()),
        inhibit_cookie: Cell::new(0),
        power_pending: Cell::new(false),
        tray: RefCell::new(None),
        background: RefCell::new(None),
        background_told: Cell::new(false),
        clipboard_seen: RefCell::new(String::new()),
        clipboard_links: RefCell::new(Vec::new()),
        host_spawn: Cell::new(false),
        dock: crate::dock::Dock::default(),
        xapp: crate::xapp::XAppProgress::default(),
        app: app.clone(),
    }));
    let f = ferry.clone();
    app.connect_startup(move |_| f.startup());
    let f = ferry.clone();
    app.connect_activate(move |_| f.present());
    let f = ferry.clone();
    app.connect_command_line(move |_, cmd| f.command_line(cmd));
    let f = ferry.clone();
    app.connect_shutdown(move |_| f.shutdown());
    app.run()
}

impl Ferry {
    pub fn app(&self) -> &adw::Application {
        &self.0.app
    }

    pub fn settings(&self) -> &gio::Settings {
        &self.0.settings
    }

    pub fn classic(&self) -> bool {
        self.settings().string("interface-style") == "classic"
    }

    pub fn model(&self) -> &gio::ListStore {
        &self.0.model
    }

    pub fn window(&self) -> Option<FerryWindow> {
        self.0.window.borrow().clone()
    }

    /// A handle that does not keep the app alive.
    pub fn downgrade(&self) -> WeakFerry {
        WeakFerry(self.weak())
    }

    /// Every download in the list.
    pub fn downloads(&self) -> Vec<DownloadObject> {
        self.0.by_id.borrow().values().cloned().collect()
    }

    fn weak(&self) -> Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    fn send(&self, command: Command) {
        if let Some(engine) = self.0.engine.borrow().as_ref() {
            engine.send(command);
        }
    }

    pub fn get(&self, id: u64) -> Option<DownloadObject> {
        self.0.by_id.borrow().get(&id).cloned()
    }

    pub fn has_active_downloads(&self) -> bool {
        self.0.by_id.borrow().values().any(|d| d.state().is_active())
    }

    // ---- life cycle ----

    fn startup(&self) {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(include_str!("style.css"));
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        categories::load(&self.0.settings);
        self.apply_color_scheme();
        self.setup_actions();
        self.start_engine();
        self.load_queues();
        self.restore();
        self.load_secrets();
        self.probe_host_spawn();
        crate::dbus_api::register(self);
        self.update_tray();
        self.watch_clipboard();
        let weak = self.weak();
        glib::timeout_add_seconds_local(1, move || {
            let Some(inner) = weak.upgrade() else { return glib::ControlFlow::Break };
            let f = Ferry(inner);
            if let Some(tray) = f.0.tray.borrow().as_ref() {
                tray.set_tooltip(&f.activity_summary());
            }
            let state = crate::dock::state_of(
                f.0.by_id
                    .borrow()
                    .values()
                    .filter(|d| d.state() == DownloadState::Downloading)
                    .map(|d| (d.downloaded(), d.size()))
                    .collect::<Vec<_>>()
                    .into_iter(),
            );
            f.0.dock.update(f.0.app.upcast_ref(), state);
            let window = f.window().map(|w| w.window().clone().upcast::<gtk::Window>());
            f.0.xapp.update(window.as_ref(), state);
            glib::ControlFlow::Continue
        });
    }

    /// The layout changed: a new window replaces the old one, which closes without asking.
    fn rebuild_window(&self) {
        let Some(old) = self.0.window.borrow_mut().take() else { return };
        let window = FerryWindow::new(self);
        *self.0.window.borrow_mut() = Some(window.clone());
        window.window().present();
        old.window().destroy();
    }

    fn open_uri(&self, uri: &str) {
        let parent = self.window().map(|w| w.window().clone());
        gtk::UriLauncher::new(uri).launch(parent.as_ref(), gio::Cancellable::NONE, |_| {});
    }

    // ---- background and panel icon ----

    /// Puts up or takes down the panel icon, following the preference.
    fn update_tray(&self) {
        let want = self.0.settings.boolean("show-tray-icon");
        if !want {
            self.0.tray.borrow_mut().take();
            return;
        }
        if self.0.tray.borrow().is_some() {
            return;
        }
        let weak = self.weak();
        let tray = crate::tray::Tray::start(self.0.app.upcast_ref(), move |name| {
            let Some(inner) = weak.upgrade() else { return };
            let f = Ferry(inner);
            match name {
                "show" => f.present(),
                // Downloads keep their progress and continue at the next start.
                "quit-now" => f.0.app.quit(),
                action => f.0.app.activate_action(action, None),
            }
        });
        *self.0.tray.borrow_mut() = tray;
    }

    /// "2 downloading, 3 MB/s", or that nothing runs.
    fn activity_summary(&self) -> String {
        let running: Vec<DownloadObject> =
            self.0.by_id.borrow().values().filter(|d| d.state() == DownloadState::Downloading).cloned().collect();
        if running.is_empty() {
            return gettext("Nothing is downloading");
        }
        let speed: u64 = running.iter().map(|d| d.speed()).sum();
        let n = running.len() as u32;
        // Translators: a number of downloads and the total speed, e.g. "2 downloading, 3 MB/s"
        fill(&ngettext("{} downloading, {}", "{} downloading, {}", n), &[&n.to_string(), &format::speed(speed)])
    }

    fn has_scheduled_queues(&self) -> bool {
        self.0.queues.borrow().iter().any(|q| q.schedule.is_some())
    }

    /// The window is closing: keeps Ferry running without it when downloads run, a queue waits for its time or the
    /// panel icon is up (and the preference allows). Returns whether it did.
    pub fn close_to_background(&self) -> bool {
        let busy = self.has_active_downloads() || self.has_scheduled_queues() || self.0.tray.borrow().is_some();
        if !self.0.settings.boolean("run-in-background") || !busy {
            return false;
        }
        if self.0.background.borrow().is_none() {
            *self.0.background.borrow_mut() = Some(self.0.app.hold());
        }
        if in_flatpak() {
            self.request_background_portal();
        }
        if !self.0.background_told.replace(true) {
            let n = gio::Notification::new(&gettext("Ferry Keeps Running"));
            n.set_body(Some(&gettext(
                "Downloads and scheduled queues go on in the background. Open Ferry again to see them.",
            )));
            n.set_default_action("app.show-window");
            self.send_notification(
                Some("background"),
                &n,
                Shown {
                    title: &gettext("Ferry Keeps Running"),
                    body: &gettext(
                        "Downloads and scheduled queues go on in the background. Open Ferry again to see them.",
                    ),
                    action: Some(("show-window", None)),
                },
            );
        }
        true
    }

    /// Asks the sandbox for permission to run without a window (Flatpak). The answer does not change what Ferry does.
    fn request_background_portal(&self) {
        let Some(connection) = self.0.app.dbus_connection() else { return };
        let options = glib::VariantDict::new(None);
        options.insert("reason", gettext("Downloads go on after the window is closed"));
        options.insert("autostart", false);
        connection.call(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Background",
            "RequestBackground",
            Some(&("", options.end()).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            |_| {},
        );
    }

    /// Without its window, Ferry quits once nothing is left to do (no downloads, no schedule, no panel icon).
    fn quit_if_idle_in_background(&self) {
        if self.0.background.borrow().is_none() || self.0.tray.borrow().is_some() {
            return;
        }
        if !self.has_active_downloads() && !self.has_scheduled_queues() {
            self.0.app.quit();
        }
    }

    fn present(&self) {
        // Back on screen: the window keeps the application alive again.
        self.0.background.borrow_mut().take();
        let window = self.0.window.borrow().clone();
        let window = window.unwrap_or_else(|| {
            let w = FerryWindow::new(self);
            *self.0.window.borrow_mut() = Some(w.clone());
            w
        });
        window.window().present();
    }

    fn command_line(&self, cmd: &gio::ApplicationCommandLine) -> glib::ExitCode {
        let mut args = cmd.arguments().into_iter().skip(1).map(|a| a.to_string_lossy().into_owned());
        while let Some(arg) = args.next() {
            if arg == "--request" {
                if let Some(path) = args.next() {
                    self.add_request_file(Path::new(&path));
                }
            } else if let Some(url) = add_dialog::download_url(&arg) {
                self.add(NewDownload { url, ..Default::default() });
            }
        }
        self.present();
        glib::ExitCode::SUCCESS
    }

    fn shutdown(&self) {
        self.0.dock.clear(self.0.app.upcast_ref());
        self.save_now();
        // Running downloads save their resume state before the engine thread ends.
        if let Some(engine) = self.0.engine.borrow_mut().take() {
            engine.shutdown();
        }
    }

    // ---- engine ----

    fn start_engine(&self) {
        let engine = match EngineHandle::start(self.engine_settings()) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("ferry: cannot start the download engine: {e}");
                return;
            }
        };
        let events = engine.events();
        *self.0.engine.borrow_mut() = Some(engine);

        let weak = self.weak();
        glib::spawn_future_local(async move {
            while let Ok(event) = events.recv().await {
                let Some(inner) = weak.upgrade() else { break };
                Ferry(inner).on_event(event);
            }
        });

        let weak = self.weak();
        self.0.settings.connect_changed(None, move |_, key| {
            let Some(inner) = weak.upgrade() else { return };
            let f = Ferry(inner);
            match key {
                "connections"
                | "max-active"
                | "speed-limit"
                | "speed-limit-enabled"
                | "max-retries"
                | "retry-delay"
                | "timeout"
                | "user-agent"
                | "user-agent-custom"
                | "proxy-mode"
                | "proxy-type"
                | "proxy-host"
                | "proxy-port"
                | "proxy-user"
                | "site-rules"
                | "on-exists" => f.update_engine(),
                "category-extensions" => {
                    categories::load(&f.0.settings);
                    if let Some(w) = f.window() {
                        w.refilter();
                    }
                }
                "color-scheme" => f.apply_color_scheme(),
                "prevent-sleep" => f.update_inhibit(),
                "interface-style" => f.rebuild_window(),
                "show-tray-icon" => f.update_tray(),
                _ => {}
            }
        });
    }

    /// After yt-dlp was set up or updated: the engine uses the new copy for the next video.
    pub fn tools_changed(&self) {
        self.update_engine();
    }

    fn update_engine(&self) {
        self.send(Command::UpdateSettings(Box::new(self.engine_settings())));
    }

    /// The engine settings from the preferences.
    pub fn engine_settings(&self) -> Settings {
        let s = &self.0.settings;
        let timeout = std::time::Duration::from_secs(s.int("timeout").clamp(5, 300) as u64);
        Settings {
            connections: s.int("connections").clamp(1, 32) as usize,
            max_active: s.int("max-active").clamp(1, 10) as usize,
            global_rate: self.speed_limit(),
            max_retries: s.int("max-retries").clamp(1, 50) as u32,
            retry_base: std::time::Duration::from_secs(s.int("retry-delay").clamp(1, 60) as u64),
            read_timeout: timeout,
            connect_timeout: timeout.min(std::time::Duration::from_secs(20)),
            user_agent: self.user_agent(),
            proxy: self.proxy(),
            on_exists: match s.string("on-exists").as_str() {
                "overwrite" => ExistsPolicy::Overwrite,
                "skip" => ExistsPolicy::Skip,
                _ => ExistsPolicy::Rename,
            },
            ytdlp: ferry_core::tools::find_ytdlp(&data_dir()),
            ffmpeg: ferry_core::tools::find_ffmpeg(&data_dir()),
            deno: ferry_core::tools::find_deno(&data_dir()),
            site_rules: {
                let network = self.network_proxy();
                crate::site_rules::load(s).iter().filter_map(|r| r.to_core(network.as_ref())).collect()
            },
            ..Settings::default()
        }
    }

    fn user_agent(&self) -> String {
        let s = &self.0.settings;
        match s.string("user-agent").as_str() {
            "firefox" => config::FIREFOX_USER_AGENT.to_string(),
            "chrome" => config::CHROME_USER_AGENT.to_string(),
            "custom" if !s.string("user-agent-custom").trim().is_empty() => {
                s.string("user-agent-custom").trim().to_string()
            }
            _ => Settings::default().user_agent,
        }
    }

    fn proxy(&self) -> Proxy {
        match self.0.settings.string("proxy-mode").as_str() {
            "none" => Proxy::None,
            "manual" => self.network_proxy().unwrap_or(Proxy::System),
            _ => Proxy::System,
        }
    }

    /// The proxy server filled in in the network settings, whether or not the general setting uses it (site rules
    /// can ask for it).
    fn network_proxy(&self) -> Option<Proxy> {
        let s = &self.0.settings;
        let host = s.string("proxy-host").trim().to_string();
        if host.is_empty() {
            return None;
        }
        let user = s.string("proxy-user").to_string();
        Some(Proxy::Manual {
            kind: if s.string("proxy-type") == "socks5" { ProxyKind::Socks5 } else { ProxyKind::Http },
            host,
            port: s.int("proxy-port").clamp(1, 65535) as u16,
            password: (!user.is_empty()).then(|| self.0.proxy_password.borrow().clone()).flatten(),
            username: (!user.is_empty()).then_some(user),
        })
    }

    /// Key of the proxy password in the keyring.
    pub fn proxy_secret_key(&self) -> String {
        let s = &self.0.settings;
        format!("{}@{}:{}", s.string("proxy-user"), s.string("proxy-host").trim(), s.int("proxy-port"))
    }

    pub fn set_proxy_password(&self, password: Option<String>) {
        *self.0.proxy_password.borrow_mut() = password;
        self.update_engine();
    }

    pub fn set_site_login(&self, host: &str, login: Option<(String, String)>) {
        let mut logins = self.0.site_logins.borrow_mut();
        match login {
            Some(l) => logins.insert(host.to_string(), l),
            None => logins.remove(host),
        };
    }

    /// Passwords come from the keyring after start-up; the engine gets the proxy password as soon as it is there.
    fn load_secrets(&self) {
        let weak = self.weak();
        let proxy_key = (!self.0.settings.string("proxy-user").is_empty()).then(|| self.proxy_secret_key());
        let sites = self.0.settings.value("site-logins").get::<Vec<(String, String)>>().unwrap_or_default();
        let waiting = std::mem::take(&mut *self.0.waiting_for_password.borrow_mut());
        let ftp_keys: std::collections::BTreeSet<String> = waiting
            .iter()
            .filter_map(|(id, _)| self.get(*id))
            .flat_map(|d| std::iter::once(d.url()).chain(d.mirror_list()).collect::<Vec<_>>())
            .filter_map(|l| ferry_core::ftp_login_key(&l))
            .collect();
        glib::spawn_future_local(async move {
            // FTP downloads restored from the list wait for their passwords. Without one the server refuses the login,
            // and the download says so.
            for key in ftp_keys {
                if let Some(password) = secrets::load(secrets::FTP, &key).await
                    && let Some(inner) = weak.upgrade()
                {
                    inner.ftp_passwords.borrow_mut().insert(key, password);
                }
            }
            if let Some(inner) = weak.upgrade() {
                let ferry = Ferry(inner);
                for (id, paused) in waiting {
                    if let Some(d) = ferry.get(id) {
                        ferry.send(Command::Add { id, spec: ferry.spec_for(&d, true), paused });
                    }
                }
            }
            if let Some(key) = proxy_key {
                let password = secrets::load(secrets::PROXY, &key).await;
                if let Some(inner) = weak.upgrade() {
                    Ferry(inner).set_proxy_password(password);
                }
            }
            for (host, user) in sites {
                if let Some(password) = secrets::load(secrets::SITE, &format!("{user}@{host}")).await
                    && let Some(inner) = weak.upgrade()
                {
                    Ferry(inner).set_site_login(&host, Some((user, password)));
                }
            }
        });
    }

    /// Basic login for a saved site; only over HTTPS, so the password never travels in clear text. The host comes
    /// from the engine's own URL parser, so a crafted link cannot make the two disagree about the server.
    fn site_header(&self, url: &str) -> Option<(String, String)> {
        let link = ferry_core::parse_link(url)?;
        if !link.https {
            return None;
        }
        let logins = self.0.site_logins.borrow();
        let (user, password) = logins.get(&link.host)?;
        let token = glib::base64_encode(format!("{user}:{password}").as_bytes());
        Some(("Authorization".into(), format!("Basic {token}")))
    }

    fn speed_limit(&self) -> u64 {
        let s = &self.0.settings;
        if s.boolean("speed-limit-enabled") { s.int("speed-limit").max(1) as u64 * 1024 } else { 0 }
    }

    fn apply_color_scheme(&self) {
        let scheme = match self.0.settings.string("color-scheme").as_str() {
            "light" => adw::ColorScheme::ForceLight,
            "dark" => adw::ColorScheme::ForceDark,
            _ => adw::ColorScheme::Default,
        };
        adw::StyleManager::default().set_color_scheme(scheme);
    }

    /// Default folder (setting, else the XDG download folder), plus per-type folders when sorting is on.
    pub fn dest_dirs(&self) -> DestDirs {
        let custom = self.0.settings.string("download-dir");
        let default = if custom.is_empty() {
            glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"))
        } else {
            PathBuf::from(custom.as_str())
        };
        let mut dirs = DestDirs::new(default);
        dirs.rules = categories::rules();
        if self.0.settings.boolean("sort-by-type") {
            for category in Category::ALL {
                if let Some(path) = categories::folder(&self.0.settings, category) {
                    dirs.by_category.insert(category, path);
                }
            }
        }
        dirs
    }

    /// Adds a download to the list and the engine; returns its id (None: not a link).
    pub fn add(&self, mut new: NewDownload) -> Option<u64> {
        // Everything below (the list entry, the login, the engine) uses the link as the engine parses it.
        let link = ferry_core::parse_link(&new.url)?;
        new.url = link.url;
        // An FTP password goes to the keyring: the list shows and keeps the link without it.
        let shown_url = self.keep_ftp_password(&new.url);
        let id = self.0.next_id.get();
        self.0.next_id.set(id + 1);
        let name = new
            .filename
            .clone()
            .or_else(|| glib::Uri::parse(&new.url, glib::UriFlags::NONE).ok().and_then(|u| url_name(&u.path())))
            .unwrap_or_else(|| shown_url.clone());
        // A video's file name comes from yt-dlp; until then the list names the site.
        let name = match &new.video {
            Some(_) if new.filename.is_none() => {
                // Translators: a video being looked up, the placeholder is a site, e.g. "Video from youtube.com"
                fill(&gettext("Video from {}"), &[&link.host])
            }
            _ => name,
        };
        let object = DownloadObject::new(id, &shown_url, &name);
        if let Some(v) = &new.video {
            object.set_video(serde_json::to_string(v).unwrap_or_default());
        }
        self.0.model.insert(0, &object);
        self.0.by_id.borrow_mut().insert(id, object.clone());
        let mut headers = new.headers;
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            && let Some(login) = self.site_header(&new.url)
        {
            headers.push(login);
        }
        let dirs = match new.dir {
            Some(dir) => DestDirs { rules: categories::rules(), ..DestDirs::new(dir) },
            None => self.dest_dirs(),
        };
        if let Some(n) = new.connections {
            object.set_wanted_connections(n as u32);
        }
        let queue = new.queue.filter(|q| self.0.queues.borrow().iter().any(|x| x.id == *q)).unwrap_or(MAIN_QUEUE);
        object.set_queue(queue);
        // Videos come through yt-dlp and are never checked: no checksum for them.
        let checksum = new.checksum.filter(|_| new.video.is_none());
        if let Some(c) = &checksum {
            object.set_checksum(c.to_string());
        }
        // Nor mirrors: a video page is not a file.
        let mirrors = if new.video.is_none() { new.mirrors } else { Vec::new() };
        object.set_mirrors(mirrors.iter().map(|m| self.keep_ftp_password(m)).collect::<Vec<_>>().join("\n"));
        let spec = DownloadSpec {
            url: new.url,
            filename: new.filename,
            dirs,
            connections: new.connections,
            rate: self.0.settings.int("speed-limit-per-download").max(0) as u64 * 1024,
            headers,
            queue,
            video: new.video,
            checksum,
            mirrors,
            ..Default::default()
        };
        self.send(Command::Add { id, spec, paused: new.paused });
        self.schedule_save();
        Some(id)
    }

    /// A request file written by the native messaging host (the browser extension). Only our own files are read.
    fn add_request_file(&self, path: &Path) {
        let dir = Request::dir();
        let ours = path.parent() == Some(dir.as_path())
            && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(Request::PREFIX));
        if !ours {
            return;
        }
        let request = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Request>(&b).ok());
        let _ = std::fs::remove_file(path);
        let Some(request) = request else { return };
        let Some(url) = add_dialog::download_url(&request.url) else { return };
        let headers = request.headers();
        let video = request.video.then(ferry_core::VideoRequest::default);
        let new = NewDownload { url, filename: request.filename, headers, video, ..Default::default() };
        // A video always asks first: the quality, playlist and subtitles are the user's choice.
        if new.video.is_some() || self.0.settings.boolean("browser-confirm") {
            self.present();
            add_dialog::show_new(self, new);
            return;
        }
        let added = self.add(new);
        // Show the window: when D-Bus activation started us for this request there is none yet, and without one the
        // application would exit on its own after a few seconds.
        self.present();
        if let Some(w) = self.window() {
            w.toast(&gettext("Download added from the browser"));
            if let Some(id) = added {
                w.show_new_download(id);
            }
        }
    }

    fn restore(&self) {
        let saved = store::load();
        let mut max_id = 0;
        for s in &saved {
            max_id = max_id.max(s.id);
            // A preview link left by an earlier run (it may keep deleted data alive).
            if let Some(path) = &s.path {
                drop_preview(path);
            }
            let object = s.to_object();
            self.0.model.append(&object);
            self.0.by_id.borrow_mut().insert(s.id, object.clone());
            if matches!(s.state, StoredState::Completed | StoredState::Cancelled) {
                continue;
            }
            if s.state == StoredState::Failed {
                self.0.restored_failed.borrow_mut().insert(s.id);
            }
            let paused = s.state != StoredState::Queued;
            // Its FTP password comes from the keyring first ([`Self::load_secrets`]).
            if std::iter::once(object.url())
                .chain(object.mirror_list())
                .any(|l| ferry_core::ftp_login_key(&l).is_some())
            {
                self.0.waiting_for_password.borrow_mut().push((s.id, paused));
                continue;
            }
            let spec = self.spec_for(&object, true);
            self.send(Command::Add { id: s.id, spec, paused });
        }
        self.0.next_id.set(max_id + 1);
    }

    /// What the engine needs to (re)start a download from the list. Browser cookies are not kept across restarts.
    fn spec_for(&self, d: &DownloadObject, resume: bool) -> DownloadSpec {
        let path = d.path();
        DownloadSpec {
            url: self.give_ftp_password(&d.url()),
            dirs: self.dest_dirs(),
            connections: (d.wanted_connections() > 0).then(|| d.wanted_connections() as usize),
            resume_path: (resume && !path.is_empty()).then(|| PathBuf::from(path)),
            headers: self.site_header(&d.url()).into_iter().collect(),
            queue: d.queue(),
            video: serde_json::from_str(&d.video()).ok(),
            sequential: d.sequential(),
            checksum: ferry_core::Checksum::parse(&d.checksum()),
            mirrors: d.mirror_list().iter().map(|m| self.give_ftp_password(m)).collect(),
            ..Default::default()
        }
    }

    /// Takes the password out of an ftp(s) link into the keyring (and this session's memory) and returns the link
    /// without it; any other link comes back as it is.
    fn keep_ftp_password(&self, link: &str) -> String {
        let Some((bare, password, key)) = ferry_core::take_ftp_password(link) else { return link.to_string() };
        self.0.ftp_passwords.borrow_mut().insert(key.clone(), password.clone());
        glib::spawn_future_local(async move {
            // Translators: the placeholder is a user name and server; shown in keyring tools
            let label = fill(&gettext("Ferry FTP login for {}"), &[&key]);
            if let Err(e) = secrets::store(secrets::FTP, &key, &label, &password).await {
                eprintln!("ferry: cannot keep the FTP password in the keyring: {e}");
            }
        });
        bare
    }

    /// The link with its FTP password back in, when it names a user and the password is known.
    fn give_ftp_password(&self, link: &str) -> String {
        let password = ferry_core::ftp_login_key(link).and_then(|key| self.0.ftp_passwords.borrow().get(&key).cloned());
        password.and_then(|p| ferry_core::with_ftp_password(link, &p)).unwrap_or_else(|| link.to_string())
    }

    fn on_event(&self, event: Event) {
        match event {
            Event::Resolved { id, path, size, resumable, host } => {
                if let Some(d) = self.get(id) {
                    d.set_name(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                    d.set_path(path.to_string_lossy().into_owned());
                    d.set_size(size.unwrap_or(0));
                    d.set_resumable(resumable);
                    d.set_host(host);
                    // The real name decides the file type in the sidebar.
                    if let Some(w) = self.window() {
                        w.refilter();
                    }
                    self.schedule_save();
                }
            }
            Event::Progress { id, downloaded, size, speed, connections, segments } => {
                if let Some(d) = self.get(id) {
                    d.set_downloaded(downloaded);
                    if let Some(size) = size {
                        d.set_size(size);
                    }
                    d.set_speed(speed);
                    d.set_connections(connections as u32);
                    d.set_segments(segments);
                }
            }
            Event::Status { id, status } => self.on_status(id, status),
            Event::Mirrors { id, hosts, used, dropped } => {
                if let Some(d) = self.get(id) {
                    d.set_sources(hosts);
                    d.set_mirror_status(crate::details::mirror_status(used, &dropped));
                }
            }
            Event::QueueDone { queue } => self.queue_done(queue),
        }
    }

    fn on_status(&self, id: u64, status: Status) {
        let Some(d) = self.get(id) else { return };
        if status == Status::Paused && self.0.restored_failed.borrow_mut().remove(&id) {
            return;
        }
        let state = match status {
            Status::Queued => DownloadState::Queued,
            Status::Downloading | Status::Verifying => DownloadState::Downloading,
            Status::Paused => DownloadState::Paused,
            Status::Completed { path, size, verified, cut_short } => {
                drop_preview(&d.path());
                d.set_path(path.to_string_lossy().into_owned());
                d.set_name(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                d.set_size(size);
                d.set_downloaded(size);
                d.set_finished(glib::DateTime::now_utc().map(|t| t.to_unix()).unwrap_or_default());
                d.set_segments(Vec::new());
                self.run_finish_command(&d, &path);
                // Only what the engine actually checked counts, and that is the checksum to show.
                if let Some(c) = &verified {
                    d.set_checksum(c.to_string());
                }
                d.set_verified(verified.is_some());
                self.notify_finished(&d, cut_short);
                DownloadState::Completed
            }
            Status::Failed { kind, code, message } => {
                // The engine no longer uses that mirror; nor do later runs.
                if kind == ErrorKind::MirrorMismatch {
                    let left: Vec<String> = d.mirror_list().into_iter().filter(|m| *m != message).collect();
                    d.set_mirrors(left.join("\n"));
                    self.schedule_save();
                }
                d.set_error(error_text(kind, code, &message));
                self.notify_failed(&d, kind == ErrorKind::LinkExpired && code != Some(410));
                DownloadState::Failed
            }
            // The file was already there: show it as finished, without a notification.
            Status::Skipped { path } => {
                d.set_path(path.to_string_lossy().into_owned());
                d.set_name(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                DownloadState::Completed
            }
            // The entry stays in the list (it can be restarted); its partial data is gone.
            Status::Cancelled => {
                drop_preview(&d.path());
                d.set_downloaded(0);
                d.set_segments(Vec::new());
                DownloadState::Cancelled
            }
        };
        if state != DownloadState::Failed {
            d.set_error("");
        }
        d.set_speed(0);
        d.set_state(state);
        if let Some(w) = self.window() {
            w.refilter();
        }
        self.schedule_save();
        self.update_inhibit();
        self.quit_if_idle_in_background();
    }

    /// Keeps the computer from going to sleep on its own while downloads run (when the preference says so).
    fn update_inhibit(&self) {
        let want = self.0.settings.boolean("prevent-sleep") && self.has_active_downloads();
        let cookie = self.0.inhibit_cookie.get();
        if want && cookie == 0 {
            let window = self.window().map(|w| w.window().clone());
            let cookie = self.0.app.inhibit(
                window.as_ref(),
                gtk::ApplicationInhibitFlags::SUSPEND,
                Some(&gettext("Downloads are running")),
            );
            self.0.inhibit_cookie.set(cookie);
        } else if !want && cookie != 0 {
            self.0.app.uninhibit(cookie);
            self.0.inhibit_cookie.set(0);
        }
    }

    // ---- queues ----

    fn load_queues(&self) {
        *self.0.queues.borrow_mut() = queues::load(&self.0.settings);
        self.send(Command::SetQueues(self.0.queues.borrow().iter().map(Queue::config).collect()));
        self.tick_schedules();
        let weak = self.weak();
        glib::timeout_add_seconds_local(20, move || {
            let Some(inner) = weak.upgrade() else { return glib::ControlFlow::Break };
            Ferry(inner).tick_schedules();
            glib::ControlFlow::Continue
        });
    }

    pub fn queues(&self) -> Vec<Queue> {
        self.0.queues.borrow().clone()
    }

    pub fn queue_running(&self, id: QueueId) -> bool {
        id == MAIN_QUEUE || self.0.queue_running.borrow().get(&id).copied().unwrap_or(false)
    }

    pub fn set_queue_running(&self, id: QueueId, running: bool) {
        if id == MAIN_QUEUE || self.queue_running(id) == running {
            return;
        }
        self.0.queue_running.borrow_mut().insert(id, running);
        self.send(Command::SetQueueRunning { queue: id, running });
        if let Some(w) = self.window() {
            w.queues_changed();
        }
    }

    /// A new queue, saved at once, named "Queue 2" and so on.
    pub fn new_queue(&self) -> Queue {
        let queue = {
            let queues = self.0.queues.borrow();
            let id = queues.iter().map(|q| q.id).max().unwrap_or(MAIN_QUEUE) + 1;
            // Translators: the name of a new queue, the placeholder is a number
            let name = fill(&gettext("Queue {}"), &[&(queues.len() + 1).to_string()]);
            Queue { id, name, ..Queue::main() }
        };
        self.0.queues.borrow_mut().push(queue.clone());
        self.commit_queues();
        queue
    }

    pub fn update_queue(&self, queue: Queue) {
        let changed_schedule = {
            let mut queues = self.0.queues.borrow_mut();
            let Some(slot) = queues.iter_mut().find(|q| q.id == queue.id) else { return };
            let changed = slot.schedule != queue.schedule;
            *slot = queue.clone();
            changed
        };
        if changed_schedule {
            // Looked at again as if new: a window that is open now starts the queue.
            self.0.queue_open.borrow_mut().remove(&queue.id);
        }
        self.commit_queues();
        self.tick_schedules();
    }

    /// Deletes a queue; its downloads move to the main queue.
    pub fn remove_queue(&self, id: QueueId) {
        if id == MAIN_QUEUE {
            return;
        }
        self.0.queues.borrow_mut().retain(|q| q.id != id);
        self.0.queue_running.borrow_mut().remove(&id);
        self.0.queue_open.borrow_mut().remove(&id);
        for d in self.0.by_id.borrow().values().filter(|d| d.queue() == id) {
            d.set_queue(MAIN_QUEUE);
        }
        self.commit_queues();
        self.schedule_save();
    }

    /// Puts `queues` in place of all queues (settings import). The main queue is always there; downloads of queues
    /// that are gone move to it.
    pub fn replace_queues(&self, mut queues: Vec<Queue>) {
        if !queues.iter().any(Queue::is_main) {
            queues.insert(0, Queue::main());
        }
        let kept: std::collections::HashSet<QueueId> = queues.iter().map(|q| q.id).collect();
        for d in self.0.by_id.borrow().values().filter(|d| !kept.contains(&d.queue())) {
            d.set_queue(MAIN_QUEUE);
        }
        self.0.queue_running.borrow_mut().retain(|id, _| kept.contains(id));
        self.0.queue_open.borrow_mut().clear();
        *self.0.queues.borrow_mut() = queues;
        self.commit_queues();
        self.tick_schedules();
        self.schedule_save();
    }

    fn commit_queues(&self) {
        if let Err(e) = queues::save(&self.0.queues.borrow()) {
            eprintln!("ferry: cannot save the queues: {e}");
        }
        self.send(Command::SetQueues(self.0.queues.borrow().iter().map(Queue::config).collect()));
        if let Some(w) = self.window() {
            w.queues_changed();
        }
    }

    pub fn move_to_queue(&self, list: &[DownloadObject], queue: QueueId) {
        if !self.0.queues.borrow().iter().any(|q| q.id == queue) {
            return;
        }
        for d in list.iter().filter(|d| !d.state().is_over()) {
            d.set_queue(queue);
            self.send(Command::MoveToQueue { id: d.id(), queue });
        }
        if let Some(w) = self.window() {
            w.refilter();
        }
        self.schedule_save();
    }

    /// Starts and stops scheduled queues when their window opens or closes. A queue started or stopped by hand
    /// stays so until the next change of its window.
    fn tick_schedules(&self) {
        let (day, minute) = queues::local_now();
        let scheduled: Vec<(QueueId, ferry_core::Schedule)> =
            self.0.queues.borrow().iter().filter_map(|q| q.schedule.map(|s| (q.id, s))).collect();
        for (id, schedule) in scheduled {
            let open = schedule.is_open(day, minute);
            let before = self.0.queue_open.borrow_mut().insert(id, open);
            match before {
                None if open => self.set_queue_running(id, true),
                Some(was) if was != open && open => self.set_queue_running(id, true),
                // An open-ended window lets the queue run until it is done.
                Some(was) if was != open && schedule.stop.is_some() => self.set_queue_running(id, false),
                _ => {}
            }
        }
    }

    /// A queue ran out of downloads: its "when done" action, if nothing else is downloading.
    fn queue_done(&self, id: QueueId) {
        let Some(queue) = self.0.queues.borrow().iter().find(|q| q.id == id).cloned() else { return };
        if queue.when_done == WhenDone::Nothing || self.has_active_downloads() {
            return;
        }
        match queue.when_done {
            // A few seconds later, so the last notification still shows.
            WhenDone::Quit => {
                let weak = self.weak();
                glib::timeout_add_seconds_local_once(5, move || {
                    if let Some(inner) = weak.upgrade() {
                        let f = Ferry(inner);
                        if !f.has_active_downloads() {
                            f.0.app.quit();
                        }
                    }
                });
            }
            WhenDone::Suspend | WhenDone::PowerOff => self.confirm_power(queue.when_done, &queue.title()),
            WhenDone::Nothing => {}
        }
    }

    /// Counts down a minute before suspending or shutting down, so the user can cancel.
    fn confirm_power(&self, action: WhenDone, queue: &str) {
        if self.0.power_pending.replace(true) {
            return;
        }
        self.present();
        let (heading, body_template, now) = match action {
            WhenDone::Suspend => (
                gettext("Suspend the Computer?"),
                // Translators: a queue name, then a number of seconds
                gettext("“{}” is done. The computer suspends in {} seconds."),
                gettext("_Suspend Now"),
            ),
            _ => (
                gettext("Shut Down the Computer?"),
                // Translators: a queue name, then a number of seconds
                gettext("“{}” is done. The computer shuts down in {} seconds."),
                gettext("_Shut Down Now"),
            ),
        };
        let left = Rc::new(Cell::new(60u32));
        let body = move |n: u32, queue: &str| fill(&body_template, &[queue, &n.to_string()]);
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(body(60, queue))
            .default_response("cancel")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("now", &now)]);
        dialog.set_response_appearance("now", adw::ResponseAppearance::Destructive);
        let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let (d, l, q, t) = (dialog.clone(), left.clone(), queue.to_string(), timer.clone());
        let source = glib::timeout_add_seconds_local(1, move || {
            let n = l.get().saturating_sub(1);
            l.set(n);
            if n == 0 {
                // The source ends with this call: nothing left to remove.
                t.borrow_mut().take();
                d.force_close();
                return glib::ControlFlow::Break;
            }
            d.set_body(&body(n, &q));
            glib::ControlFlow::Continue
        });
        *timer.borrow_mut() = Some(source);
        // "Now" ends the countdown at once; closing the dialog any other way before it runs out cancels.
        let l = left.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "now" {
                l.set(0);
            }
        });
        let weak = self.weak();
        dialog.connect_closed(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            let f = Ferry(inner);
            f.0.power_pending.set(false);
            if let Some(source) = timer.borrow_mut().take() {
                source.remove();
            }
            if left.get() == 0 {
                f.power(action);
            }
        });
        dialog.present(self.window().map(|w| w.window().clone()).as_ref());
    }

    fn power(&self, action: WhenDone) {
        let weak = self.weak();
        glib::spawn_future_local(async move {
            if let Err(e) = queues::power_action(action).await
                && let Some(inner) = weak.upgrade()
                && let Some(w) = Ferry(inner).window()
            {
                // Translators: the placeholder is a technical error message
                w.toast(&fill(&gettext("The computer could not be suspended or shut down ({})"), &[e.message()]));
            }
        });
    }

    /// `expired`: the link may only have run out, so the notification offers "New Link…".
    fn notify_failed(&self, d: &DownloadObject, expired: bool) {
        if !self.0.settings.boolean("notify-errors") || self.window().is_some_and(|w| w.window().is_active()) {
            return;
        }
        let title = gettext("Download Failed");
        // Translators: a notification body, file name and the reason
        let body = fill(&gettext("{}: {}"), &[&d.name(), &d.error()]);
        let n = gio::Notification::new(&title);
        n.set_body(Some(&body));
        if expired && crate::relink::can_relink(d) {
            n.add_button_with_target_value(&gettext("New Link…"), "app.new-link", Some(&d.id().to_variant()));
        }
        let shown = Shown { title: &title, body: &body, action: Some(("show-window", None)) };
        self.send_notification(Some(&format!("failed-{}", d.id())), &n, shown);
    }

    /// Sends `n`. GLib shows no notifications on Windows: there the notification-area icon shows `shown` instead
    /// (when the icon is on), and a click runs its action.
    fn send_notification(&self, id: Option<&str>, n: &gio::Notification, shown: Shown<'_>) {
        #[cfg(windows)]
        {
            let _ = (id, n);
            if let Some(tray) = self.0.tray.borrow().as_ref() {
                let app = self.0.app.clone();
                let click = shown.action.map(|(action, target)| {
                    Box::new(move || app.activate_action(action, target.as_ref())) as Box<dyn Fn()>
                });
                tray.notify(shown.title, shown.body, click);
            }
        }
        #[cfg(not(windows))]
        {
            let _ = shown;
            self.0.app.send_notification(id, n);
        }
    }

    fn remove_object(&self, id: u64) {
        if let Some(w) = self.window() {
            w.close_progress(id);
        }
        if let Some(d) = self.get(id) {
            drop_preview(&d.path());
        }
        if let Some(d) = self.0.by_id.borrow_mut().remove(&id)
            && let Some(pos) = self.0.model.find(&d)
        {
            self.0.model.remove(pos);
        }
        self.schedule_save();
    }

    /// `cut_short`: a live stream broke off and could not be reached again; what was recorded is the file.
    fn notify_finished(&self, d: &DownloadObject, cut_short: bool) {
        if self.0.settings.boolean("finished-dialog") && !cut_short {
            self.finished_dialog(d);
        }
        let window_active = self.window().is_some_and(|w| w.window().is_active());
        if window_active {
            if let Some(w) = self.window() {
                w.toast(&if cut_short {
                    // Translators: a toast about a live stream (internet radio); the placeholder is a file name
                    fill(&gettext("“{}” broke off. What was recorded is kept."), &[&d.name()])
                } else {
                    // Translators: a toast, the placeholder is a file name
                    fill(&gettext("“{}” finished"), &[&d.name()])
                });
            }
            return;
        }
        if !self.0.settings.boolean("notify") {
            return;
        }
        let title = if cut_short {
            // Translators: a notification title: a live stream (internet radio) ended unexpectedly and the recording
            // up to then was kept
            gettext("Stream Broke Off")
        } else {
            gettext("Download Finished")
        };
        let n = gio::Notification::new(&title);
        n.set_body(Some(&d.name()));
        n.set_default_action_and_target_value("app.open", Some(&d.id().to_variant()));
        n.add_button_with_target_value(&gettext("Show in Folder"), "app.show-in-folder", Some(&d.id().to_variant()));
        let shown = Shown { title: &title, body: &d.name(), action: Some(("open", Some(d.id().to_variant()))) };
        self.send_notification(Some(&format!("finished-{}", d.id())), &n, shown);
    }

    /// The optional "Download Finished" window with Open and Show in Folder.
    fn finished_dialog(&self, d: &DownloadObject) {
        if self.classic() {
            self.present();
            if let Some(w) = self.window() {
                w.close_progress(d.id());
            }
            crate::classic::dialogs::finished(self, d);
            return;
        }
        let body =
            format!("{}\n{} · {}", d.name(), format::size(d.size()), add_dialog::display_path(Path::new(&d.path())));
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Download Finished"))
            .body(body)
            .default_response("open")
            .close_response("close")
            .build();
        dialog.add_responses(&[
            ("close", &gettext("_Close")),
            ("folder", &gettext("Show in _Folder")),
            ("open", &gettext("_Open")),
        ]);
        dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
        let (weak, id) = (self.weak(), d.id());
        dialog.connect_response(None, move |_, response| {
            if let Some(inner) = weak.upgrade() {
                match response {
                    "open" => Ferry(inner).launch(id, false),
                    "folder" => Ferry(inner).launch(id, true),
                    _ => {}
                }
            }
        });
        self.present();
        dialog.present(self.window().map(|w| w.window().clone()).as_ref());
    }

    // ---- persistence ----

    fn schedule_save(&self) {
        if self.0.save_pending.replace(true) {
            return;
        }
        let weak = self.weak();
        glib::timeout_add_seconds_local_once(1, move || {
            if let Some(inner) = weak.upgrade() {
                Ferry(inner).save_now();
            }
        });
    }

    fn save_now(&self) {
        self.0.save_pending.set(false);
        let downloads: Vec<StoredDownload> = (0..self.0.model.n_items())
            .filter_map(|i| self.0.model.item(i).and_downcast::<DownloadObject>())
            .map(|d| StoredDownload::from_object(&d))
            .collect();
        if let Err(e) = store::save(&downloads) {
            eprintln!("ferry: cannot save the download list: {e}");
        }
    }

    // ---- actions ----

    fn setup_actions(&self) {
        self.id_action("pause", |f, id| f.send(Command::Pause(id)));
        self.id_action("resume", |f, id| f.send(Command::Resume(id)));
        self.id_action("cancel", |f, id| f.with_object(id, |f, d| f.cancel_all_of(&[d])));
        self.id_action("remove", |f, id| f.with_object(id, |f, d| f.remove_all_of(&[d])));
        self.id_action("open", |f, id| f.launch(id, false));
        self.id_action("show-in-folder", |f, id| f.launch(id, true));
        self.id_action("new-link", |f, id| {
            if let Some(d) = f.get(id) {
                f.present();
                crate::relink::ask(f, &d);
            }
        });
        self.string_action("add-request", |f, path| f.add_request_file(Path::new(path)));

        self.action("add", |f| add_dialog::show(f, None));
        self.action("paste", |f| f.paste());
        self.action("pause-all", |f| f.for_each(|d| d.state().is_active(), Command::Pause));
        self.action("resume-all", |f| {
            f.for_each(|d| matches!(d.state(), DownloadState::Paused | DownloadState::Failed), Command::Resume)
        });
        self.action("clear-finished", |f| f.clear(DownloadState::Completed));
        self.action("clear-cancelled", |f| f.clear(DownloadState::Cancelled));
        self.action("preferences", |f| {
            if f.classic() {
                crate::classic::options::show(f);
            } else {
                preferences::show(f);
            }
        });
        self.action("queues", queue_dialog::show);
        self.action("export-settings", crate::settings_io::export);
        self.action("import-settings", crate::settings_io::import);
        self.action("show-window", |f| f.present());
        self.action("grab-links", |f| crate::link_grabber::show(f, ""));
        self.action("clipboard-add", |f| {
            let links = f.0.clipboard_links.borrow().clone();
            f.present();
            f.offer_links(&links);
        });
        self.0.app.add_action(&self.0.settings.create_action("interface-style"));
        self.action("website", |f| f.open_uri(config::WEBSITE));
        self.action("report-problem", |f| f.open_uri(config::ISSUES));
        self.action("restart", |f| {
            RESTART.store(true, std::sync::atomic::Ordering::SeqCst);
            f.0.app.quit();
        });
        self.u32_action("queue-start", |f, id| f.set_queue_running(id, true));
        self.u32_action("queue-stop", |f, id| f.set_queue_running(id, false));
        self.action("about", |f| f.about());
        self.action("quit", |f| match f.window() {
            Some(w) => w.request_quit(),
            None => f.0.app.quit(),
        });

        let app = &self.0.app;
        app.set_accels_for_action("app.add", &["<Control>n"]);
        app.set_accels_for_action("app.paste", &["<Control>v"]);
        app.set_accels_for_action("app.preferences", &["<Control>comma"]);
        app.set_accels_for_action("app.quit", &["<Control>q"]);
        app.set_accels_for_action("window.close", &["<Control>w"]);
    }

    fn action(&self, name: &str, f: impl Fn(&Ferry) + 'static) {
        let action = gio::SimpleAction::new(name, None);
        let weak = self.weak();
        action.connect_activate(move |_, _| {
            if let Some(inner) = weak.upgrade() {
                f(&Ferry(inner));
            }
        });
        self.0.app.add_action(&action);
    }

    fn id_action(&self, name: &str, f: impl Fn(&Ferry, u64) + 'static) {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::UINT64));
        let weak = self.weak();
        action.connect_activate(move |_, param| {
            if let (Some(inner), Some(id)) = (weak.upgrade(), param.and_then(|p| p.get::<u64>())) {
                f(&Ferry(inner), id);
            }
        });
        self.0.app.add_action(&action);
    }

    fn u32_action(&self, name: &str, f: impl Fn(&Ferry, u32) + 'static) {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::UINT32));
        let weak = self.weak();
        action.connect_activate(move |_, param| {
            if let (Some(inner), Some(id)) = (weak.upgrade(), param.and_then(|p| p.get::<u32>())) {
                f(&Ferry(inner), id);
            }
        });
        self.0.app.add_action(&action);
    }

    fn string_action(&self, name: &str, f: impl Fn(&Ferry, &str) + 'static) {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        let weak = self.weak();
        action.connect_activate(move |_, param| {
            if let (Some(inner), Some(s)) = (weak.upgrade(), param.and_then(|p| p.get::<String>())) {
                f(&Ferry(inner), &s);
            }
        });
        self.0.app.add_action(&action);
    }

    fn for_each(&self, select: impl Fn(&DownloadObject) -> bool, command: impl Fn(u64) -> Command) {
        let ids: Vec<u64> = self.0.by_id.borrow().values().filter(|d| select(d)).map(|d| d.id()).collect();
        for id in ids {
            self.send(command(id));
        }
    }

    fn with_object(&self, id: u64, f: impl FnOnce(&Ferry, DownloadObject)) {
        if let Some(d) = self.get(id) {
            f(self, d);
        }
    }

    pub fn default_connections(&self) -> u32 {
        self.0.settings.int("connections").clamp(1, 32) as u32
    }

    /// Changes the connections of one download, also while it runs.
    pub fn set_download_connections(&self, d: &DownloadObject, connections: u32) {
        let connections = connections.clamp(1, 32);
        if d.wanted_connections() == connections {
            return;
        }
        d.set_wanted_connections(connections);
        self.send(Command::SetDownloadConnections { id: d.id(), connections: connections as usize });
        self.schedule_save();
    }

    pub fn resume_all_of(&self, list: &[DownloadObject]) {
        for d in list.iter().filter(|d| matches!(d.state(), DownloadState::Paused | DownloadState::Failed)) {
            self.send(Command::Resume(d.id()));
        }
    }

    pub fn pause_all_of(&self, list: &[DownloadObject]) {
        for d in list.iter().filter(|d| d.state().is_active()) {
            self.send(Command::Pause(d.id()));
        }
    }

    /// Whether `d` is a running stream with no end (no size, such as internet radio) that can be ended and kept.
    pub fn can_keep(d: &DownloadObject) -> bool {
        d.state() == DownloadState::Downloading && d.video().is_empty() && d.size() == 0 && !d.path().is_empty()
    }

    /// "Stop and Keep": ends the selected streams and keeps what arrived as finished files.
    pub fn keep_all_of(&self, list: &[DownloadObject]) {
        for d in list.iter().filter(|d| Self::can_keep(d)) {
            self.send(Command::Keep(d.id()));
        }
    }

    /// In Flatpak, finds out once whether the user allowed Ferry to start programs on the system
    /// (`flatpak override --talk-name=org.freedesktop.Flatpak`); the finish command then runs there.
    fn probe_host_spawn(&self) {
        if !in_flatpak() {
            return;
        }
        let Ok(probe) = gio::Subprocess::newv(
            &["flatpak-spawn".as_ref(), "--host".as_ref(), "true".as_ref()],
            gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE,
        ) else {
            return;
        };
        let weak = self.weak();
        glib::spawn_future_local(async move {
            let allowed = probe.wait_check_future().await.is_ok();
            if let Some(inner) = weak.upgrade() {
                inner.host_spawn.set(allowed);
            }
        });
    }

    /// Runs the user's command for a finished download (never through a shell; see [`ferry_core::post`]) and says
    /// when it fails.
    fn run_finish_command(&self, d: &DownloadObject, file: &Path) {
        let s = &self.0.settings;
        if !s.boolean("finish-command-enabled") {
            return;
        }
        let Ok(mut argv) = ferry_core::post::argv(&s.string("finish-command"), file) else { return };
        let folder = file.parent().map(Path::to_path_buf).unwrap_or_else(glib::home_dir);
        if in_flatpak() && self.0.host_spawn.get() {
            let mut host =
                vec!["flatpak-spawn".to_string(), "--host".into(), format!("--directory={}", folder.display())];
            host.append(&mut argv);
            argv = host;
        }
        let launcher =
            gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_PIPE);
        launcher.set_cwd(&folder);
        let args: Vec<&std::ffi::OsStr> = argv.iter().map(|a| a.as_ref()).collect();
        let name = d.name();
        let weak = self.weak();
        let report = move |detail: String| {
            if let Some(inner) = weak.upgrade() {
                let f = Ferry(inner);
                // Translators: the placeholders are a file name and a technical error message
                let text = fill(&gettext("The command after “{}” failed: {}"), &[&name, &detail]);
                match f.window() {
                    Some(w) if w.window().is_active() => w.toast(&text),
                    _ => {
                        let title = gettext("Command Failed");
                        let n = gio::Notification::new(&title);
                        n.set_body(Some(&text));
                        f.send_notification(None, &n, Shown { title: &title, body: &text, action: None });
                    }
                }
            }
        };
        let child = match launcher.spawn(&args) {
            Ok(child) => child,
            Err(e) => return report(e.message().to_string()),
        };
        glib::spawn_future_local(async move {
            let (_, err) = child.communicate_utf8_future(None).await.unwrap_or_default();
            if child.is_successful() {
                return;
            }
            let first = err.as_deref().and_then(|e| e.lines().find(|l| !l.trim().is_empty())).unwrap_or_default();
            let first: String = first.chars().take(200).collect();
            // Translators: the placeholder is a process exit code
            let code = fill(&gettext("exit code {}"), &[&child.exit_status().to_string()]);
            report(if first.is_empty() { code } else { format!("{code} ({first})") });
        });
    }

    /// Sets or clears the checksum an unfinished download is checked against when it finishes.
    pub fn set_checksum(&self, d: &DownloadObject, checksum: Option<ferry_core::Checksum>) {
        if d.state().is_over() {
            return;
        }
        d.set_checksum(checksum.as_ref().map(ToString::to_string).unwrap_or_default());
        self.send(Command::SetChecksum { id: d.id(), checksum });
        self.refresh_details();
        self.schedule_save();
    }

    /// A finished file was checked and matched `checksum`.
    pub fn mark_verified(&self, d: &DownloadObject, checksum: ferry_core::Checksum) {
        d.set_checksum(checksum.to_string());
        d.set_verified(true);
        self.refresh_details();
        self.schedule_save();
    }

    fn refresh_details(&self) {
        if let Some(w) = self.window() {
            w.refilter();
        }
    }

    /// Downloads in order from the front (or in the fastest order), also while they run.
    pub fn set_sequential(&self, list: &[DownloadObject], on: bool) {
        for d in list.iter().filter(|d| d.video().is_empty() && !d.state().is_over()) {
            d.set_sequential(on);
            self.send(Command::SetSequential { id: d.id(), on });
        }
        self.schedule_save();
    }

    /// Whether `d` can be watched or listened to while it downloads: an unfinished video or sound file with data.
    pub fn can_preview(d: &DownloadObject) -> bool {
        d.video().is_empty()
            && matches!(d.state(), DownloadState::Downloading | DownloadState::Paused | DownloadState::Queued)
            && d.downloaded() > 0
            && !d.path().is_empty()
            && matches!(d.category(), ferry_core::Category::Video | ferry_core::Category::Audio)
    }

    /// Opens the partly downloaded file in the player for its type, and from now on fetches it in order so the
    /// player keeps finding the next part.
    pub fn preview(&self, d: &DownloadObject) {
        if !Self::can_preview(d) {
            return;
        }
        if !d.sequential() {
            self.set_sequential(std::slice::from_ref(d), true);
        }
        let part = ferry_core::state::part_path(Path::new(&d.path()));
        // Opened under its real name, so the player (or the portal) sees what kind of file it is.
        let file = gio::File::for_path(preview_link(Path::new(&d.path()), &part).unwrap_or(part));
        let weak = self.weak();
        let failed = move || {
            if let Some(inner) = weak.upgrade()
                && let Some(w) = Ferry(inner).window()
            {
                w.toast(&gettext("No player could open the file"));
            }
        };
        // The partial file's name ends in .part: pick the app by the real name. In a sandbox the portal chooses.
        let (content_type, _) = gio::content_type_guess(Some(d.name().as_str()), None);
        let app = (!in_flatpak()).then(|| gio::AppInfo::default_for_type(&content_type, false)).flatten();
        match app {
            Some(app) => {
                let context = gdk::Display::default().map(|d| d.app_launch_context());
                if app.launch(&[file], context.as_ref()).is_err() {
                    failed();
                }
            }
            None => {
                let launcher = gtk::FileLauncher::new(Some(&file));
                let parent = self.window().map(|w| w.window().clone());
                launcher.launch(parent.as_ref(), gio::Cancellable::NONE, move |result| {
                    if result.is_err_and(|e| !e.matches(gtk::DialogError::Dismissed)) {
                        failed();
                    }
                });
            }
        }
    }

    /// Gives a download a fresh link to the same file; the engine continues it, or keeps the part if the file differs.
    pub fn set_url(&self, d: &DownloadObject, url: &str) {
        if !crate::relink::can_relink(d) || d.url() == url {
            return;
        }
        d.set_url(self.keep_ftp_password(url));
        d.set_error("");
        self.send(Command::SetUrl { id: d.id(), url: url.to_string() });
        self.schedule_save();
    }

    /// Downloads again from the first byte. A finished file is kept and the new copy gets a free name.
    pub fn restart_all_of(&self, list: &[DownloadObject]) {
        for d in list {
            drop_preview(&d.path());
            d.set_verified(false);
            d.set_error("");
            d.set_downloaded(0);
            d.set_speed(0);
            d.set_finished(0);
            d.set_segments(Vec::new());
            if d.state() == DownloadState::Cancelled {
                // The engine forgot it: add it again.
                d.set_state(DownloadState::Queued);
                self.send(Command::Add { id: d.id(), spec: self.spec_for(d, false), paused: false });
            } else {
                self.send(Command::Restart(d.id()));
            }
        }
        if let Some(w) = self.window() {
            w.refilter();
        }
        self.schedule_save();
    }

    /// Asks first, then cancels the unfinished ones and deletes their partial data.
    pub fn cancel_all_of(&self, list: &[DownloadObject]) {
        let parent = self.window().map(|w| w.window().clone());
        self.confirm_cancel(list, parent.as_ref().map(|w| w.upcast_ref()));
    }

    pub fn confirm_cancel(&self, list: &[DownloadObject], parent: Option<&gtk::Window>) {
        let targets: Vec<DownloadObject> = list.iter().filter(|d| !d.state().is_over()).cloned().collect();
        let Some(first) = targets.first() else { return };
        let body = if targets.len() == 1 {
            // Translators: the placeholder is a file name
            fill(&gettext("The partly downloaded “{}” will be deleted."), &[&first.name()])
        } else {
            // Translators: the placeholder is a number of downloads
            fill(
                &ngettext(
                    "The partly downloaded data of {} download will be deleted.",
                    "The partly downloaded data of {} downloads will be deleted.",
                    targets.len() as u32,
                ),
                &[&targets.len().to_string()],
            )
        };
        let title = gettext("Cancel Download?");
        let keep =
            if targets.iter().any(|d| d.state().is_active()) { gettext("_Keep Downloading") } else { gettext("_Keep") };
        let cancel = gettext("_Cancel Download");
        let weak = self.downgrade();
        let ids: Vec<u64> = targets.iter().map(|d| d.id()).collect();
        let confirm = move || {
            if let Some(f) = weak.upgrade() {
                for &id in &ids {
                    if f.get(id).is_some_and(|d| !d.state().is_over()) {
                        f.send(Command::Cancel(id));
                    }
                }
            }
        };
        if self.classic() {
            Confirmation {
                title: &title,
                message: &body,
                downloads: &targets,
                accept: &cancel,
                keep: &keep,
                trash: None,
            }
            .show(parent, move |_| confirm());
            return;
        }
        let dialog = adw::AlertDialog::builder()
            .heading(title)
            .body(body)
            .default_response("keep")
            .close_response("keep")
            .build();
        dialog.add_responses(&[("keep", &keep), ("cancel", &cancel)]);
        dialog.set_response_appearance("cancel", adw::ResponseAppearance::Destructive);
        dialog.connect_response(None, move |_, response| {
            if response == "cancel" {
                confirm();
            }
        });
        dialog.present(parent);
    }

    /// Clearing history never offers to trash files. Recheck the state on confirmation:
    /// another window or the command line may have restarted a download in the meantime.
    fn clear(&self, state: DownloadState) {
        let list: Vec<_> = self.model().iter::<DownloadObject>().flatten().filter(|d| d.state() == state).collect();
        if list.is_empty() {
            return;
        }
        let weak = self.downgrade();
        let ids: Vec<_> = list.iter().map(|d| d.id()).collect();
        let clear = move || {
            if let Some(f) = weak.upgrade() {
                for &id in &ids {
                    if f.get(id).is_some_and(|d| d.state() == state) {
                        f.remove_quietly(id);
                    }
                }
            }
        };
        if !self.classic() {
            clear();
            return;
        }
        let parent = self.window().map(|w| w.window().clone());
        Confirmation {
            title: &ngettext("Remove Download?", "Remove Downloads?", list.len() as u32),
            message: &removal_message(&list),
            downloads: &list,
            accept: &gettext("Remove From _List"),
            keep: &gettext("_Cancel"),
            trash: None,
        }
        .show(parent.as_ref().map(|p| p.upcast_ref()), move |_| clear());
    }

    pub fn remove_all_of(&self, list: &[DownloadObject]) {
        self.request_removal(list, false);
    }

    pub fn trash_all_of(&self, list: &[DownloadObject]) {
        self.request_removal(list, true);
    }

    /// The trash option applies only to the finished files shown in the confirmation.
    fn request_removal(&self, list: &[DownloadObject], trash_selected: bool) {
        if list.is_empty() {
            return;
        }
        let mut files: HashMap<PathBuf, Vec<u64>> = HashMap::new();
        let mut other = Vec::new();
        for d in list {
            let path = PathBuf::from(d.path());
            if d.state().is_finished() && path.is_file() {
                files.entry(path).or_default().push(d.id());
            } else {
                other.push((d.id(), d.state().is_over()));
            }
        }
        if trash_selected && !other.is_empty() {
            if let Some(w) = self.window() {
                w.toast(&gettext("The file could not be opened. Was it moved or deleted?"));
            }
            return;
        }
        let trash_label = (!files.is_empty()).then(|| {
            let label = ngettext(
                "Also move the downloaded file to the _Trash",
                "Also move the {} downloaded files to the _Trash",
                files.len() as u32,
            );
            fill(&label, &[&files.len().to_string()])
        });
        let weak = self.downgrade();
        let confirm = move |trash: bool| {
            let Some(f) = weak.upgrade() else { return };
            for &(id, was_over) in &other {
                // A restart while this dialog was open was not part of the confirmation.
                if f.get(id).is_some_and(|d| !was_over || d.state().is_over()) {
                    f.remove_quietly(id);
                }
            }
            if trash {
                f.move_to_trash(files.clone());
            } else {
                for (path, ids) in &files {
                    f.remove_finished(path, ids);
                }
            }
        };
        let title = ngettext("Remove Download?", "Remove Downloads?", list.len() as u32);
        let body = removal_message(list);
        let parent = self.window().map(|w| w.window().clone());
        if self.classic() {
            Confirmation {
                title: &title,
                message: &body,
                downloads: list,
                accept: &gettext("Remove From _List"),
                keep: &gettext("_Cancel"),
                trash: trash_label.as_deref().map(|label| (label, trash_selected)),
            }
            .show(parent.as_ref().map(|p| p.upcast_ref()), confirm);
            return;
        }
        let dialog = adw::AlertDialog::builder()
            .heading(title)
            .body(body)
            .default_response("remove")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("remove", &gettext("_Remove"))]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        let trash = trash_label.map(|label| {
            let check = gtk::CheckButton::builder().label(label).use_underline(true).halign(gtk::Align::Center).build();
            // With files at stake, Enter should not be what deletes them.
            let d = dialog.downgrade();
            check.connect_toggled(move |c| {
                if let Some(d) = d.upgrade() {
                    d.set_default_response(Some(if c.is_active() { "cancel" } else { "remove" }));
                }
            });
            dialog.set_extra_child(Some(&check));
            check
        });
        dialog.connect_response(None, move |_, response| {
            if response == "remove" {
                confirm(trash.as_ref().is_some_and(|c| c.is_active()));
            }
        });
        dialog.present(parent.as_ref());
    }

    /// Takes a download off the list without asking (the D-Bus interface): an unfinished one is cancelled and its
    /// partial data deleted; a finished file stays where it is.
    pub fn remove_quietly(&self, id: u64) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        self.remove_object(id);
        self.send(Command::Cancel(id));
        true
    }

    fn still_finished(&self, id: u64, path: &Path) -> bool {
        self.get(id).is_some_and(|d| d.state().is_finished() && Path::new(&d.path()) == path)
    }

    fn remove_finished(&self, path: &Path, ids: &[u64]) {
        for &id in ids {
            if self.still_finished(id, path) {
                self.remove_quietly(id);
            }
        }
    }

    /// Keep the entries if the system Trash is unavailable. Multiple history entries may refer to one file.
    fn move_to_trash(&self, files: HashMap<PathBuf, Vec<u64>>) {
        let weak = self.downgrade();
        glib::spawn_future_local(async move {
            let mut failed = Vec::new();
            for (path, ids) in files {
                let Some(f) = weak.upgrade() else { return };
                if !ids.iter().any(|&id| f.still_finished(id, &path)) {
                    continue;
                }
                if path.is_file() && gio::File::for_path(&path).trash_future(glib::Priority::DEFAULT).await.is_ok() {
                    f.remove_finished(&path, &ids);
                } else {
                    failed.push(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                }
            }
            let Some(w) = weak.upgrade().and_then(|f| f.window()) else { return };
            match failed.as_slice() {
                [] => {}
                // Translators: the placeholder is a file name
                [one] => w.toast(&fill(&gettext("“{}” could not be moved to the Trash; it is still there"), &[one])),
                many => w.toast(&fill(
                    // Translators: the placeholder is a number of files
                    &gettext("{} files could not be moved to the Trash; they are still there"),
                    &[&many.len().to_string()],
                )),
            }
        });
    }

    pub fn launch(&self, id: u64, folder: bool) {
        let Some(d) = self.get(id) else { return };
        let path = d.path();
        if path.is_empty() {
            return;
        }
        let file = gio::File::for_path(&path);
        let launcher = gtk::FileLauncher::new(Some(&file));
        let parent = self.window().map(|w| w.window().clone());
        let weak = self.weak();
        let done = move |result: Result<(), glib::Error>| {
            if let (Err(e), Some(inner)) = (result, weak.upgrade())
                && !e.matches(gtk::DialogError::Dismissed)
                && let Some(w) = Ferry(inner).window()
            {
                w.toast(&gettext("The file could not be opened. Was it moved or deleted?"));
            }
        };
        if folder {
            launcher.open_containing_folder(parent.as_ref(), gio::Cancellable::NONE, done);
        } else {
            launcher.launch(parent.as_ref(), gio::Cancellable::NONE, done);
        }
    }

    fn paste(&self) {
        let Some(display) = gdk::Display::default() else { return };
        let clipboard = display.clipboard();
        let weak = self.weak();
        glib::spawn_future_local(async move {
            let text = clipboard.read_text_future().await.ok().flatten();
            let Some(inner) = weak.upgrade() else { return };
            let f = Ferry(inner);
            let links = text.as_deref().map(ferry_core::links::extract).unwrap_or_default();
            if links.is_empty() {
                if let Some(w) = f.window() {
                    w.toast(&gettext("There is no download link on the clipboard"));
                }
                return;
            }
            f.offer_links(&links);
        });
    }

    /// One link opens Add Download; several open Add Many Links with all of them.
    pub fn offer_links(&self, links: &[String]) {
        match links {
            [] => {}
            [one] => add_dialog::show(self, Some(one.clone())),
            many => crate::link_grabber::show(self, &many.join("\n")),
        }
    }

    /// With the preference on, a newly copied download link is offered: in the window while it is in front, else as
    /// a notification. Wayland lets an application read the clipboard only while it has the focus, so there Ferry
    /// notices links when its window becomes active.
    fn watch_clipboard(&self) {
        let Some(display) = gdk::Display::default() else { return };
        let weak = self.weak();
        display.clipboard().connect_changed(move |_| {
            if let Some(inner) = weak.upgrade() {
                Ferry(inner).check_clipboard();
            }
        });
    }

    pub fn check_clipboard(&self) {
        if !self.0.settings.boolean("watch-clipboard") {
            return;
        }
        let Some(display) = gdk::Display::default() else { return };
        let clipboard = display.clipboard();
        // Ferry's own copies ("Copy Address") are not offered back.
        if clipboard.is_local() {
            return;
        }
        let weak = self.weak();
        glib::spawn_future_local(async move {
            let Ok(Some(text)) = clipboard.read_text_future().await else { return };
            let Some(inner) = weak.upgrade() else { return };
            let f = Ferry(inner);
            if *f.0.clipboard_seen.borrow() == text.as_str() {
                return;
            }
            *f.0.clipboard_seen.borrow_mut() = text.to_string();
            let known: Vec<String> = f.0.by_id.borrow().values().map(|d| d.url()).collect();
            let links: Vec<String> =
                ferry_core::links::extract(&text).into_iter().filter(|l| !known.contains(l)).collect();
            if links.is_empty() {
                return;
            }
            let title = match links.as_slice() {
                [one] => {
                    let name = url_name_of(one).unwrap_or_else(|| one.clone());
                    // Translators: the placeholder is a file name
                    fill(&gettext("Copied: {}"), &[&name])
                }
                many => {
                    let n = many.len() as u32;
                    // Translators: the placeholder is a number of links
                    fill(&ngettext("{} link copied", "{} links copied", n), &[&n.to_string()])
                }
            };
            *f.0.clipboard_links.borrow_mut() = links;
            match f.window().filter(|w| w.window().is_active()) {
                Some(w) => w.toast_action(&title, &gettext("_Download"), "app.clipboard-add"),
                None => {
                    let n = gio::Notification::new(&title);
                    n.set_default_action("app.clipboard-add");
                    n.add_button(&gettext("Download"), "app.clipboard-add");
                    let shown = Shown { title: &title, body: "", action: Some(("clipboard-add", None)) };
                    f.send_notification(Some("clipboard"), &n, shown);
                }
            }
        });
    }

    fn about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("Ferry")
            .application_icon(APP_ID)
            .developer_name("CodesXlab")
            .version(config::VERSION)
            .website(config::WEBSITE)
            .issue_url(config::ISSUES)
            .license_type(gtk::License::Gpl30)
            .copyright("© 2026 CodesXlab")
            // Translators: replace with your name, one per line, to be credited in the About dialog
            .translator_credits(gettext("translator-credits"))
            .build();
        about.present(self.window().map(|w| w.window().clone()).as_ref());
    }
}

/// Ferry's own data folder (`~/.local/share/ferry`, or the sandbox's).
pub fn data_dir() -> PathBuf {
    glib::user_data_dir().join("ferry")
}

/// The file name a link suggests: the last part of its path, decoded.
pub fn url_name_of(url: &str) -> Option<String> {
    glib::Uri::parse(url, glib::UriFlags::NONE).ok().and_then(|u| url_name(&u.path()))
}

fn removal_message(list: &[DownloadObject]) -> String {
    let unfinished = list.iter().filter(|d| !d.state().is_over()).count();
    let mut body = if list.len() == 1 {
        // Translators: the placeholder is a file name
        fill(&gettext("“{}” is removed from the list."), &[&list[0].name()])
    } else {
        // Translators: the placeholder is a number of downloads
        fill(
            &ngettext(
                "{} download is removed from the list.",
                "{} downloads are removed from the list.",
                list.len() as u32,
            ),
            &[&list.len().to_string()],
        )
    };
    if unfinished > 0 {
        body.push(' ');
        body.push_str(&ngettext(
            "The unfinished download is cancelled and its partly downloaded data is deleted.",
            "Unfinished downloads are cancelled and their partly downloaded data is deleted.",
            unfinished as u32,
        ));
    }
    body
}

/// The last path segment of a URL path, percent-decoded, as a first guess at the file name.
fn url_name(path: &str) -> Option<String> {
    let last = path.rsplit('/').find(|s| !s.is_empty())?;
    let decoded = glib::Uri::unescape_string(last, None::<&str>).map(|s| s.to_string()).unwrap_or_else(|| last.into());
    (!decoded.is_empty()).then_some(decoded)
}

/// What the finish command's field explains: the placeholders, no shell, and where it runs in Flatpak.
pub fn finish_command_hint() -> String {
    let mut text = gettext(
        "{file} stands for the downloaded file, {folder} for its folder and {name} for its name, each as an argument of its own; without one the file is added at the end. No shell runs the command: for a script, write sh -c 'your script \"$1\"' sh {file}.",
    );
    if in_flatpak() {
        text.push(' ');
        text.push_str(&gettext(
            "In the Flatpak version the command runs inside Ferry’s sandbox, unless you allow Ferry to start programs on the system: flatpak override --user --talk-name=org.freedesktop.Flatpak io.github.codesxlab.Ferry",
        ));
    }
    text
}

/// Why a finish command cannot be used, in the user's language; `None` when it can (or is empty).
pub fn finish_command_problem(line: &str) -> Option<String> {
    use ferry_core::post::CommandError;
    match ferry_core::post::check(line) {
        Ok(()) | Err(CommandError::Empty) => None,
        Err(CommandError::Unclosed) => Some(gettext("A quote is not closed.")),
        // Translators: the placeholder is one word of the command, such as --out={file}
        Err(CommandError::Embedded(word)) => Some(fill(
            &gettext(
                "{file}, {folder} and {name} must stand alone, not inside “{}”: the file name must never become part of a script.",
            ),
            &[&word],
        )),
    }
}

/// Where the preview link of the download saved as `target` goes: a hidden file next to it that keeps its
/// extension, `.name.ferry-preview.ext`.
fn preview_path(target: &Path) -> Option<PathBuf> {
    let name = target.file_name()?.to_string_lossy();
    let link = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!(".{stem}.ferry-preview.{ext}"),
        _ => format!(".{name}.ferry-preview"),
    };
    Some(target.with_file_name(link))
}

/// A hard link to the partial file under a name with the real extension (same data, growing with it), for players
/// and the file-opening portal, which go by the name. It sits in the same folder: a sandbox shows the cache and the
/// download folder as separate mounts, and hard links cannot cross mounts. `None` if it cannot be made.
fn preview_link(target: &Path, part: &Path) -> Option<PathBuf> {
    let link = preview_path(target)?;
    let _ = std::fs::remove_file(&link);
    std::fs::hard_link(part, &link).ok()?;
    Some(link)
}

/// Removes the preview link of the download saved as `target`, so it never keeps deleted data alive.
fn drop_preview(target: &str) {
    if target.is_empty() {
        return;
    }
    if let Some(link) = preview_path(Path::new(target)) {
        let _ = std::fs::remove_file(link);
    }
}

/// A translated sentence for the failure, with the technical detail in brackets where it helps.
fn error_text(kind: ErrorKind, code: Option<u16>, message: &str) -> String {
    match kind {
        ErrorKind::InvalidUrl => gettext("This is not a valid download link"),
        ErrorKind::LinkExpired if code == Some(410) => gettext("The file is not on the server (anymore)"),
        ErrorKind::LinkExpired => gettext(
            "The server refused access; the link may have expired. Copy the link again from the website and choose “New Link…”",
        ),
        ErrorKind::LinkMismatch => gettext(
            "The new link cannot continue this download: it leads to a different file, or its server cannot resume. The downloaded part was kept; give another link, or restart from the beginning",
        ),
        ErrorKind::ProxyUnsupported => gettext(
            "FTP links cannot go through the proxy set in Ferry; give the FTP server a site rule without a proxy",
        ),
        ErrorKind::Http => match code {
            Some(404) => gettext("The file is not on the server (anymore)"),
            Some(530) => gettext("The FTP server did not accept the user name or password in the link"),
            Some(429) => gettext("The server asks to slow down; try again later"),
            // Translators: the placeholder is an HTTP status code
            Some(c) => fill(&gettext("The server answered with error {}"), &[&c.to_string()]),
            None => gettext("The server answered with an error"),
        },
        ErrorKind::Corrupt => gettext("The file is damaged: it does not match its checksum. Restart the download"),
        // Translators: the placeholder is a server name
        ErrorKind::MirrorMismatch => fill(
            &gettext(
                "The mirror {} sent different data than the main link and was removed. Resume to fetch its parts again",
            ),
            &[&ferry_core::parse_link(message).map_or_else(|| message.to_string(), |l| l.host)],
        ),
        ErrorKind::ToolMissing => gettext("yt-dlp is needed for videos; set it up in the preferences"),
        ErrorKind::Network => gettext("The connection failed; check your internet connection"),
        ErrorKind::Server => gettext("The server sent incomplete data; try again"),
        ErrorKind::Disk => {
            fill(&gettext("The file could not be written ({})"), &[message.trim_start_matches("file error: ")])
        }
        ErrorKind::Other => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_links_are_hidden_and_keep_the_extension() {
        let p = |s: &str| preview_path(Path::new(s)).unwrap();
        assert_eq!(p("/d/film.mkv"), Path::new("/d/.film.ferry-preview.mkv"));
        assert_eq!(p("/d/a.b.mp4"), Path::new("/d/.a.b.ferry-preview.mp4"));
        assert_eq!(p("/d/noext"), Path::new("/d/.noext.ferry-preview"));
        assert_eq!(p("/d/.hidden"), Path::new("/d/..hidden.ferry-preview"));
    }
}
