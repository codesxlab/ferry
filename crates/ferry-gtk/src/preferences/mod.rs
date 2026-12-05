//! Preferences, one page per topic: general behaviour, downloads and file types, connections, network (proxy and
//! site logins), the browser connection, and appearance.

mod appearance;
mod browser;
mod connections;
mod downloads;
mod general;
mod network;

use adw::prelude::*;
use gtk::gio;

use crate::application::Ferry;

pub fn show(ferry: &Ferry) {
    let dialog = adw::PreferencesDialog::new();
    dialog.set_search_enabled(true);
    dialog.add(&general::page(ferry));
    dialog.add(&downloads::page(ferry, &dialog));
    dialog.add(&connections::page(ferry));
    dialog.add(&network::page(ferry, &dialog));
    dialog.add(&browser::page(&dialog));
    dialog.add(&appearance::page(ferry, &dialog));
    dialog.present(ferry.window().map(|w| w.window().clone()).as_ref());
}

/// A combo row bound to a string setting with fixed choices (`values[i]` is shown as `labels[i]`).
fn choice_row(
    settings: &gio::Settings,
    key: &str,
    title: &str,
    values: &'static [&'static str],
    labels: &[String],
) -> adw::ComboRow {
    let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
    let row = adw::ComboRow::builder().use_markup(false).title(title).model(&model).build();
    let current = settings.string(key);
    row.set_selected(values.iter().position(|v| *v == current.as_str()).unwrap_or(0) as u32);
    let (s, k) = (settings.clone(), key.to_string());
    row.connect_selected_notify(move |row| {
        if let Some(value) = values.get(row.selected() as usize) {
            let _ = s.set_string(&k, value);
        }
    });
    row
}

fn switch_row(settings: &gio::Settings, key: &str, title: &str, subtitle: Option<&str>) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().use_markup(false).title(title).build();
    if let Some(sub) = subtitle {
        row.set_subtitle(sub);
    }
    settings.bind(key, &row, "active").build();
    row
}

fn spin_row(settings: &gio::Settings, key: &str, title: &str, subtitle: &str, range: (f64, f64, f64)) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(range.0, range.1, range.2);
    row.set_use_markup(false);
    row.set_title(title);
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    settings.bind(key, &row, "value").build();
    row
}
