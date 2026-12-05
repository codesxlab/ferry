//! "Add Download": a link (filled from the clipboard), the folder, the number of connections and the queue.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};

use crate::application::{Ferry, NewDownload};

/// Returns the text as a download link if it is a single http(s) URL with a host, normalised the way the engine reads
/// it (so the host the UI sees is the host the engine connects to).
pub fn download_url(text: &str) -> Option<String> {
    let candidate = text.trim().lines().next()?.trim();
    ferry_core::parse_link(candidate).map(|link| link.url)
}

pub fn show(ferry: &Ferry, url: Option<String>) {
    show_new(ferry, NewDownload { url: url.unwrap_or_default(), ..Default::default() });
}

/// The dialog filled from `template` (a link from the browser keeps its cookies and file name). An empty link is
/// taken from the clipboard.
pub fn show_new(ferry: &Ferry, template: NewDownload) {
    let dirs = ferry.dest_dirs();
    let chosen: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));

    let url_row = adw::EntryRow::builder()
        .use_markup(false)
        .title(gettext("Link"))
        .input_purpose(gtk::InputPurpose::Url)
        .activates_default(true)
        .build();
    let folder_row = adw::ActionRow::builder()
        .use_markup(false)
        .title(gettext("Save To"))
        .subtitle(display_path(&dirs.default))
        .build();
    let change =
        gtk::Button::builder().label(gettext("_Change…")).use_underline(true).valign(gtk::Align::Center).build();
    folder_row.add_suffix(&change);
    folder_row.set_activatable_widget(Some(&change));
    let connections = adw::SpinRow::with_range(1.0, 32.0, 1.0);
    connections.set_title(&gettext("Connections"));
    connections.set_subtitle(&gettext("Used when the server allows it"));
    connections.set_value(ferry.settings().int("connections") as f64);

    // The queue, when there is more than the main one.
    let queues = ferry.queues();
    let titles: Vec<String> = queues.iter().map(|q| q.title()).collect();
    let queue_row = adw::ComboRow::builder()
        .use_markup(false)
        .title(gettext("Queue"))
        .model(&gtk::StringList::new(&titles.iter().map(String::as_str).collect::<Vec<_>>()))
        .visible(queues.len() > 1)
        .build();
    queue_row.set_selected(template.queue.and_then(|id| queues.iter().position(|q| q.id == id)).unwrap_or(0) as u32);

    let group = adw::PreferencesGroup::new();
    group.add(&url_row);
    group.add(&folder_row);
    group.add(&connections);
    group.add(&queue_row);

    let cancel = gtk::Button::builder().label(gettext("_Cancel")).use_underline(true).build();
    let start = gtk::Button::builder().label(gettext("_Download")).use_underline(true).sensitive(false).build();
    start.add_css_class("suggested-action");
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&start);

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    body.append(&group);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&body));

    let dialog = adw::Dialog::builder()
        .title(gettext("Add Download"))
        .content_width(480)
        .child(&toolbar)
        .default_widget(&start)
        .focus_widget(&url_row)
        .build();

    let s = start.clone();
    url_row.connect_changed(move |row| s.set_sensitive(download_url(&row.text()).is_some()));
    if template.url.is_empty() {
        fill_from_clipboard(&url_row);
    } else {
        url_row.set_text(&template.url);
    }

    let d = dialog.clone();
    cancel.connect_clicked(move |_| {
        d.close();
    });

    let parent = ferry.window().map(|w| w.window().clone());
    let c = chosen.clone();
    let row = folder_row.clone();
    let p = parent.clone();
    change.connect_clicked(move |_| {
        let file_dialog = gtk::FileDialog::builder().title(gettext("Save Downloads To")).modal(true).build();
        let c = c.clone();
        let row = row.clone();
        file_dialog.select_folder(p.as_ref(), gio::Cancellable::NONE, move |result| {
            if let Ok(folder) = result
                && let Some(path) = folder.path()
            {
                row.set_subtitle(&display_path(&path));
                *c.borrow_mut() = Some(path);
            }
        });
    });

    let f = ferry.clone();
    let d = dialog.clone();
    start.connect_clicked(move |_| {
        let Some(url) = download_url(&url_row.text()) else { return };
        // The browser's cookies only belong to the link they came with.
        let same_link = url == template.url;
        f.add(NewDownload {
            url,
            filename: if same_link { template.filename.clone() } else { None },
            headers: if same_link { template.headers.clone() } else { Vec::new() },
            dir: chosen.borrow().clone(),
            connections: Some(connections.value() as usize),
            queue: queues.get(queue_row.selected() as usize).map(|q| q.id),
            paused: false,
        });
        d.close();
    });

    dialog.present(parent.as_ref());
}

fn fill_from_clipboard(row: &adw::EntryRow) {
    let Some(display) = gdk::Display::default() else { return };
    let clipboard = display.clipboard();
    let row = row.clone();
    glib::spawn_future_local(async move {
        if let Ok(Some(text)) = clipboard.read_text_future().await
            && let Some(url) = download_url(&text)
            && row.text().is_empty()
        {
            row.set_text(&url);
            row.select_region(0, -1);
        }
    });
}

/// `~/Downloads` instead of `/home/user/Downloads`.
pub fn display_path(path: &std::path::Path) -> String {
    let home = glib::home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}
