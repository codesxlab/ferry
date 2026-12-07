//! "ZIP Contents": looks inside a ZIP file on a server without downloading it, and unpacks only the files chosen
//! ([`ferry_core::remote_zip`]). The ZIP is read and unpacked off the UI thread; Cancel stops at the next read.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use ferry_core::remote_zip::{RemoteZip, ZipEntry};
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib, pango};

use crate::add_dialog::display_path;
use crate::application::Ferry;
use crate::format::fill;

struct Row {
    entry: ZipEntry,
    check: gtk::CheckButton,
}

struct Parts {
    ferry: Ferry,
    dialog: adw::Dialog,
    list: gtk::ListBox,
    rows: RefCell<Vec<Row>>,
    status: gtk::Label,
    spinner: gtk::Spinner,
    progress: gtk::ProgressBar,
    count: gtk::Label,
    unpack: gtk::Button,
    folder: gtk::Label,
    /// Where the files go: the chosen folder (or the download folder) and the ZIP's name.
    dest: RefCell<Option<PathBuf>>,
    zip: RefCell<Option<RemoteZip>>,
    /// Set while unpacking: Cancel stops through it.
    stop: RefCell<Option<Arc<AtomicBool>>>,
}

/// Opens the window for the ZIP at `url`; `dir` is the folder chosen in the add dialog, if any.
pub fn show(ferry: &Ferry, url: String, headers: Vec<(String, String)>, dir: Option<PathBuf>) {
    let spinner = gtk::Spinner::builder().spinning(true).build();
    let status = gtk::Label::builder().label(gettext("Reading the ZIP’s contents…")).xalign(0.0).wrap(true).build();
    status.set_hexpand(true);
    let status_box = gtk::Box::builder().spacing(8).build();
    status_box.append(&spinner);
    status_box.append(&status);

    let all = gtk::Button::builder().label(gettext("Select _All")).use_underline(true).build();
    let none = gtk::Button::builder().label(gettext("Select _None")).use_underline(true).build();
    let count = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    count.add_css_class("dimmed");
    count.add_css_class("caption");
    let tools = gtk::Box::builder().spacing(8).build();
    tools.append(&count);
    tools.append(&all);
    tools.append(&none);

    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    list.update_property(&[gtk::accessible::Property::Label(&gettext("Files in the ZIP"))]);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .min_content_height(240)
        .child(&list)
        .build();
    let progress = gtk::ProgressBar::builder().show_text(true).visible(false).build();

    let folder = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::Middle)
        .label(display_path(&dir.clone().unwrap_or_else(|| ferry.dest_dirs().default)))
        .build();
    let change = gtk::Button::builder().label(gettext("_Change…")).use_underline(true).build();
    let folder_label = gtk::Label::builder().label(gettext("Save to:")).xalign(0.0).mnemonic_widget(&change).build();
    let place = gtk::Box::builder().spacing(12).build();
    place.append(&folder_label);
    place.append(&folder);
    place.append(&change);

    let cancel = gtk::Button::builder().label(gettext("_Cancel")).use_underline(true).build();
    let unpack = gtk::Button::builder().label(gettext("_Unpack")).use_underline(true).sensitive(false).build();
    unpack.add_css_class("suggested-action");
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&unpack);

    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(16)
        .margin_start(16)
        .margin_end(16)
        .build();
    body.append(&status_box);
    body.append(&tools);
    body.append(&scroll);
    body.append(&progress);
    body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    body.append(&place);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&body));
    let dialog = adw::Dialog::builder()
        .title(gettext("ZIP Contents"))
        .content_width(640)
        .content_height(600)
        .child(&view)
        .default_widget(&unpack)
        .build();

    let p = Rc::new(Parts {
        ferry: ferry.clone(),
        dialog: dialog.clone(),
        list,
        rows: RefCell::new(Vec::new()),
        status,
        spinner,
        progress,
        count,
        unpack: unpack.clone(),
        folder,
        dest: RefCell::new(dir),
        zip: RefCell::new(None),
        stop: RefCell::new(None),
    });
    update_count(&p);

    for (button, on) in [(&all, true), (&none, false)] {
        let p = p.clone();
        button.connect_clicked(move |_| {
            for row in p.rows.borrow().iter().filter(|r| r.entry.can_extract) {
                row.check.set_active(on);
            }
            update_count(&p);
        });
    }
    {
        let p = p.clone();
        change.connect_clicked(move |_| {
            let picker = gtk::FileDialog::builder().title(gettext("Save Downloads To")).modal(true).build();
            let parent = p.dialog.root().and_downcast::<gtk::Window>();
            let p = p.clone();
            picker.select_folder(parent.as_ref(), gio::Cancellable::NONE, move |result| {
                if let Ok(dir) = result
                    && let Some(path) = dir.path()
                {
                    *p.dest.borrow_mut() = Some(path);
                    show_dest(&p);
                }
            });
        });
    }
    {
        let p = p.clone();
        cancel.connect_clicked(move |_| {
            if let Some(stop) = p.stop.borrow().as_ref() {
                stop.store(true, Ordering::SeqCst);
            }
            p.dialog.close();
        });
    }
    {
        let p = p.clone();
        unpack.connect_clicked(move |_| start_unpacking(&p));
    }
    {
        // Escape or the close button stop unpacking too, like Cancel.
        let p = p.clone();
        dialog.connect_closed(move |_| {
            if let Some(stop) = p.stop.borrow().as_ref() {
                stop.store(true, Ordering::SeqCst);
            }
        });
    }

    let settings = ferry.engine_settings();
    let p2 = p.clone();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            let zip = ferry_core::remote_zip::open(&url, &settings, &headers)?;
            let entries = zip.entries();
            Ok::<_, ferry_core::Error>((zip, entries))
        })
        .await;
        p2.spinner.set_spinning(false);
        p2.spinner.set_visible(false);
        match result {
            Ok(Ok((zip, entries))) => show_entries(&p2, zip, entries),
            Ok(Err(e)) => {
                // Translators: the placeholder is a technical error message
                p2.status.set_label(&fill(&gettext("The ZIP could not be read: {}"), &[&e.to_string()]));
                p2.status.add_css_class("error");
            }
            Err(_) => {}
        }
    });

    dialog.present(ferry.window().map(|w| w.window().clone()).as_ref());
}

fn show_entries(p: &Rc<Parts>, zip: RemoteZip, entries: Vec<ZipEntry>) {
    // Translators: the placeholder is a ZIP file's name
    p.status.set_label(&fill(&gettext("Files in “{}”"), &[&zip.name]));
    let mut rows = Vec::new();
    for entry in entries {
        let shown = [entry.folders.clone(), vec![entry.name.clone()]].concat().join("/");
        let check = gtk::CheckButton::builder().active(entry.can_extract).valign(gtk::Align::Center).build();
        check.set_sensitive(entry.can_extract);
        let title = gtk::Label::builder().label(&shown).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
        let sub_text = if entry.can_extract {
            crate::format::size(entry.size)
        } else {
            gettext("Cannot be unpacked: encrypted or packed another way")
        };
        let sub = gtk::Label::builder().label(&sub_text).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
        sub.add_css_class("dimmed");
        sub.add_css_class("caption");
        let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        texts.append(&title);
        texts.append(&sub);
        let line =
            gtk::Box::builder().spacing(10).margin_top(6).margin_bottom(6).margin_start(10).margin_end(10).build();
        line.append(&check);
        line.append(&texts);
        let row = gtk::ListBoxRow::builder().child(&line).activatable(entry.can_extract).build();
        check.update_property(&[gtk::accessible::Property::Label(&format!("{shown}, {sub_text}"))]);
        let c = check.clone();
        row.connect_activate(move |_| c.set_active(!c.is_active()));
        let p2 = p.clone();
        check.connect_toggled(move |_| update_count(&p2));
        p.list.append(&row);
        rows.push(Row { entry, check });
    }
    *p.rows.borrow_mut() = rows;
    *p.zip.borrow_mut() = Some(zip);
    show_dest(p);
    update_count(p);
}

/// The folder the files go to: under the chosen one, in a folder named after the ZIP.
fn dest_dir(p: &Parts) -> PathBuf {
    let base = p.dest.borrow().clone().unwrap_or_else(|| p.ferry.dest_dirs().default);
    match p.zip.borrow().as_ref() {
        Some(zip) => base.join(&zip.name),
        None => base,
    }
}

fn show_dest(p: &Parts) {
    p.folder.set_label(&display_path(&dest_dir(p)));
}

fn update_count(p: &Parts) {
    let rows = p.rows.borrow();
    let ticked = rows.iter().filter(|r| r.check.is_active()).count() as u32;
    let total = rows.len() as u32;
    // Translators: e.g. "12 files, 10 selected"
    let text = fill(
        &ngettext("{} file, {} selected", "{} files, {} selected", total),
        &[&total.to_string(), &ticked.to_string()],
    );
    p.count.set_label(&text);
    p.unpack.set_sensitive(ticked > 0 && p.zip.borrow().is_some() && p.stop.borrow().is_none());
    let label = if ticked > 0 {
        // Translators: the button that unpacks the selected files; the placeholder is how many
        fill(&ngettext("_Unpack {}", "_Unpack {}", ticked), &[&ticked.to_string()])
    } else {
        gettext("_Unpack")
    };
    p.unpack.set_label(&label);
}

/// What the unpacking thread tells the window.
enum Step {
    /// File number (from 1), how many, its name, bytes of it so far, its size.
    Progress(usize, usize, String, u64, u64),
    Done(Result<usize, String>, Box<RemoteZip>),
}

fn start_unpacking(p: &Rc<Parts>) {
    let Some(mut zip) = p.zip.borrow_mut().take() else { return };
    let chosen: Vec<ZipEntry> =
        p.rows.borrow().iter().filter(|r| r.check.is_active()).map(|r| r.entry.clone()).collect();
    if chosen.is_empty() {
        *p.zip.borrow_mut() = Some(zip);
        return;
    }
    let dest = {
        // `dest_dir` reads the ZIP's name, which is taken out for the thread.
        let base = p.dest.borrow().clone().unwrap_or_else(|| p.ferry.dest_dirs().default);
        base.join(&zip.name)
    };
    let stop = zip.stop_handle();
    *p.stop.borrow_mut() = Some(stop);
    p.list.set_sensitive(false);
    p.unpack.set_sensitive(false);
    p.progress.set_visible(true);
    let (tx, rx) = async_channel::unbounded::<Step>();
    let target = dest.clone();
    let stop_seen = zip.stop_handle();
    std::thread::spawn(move || {
        let total = chosen.len();
        let mut result = Ok(0);
        for (i, entry) in chosen.iter().enumerate() {
            if stop_seen.load(Ordering::SeqCst) {
                break;
            }
            let send = |done| {
                let _ = tx.send_blocking(Step::Progress(i + 1, total, entry.name.clone(), done, entry.size));
            };
            send(0);
            let mut last = std::time::Instant::now();
            let unpacked = zip.extract(entry, &target, |done| {
                if last.elapsed() > std::time::Duration::from_millis(150) {
                    last = std::time::Instant::now();
                    send(done);
                }
            });
            match unpacked {
                Ok(_) => result = Ok(i + 1),
                Err(e) => {
                    result = Err(e.to_string());
                    break;
                }
            }
        }
        let _ = tx.send_blocking(Step::Done(result, Box::new(zip)));
    });
    let p = p.clone();
    glib::spawn_future_local(async move {
        while let Ok(step) = rx.recv().await {
            match step {
                Step::Progress(n, total, name, done, size) => {
                    // Translators: e.g. "Unpacking 2 of 5: readme.txt"
                    p.progress.set_text(Some(&fill(
                        &gettext("Unpacking {} of {}: {}"),
                        &[&n.to_string(), &total.to_string(), &name],
                    )));
                    let within = if size > 0 { done as f64 / size as f64 } else { 1.0 };
                    p.progress.set_fraction(((n - 1) as f64 + within) / total as f64);
                }
                Step::Done(result, zip) => {
                    let stopped = p.stop.borrow_mut().take().is_some_and(|s| s.load(Ordering::SeqCst));
                    *p.zip.borrow_mut() = Some(*zip);
                    if stopped {
                        return;
                    }
                    match result {
                        Ok(n) => {
                            if let Some(w) = p.ferry.window() {
                                // Translators: e.g. "3 files unpacked to ~/Downloads/archive"
                                w.toast(&fill(
                                    &ngettext("{} file unpacked to {}", "{} files unpacked to {}", n as u32),
                                    &[&n.to_string(), &display_path(&dest)],
                                ));
                            }
                            p.dialog.close();
                        }
                        Err(e) => {
                            p.progress.set_visible(false);
                            p.list.set_sensitive(true);
                            // Translators: the placeholder is a technical error message
                            p.status.set_label(&fill(&gettext("Unpacking failed: {}"), &[&e]));
                            p.status.add_css_class("error");
                            update_count(&p);
                        }
                    }
                    return;
                }
            }
        }
    });
}
