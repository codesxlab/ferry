//! Connections: per download, retries, timeouts, speed limits and how Ferry introduces itself.

use adw::prelude::*;
use gettextrs::gettext;

use super::{choice_row, spin_row};
use crate::application::Ferry;

pub fn page(ferry: &Ferry) -> adw::PreferencesPage {
    let s = ferry.settings();
    let page = adw::PreferencesPage::builder()
        .title(gettext("Connections"))
        .icon_name("network-transmit-receive-symbolic")
        .build();

    let conns = adw::PreferencesGroup::builder().title(gettext("Connections")).build();
    conns.add(&spin_row(
        s,
        "connections",
        &gettext("Connections per Download"),
        &gettext("More connections are faster on most servers; each download can also be changed while it runs"),
        (1.0, 32.0, 1.0),
    ));
    conns.add(&spin_row(
        s,
        "max-retries",
        &gettext("Retries"),
        &gettext("Attempts per part without progress before a download fails"),
        (1.0, 50.0, 1.0),
    ));
    conns.add(&spin_row(
        s,
        "retry-delay",
        &gettext("First Retry After (Seconds)"),
        &gettext("Doubles with each retry, up to 30 seconds"),
        (1.0, 60.0, 1.0),
    ));
    conns.add(&spin_row(
        s,
        "timeout",
        &gettext("Timeout (Seconds)"),
        &gettext("A connection without data for this long is opened again"),
        (5.0, 300.0, 5.0),
    ));
    page.add(&conns);

    let speed = adw::PreferencesGroup::builder().title(gettext("Speed")).build();
    let limit = adw::ExpanderRow::builder()
        .use_markup(false)
        .title(gettext("Limit Total Speed"))
        .show_enable_switch(true)
        .build();
    s.bind("speed-limit-enabled", &limit, "enable-expansion").build();
    limit.add_row(&spin_row(
        s,
        "speed-limit",
        &gettext("Maximum Speed (KB/s)"),
        &gettext("For all downloads together"),
        (64.0, 1_000_000.0, 64.0),
    ));
    speed.add(&limit);
    speed.add(&spin_row(
        s,
        "speed-limit-per-download",
        &gettext("Limit per Download (KB/s)"),
        &gettext("For each new download; 0 means no limit"),
        (0.0, 1_000_000.0, 64.0),
    ));
    page.add(&speed);

    let id = adw::PreferencesGroup::builder()
        .title(gettext("Identification"))
        .description(gettext("Some servers only serve files to browsers. Downloads from the browser extension always use the browser’s own identification."))
        .build();
    let agent = choice_row(
        s,
        "user-agent",
        &gettext("Identify As"),
        &["ferry", "firefox", "chrome", "custom"],
        &["Ferry".to_string(), "Firefox".to_string(), "Chrome".to_string(), gettext("Custom")],
    );
    let custom =
        adw::EntryRow::builder().use_markup(false).title(gettext("Custom User Agent")).show_apply_button(true).build();
    custom.set_text(&s.string("user-agent-custom"));
    let st = s.clone();
    custom.connect_apply(move |e| {
        let _ = st.set_string("user-agent-custom", e.text().trim());
    });
    let c = custom.clone();
    let update = move |a: &adw::ComboRow| c.set_visible(a.selected() == 3);
    update(&agent);
    agent.connect_selected_notify(update);
    id.add(&agent);
    id.add(&custom);
    page.add(&id);
    page
}
