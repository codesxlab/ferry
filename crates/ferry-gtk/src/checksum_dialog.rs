//! "Checksum…": gives an unfinished download the checksum it is checked against when it finishes, or checks a
//! finished file now (and shows its SHA-256 when no checksum is at hand).

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use ferry_core::{Checksum, HashAlgo};
use gettextrs::gettext;
use gtk::{gdk, glib};

use crate::application::Ferry;
use crate::download_object::{DownloadObject, DownloadState};
use crate::format::fill;

/// Whether `d` can take or be checked against a checksum: an ordinary download that is not cancelled.
pub fn applies(d: &DownloadObject) -> bool {
    d.video().is_empty() && d.state() != DownloadState::Cancelled
}

/// Reads the entry: `Ok(None)` when empty, `Err(())` when it is not a checksum.
pub fn read(text: &str) -> Result<Option<Checksum>, ()> {
    let text = text.trim();
    if text.is_empty() { Ok(None) } else { Checksum::parse(text).map(Some).ok_or(()) }
}

pub fn show(ferry: &Ferry, d: &DownloadObject) {
    if !applies(d) {
        return;
    }
    let finished = d.state() == DownloadState::Completed;
    let intro = gtk::Label::builder().wrap(true).xalign(0.0).build();
    intro.set_label(&if finished {
        // Translators: the placeholder is a file name
        fill(
            &gettext("Paste the checksum the website lists for “{}”. Without one, checking shows the file’s SHA-256."),
            &[&d.name()],
        )
    } else {
        // Translators: the placeholder is a file name
        fill(
            &gettext(
                "Ferry checks “{}” against this checksum when it has finished downloading. Leave it empty to check nothing.",
            ),
            &[&d.name()],
        )
    });
    let entry = adw::EntryRow::builder()
        .use_markup(false)
        .title(gettext("SHA-256 or SHA-512 Checksum"))
        .activates_default(true)
        .build();
    entry.set_text(&d.checksum());
    let fields = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    fields.append(&entry);
    let result = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .selectable(true)
        .visible(false)
        .build();
    // gtk::Spinner, not adw::Spinner: the .deb and the AppImage are built against libadwaita 1.5, which lacks it.
    let spinner = gtk::Spinner::builder().spinning(true).visible(false).halign(gtk::Align::Start).build();

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(16)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(18)
        .margin_end(18)
        .build();
    body.append(&intro);
    body.append(&fields);
    body.append(&spinner);
    body.append(&result);

    let cancel = gtk::Button::builder().label(gettext("_Close")).use_underline(true).build();
    let action = gtk::Button::builder()
        .label(if finished { gettext("C_heck") } else { gettext("_Save") })
        .use_underline(true)
        .build();
    action.add_css_class("suggested-action");
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&action);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&body));
    let dialog = adw::Dialog::builder()
        .title(gettext("Checksum"))
        .content_width(480)
        .child(&view)
        .default_widget(&action)
        .focus_widget(&entry)
        .build();

    let check = {
        let (action, entry) = (action.clone(), entry.clone());
        Rc::new(move || {
            let ok = read(&entry.text()).is_ok();
            action.set_sensitive(ok);
            if ok {
                entry.remove_css_class("error");
            } else {
                entry.add_css_class("error");
            }
        })
    };
    check();
    {
        let (check, result) = (check.clone(), result.clone());
        entry.connect_changed(move |_| {
            result.set_visible(false);
            check();
        });
    }
    if entry.text().is_empty() {
        offer_clipboard(&entry);
    }
    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| {
            dialog.close();
        });
    }
    let parent = ferry.window().map(|w| w.window().clone());
    let (app, d, dlg) = (ferry.clone(), d.clone(), dialog.clone());
    action.connect_clicked(move |button| {
        let Ok(expected) = read(&entry.text()) else { return };
        if !finished {
            app.set_checksum(&d, expected);
            dlg.close();
            return;
        }
        check_file(&app, &d, expected, button, &spinner, &result);
    });
    dialog.present(parent.as_ref());
}

/// Hashes the finished file off the UI thread and says whether it matches.
fn check_file(
    ferry: &Ferry,
    d: &DownloadObject,
    expected: Option<Checksum>,
    button: &gtk::Button,
    spinner: &gtk::Spinner,
    result: &gtk::Label,
) {
    let path = PathBuf::from(d.path());
    let algo = expected.as_ref().map_or(HashAlgo::Sha256, |c| c.algo);
    button.set_sensitive(false);
    spinner.set_visible(true);
    result.set_visible(false);
    let (ferry, d, button, spinner, result) =
        (ferry.clone(), d.clone(), button.clone(), spinner.clone(), result.clone());
    glib::spawn_future_local(async move {
        let hashed = gtk::gio::spawn_blocking(move || ferry_core::checksum::compute(&path, algo)).await;
        button.set_sensitive(true);
        spinner.set_visible(false);
        result.remove_css_class("success");
        result.remove_css_class("error");
        let (text, good) = match (hashed, &expected) {
            (Ok(Ok(hex)), Some(c)) if hex == c.hex => {
                ferry.mark_verified(&d, c.clone());
                (gettext("The file matches the checksum: it arrived complete and unchanged."), Some(true))
            }
            // Translators: the placeholders are a hash name (SHA-256) and the file's checksum in hex
            (Ok(Ok(hex)), Some(c)) => (
                fill(
                    &gettext(
                        "The file does not match the checksum. Its {} is:\n{}\nRestart the download, or check that the checksum is the one for this file.",
                    ),
                    &[c.algo.name(), &hex],
                ),
                Some(false),
            ),
            // Translators: the placeholder is the file's SHA-256 checksum in hex
            (Ok(Ok(hex)), None) => (fill(&gettext("The file’s SHA-256 is:\n{}"), &[&hex]), None),
            // Translators: the placeholder is a technical error message
            (Ok(Err(e)), _) => (fill(&gettext("The file could not be read ({})"), &[&e.to_string()]), Some(false)),
            (Err(_), _) => (gettext("The file could not be read"), Some(false)),
        };
        match good {
            Some(true) => result.add_css_class("success"),
            Some(false) => result.add_css_class("error"),
            None => {}
        }
        result.set_label(&text);
        result.set_visible(true);
    });
}

/// Fills in a checksum from the clipboard, when the clipboard holds one.
fn offer_clipboard(entry: &adw::EntryRow) {
    let Some(display) = gdk::Display::default() else { return };
    let clipboard = display.clipboard();
    let entry = entry.clone();
    glib::spawn_future_local(async move {
        if let Ok(Some(text)) = clipboard.read_text_future().await
            && let Ok(Some(c)) = read(&text)
            && entry.text().is_empty()
        {
            entry.set_text(&c.to_string());
            entry.select_region(0, -1);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_empty_valid_and_invalid_entries() {
        assert_eq!(read("  "), Ok(None));
        assert!(matches!(read(&"a".repeat(64)), Ok(Some(_))));
        assert_eq!(read("abc"), Err(()));
    }
}
