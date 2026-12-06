//! The classic Options window: two rows of tabs, framed groups of check boxes and fields, OK and Cancel.
//!
//! Every control is bound to a GSettings object in delay mode, so nothing changes until OK; Cancel or closing the
//! window throws the changes away. Keyring passwords are kept aside the same way and written on OK.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use ferry_core::{Category, Rules, builtin_extensions};
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::add_dialog::display_path;
use crate::application::Ferry;
use crate::config::{self, APP_ID};
use crate::format::fill;
use crate::language::LANGUAGES;
use crate::sidebar::Section;
use crate::{browser, categories, secrets};

/// A keyring change made in the window, written on OK.
enum SecretChange {
    ProxyPassword(String),
    SiteLogin { host: String, user: String, password: String },
    RemoveSiteLogin { host: String, user: String },
}

struct Parts {
    ferry: Ferry,
    /// Delay mode: the window's view of the settings, applied on OK.
    settings: gio::Settings,
    window: adw::Window,
    pending: RefCell<Vec<SecretChange>>,
}

/// The tabs: (id, label), in two rows; the second row sits on the pages.
fn tabs() -> [Vec<(&'static str, String)>; 2] {
    [
        vec![
            ("proxy", gettext("Proxy")),
            ("logins", gettext("Site Logins")),
            ("rules", gettext("Site Rules")),
            ("browser", gettext("Browser")),
            ("videos", gettext("Videos")),
            ("appearance", gettext("Appearance")),
        ],
        vec![
            ("general", gettext("General")),
            ("types", gettext("File Types")),
            ("save", gettext("Save To")),
            ("downloads", gettext("Downloads")),
            ("connection", gettext("Connection")),
        ],
    ]
}

pub fn show(ferry: &Ferry) {
    let settings = gio::Settings::new(APP_ID);
    settings.delay();
    let window = adw::Window::builder()
        .title(gettext("Ferry Options"))
        .modal(true)
        .default_width(600)
        .default_height(640)
        .build();
    if let Some(parent) = ferry.window() {
        window.set_transient_for(Some(parent.window()));
    }
    let p =
        Rc::new(Parts { ferry: ferry.clone(), settings, window: window.clone(), pending: RefCell::new(Vec::new()) });

    let stack = gtk::Stack::builder().vexpand(true).hhomogeneous(true).vhomogeneous(false).build();
    stack.add_named(&general_page(&p), Some("general"));
    stack.add_named(&types_page(&p), Some("types"));
    stack.add_named(&save_page(&p), Some("save"));
    stack.add_named(&downloads_page(&p), Some("downloads"));
    stack.add_named(&connection_page(&p), Some("connection"));
    stack.add_named(&proxy_page(&p), Some("proxy"));
    stack.add_named(&logins_page(&p), Some("logins"));
    stack.add_named(&rules_page(&p), Some("rules"));
    stack.add_named(&browser_page(&p), Some("browser"));
    stack.add_named(&videos_page(&p), Some("videos"));
    stack.add_named(&appearance_page(&p), Some("appearance"));

    // ---- two rows of tabs ----
    let tab_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    tab_box.add_css_class("options-tabs");
    tab_box.update_property(&[gtk::accessible::Property::Label(&gettext("Option Pages"))]);
    let mut first: Option<gtk::ToggleButton> = None;
    let mut buttons: Vec<gtk::ToggleButton> = Vec::new();
    for row in tabs() {
        let line = gtk::Box::builder().homogeneous(false).build();
        for (id, label) in row {
            let tab = gtk::ToggleButton::builder().label(&label).hexpand(true).build();
            tab.add_css_class("options-tab");
            if let Some(f) = &first {
                tab.set_group(Some(f));
            } else {
                first = Some(tab.clone());
            }
            let s = stack.clone();
            tab.connect_toggled(move |t| {
                if t.is_active() {
                    s.set_visible_child_name(id);
                }
            });
            if id == "general" {
                tab.set_active(true);
            }
            line.append(&tab);
            buttons.push(tab);
        }
        tab_box.append(&line);
    }
    // Ctrl+Page Up / Page Down move between the tabs, as in other tabbed windows.
    let keys = gtk::EventControllerKey::new();
    let tabs_list = buttons.clone();
    keys.connect_key_pressed(move |_, key, _, state| {
        if !state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
            return glib::Propagation::Proceed;
        }
        let step: isize = match key {
            gtk::gdk::Key::Page_Down => 1,
            gtk::gdk::Key::Page_Up => -1,
            _ => return glib::Propagation::Proceed,
        };
        let n = tabs_list.len() as isize;
        let at = tabs_list.iter().position(|t| t.is_active()).unwrap_or(0) as isize;
        tabs_list[((at + step).rem_euclid(n)) as usize].set_active(true);
        glib::Propagation::Stop
    });
    window.add_controller(keys);

    let page_frame = gtk::Frame::builder().child(&stack).build();
    page_frame.add_css_class("options-page");

    // ---- OK / Cancel ----
    let ok = gtk::Button::builder().label(gettext("_OK")).use_underline(true).width_request(96).build();
    ok.add_css_class("suggested-action");
    let cancel = gtk::Button::builder().label(gettext("_Cancel")).use_underline(true).width_request(96).build();
    let buttons_row = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    buttons_row.append(&cancel);
    buttons_row.append(&ok);

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(8)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let tabs_and_page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    tabs_and_page.append(&tab_box);
    tabs_and_page.append(&page_frame);
    body.append(&tabs_and_page);
    body.append(&buttons_row);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&body));
    window.set_content(Some(&view));
    window.set_default_widget(Some(&ok));

    let pp = p.clone();
    ok.connect_clicked(move |_| apply(&pp));
    let w = window.clone();
    cancel.connect_clicked(move |_| w.close());
    let pp = p.clone();
    window.connect_close_request(move |_| {
        // Whatever was not applied is dropped.
        pp.settings.revert();
        glib::Propagation::Proceed
    });
    window.present();
}

/// OK: the settings and the keyring changes take effect, then the window closes.
fn apply(p: &Rc<Parts>) {
    let ferry = p.ferry.clone();
    let language_before = ferry.settings().string("language");
    p.settings.apply();
    for change in p.pending.borrow_mut().drain(..) {
        let ferry = ferry.clone();
        match change {
            SecretChange::ProxyPassword(secret) => {
                ferry.set_proxy_password(Some(secret.clone()));
                let key = ferry.proxy_secret_key();
                glib::spawn_future_local(async move {
                    let _ = secrets::store(secrets::PROXY, &key, &gettext("Ferry proxy password"), &secret).await;
                });
            }
            SecretChange::SiteLogin { host, user, password } => {
                ferry.set_site_login(&host, Some((user.clone(), password.clone())));
                glib::spawn_future_local(async move {
                    // Translators: the placeholder is a host name; shown in keyring tools
                    let label = fill(&gettext("Ferry login for {}"), &[&host]);
                    let _ = secrets::store(secrets::SITE, &format!("{user}@{host}"), &label, &password).await;
                });
            }
            SecretChange::RemoveSiteLogin { host, user } => {
                ferry.set_site_login(&host, None);
                glib::spawn_future_local(async move {
                    secrets::delete(secrets::SITE, &format!("{user}@{host}")).await;
                });
            }
        }
    }
    let language_changed = ferry.settings().string("language") != language_before;
    p.window.close();
    if language_changed {
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Restart Ferry?"))
            .body(gettext("The new language is used after a restart."))
            .default_response("restart")
            .close_response("later")
            .build();
        dialog.add_responses(&[("later", &gettext("_Later")), ("restart", &gettext("_Restart Now"))]);
        dialog.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
        dialog.connect_response(None, move |_, response| {
            if response == "restart" {
                gtk::prelude::ActionGroupExt::activate_action(ferry.app(), "restart", None);
            }
        });
        dialog.present(ferry_parent(&p.ferry).as_ref());
    }
}

fn ferry_parent(ferry: &Ferry) -> Option<gtk::Widget> {
    ferry.window().map(|w| w.window().clone().upcast())
}

// ---- building blocks ----

/// A page: a heading with an icon, then the groups, scrolling when the window is small.
fn page(icon: &str, title: &str, groups: &[gtk::Widget]) -> gtk::Widget {
    let heading_icon = gtk::Image::builder().icon_name(icon).pixel_size(32).build();
    heading_icon.add_css_class("accent");
    let heading = gtk::Label::builder().label(title).xalign(1.0).hexpand(true).build();
    heading.add_css_class("title-3");
    let head = gtk::Box::builder().spacing(12).build();
    head.append(&heading_icon);
    head.append(&heading);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(16)
        .margin_end(16)
        .build();
    content.append(&head);
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    for g in groups {
        content.append(g);
    }
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&content)
        .build()
        .upcast()
}

/// A framed group with a title in its border.
fn frame(title: &str, children: &[gtk::Widget]) -> gtk::Widget {
    let inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(8)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .build();
    for c in children {
        inner.append(c);
    }
    let f = gtk::Frame::builder().label(title).child(&inner).build();
    f.add_css_class("options-group");
    f.upcast()
}

fn check(s: &gio::Settings, key: &str, label: &str) -> gtk::CheckButton {
    let c = gtk::CheckButton::builder().label(label).use_underline(false).build();
    s.bind(key, &c, "active").build();
    c
}

fn spin(s: &gio::Settings, key: &str, range: (f64, f64, f64)) -> gtk::SpinButton {
    let b = gtk::SpinButton::with_range(range.0, range.1, range.2);
    b.set_numeric(true);
    b.set_valign(gtk::Align::Center);
    s.bind(key, &b, "value").build();
    b
}

/// A drop-down bound to a string setting with fixed choices.
fn choice(s: &gio::Settings, key: &str, values: &'static [&'static str], labels: &[String]) -> gtk::DropDown {
    let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
    let d = gtk::DropDown::builder().model(&model).valign(gtk::Align::Center).build();
    let current = s.string(key);
    d.set_selected(values.iter().position(|v| *v == current.as_str()).unwrap_or(0) as u32);
    let (st, k) = (s.clone(), key.to_string());
    d.connect_selected_notify(move |d| {
        if let Some(v) = values.get(d.selected() as usize) {
            let _ = st.set_string(&k, v);
        }
    });
    d
}

fn entry(s: &gio::Settings, key: &str) -> gtk::Entry {
    let e = gtk::Entry::builder().hexpand(true).build();
    s.bind(key, &e, "text").build();
    e
}

/// Label and control pairs in two columns; the label names the control for screen readers.
fn form(rows: &[(&str, gtk::Widget)]) -> gtk::Widget {
    let grid = gtk::Grid::builder().row_spacing(8).column_spacing(12).build();
    for (i, (label, widget)) in rows.iter().enumerate() {
        let l = gtk::Label::builder().label(*label).xalign(0.0).build();
        l.set_mnemonic_widget(Some(widget));
        widget.update_relation(&[gtk::accessible::Relation::LabelledBy(&[l.upcast_ref()])]);
        grid.attach(&l, 0, i as i32, 1, 1);
        grid.attach(widget, 1, i as i32, 1, 1);
    }
    grid.upcast()
}

fn hint(text: &str) -> gtk::Widget {
    let l = gtk::Label::builder().label(text).xalign(0.0).wrap(true).build();
    l.add_css_class("dimmed");
    l.add_css_class("caption");
    l.upcast()
}

fn pick_folder(p: &Rc<Parts>, title: &str, done: impl Fn(PathBuf) + 'static) {
    let picker = gtk::FileDialog::builder().title(title).modal(true).build();
    picker.select_folder(Some(&p.window), gio::Cancellable::NONE, move |result| {
        if let Ok(dir) = result
            && let Some(path) = dir.path()
        {
            done(path);
        }
    });
}

// ---- pages ----

fn general_page(p: &Rc<Parts>) -> gtk::Widget {
    let s = &p.settings;
    page(
        "preferences-system-symbolic",
        &gettext("General"),
        &[
            frame(
                &gettext("While Downloading"),
                &[
                    check(s, "confirm-quit", &gettext("Ask before quitting while downloads run")).upcast(),
                    check(s, "run-in-background", &gettext("Keep running when the window is closed")).upcast(),
                    check(s, "show-tray-icon", &gettext("Show an icon in the panel (where the desktop has one)"))
                        .upcast(),
                    check(s, "prevent-sleep", &gettext("Keep the computer awake while downloads run")).upcast(),
                    check(s, "speed-in-title", &gettext("Show the total speed in the window title")).upcast(),
                ],
            ),
            frame(
                &gettext("When a Download Finishes"),
                &[
                    check(s, "notify", &gettext("Notify me (while Ferry’s window is not in front)")).upcast(),
                    check(s, "notify-errors", &gettext("Notify me about failed downloads")).upcast(),
                    check(s, "finished-dialog", &gettext("Show a window with Open and Show in Folder")).upcast(),
                ],
            ),
            frame(&gettext("Command After Each Download"), &finish_command(s)),
            frame(
                &gettext("When the File Already Exists"),
                &[form(&[(
                    &gettext("Existing file:"),
                    choice(
                        s,
                        "on-exists",
                        &["rename", "overwrite", "skip"],
                        &[
                            gettext("Save under a new name"),
                            gettext("Replace it when complete"),
                            gettext("Skip the download"),
                        ],
                    )
                    .upcast(),
                )])],
            ),
        ],
    )
}

/// The finish command: a check box, the command (marked while it cannot be used) and what it may contain.
fn finish_command(s: &gio::Settings) -> Vec<gtk::Widget> {
    let enabled = check(s, "finish-command-enabled", &gettext("Run this command after each finished download:"));
    let line = gtk::Entry::builder().hexpand(true).placeholder_text("clamscan {file}").build();
    line.set_text(&s.string("finish-command"));
    line.update_property(&[gtk::accessible::Property::Label(&gettext("Command"))]);
    s.bind("finish-command-enabled", &line, "sensitive").get().build();
    let problem = gtk::Label::builder().xalign(0.0).wrap(true).visible(false).build();
    problem.add_css_class("error");
    problem.add_css_class("caption");
    let (st, p) = (s.clone(), problem.clone());
    line.connect_changed(move |e| {
        let text = e.text();
        match crate::application::finish_command_problem(&text) {
            Some(why) => {
                e.add_css_class("error");
                p.set_label(&why);
                p.set_visible(true);
            }
            None => {
                e.remove_css_class("error");
                p.set_visible(false);
                let _ = st.set_string("finish-command", text.trim());
            }
        }
    });
    vec![enabled.upcast(), line.upcast(), problem.upcast(), hint(&crate::application::finish_command_hint())]
}

fn types_page(p: &Rc<Parts>) -> gtk::Widget {
    let s = &p.settings;
    let grid = gtk::Grid::builder().row_spacing(8).column_spacing(12).build();
    let head = |text: &str, col: i32| {
        let l = gtk::Label::builder().label(text).xalign(0.0).build();
        l.add_css_class("heading");
        grid.attach(&l, col, 0, 1, 1);
    };
    head(&gettext("Type"), 0);
    head(&gettext("Your extensions, separated by commas"), 1);
    for (i, c) in Category::ALL.into_iter().enumerate() {
        let row = i as i32 + 1;
        let name = gtk::Label::builder().label(Section::Kind(c).title()).xalign(0.0).build();
        let builtin = builtin_extensions(c);
        let tip = if builtin.is_empty() {
            gettext("Everything that is not listed elsewhere")
        } else {
            // Translators: followed by a list of file extensions
            fill(&gettext("Built in: {}"), &[&builtin.join(", ")])
        };
        name.set_tooltip_text(Some(&tip));
        let e = gtk::Entry::builder().hexpand(true).text(categories::user_extensions(s, c).join(", ")).build();
        e.set_tooltip_text(Some(&tip));
        e.update_relation(&[gtk::accessible::Relation::LabelledBy(&[name.upcast_ref()])]);
        e.update_property(&[gtk::accessible::Property::Description(&tip)]);
        let st = s.clone();
        e.connect_changed(move |e| categories::set_user_extensions(&st, c, Rules::parse_list(&e.text())));
        grid.attach(&name, 0, row, 1, 1);
        grid.attach(&e, 1, row, 1, 1);
    }
    page(
        "folder-documents-symbolic",
        &gettext("File Types"),
        &[frame(
            &gettext("Extensions"),
            &[
                hint(&gettext(
                    "Extensions decide the type of a file and its folder. Your extensions come before the built-in ones; point at a type to see them.",
                )),
                grid.upcast(),
            ],
        )],
    )
}

fn save_page(p: &Rc<Parts>) -> gtk::Widget {
    let s = p.settings.clone();
    let default_dir = || {
        let custom = s.string("download-dir");
        if custom.is_empty() {
            glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"))
        } else {
            PathBuf::from(custom.as_str())
        }
    };
    let folder = gtk::Label::builder().label(display_path(&default_dir())).xalign(0.0).hexpand(true).build();
    folder.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    let browse = gtk::Button::builder().label(gettext("_Browse…")).use_underline(true).build();
    browse.update_property(&[gtk::accessible::Property::Label(&gettext("Choose the download folder"))]);
    let line = gtk::Box::builder().spacing(12).build();
    line.append(&folder);
    line.append(&browse);
    {
        let (p2, st, label) = (p.clone(), s.clone(), folder.clone());
        browse.connect_clicked(move |_| {
            let (st, label) = (st.clone(), label.clone());
            pick_folder(&p2, &gettext("Download Folder"), move |path| {
                let _ = st.set_string("download-dir", &path.to_string_lossy());
                label.set_label(&display_path(&path));
            });
        });
    }

    let sort = check(&s, "sort-by-type", &gettext("Sort into folders by file type"));
    let grid = gtk::Grid::builder().row_spacing(6).column_spacing(12).build();
    for (i, c) in Category::ALL.into_iter().enumerate() {
        let row = i as i32;
        let name = gtk::Label::builder().label(Section::Kind(c).title()).xalign(0.0).build();
        let text = move |st: &gio::Settings| match categories::folder(st, c) {
            Some(path) => display_path(&path),
            None => gettext("Download folder"),
        };
        let path = gtk::Label::builder().label(text(&s)).xalign(0.0).hexpand(true).build();
        path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        path.add_css_class("dimmed");
        let choose = gtk::Button::builder().icon_name("folder-open-symbolic").build();
        // Translators: the placeholder is a file type, e.g. "Videos"
        let label = fill(&gettext("Choose the folder for {}"), &[&Section::Kind(c).title()]);
        choose.set_tooltip_text(Some(&label));
        choose.update_property(&[gtk::accessible::Property::Label(&label)]);
        let reset = gtk::Button::builder().icon_name("edit-undo-symbolic").build();
        // Translators: the placeholder is a file type, e.g. "Videos"
        let label = fill(&gettext("Use the download folder for {}"), &[&Section::Kind(c).title()]);
        reset.set_tooltip_text(Some(&label));
        reset.update_property(&[gtk::accessible::Property::Label(&label)]);
        {
            let (p2, st, l) = (p.clone(), s.clone(), path.clone());
            choose.connect_clicked(move |_| {
                let (st, l) = (st.clone(), l.clone());
                pick_folder(&p2, &gettext("Choose Folder"), move |dir| {
                    categories::set_folder(&st, c, Some(dir));
                    l.set_label(&text(&st));
                });
            });
        }
        {
            let (st, l) = (s.clone(), path.clone());
            reset.connect_clicked(move |_| {
                categories::set_folder(&st, c, None);
                l.set_label(&text(&st));
            });
        }
        sort.bind_property("active", &grid, "sensitive").sync_create().build();
        grid.attach(&name, 0, row, 1, 1);
        grid.attach(&path, 1, row, 1, 1);
        grid.attach(&choose, 2, row, 1, 1);
        grid.attach(&reset, 3, row, 1, 1);
    }
    page(
        "folder-download-symbolic",
        &gettext("Save To"),
        &[
            frame(&gettext("Download Folder"), &[line.upcast()]),
            frame(&gettext("Folders by File Type"), &[sort.upcast(), grid.upcast()]),
        ],
    )
}

fn downloads_page(p: &Rc<Parts>) -> gtk::Widget {
    let s = &p.settings;
    let limit_on = check(s, "speed-limit-enabled", &gettext("Limit the total speed"));
    let limit = spin(s, "speed-limit", (64.0, 1_000_000.0, 64.0));
    limit_on.bind_property("active", &limit, "sensitive").sync_create().build();
    let queues = gtk::Button::builder()
        .label(gettext("_Queues and Schedules…"))
        .use_underline(true)
        .halign(gtk::Align::Start)
        .action_name("app.queues")
        .build();
    page(
        "folder-download-symbolic",
        &gettext("Downloads"),
        &[
            frame(
                &gettext("Queue"),
                &[
                    form(&[(
                        &gettext("Downloads at the same time:"),
                        spin(s, "max-active", (1.0, 10.0, 1.0)).upcast(),
                    )]),
                    hint(&gettext("Other downloads wait in their queue.")),
                    queues.upcast(),
                ],
            ),
            frame(
                &gettext("Clipboard"),
                &[
                    check(s, "watch-clipboard", &gettext("Offer download links copied to the clipboard")).upcast(),
                    hint(&gettext("On Wayland, Ferry notices a copied link when its window is in front.")),
                ],
            ),
            frame(
                &gettext("Speed Limits"),
                &[
                    limit_on.upcast(),
                    form(&[
                        (&gettext("Total speed (KB/s):"), limit.upcast()),
                        (
                            &gettext("Each new download (KB/s, 0 = no limit):"),
                            spin(s, "speed-limit-per-download", (0.0, 1_000_000.0, 64.0)).upcast(),
                        ),
                    ]),
                ],
            ),
        ],
    )
}

fn connection_page(p: &Rc<Parts>) -> gtk::Widget {
    let s = &p.settings;
    let agent = choice(
        s,
        "user-agent",
        &["ferry", "firefox", "chrome", "custom"],
        &["Ferry".to_string(), "Firefox".to_string(), "Chrome".to_string(), gettext("Custom")],
    );
    let custom = entry(s, "user-agent-custom");
    let c = custom.clone();
    let update = move |d: &gtk::DropDown| c.set_sensitive(d.selected() == 3);
    update(&agent);
    agent.connect_selected_notify(update);
    page(
        "network-transmit-receive-symbolic",
        &gettext("Connections and Limits"),
        &[
            frame(
                &gettext("Connections"),
                &[form(&[
                    (&gettext("Connections per download:"), spin(s, "connections", (1.0, 32.0, 1.0)).upcast()),
                    (&gettext("Retries without progress:"), spin(s, "max-retries", (1.0, 50.0, 1.0)).upcast()),
                    (&gettext("First retry after (seconds):"), spin(s, "retry-delay", (1.0, 60.0, 1.0)).upcast()),
                    (&gettext("Timeout (seconds):"), spin(s, "timeout", (5.0, 300.0, 5.0)).upcast()),
                ])],
            ),
            frame(
                &gettext("Identification"),
                &[
                    hint(&gettext(
                        "Some servers only serve files to browsers. Downloads from the browser extension always use the browser’s own identification.",
                    )),
                    form(&[
                        (&gettext("Identify as:"), agent.upcast()),
                        (&gettext("Custom user agent:"), custom.upcast()),
                    ]),
                ],
            ),
        ],
    )
}

fn proxy_page(p: &Rc<Parts>) -> gtk::Widget {
    let s = &p.settings;
    let modes: [(&str, String); 3] = [
        ("none", gettext("No proxy")),
        ("system", gettext("Use the system’s proxy (http_proxy, https_proxy)")),
        ("manual", gettext("Use this proxy:")),
    ];
    let mut radios: Vec<gtk::CheckButton> = Vec::new();
    let current = s.string("proxy-mode");
    for (value, label) in modes.iter() {
        let r = gtk::CheckButton::builder().label(label).active(current.as_str() == *value).build();
        if let Some(first) = radios.first() {
            r.set_group(Some(first));
        }
        let (st, v) = (s.clone(), *value);
        r.connect_toggled(move |r| {
            if r.is_active() {
                let _ = st.set_string("proxy-mode", v);
            }
        });
        radios.push(r);
    }
    let password = gtk::PasswordEntry::builder().show_peek_icon(true).hexpand(true).build();
    password.set_placeholder_text(Some(&gettext("Unchanged")));
    {
        let p2 = p.clone();
        password.connect_changed(move |e| {
            let mut pending = p2.pending.borrow_mut();
            pending.retain(|c| !matches!(c, SecretChange::ProxyPassword(_)));
            if !e.text().is_empty() {
                pending.push(SecretChange::ProxyPassword(e.text().to_string()));
            }
        });
    }
    let fields = form(&[
        (&gettext("Type:"), choice(s, "proxy-type", &["http", "socks5"], &["HTTP".into(), "SOCKS5".into()]).upcast()),
        (&gettext("Server:"), entry(s, "proxy-host").upcast()),
        (&gettext("Port:"), spin(s, "proxy-port", (1.0, 65535.0, 1.0)).upcast()),
        (&gettext("User name (optional):"), entry(s, "proxy-user").upcast()),
        (&gettext("Password:"), password.upcast()),
    ]);
    fields.set_margin_start(28);
    radios[2].bind_property("active", &fields, "sensitive").sync_create().build();
    let mut children: Vec<gtk::Widget> = radios.iter().map(|r| r.clone().upcast()).collect();
    children.push(fields);
    children.push(hint(&gettext("The password is kept in your keyring, never in the settings.")));
    page("network-wired-symbolic", &gettext("Proxy"), &[frame(&gettext("Proxy Server"), &children)])
}

fn logins_of(s: &gio::Settings) -> Vec<(String, String)> {
    s.value("site-logins").get::<Vec<(String, String)>>().unwrap_or_default()
}

fn logins_page(p: &Rc<Parts>) -> gtk::Widget {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).vexpand(true).build();
    list.add_css_class("options-list");
    list.update_property(&[gtk::accessible::Property::Label(&gettext("Sites with a login"))]);
    let scrolled = gtk::ScrolledWindow::builder().min_content_height(180).hexpand(true).child(&list).build();
    scrolled.add_css_class("options-list-frame");
    let new = gtk::Button::builder().label(gettext("_New…")).use_underline(true).build();
    let delete = gtk::Button::builder().label(gettext("_Delete")).use_underline(true).sensitive(false).build();
    let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).valign(gtk::Align::Start).build();
    side.append(&new);
    side.append(&delete);
    let row = gtk::Box::builder().spacing(12).build();
    row.append(&scrolled);
    row.append(&side);

    let fill_list = {
        let (s, list) = (p.settings.clone(), list.clone());
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            for (host, user) in logins_of(&s) {
                let label = gtk::Label::builder()
                    .label(format!("{host}  ·  {user}"))
                    .xalign(0.0)
                    .margin_top(6)
                    .margin_bottom(6)
                    .margin_start(8)
                    .build();
                list.append(&label);
            }
        })
    };
    fill_list();
    {
        let d = delete.clone();
        list.connect_row_selected(move |_, row| d.set_sensitive(row.is_some()));
    }
    {
        let (p2, list, fill_list) = (p.clone(), list.clone(), fill_list.clone());
        delete.connect_clicked(move |_| {
            let Some(row) = list.selected_row() else { return };
            let mut entries = logins_of(&p2.settings);
            let index = row.index() as usize;
            if index >= entries.len() {
                return;
            }
            let (host, user) = entries.remove(index);
            let _ = p2.settings.set_value("site-logins", &entries.to_variant());
            p2.pending.borrow_mut().push(SecretChange::RemoveSiteLogin { host, user });
            fill_list();
        });
    }
    {
        let (p2, fill_list) = (p.clone(), fill_list.clone());
        new.connect_clicked(move |_| add_login(&p2, fill_list.clone()));
    }
    page(
        "dialog-password-symbolic",
        &gettext("Site Logins"),
        &[frame(
            &gettext("Sites With a Login"),
            &[
                hint(&gettext(
                    "Ferry signs in to these sites with the user name and password (HTTP basic login, over HTTPS only). Passwords are kept in your keyring.",
                )),
                row.upcast(),
            ],
        )],
    )
}

fn rules_page(p: &Rc<Parts>) -> gtk::Widget {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).vexpand(true).build();
    list.add_css_class("options-list");
    list.update_property(&[gtk::accessible::Property::Label(&gettext("Site rules"))]);
    let scrolled = gtk::ScrolledWindow::builder().min_content_height(180).hexpand(true).child(&list).build();
    scrolled.add_css_class("options-list-frame");
    let new = gtk::Button::builder().label(gettext("_New…")).use_underline(true).build();
    let change = gtk::Button::builder().label(gettext("_Edit…")).use_underline(true).sensitive(false).build();
    let delete = gtk::Button::builder().label(gettext("_Delete")).use_underline(true).sensitive(false).build();
    let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).valign(gtk::Align::Start).build();
    side.append(&new);
    side.append(&change);
    side.append(&delete);
    let row = gtk::Box::builder().spacing(12).build();
    row.append(&scrolled);
    row.append(&side);

    let fill_list: Rc<dyn Fn()> = {
        let (s, list) = (p.settings.clone(), list.clone());
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            for rule in crate::site_rules::load(&s) {
                let label = gtk::Label::builder()
                    .label(format!("{}  ·  {}", rule.pattern, rule.summary()))
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .margin_top(6)
                    .margin_bottom(6)
                    .margin_start(8)
                    .build();
                list.append(&label);
            }
        })
    };
    fill_list();
    {
        let (c, d) = (change.clone(), delete.clone());
        list.connect_row_selected(move |_, row| {
            c.set_sensitive(row.is_some());
            d.set_sensitive(row.is_some());
        });
    }
    let selected = {
        let list = list.clone();
        move || list.selected_row().map(|r| r.index() as usize)
    };
    {
        let (p2, f) = (p.clone(), fill_list.clone());
        new.connect_clicked(move |_| crate::site_rules::edit(&p2.window, &p2.settings, None, f.clone()));
    }
    {
        let (p2, f, sel) = (p.clone(), fill_list.clone(), selected.clone());
        change.connect_clicked(move |_| {
            if let Some(i) = sel() {
                crate::site_rules::edit(&p2.window, &p2.settings, Some(i), f.clone());
            }
        });
    }
    {
        let (p2, f) = (p.clone(), fill_list.clone());
        list.connect_row_activated(move |_, row| {
            crate::site_rules::edit(&p2.window, &p2.settings, Some(row.index() as usize), f.clone());
        });
    }
    {
        let (p2, f) = (p.clone(), fill_list.clone());
        delete.connect_clicked(move |_| {
            if let Some(i) = selected() {
                crate::site_rules::confirm_delete(&p2.window, &p2.settings, i, f.clone());
            }
        });
    }
    page(
        "network-server-symbolic",
        &gettext("Site Rules"),
        &[frame(
            &gettext("Site Rules"),
            &[
                hint(&gettext(
                    "Settings for the downloads from one site: how Ferry identifies itself, extra headers, connections and proxy.",
                )),
                row.upcast(),
            ],
        )],
    )
}

/// Host names only: no scheme, path or port, lower case.
fn clean_host(text: &str) -> Option<String> {
    let t = text.trim().trim_start_matches("https://").trim_start_matches("http://");
    let host = t.split(['/', ':']).next()?.to_ascii_lowercase();
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then_some(host)
}

fn add_login(p: &Rc<Parts>, refresh: Rc<dyn Fn()>) {
    let host = gtk::Entry::builder().hexpand(true).placeholder_text("files.example.com").build();
    let user = gtk::Entry::new();
    let password = gtk::PasswordEntry::builder().show_peek_icon(true).build();
    let fields = form(&[
        (&gettext("Site:"), host.clone().upcast()),
        (&gettext("User name:"), user.clone().upcast()),
        (&gettext("Password:"), password.clone().upcast()),
    ]);
    let alert = adw::AlertDialog::builder()
        .heading(gettext("Add Site"))
        .extra_child(&fields)
        .default_response("add")
        .close_response("cancel")
        .build();
    alert.add_responses(&[("cancel", &gettext("_Cancel")), ("add", &gettext("_Add"))]);
    alert.set_response_appearance("add", adw::ResponseAppearance::Suggested);
    alert.set_response_enabled("add", false);
    let check_fields = {
        let (a, h, u) = (alert.clone(), host.clone(), user.clone());
        move || a.set_response_enabled("add", clean_host(&h.text()).is_some() && !u.text().trim().is_empty())
    };
    let c = check_fields.clone();
    host.connect_changed(move |_| c());
    user.connect_changed(move |_| check_fields());
    let p2 = p.clone();
    alert.connect_response(None, move |_, response| {
        if response != "add" {
            return;
        }
        let Some(h) = clean_host(&host.text()) else { return };
        let u = user.text().trim().to_string();
        let mut entries: Vec<(String, String)> =
            logins_of(&p2.settings).into_iter().filter(|(eh, _)| eh != &h).collect();
        entries.push((h.clone(), u.clone()));
        let _ = p2.settings.set_value("site-logins", &entries.to_variant());
        p2.pending.borrow_mut().push(SecretChange::SiteLogin {
            host: h,
            user: u,
            password: password.text().to_string(),
        });
        refresh();
    });
    alert.present(Some(&p.window));
}

fn browser_page(p: &Rc<Parts>) -> gtk::Widget {
    let mut children: Vec<gtk::Widget> =
        vec![hint(&gettext("Downloads you start in Chrome, Chromium, Brave, Edge, Vivaldi or Firefox open in Ferry."))];
    if browser::in_flatpak() {
        children.push(hint(&gettext("Run this command once in a terminal:")));
        let command = gtk::Label::builder()
            .label(browser::FLATPAK_SETUP_COMMAND)
            .selectable(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::Char)
            .xalign(0.0)
            .build();
        command.add_css_class("monospace");
        let copy = gtk::Button::builder()
            .label(gettext("_Copy Command"))
            .use_underline(true)
            .halign(gtk::Align::Start)
            .build();
        copy.connect_clicked(|b| b.clipboard().set_text(browser::FLATPAK_SETUP_COMMAND));
        children.push(command.upcast());
        children.push(copy.upcast());
    } else {
        let status = gtk::Label::builder().label(browser_status()).xalign(0.0).wrap(true).build();
        let setup =
            gtk::Button::builder().label(gettext("_Set Up")).use_underline(true).halign(gtk::Align::Start).build();
        let l = status.clone();
        setup.connect_clicked(move |_| {
            let message = match browser::install() {
                Ok(browsers) if browsers.is_empty() => gettext("No supported browser was found"),
                Ok(_) => gettext("Done. Now add the Ferry extension to your browser."),
                // Translators: the placeholder is a technical error message
                Err(e) => fill(&gettext("Setup failed: {}"), &[&e.to_string()]),
            };
            l.set_label(&format!("{}\n{message}", browser_status()));
        });
        children.push(status.upcast());
        children.push(setup.upcast());
    }
    let link = gtk::LinkButton::builder()
        .uri(config::EXTENSION_HELP)
        .label(gettext("How to get the browser extension"))
        .halign(gtk::Align::Start)
        .build();
    children.push(link.upcast());
    page(
        "web-browser-symbolic",
        &gettext("Browser"),
        &[
            frame(&gettext("Browser Connection"), &children),
            frame(
                &gettext("Downloads From the Browser"),
                &[check(
                    &p.settings,
                    "browser-confirm",
                    &gettext("Ask before downloading (show the Add Download window)"),
                )
                .upcast()],
            ),
        ],
    )
}

fn videos_page(p: &Rc<Parts>) -> gtk::Widget {
    let ytdlp = gtk::Label::builder().xalign(0.0).wrap(true).build();
    let deno = gtk::Label::builder().xalign(0.0).wrap(true).build();
    let ffmpeg = gtk::Label::builder().xalign(0.0).wrap(true).build();
    let result = gtk::Label::builder().xalign(0.0).wrap(true).build();
    result.add_css_class("dimmed");
    let button = gtk::Button::builder().label(gettext("_Set Up")).use_underline(true).halign(gtk::Align::Start).build();
    let refresh = {
        let (ytdlp, deno, ffmpeg, button) = (ytdlp.clone(), deno.clone(), ffmpeg.clone(), button.clone());
        Rc::new(move || {
            let (ytdlp, deno, ffmpeg, button) = (ytdlp.clone(), deno.clone(), ffmpeg.clone(), button.clone());
            glib::spawn_future_local(async move {
                let status = crate::video_tools::status().await;
                ytdlp.set_label(&status.ytdlp);
                deno.set_label(&status.deno);
                ffmpeg.set_label(&status.ffmpeg);
                button.set_label(&if status.ytdlp_ready { gettext("_Update") } else { gettext("_Set Up") });
            });
        })
    };
    refresh();
    let (f, r) = (p.ferry.clone(), result.clone());
    button.connect_clicked(move |b| {
        let (r, refresh) = (r.clone(), refresh.clone());
        crate::video_tools::install(&f, b, move |text| {
            r.set_label(text);
            refresh();
        });
    });
    page(
        "video-x-generic-symbolic",
        &gettext("Videos"),
        &[
            frame(
                "yt-dlp",
                &[hint(&gettext("Fetches the video on a page: YouTube and many other sites.")), ytdlp.upcast()],
            ),
            frame(
                "Deno",
                &[
                    hint(&gettext("Runs YouTube’s player code for yt-dlp, so all of YouTube’s formats are offered.")),
                    deno.upcast(),
                    hint(&gettext("Setting up downloads yt-dlp and Deno, about 80 MB.")),
                    button.upcast(),
                    result.upcast(),
                ],
            ),
            frame("ffmpeg", &[hint(&gettext("Joins the best video with the best sound.")), ffmpeg.upcast()]),
        ],
    )
}

fn browser_status() -> String {
    let set_up = browser::installed_browsers();
    if set_up.is_empty() {
        gettext("Not set up")
    } else {
        // Translators: followed by a list of browser names
        fill(&gettext("Set up for {}"), &[&set_up.join(", ")])
    }
}

fn appearance_page(p: &Rc<Parts>) -> gtk::Widget {
    let s = &p.settings;
    let modern = gtk::CheckButton::builder().label(gettext("Modern: a sidebar and a compact header")).build();
    let classic = gtk::CheckButton::builder()
        .label(gettext("Classic: a menu bar, a large toolbar and a status bar"))
        .group(&modern)
        .build();
    if s.string("interface-style") == "classic" {
        classic.set_active(true);
    } else {
        modern.set_active(true);
    }
    for (button, value) in [(&modern, "modern"), (&classic, "classic")] {
        let st = s.clone();
        button.connect_toggled(move |b| {
            if b.is_active() {
                let _ = st.set_string("interface-style", value);
            }
        });
    }

    let mut names = vec![gettext("System language")];
    names.extend(LANGUAGES.iter().map(|(_, name)| name.to_string()));
    let model = gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let language = gtk::DropDown::builder().model(&model).valign(gtk::Align::Center).build();
    let current = s.string("language");
    language.set_selected(LANGUAGES.iter().position(|(c, _)| *c == current.as_str()).map_or(0, |i| i + 1) as u32);
    let st = s.clone();
    language.connect_selected_notify(move |d| {
        let code = match d.selected() {
            0 => "",
            i => LANGUAGES.get(i as usize - 1).map_or("", |(c, _)| *c),
        };
        let _ = st.set_string("language", code);
    });

    page(
        "applications-graphics-symbolic",
        &gettext("Appearance"),
        &[
            frame(&gettext("Window Layout"), &[modern.upcast(), classic.upcast()]),
            frame(
                &gettext("Colors"),
                &[form(&[(
                    &gettext("Style:"),
                    choice(
                        s,
                        "color-scheme",
                        &["default", "light", "dark"],
                        &[gettext("Follow system"), gettext("Light"), gettext("Dark")],
                    )
                    .upcast(),
                )])],
            ),
            frame(
                &gettext("Language"),
                &[
                    form(&[(&gettext("Language:"), language.upcast())]),
                    hint(&gettext("Takes effect when Ferry starts again.")),
                ],
            ),
        ],
    )
}
