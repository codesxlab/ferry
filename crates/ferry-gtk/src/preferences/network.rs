//! Network: the proxy, and sites that need a login. Passwords go to the system keyring, never to the settings.

use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use super::{choice_row, spin_row};
use crate::application::Ferry;
use crate::format::fill;
use crate::secrets;

pub fn page(ferry: &Ferry, dialog: &adw::PreferencesDialog) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder().title(gettext("Network")).icon_name("network-wired-symbolic").build();
    page.add(&proxy_group(ferry, dialog));
    page.add(&sites_group(ferry, dialog));
    page.add(&crate::site_rules::group(ferry.settings(), dialog));
    page
}

fn proxy_group(ferry: &Ferry, dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let s = ferry.settings();
    let group = adw::PreferencesGroup::builder().title(gettext("Proxy")).build();
    let mode = choice_row(
        s,
        "proxy-mode",
        &gettext("Proxy"),
        &["none", "system", "manual"],
        &[gettext("No Proxy"), gettext("From the System"), gettext("Manual")],
    );
    mode.set_subtitle(&gettext("“From the system” uses the http_proxy and https_proxy environment variables"));
    let kind = choice_row(s, "proxy-type", &gettext("Type"), &["http", "socks5"], &["HTTP".into(), "SOCKS5".into()]);
    let host = adw::EntryRow::builder().use_markup(false).title(gettext("Server")).show_apply_button(true).build();
    host.set_text(&s.string("proxy-host"));
    let st = s.clone();
    host.connect_apply(move |e| {
        let _ = st.set_string("proxy-host", e.text().trim());
    });
    let port = spin_row(s, "proxy-port", &gettext("Port"), "", (1.0, 65535.0, 1.0));
    let user = adw::EntryRow::builder()
        .use_markup(false)
        .title(gettext("User Name (Optional)"))
        .show_apply_button(true)
        .build();
    user.set_text(&s.string("proxy-user"));
    let st = s.clone();
    user.connect_apply(move |e| {
        let _ = st.set_string("proxy-user", e.text().trim());
    });
    let password =
        adw::PasswordEntryRow::builder().use_markup(false).title(gettext("Password")).show_apply_button(true).build();
    let (f, d) = (ferry.clone(), dialog.clone());
    password.connect_apply(move |e| {
        let secret = e.text().to_string();
        let key = f.proxy_secret_key();
        let (f, d) = (f.clone(), d.clone());
        glib::spawn_future_local(async move {
            let label = gettext("Ferry proxy password");
            let toast = match secrets::store(secrets::PROXY, &key, &label, &secret).await {
                Ok(()) => gettext("Password saved in the keyring"),
                // Translators: the placeholder is a technical error message
                Err(e) => fill(
                    &gettext("The password could not be saved in the keyring ({}); it is used until Ferry quits"),
                    &[&e],
                ),
            };
            f.set_proxy_password(Some(secret));
            d.add_toast(adw::Toast::new(&toast));
        });
        e.set_text("");
    });
    let manual: Rc<Vec<gtk::Widget>> =
        Rc::new(vec![kind.clone().upcast(), host.upcast(), port.upcast(), user.upcast(), password.upcast()]);
    let m = manual.clone();
    let update = move |row: &adw::ComboRow| {
        for w in m.iter() {
            w.set_visible(row.selected() == 2);
        }
    };
    update(&mode);
    mode.connect_selected_notify(update);
    group.add(&mode);
    for w in manual.iter() {
        group.add(w);
    }
    group
}

fn logins(s: &gio::Settings) -> Vec<(String, String)> {
    s.value("site-logins").get::<Vec<(String, String)>>().unwrap_or_default()
}

fn sites_group(ferry: &Ferry, dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Sites With a Login"))
        .description(gettext(
            "Ferry signs in to these sites with the user name and password (HTTP basic login, over HTTPS only). Passwords are kept in your keyring.",
        ))
        .build();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").valign(gtk::Align::Center).build();
    add.add_css_class("flat");
    add.set_tooltip_text(Some(&gettext("Add Site")));
    add.update_property(&[gtk::accessible::Property::Label(&gettext("Add Site"))]);
    group.set_header_suffix(Some(&add));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    group.add(&list);
    refresh(ferry, &list);
    let (f, d, l) = (ferry.clone(), dialog.clone(), list.clone());
    add.connect_clicked(move |_| add_site(&f, &d, &l));
    group
}

fn refresh(ferry: &Ferry, list: &gtk::ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let entries = logins(ferry.settings());
    if entries.is_empty() {
        let row = adw::ActionRow::builder().use_markup(false).title(gettext("No sites yet")).build();
        row.add_css_class("dim-label");
        list.append(&row);
    }
    for (host, user) in entries {
        let row = adw::ActionRow::builder().use_markup(false).title(&host).subtitle(&user).build();
        let remove = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).build();
        remove.add_css_class("flat");
        // Translators: the placeholder is a host name
        let label = fill(&gettext("Remove {}"), &[&host]);
        remove.set_tooltip_text(Some(&label));
        remove.update_property(&[gtk::accessible::Property::Label(&label)]);
        row.add_suffix(&remove);
        let (f, l) = (ferry.clone(), list.clone());
        remove.connect_clicked(move |_| {
            let s = f.settings();
            let kept: Vec<(String, String)> =
                logins(s).into_iter().filter(|(h, u)| !(h == &host && u == &user)).collect();
            let _ = s.set_value("site-logins", &kept.to_variant());
            f.set_site_login(&host, None);
            let key = format!("{user}@{host}");
            glib::spawn_future_local(async move { secrets::delete(secrets::SITE, &key).await });
            refresh(&f, &l);
        });
        list.append(&row);
    }
}

/// Host names only: no scheme, path or port, lower case.
fn clean_host(text: &str) -> Option<String> {
    let t = text.trim().trim_start_matches("https://").trim_start_matches("http://");
    let host = t.split(['/', ':']).next()?.to_ascii_lowercase();
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then_some(host)
}

fn add_site(ferry: &Ferry, dialog: &adw::PreferencesDialog, list: &gtk::ListBox) {
    let host = adw::EntryRow::builder().use_markup(false).title(gettext("Site, for Example files.example.com")).build();
    let user = adw::EntryRow::builder().use_markup(false).title(gettext("User Name")).build();
    let password = adw::PasswordEntryRow::builder().use_markup(false).title(gettext("Password")).build();
    let fields = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    fields.add_css_class("boxed-list");
    fields.append(&host);
    fields.append(&user);
    fields.append(&password);
    let alert = adw::AlertDialog::builder()
        .heading(gettext("Add Site"))
        .extra_child(&fields)
        .default_response("add")
        .close_response("cancel")
        .build();
    alert.add_responses(&[("cancel", &gettext("_Cancel")), ("add", &gettext("_Add"))]);
    alert.set_response_appearance("add", adw::ResponseAppearance::Suggested);
    alert.set_response_enabled("add", false);
    let a = alert.clone();
    let check = {
        let (h, u) = (host.clone(), user.clone());
        move || a.set_response_enabled("add", clean_host(&h.text()).is_some() && !u.text().trim().is_empty())
    };
    let c = check.clone();
    host.connect_changed(move |_| c());
    user.connect_changed(move |_| check());
    let (f, d, l) = (ferry.clone(), dialog.clone(), list.clone());
    alert.connect_response(None, move |_, response| {
        if response != "add" {
            return;
        }
        let Some(h) = clean_host(&host.text()) else { return };
        let u = user.text().trim().to_string();
        let p = password.text().to_string();
        let s = f.settings();
        let mut entries: Vec<(String, String)> = logins(s).into_iter().filter(|(eh, _)| eh != &h).collect();
        entries.push((h.clone(), u.clone()));
        let _ = s.set_value("site-logins", &entries.to_variant());
        f.set_site_login(&h, Some((u.clone(), p.clone())));
        refresh(&f, &l);
        let d = d.clone();
        glib::spawn_future_local(async move {
            // Translators: the placeholder is a host name; shown in keyring tools
            let label = fill(&gettext("Ferry login for {}"), &[&h]);
            if let Err(e) = secrets::store(secrets::SITE, &format!("{u}@{h}"), &label, &p).await {
                // Translators: the placeholder is a technical error message
                let text = fill(
                    &gettext("The password could not be saved in the keyring ({}); it is used until Ferry quits"),
                    &[&e],
                );
                d.add_toast(adw::Toast::new(&text));
            }
        });
    });
    alert.present(Some(dialog));
}
