//! Appearance: light or dark style, the speed in the window title, the language.

use adw::prelude::*;
use gettextrs::gettext;

use super::{choice_row, switch_row};
use crate::application::Ferry;
use crate::language::LANGUAGES;

pub fn page(ferry: &Ferry, dialog: &adw::PreferencesDialog) -> adw::PreferencesPage {
    let s = ferry.settings();
    let page = adw::PreferencesPage::builder()
        .title(gettext("Appearance"))
        .icon_name("applications-graphics-symbolic")
        .build();
    let style = adw::PreferencesGroup::builder().title(gettext("Style")).build();
    style.add(&choice_row(
        s,
        "color-scheme",
        &gettext("Style"),
        &["default", "light", "dark"],
        &[gettext("Follow System"), gettext("Light"), gettext("Dark")],
    ));
    style.add(&choice_row(
        s,
        "interface-style",
        &gettext("Window Layout"),
        &["modern", "classic"],
        &[gettext("Modern"), gettext("Classic")],
    ));
    style.add(&switch_row(
        s,
        "speed-in-title",
        &gettext("Show Total Speed in the Window Title"),
        Some(&gettext("Visible in the taskbar and the window switcher")),
    ));
    page.add(&style);
    page.add(&language_group(ferry, dialog));
    page
}

/// The language: the system's or one of the translations, by its own name. Applies after a restart.
fn language_group(ferry: &Ferry, dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let s = ferry.settings().clone();
    let group = adw::PreferencesGroup::builder().title(gettext("Language")).build();
    let mut names = vec![gettext("System Language")];
    names.extend(LANGUAGES.iter().map(|(_, name)| name.to_string()));
    let model = gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let row = adw::ComboRow::builder()
        .use_markup(false)
        .title(gettext("Language"))
        .subtitle(gettext("Takes effect when Ferry starts again"))
        .model(&model)
        .build();
    let current = s.string("language");
    row.set_selected(LANGUAGES.iter().position(|(c, _)| *c == current.as_str()).map_or(0, |i| i + 1) as u32);
    let dialog = dialog.clone();
    row.connect_selected_notify(move |row| {
        let code = match row.selected() {
            0 => "",
            i => LANGUAGES.get(i as usize - 1).map_or("", |(c, _)| *c),
        };
        if s.string("language") == code {
            return;
        }
        let _ = s.set_string("language", code);
        let toast = adw::Toast::builder()
            .title(gettext("The new language is used after a restart"))
            .button_label(gettext("_Restart Now"))
            .action_name("app.restart")
            .timeout(0)
            .build();
        dialog.add_toast(toast);
    });
    group.add(&row);
    group
}
