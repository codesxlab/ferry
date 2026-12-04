//! Browser: connecting Ferry to the browser extension (native messaging).

use adw::prelude::*;
use gettextrs::gettext;
use gtk::gio;

use crate::browser;
use crate::config;
use crate::format::fill;

pub fn page(dialog: &adw::PreferencesDialog) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder().title(gettext("Browser")).icon_name("web-browser-symbolic").build();
    // Browser
    let browser_group = adw::PreferencesGroup::builder()
        .title(gettext("Browser"))
        .description(gettext("Downloads you start in Chrome, Chromium, Brave, Edge, Vivaldi or Firefox open in Ferry."))
        .build();
    let setup = adw::ActionRow::builder().use_markup(false).title(gettext("Browser Connection")).build();
    if browser::in_flatpak() {
        // The sandbox may not write browser settings: the user runs a one-line command on the host once.
        setup.set_subtitle(&gettext("Run this command once in a terminal"));
        let copy = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text(gettext("Copy Command"))
            .valign(gtk::Align::Center)
            .build();
        copy.add_css_class("flat");
        copy.update_property(&[gtk::accessible::Property::Label(&gettext("Copy Command"))]);
        setup.add_suffix(&copy);
        setup.set_activatable_widget(Some(&copy));
        let d = dialog.clone();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(browser::FLATPAK_SETUP_COMMAND);
            d.add_toast(adw::Toast::new(&gettext("Command copied. Paste it into a terminal and press Enter.")));
        });
        let command = gtk::Label::builder()
            .label(browser::FLATPAK_SETUP_COMMAND)
            .selectable(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::Char)
            .xalign(0.0)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        command.add_css_class("monospace");
        let command_row = gtk::ListBoxRow::builder().child(&command).activatable(false).build();
        browser_group.add(&setup);
        browser_group.add(&command_row);
    } else {
        setup.set_subtitle(&browser_status());
        let setup_button =
            gtk::Button::builder().label(gettext("_Set Up")).use_underline(true).valign(gtk::Align::Center).build();
        setup.add_suffix(&setup_button);
        setup.set_activatable_widget(Some(&setup_button));
        let (row, d) = (setup.clone(), dialog.clone());
        setup_button.connect_clicked(move |_| {
            let message = match browser::install() {
                Ok(browsers) if browsers.is_empty() => gettext("No supported browser was found"),
                Ok(_) => gettext("Done. Now add the Ferry extension to your browser."),
                // Translators: the placeholder is a technical error message
                Err(e) => fill(&gettext("Setup failed: {}"), &[&e.to_string()]),
            };
            row.set_subtitle(&browser_status());
            d.add_toast(adw::Toast::new(&message));
        });
        browser_group.add(&setup);
    }
    let extension = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("Get the Browser Extension"))
        .subtitle(gettext("Installation steps on the project page"))
        .activatable(true)
        .build();
    extension.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    let d = dialog.clone();
    extension.connect_activated(move |_| {
        let parent = d.root().and_downcast::<gtk::Window>();
        gtk::UriLauncher::new(config::EXTENSION_HELP).launch(parent.as_ref(), gio::Cancellable::NONE, |_| {});
    });
    browser_group.add(&extension);

    page.add(&browser_group);
    page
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
