//! Preferences: folders, speed, notifications and the browser integration.

use adw::prelude::*;
use gettextrs::gettext;
use gtk::gio;

use crate::add_dialog::display_path;
use crate::application::Ferry;
use crate::browser;
use crate::config;
use crate::format::fill;

pub fn show(ferry: &Ferry) {
    let settings = ferry.settings().clone();
    let dialog = adw::PreferencesDialog::new();
    let page = adw::PreferencesPage::builder().title(gettext("General")).icon_name("folder-download-symbolic").build();

    // Downloads
    let downloads = adw::PreferencesGroup::builder().title(gettext("Downloads")).build();
    let folder = adw::ActionRow::builder().title(gettext("Download Folder")).build();
    folder.set_subtitle(&display_path(&ferry.dest_dirs().default));
    let change =
        gtk::Button::builder().label(gettext("_Change…")).use_underline(true).valign(gtk::Align::Center).build();
    folder.add_suffix(&change);
    folder.set_activatable_widget(Some(&change));
    let (f, s, row) = (ferry.clone(), settings.clone(), folder.clone());
    let d = dialog.clone();
    change.connect_clicked(move |_| {
        let picker = gtk::FileDialog::builder().title(gettext("Download Folder")).modal(true).build();
        let parent = d.root().and_downcast::<gtk::Window>();
        let (f, s, row) = (f.clone(), s.clone(), row.clone());
        picker.select_folder(parent.as_ref(), gio::Cancellable::NONE, move |result| {
            if let Ok(dir) = result
                && let Some(path) = dir.path()
            {
                let _ = s.set_string("download-dir", &path.to_string_lossy());
                row.set_subtitle(&display_path(&f.dest_dirs().default));
            }
        });
    });
    let sort = adw::SwitchRow::builder()
        .title(gettext("Sort by File Type"))
        .subtitle(gettext("Music, videos, pictures and documents go to their own folders"))
        .build();
    settings.bind("sort-by-type", &sort, "active").build();
    let notify = adw::SwitchRow::builder()
        .title(gettext("Notify When Finished"))
        .subtitle(gettext("Only while Ferry’s window is not in front"))
        .build();
    settings.bind("notify", &notify, "active").build();
    downloads.add(&folder);
    downloads.add(&sort);
    downloads.add(&notify);

    // Speed
    let speed = adw::PreferencesGroup::builder().title(gettext("Speed")).build();
    let connections = adw::SpinRow::with_range(1.0, 32.0, 1.0);
    connections.set_title(&gettext("Connections per Download"));
    connections.set_subtitle(&gettext("More connections are faster on most servers"));
    settings.bind("connections", &connections, "value").build();
    let active = adw::SpinRow::with_range(1.0, 10.0, 1.0);
    active.set_title(&gettext("Simultaneous Downloads"));
    active.set_subtitle(&gettext("Others wait in the queue"));
    settings.bind("max-active", &active, "value").build();
    let limit = adw::ExpanderRow::builder().title(gettext("Limit Download Speed")).show_enable_switch(true).build();
    settings.bind("speed-limit-enabled", &limit, "enable-expansion").build();
    let max_speed = adw::SpinRow::with_range(64.0, 1_000_000.0, 64.0);
    max_speed.set_title(&gettext("Maximum Speed (KB/s)"));
    max_speed.set_subtitle(&gettext("For all downloads together"));
    settings.bind("speed-limit", &max_speed, "value").build();
    limit.add_row(&max_speed);
    speed.add(&connections);
    speed.add(&active);
    speed.add(&limit);

    // Browser
    let browser_group = adw::PreferencesGroup::builder()
        .title(gettext("Browser"))
        .description(gettext("Downloads you start in Chrome, Chromium, Brave, Edge, Vivaldi or Firefox open in Ferry."))
        .build();
    let setup = adw::ActionRow::builder().title(gettext("Browser Connection")).build();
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

    page.add(&downloads);
    page.add(&speed);
    page.add(&browser_group);
    dialog.add(&page);
    dialog.present(ferry.window().map(|w| w.window().clone()).as_ref());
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
