//! Site rules in the app: how they are stored (JSON in the `site-rules` setting, so the classic options window can
//! apply or drop them with the rest), the window that edits one, and the list in the preferences.

use std::rc::Rc;

use adw::prelude::*;
use ferry_core::engine::{Proxy, ProxyKind};
use ferry_core::{SiteRule, rules};
use gettextrs::{gettext, ngettext};
use gtk::gio;
use serde::{Deserialize, Serialize};

use crate::config;
use crate::format::fill;

const KEY: &str = "site-rules";

/// Browser identity choices: stored value and label. "" keeps the general setting.
fn identities() -> [(&'static str, String); 5] {
    [
        ("", gettext("General Setting")),
        ("ferry", "Ferry".to_string()),
        ("firefox", "Firefox".to_string()),
        ("chrome", "Chrome".to_string()),
        ("custom", gettext("Custom")),
    ]
}

/// Proxy choices: stored value and label. "" keeps the general setting.
fn proxies() -> [(&'static str, String); 4] {
    [
        ("", gettext("General Setting")),
        ("direct", gettext("No Proxy")),
        ("network", gettext("Network Proxy")),
        ("custom", gettext("Other Server")),
    ]
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRule {
    pub pattern: String,
    #[serde(default)]
    pub identity: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user_agent: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    /// 0 = the general setting.
    #[serde(default)]
    pub connections: u32,
    #[serde(default)]
    pub proxy: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proxy_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proxy_host: String,
    #[serde(default)]
    pub proxy_port: u16,
}

impl StoredRule {
    /// The engine's rule. `network` is the manual proxy server from the network settings, if one is filled in.
    pub fn to_core(&self, network: Option<&Proxy>) -> Option<SiteRule> {
        let pattern = rules::clean_pattern(&self.pattern)?;
        let user_agent = match self.identity.as_str() {
            "ferry" => Some(ferry_core::Settings::default().user_agent),
            "firefox" => Some(config::FIREFOX_USER_AGENT.to_string()),
            "chrome" => Some(config::CHROME_USER_AGENT.to_string()),
            "custom" => Some(self.user_agent.trim().to_string()).filter(|a| !a.is_empty()),
            _ => None,
        };
        // A proxy the rule asks for but that is not filled in must fail the download, not go direct: an empty host
        // is refused by the engine.
        let unset =
            || Proxy::Manual { kind: ProxyKind::Http, host: String::new(), port: 1, username: None, password: None };
        let proxy = match self.proxy.as_str() {
            "direct" => Some(Proxy::None),
            "network" => Some(network.cloned().unwrap_or_else(unset)),
            "custom" => Some(Proxy::Manual {
                kind: if self.proxy_type == "socks5" { ProxyKind::Socks5 } else { ProxyKind::Http },
                host: self.proxy_host.trim().to_string(),
                port: self.proxy_port.max(1),
                username: None,
                password: None,
            }),
            _ => None,
        };
        let headers = self.headers.iter().filter(|(n, _)| rules::header_allowed(n)).cloned().collect();
        Some(SiteRule {
            pattern,
            user_agent,
            headers,
            connections: (self.connections > 0).then(|| self.connections.min(32) as usize),
            proxy,
        })
    }

    /// One line for the lists: what the rule changes.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some((_, label)) = identities().into_iter().find(|(v, _)| !v.is_empty() && *v == self.identity) {
            // Translators: a site rule summary item, the placeholder is a browser name
            parts.push(fill(&gettext("as {}"), &[&label]));
        }
        if !self.headers.is_empty() {
            let n = self.headers.len();
            // Translators: a site rule summary item
            parts.push(fill(&ngettext("{} header", "{} headers", n as u32), &[&n.to_string()]));
        }
        if self.connections > 0 {
            // Translators: a site rule summary item
            parts.push(fill(
                &ngettext("{} connection", "{} connections", self.connections),
                &[&self.connections.to_string()],
            ));
        }
        match self.proxy.as_str() {
            "direct" => parts.push(gettext("no proxy")),
            "network" | "custom" => parts.push(gettext("own proxy")),
            _ => {}
        }
        if parts.is_empty() { gettext("Changes nothing yet") } else { parts.join(" · ") }
    }
}

pub fn load(settings: &gio::Settings) -> Vec<StoredRule> {
    serde_json::from_str(&settings.string(KEY)).unwrap_or_default()
}

pub fn save(settings: &gio::Settings, rules: &[StoredRule]) {
    if let Ok(json) = serde_json::to_string(rules) {
        let _ = settings.set_string(KEY, &json);
    }
}

fn headers_text(headers: &[(String, String)]) -> String {
    headers.iter().map(|(n, v)| format!("{n}: {v}")).collect::<Vec<_>>().join("\n")
}

/// The window that edits rule `index` (or adds one when `None`). `done` runs after the rules were saved.
pub fn edit(parent: &impl IsA<gtk::Widget>, settings: &gio::Settings, index: Option<usize>, done: Rc<dyn Fn()>) {
    let all = load(settings);
    let rule = index.and_then(|i| all.get(i).cloned()).unwrap_or_default();

    let pattern = adw::EntryRow::builder().use_markup(false).title(gettext("Site, for Example example.com")).build();
    pattern.set_text(&rule.pattern);
    let site = adw::PreferencesGroup::builder()
        .description(gettext(
            "example.com also covers the sites under it, such as cdn.example.com; *.example.com covers only those.",
        ))
        .build();
    site.add(&pattern);

    let identity_labels: Vec<String> = identities().into_iter().map(|(_, l)| l).collect();
    let identity = adw::ComboRow::builder()
        .use_markup(false)
        .title(gettext("Identify As"))
        .model(&gtk::StringList::new(&identity_labels.iter().map(String::as_str).collect::<Vec<_>>()))
        .build();
    identity.set_selected(identities().iter().position(|(v, _)| *v == rule.identity).unwrap_or(0) as u32);
    let agent = adw::EntryRow::builder().use_markup(false).title(gettext("Custom User Agent")).build();
    agent.set_text(&rule.user_agent);
    let connections = adw::SpinRow::with_range(0.0, 32.0, 1.0);
    connections.set_title(&gettext("Connections per Download"));
    connections.set_subtitle(&gettext("0 keeps the general setting"));
    connections.set_value(rule.connections.min(32) as f64);
    let requests = adw::PreferencesGroup::builder().title(gettext("Requests")).build();
    requests.add(&identity);
    requests.add(&agent);
    requests.add(&connections);

    let headers = gtk::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .height_request(84)
        .accepts_tab(false)
        .build();
    headers.buffer().set_text(&headers_text(&rule.headers));
    headers.update_property(&[gtk::accessible::Property::Label(&gettext("Extra Headers"))]);
    let headers_frame = gtk::Frame::builder().child(&headers).build();
    headers_frame.add_css_class("card");
    let headers_error = gtk::Label::builder().xalign(0.0).wrap(true).visible(false).build();
    headers_error.add_css_class("error");
    headers_error.add_css_class("caption");
    let headers_group = adw::PreferencesGroup::builder()
        .title(gettext("Extra Headers"))
        .description(gettext(
            "One per line, as Name: value, for example Referer: https://example.com/. They replace headers of the same name, also those from the browser.",
        ))
        .build();
    headers_group.add(&headers_frame);
    headers_group.add(&headers_error);

    let proxy_labels: Vec<String> = proxies().into_iter().map(|(_, l)| l).collect();
    let proxy = adw::ComboRow::builder()
        .use_markup(false)
        .title(gettext("Proxy"))
        .model(&gtk::StringList::new(&proxy_labels.iter().map(String::as_str).collect::<Vec<_>>()))
        .build();
    proxy.set_selected(proxies().iter().position(|(v, _)| *v == rule.proxy).unwrap_or(0) as u32);
    let network_missing = settings.string("proxy-host").trim().is_empty();
    let proxy_type = adw::ComboRow::builder()
        .use_markup(false)
        .title(gettext("Type"))
        .model(&gtk::StringList::new(&["HTTP", "SOCKS5"]))
        .build();
    proxy_type.set_selected(u32::from(rule.proxy_type == "socks5"));
    let proxy_host = adw::EntryRow::builder().use_markup(false).title(gettext("Server")).build();
    proxy_host.set_text(&rule.proxy_host);
    let proxy_port = adw::SpinRow::with_range(1.0, 65535.0, 1.0);
    proxy_port.set_title(&gettext("Port"));
    proxy_port.set_value(if rule.proxy_port == 0 { 8080.0 } else { rule.proxy_port as f64 });
    let proxy_group = adw::PreferencesGroup::builder().title(gettext("Proxy")).build();
    proxy_group.add(&proxy);
    proxy_group.add(&proxy_type);
    proxy_group.add(&proxy_host);
    proxy_group.add(&proxy_port);

    let page = adw::PreferencesPage::new();
    page.add(&site);
    page.add(&requests);
    page.add(&headers_group);
    page.add(&proxy_group);

    let save_button = gtk::Button::builder().label(gettext("_Save")).use_underline(true).build();
    save_button.add_css_class("suggested-action");
    let cancel = gtk::Button::builder().label(gettext("_Cancel")).use_underline(true).build();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&save_button);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&page));
    let dialog = adw::Dialog::builder()
        .title(if index.is_some() { gettext("Site Rule") } else { gettext("New Site Rule") })
        .content_width(480)
        .content_height(640)
        .child(&view)
        .build();
    dialog.set_default_widget(Some(&save_button));

    // What the fields say, if it can be saved.
    let read = {
        let (pattern, identity, agent, connections, headers, proxy, proxy_type, proxy_host, proxy_port) = (
            pattern.clone(),
            identity.clone(),
            agent.clone(),
            connections.clone(),
            headers.clone(),
            proxy.clone(),
            proxy_type.clone(),
            proxy_host.clone(),
            proxy_port.clone(),
        );
        let (headers_error, all) = (headers_error.clone(), all.clone());
        Rc::new(move || -> Option<StoredRule> {
            let clean = rules::clean_pattern(&pattern.text());
            let taken = clean
                .as_ref()
                .is_some_and(|c| all.iter().enumerate().any(|(i, r)| Some(i) != index && r.pattern == *c));
            set_error(&pattern, clean.is_none() && !pattern.text().trim().is_empty() || taken);
            if taken {
                pattern.set_tooltip_text(Some(&gettext("There is already a rule for this site")));
            } else {
                pattern.set_tooltip_text(None);
            }
            let identity_value = identities()[identity.selected() as usize % 5].0.to_string();
            agent.set_visible(identity_value == "custom");
            let proxy_value = proxies()[proxy.selected() as usize % 4].0.to_string();
            proxy.set_subtitle(&match proxy_value.as_str() {
                "network" if network_missing => gettext("No proxy server is filled in in the network settings yet"),
                "network" => gettext("The proxy server filled in in the network settings"),
                _ => String::new(),
            });
            for w in [proxy_type.upcast_ref::<gtk::Widget>(), proxy_host.upcast_ref(), proxy_port.upcast_ref()] {
                w.set_visible(proxy_value == "custom");
            }
            let buffer = headers.buffer();
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            let parsed = rules::parse_headers(&text);
            match &parsed {
                Err(line) => {
                    let name = text.lines().nth(line - 1).and_then(|l| l.split_once(':')).map(|(n, _)| n.trim());
                    let message = match name.filter(|n| rules::header_reserved(n)) {
                        // Translators: the placeholders are a line number and a header name such as Range
                        Some(name) => fill(
                            &gettext("Line {}: Ferry sets {} itself, so a rule cannot change it"),
                            &[&line.to_string(), name],
                        ),
                        // Translators: the placeholder is a line number
                        None => {
                            fill(&gettext("Line {} is not a header Ferry can send (Name: value)"), &[&line.to_string()])
                        }
                    };
                    headers_error.set_label(&message);
                    headers_error.set_visible(true);
                }
                Ok(_) => headers_error.set_visible(false),
            }
            let agent_ok = identity_value != "custom" || !agent.text().trim().is_empty();
            let host_ok = proxy_value != "custom" || !proxy_host.text().trim().is_empty();
            let pattern = clean.filter(|_| !taken)?;
            let headers = parsed.ok()?;
            (agent_ok && host_ok).then(|| StoredRule {
                pattern,
                user_agent: if identity_value == "custom" { agent.text().trim().to_string() } else { String::new() },
                identity: identity_value,
                headers,
                connections: connections.value() as u32,
                proxy_type: if proxy_value == "custom" && proxy_type.selected() == 1 {
                    "socks5".into()
                } else if proxy_value == "custom" {
                    "http".into()
                } else {
                    String::new()
                },
                proxy_host: if proxy_value == "custom" { proxy_host.text().trim().to_string() } else { String::new() },
                proxy_port: if proxy_value == "custom" { proxy_port.value() as u16 } else { 0 },
                proxy: proxy_value,
            })
        })
    };
    let check = {
        let (read, save_button) = (read.clone(), save_button.clone());
        Rc::new(move || save_button.set_sensitive(read().is_some()))
    };
    check();
    for row in [&pattern, &agent, &proxy_host] {
        let c = check.clone();
        row.connect_changed(move |_| c());
    }
    for row in [&identity, &proxy] {
        let c = check.clone();
        row.connect_selected_notify(move |_| c());
    }
    {
        let c = check.clone();
        headers.buffer().connect_changed(move |_| c());
    }
    {
        let d = dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
    }
    {
        let (d, settings) = (dialog.clone(), settings.clone());
        save_button.connect_clicked(move |_| {
            let Some(new) = read() else { return };
            let mut all = load(&settings);
            match index.filter(|i| *i < all.len()) {
                Some(i) => all[i] = new,
                None => all.push(new),
            }
            save(&settings, &all);
            done();
            d.close();
        });
    }
    dialog.present(Some(parent));
    dialog.set_focus(Some(&pattern));
}

fn set_error(row: &impl IsA<gtk::Widget>, bad: bool) {
    if bad {
        row.add_css_class("error");
    } else {
        row.remove_css_class("error");
    }
}

/// Asks before deleting rule `index`.
pub fn confirm_delete(parent: &impl IsA<gtk::Widget>, settings: &gio::Settings, index: usize, done: Rc<dyn Fn()>) {
    let Some(rule) = load(settings).get(index).cloned() else { return };
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Delete Site Rule?"))
        // Translators: the placeholder is a site such as example.com
        .body(fill(&gettext("Downloads from {} use the general settings again."), &[&rule.pattern]))
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("delete", &gettext("_Delete"))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let settings = settings.clone();
    dialog.connect_response(None, move |_, response| {
        if response != "delete" {
            return;
        }
        let mut all = load(&settings);
        if index < all.len() && all[index] == rule {
            all.remove(index);
            save(&settings, &all);
        }
        done();
    });
    dialog.present(Some(parent));
}

/// The "Site Rules" group of the preferences: one row per rule (click to edit), add and delete buttons.
pub fn group(settings: &gio::Settings, dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Site Rules"))
        .description(gettext(
            "Settings for the downloads from one site: how Ferry identifies itself, extra headers, connections and proxy.",
        ))
        .build();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").valign(gtk::Align::Center).build();
    add.add_css_class("flat");
    add.set_tooltip_text(Some(&gettext("Add Site Rule")));
    add.update_property(&[gtk::accessible::Property::Label(&gettext("Add Site Rule"))]);
    group.set_header_suffix(Some(&add));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    group.add(&list);

    fill_rows(settings, &list, dialog);
    let (s, d, l) = (settings.clone(), dialog.clone(), list.clone());
    add.connect_clicked(move |_| edit(&d, &s, None, refresher(&s, &l, &d)));
    group
}

/// A callback that redraws the rows after a change.
fn refresher(settings: &gio::Settings, list: &gtk::ListBox, dialog: &adw::PreferencesDialog) -> Rc<dyn Fn()> {
    let (s, l, d) = (settings.clone(), list.clone(), dialog.clone());
    Rc::new(move || fill_rows(&s, &l, &d))
}

fn fill_rows(settings: &gio::Settings, list: &gtk::ListBox, dialog: &adw::PreferencesDialog) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let all = load(settings);
    if all.is_empty() {
        let row = adw::ActionRow::builder().use_markup(false).title(gettext("No site rules yet")).build();
        row.add_css_class("dim-label");
        list.append(&row);
    }
    for (i, rule) in all.iter().enumerate() {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&rule.pattern)
            .subtitle(rule.summary())
            .activatable(true)
            .build();
        let remove = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).build();
        remove.add_css_class("flat");
        // Translators: the placeholder is a site such as example.com
        let label = fill(&gettext("Delete the rule for {}"), &[&rule.pattern]);
        remove.set_tooltip_text(Some(&label));
        remove.update_property(&[gtk::accessible::Property::Label(&label)]);
        row.add_suffix(&remove);
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let (s, d, l) = (settings.clone(), dialog.clone(), list.clone());
        remove.connect_clicked(move |_| confirm_delete(&d, &s, i, refresher(&s, &l, &d)));
        let (s, d, l) = (settings.clone(), dialog.clone(), list.clone());
        row.connect_activated(move |_| edit(&d, &s, Some(i), refresher(&s, &l, &d)));
        list.append(&row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_rules_become_engine_rules() {
        let stored = StoredRule {
            pattern: "Files.Example.com".into(),
            identity: "custom".into(),
            user_agent: " Agent/1 ".into(),
            headers: vec![("Referer".into(), "x".into()), ("Range".into(), "bytes=0-".into())],
            connections: 40,
            proxy: "custom".into(),
            proxy_type: "socks5".into(),
            proxy_host: " 10.0.0.2 ".into(),
            proxy_port: 1080,
        };
        let rule = stored.to_core(None).unwrap();
        assert_eq!(rule.pattern, "files.example.com");
        assert_eq!(rule.user_agent.as_deref(), Some("Agent/1"));
        assert_eq!(rule.headers, vec![("Referer".to_string(), "x".to_string())]);
        assert_eq!(rule.connections, Some(32));
        assert!(
            matches!(rule.proxy, Some(Proxy::Manual { kind: ProxyKind::Socks5, ref host, port: 1080, .. }) if host == "10.0.0.2")
        );
        assert!(StoredRule { pattern: "not a host".into(), ..Default::default() }.to_core(None).is_none());
    }

    #[test]
    fn a_missing_network_proxy_is_not_a_direct_connection() {
        let stored = StoredRule { pattern: "a.example".into(), proxy: "network".into(), ..Default::default() };
        assert!(matches!(stored.to_core(None).unwrap().proxy, Some(Proxy::Manual { ref host, .. }) if host.is_empty()));
        assert_eq!(StoredRule { pattern: "a.example".into(), ..Default::default() }.to_core(None).unwrap().proxy, None);
    }

    #[test]
    fn json_round_trip_keeps_rules() {
        let rules = vec![StoredRule { pattern: "a.example".into(), connections: 2, ..Default::default() }];
        let json = serde_json::to_string(&rules).unwrap();
        assert_eq!(serde_json::from_str::<Vec<StoredRule>>(&json).unwrap(), rules);
    }
}
