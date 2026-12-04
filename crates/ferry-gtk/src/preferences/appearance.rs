//! Appearance: light or dark style, the speed in the window title.

use adw::prelude::*;
use gettextrs::gettext;

use super::{choice_row, switch_row};
use crate::application::Ferry;

pub fn page(ferry: &Ferry) -> adw::PreferencesPage {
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
    style.add(&switch_row(
        s,
        "speed-in-title",
        &gettext("Show Total Speed in the Window Title"),
        Some(&gettext("Visible in the taskbar and the window switcher")),
    ));
    page.add(&style);
    page
}
