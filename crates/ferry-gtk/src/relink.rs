//! "New Link…": gives a download whose link expired a fresh link to the same file, so it continues where it stopped.

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, glib};

use crate::application::Ferry;
use crate::download_object::DownloadObject;
use crate::format::fill;

/// Whether `d` can take a new link: an ordinary download that is not finished or cancelled.
pub fn can_relink(d: &DownloadObject) -> bool {
    d.video().is_empty() && !d.state().is_over()
}

/// Asks for the new link, offering the one on the clipboard, and hands it to the engine.
pub fn ask(ferry: &Ferry, d: &DownloadObject) {
    if !can_relink(d) {
        return;
    }
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("New Link"))
        // Translators: the placeholder is a file name
        .body(fill(
            &gettext(
                "Paste a fresh link to “{}”, for example copied again from the website. If it leads to the same file, the download continues where it stopped.",
            ),
            &[&d.name()],
        ))
        .default_response("use")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("use", &gettext("_Use Link"))]);
    dialog.set_response_appearance("use", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("use", false);

    let row = adw::EntryRow::builder().title(gettext("Link")).input_purpose(gtk::InputPurpose::Url).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&row);
    dialog.set_extra_child(Some(&list));

    let old = d.url();
    let check = {
        let (dialog, old) = (dialog.clone(), old.clone());
        move |row: &adw::EntryRow| {
            let link = ferry_core::parse_link(row.text().trim());
            let usable = link.is_some_and(|l| l.url != old);
            dialog.set_response_enabled("use", usable);
            if usable || row.text().trim().is_empty() {
                row.remove_css_class("error");
            } else {
                row.add_css_class("error");
            }
        }
    };
    row.connect_changed(check);
    {
        let dialog = dialog.clone();
        row.connect_entry_activated(move |_| {
            if dialog.is_response_enabled("use") {
                // Emitting the response by hand does not close the dialog; the buttons do both.
                dialog.emit_by_name::<()>("response", &[&"use"]);
                dialog.force_close();
            }
        });
    }
    offer_clipboard(&row, &old);

    let parent = ferry.window().map(|w| w.window().clone());
    let (app, d, entry) = (ferry.clone(), d.clone(), row.clone());
    dialog.connect_response(None, move |_, response| {
        if response != "use" {
            return;
        }
        if let Some(link) = ferry_core::parse_link(entry.text().trim()) {
            app.set_url(&d, &link.url);
        }
    });
    dialog.present(parent.as_ref());
    dialog.set_focus(Some(&row));
}

/// Fills in the clipboard's link when it is one and not the old link.
fn offer_clipboard(row: &adw::EntryRow, old: &str) {
    let Some(display) = gdk::Display::default() else { return };
    let clipboard = display.clipboard();
    let (row, old) = (row.clone(), old.to_string());
    glib::spawn_future_local(async move {
        if let Ok(Some(text)) = clipboard.read_text_future().await
            && let Some(link) = ferry_core::parse_link(text.trim())
            && link.url != old
            && row.text().is_empty()
        {
            row.set_text(&link.url);
            row.select_region(0, -1);
        }
    });
}
