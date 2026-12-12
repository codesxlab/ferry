//! Compact, transient windows shared by the classic download actions.

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};

use crate::add_dialog::display_path;
use crate::application::Ferry;
use crate::download_object::DownloadObject;
use crate::format;
use crate::sidebar::Section;

pub struct Dialog {
    pub window: gtk::Window,
    pub content: gtk::Box,
    pub actions: gtk::Box,
}

impl Dialog {
    pub fn new(parent: Option<&gtk::Window>, title: &str, width: i32) -> Self {
        let window = gtk::Window::builder()
            .title(title)
            .default_width(width)
            .destroy_with_parent(true)
            .modal(true)
            .resizable(false)
            .build();
        window.set_transient_for(parent);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("classic-dialog");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
        content.add_css_class("dialog-content");
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.add_css_class("dialog-actions");
        root.append(&content);
        root.append(&actions);
        window.set_child(Some(&root));
        let keys = gtk::EventControllerKey::new();
        let weak = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(w) = weak.upgrade()
            {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        Self { window, content, actions }
    }

    pub fn spacer(&self) {
        self.actions.append(&gtk::Box::builder().hexpand(true).build());
    }

    pub fn dismiss(&self, label: &str) -> gtk::Button {
        let button = gtk::Button::with_mnemonic(label);
        let weak = self.window.downgrade();
        button.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                glib::idle_add_local_once(move || window.close());
            }
        });
        self.actions.append(&button);
        button
    }
}

fn picture(section: Section, size: i32) -> gtk::Image {
    let image = gtk::Image::builder().pixel_size(size).build();
    image.set_paintable(section.texture().as_ref());
    image
}

fn text_line(text: &str) -> gtk::Label {
    let label =
        gtk::Label::builder().label(text).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::Middle).build();
    label.set_tooltip_text(Some(text));
    label
}

/// The same read-only file information is shown on completion and before removing files.
fn file_list(items: &[DownloadObject]) -> gtk::ScrolledWindow {
    // Bulk cleanup can include thousands of entries. Build widgets only for the visible rows.
    let model = gio::ListStore::new::<DownloadObject>();
    model.extend_from_slice(items);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(|_, obj| {
        let item = obj.downcast_ref::<gtk::ListItem>().expect("a download row");
        let Some(d) = item.item().and_downcast::<DownloadObject>() else { return };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.add_css_class("dialog-file");
        row.append(&picture(Section::Kind(d.category()), 24));
        let fields = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let name = text_line(&d.name());
        name.add_css_class("heading");
        fields.append(&name);
        let path = d.path();
        if !path.is_empty() {
            let path = text_line(&display_path(std::path::Path::new(&path)));
            path.add_css_class("dimmed");
            path.add_css_class("caption");
            path.set_selectable(true);
            fields.append(&path);
        }
        row.append(&fields);
        if d.size() > 0 {
            let size = gtk::Label::new(Some(&format::size(d.size())));
            size.add_css_class("numeric");
            row.append(&size);
        }
        item.set_child(Some(&row));
    });
    let list = gtk::ListView::new(Some(gtk::NoSelection::new(Some(model))), Some(factory));
    list.set_show_separators(items.len() > 1);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(248)
        .child(&list)
        .build();
    scroll.add_css_class("dialog-files");
    scroll
}

pub struct Confirmation<'a> {
    pub title: &'a str,
    pub message: &'a str,
    pub downloads: &'a [DownloadObject],
    pub accept: &'a str,
    pub keep: &'a str,
    /// Optional label and initial state, only for completed local files.
    pub trash: Option<(&'a str, bool)>,
}

impl Confirmation<'_> {
    pub fn show(self, parent: Option<&gtk::Window>, confirm: impl Fn(bool) + 'static) {
        let dialog = Dialog::new(parent, self.title, 484);
        let prompt = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        prompt.append(&picture(Section::Failed, 32));
        let message = gtk::Label::builder()
            .label(self.message)
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .max_width_chars(52)
            .build();
        prompt.append(&message);
        dialog.content.append(&prompt);
        dialog.content.append(&file_list(self.downloads));
        let accept = gtk::Button::with_mnemonic(self.accept);
        let check = self.trash.map(|(label, active)| {
            let check = gtk::CheckButton::with_mnemonic(label);
            let button = accept.downgrade();
            let plain = self.accept.to_string();
            check.connect_toggled(move |check| {
                let Some(button) = button.upgrade() else { return };
                if check.is_active() {
                    button.set_label(&gettext("Move to _Trash"));
                    button.add_css_class("danger");
                } else {
                    button.set_label(&plain);
                    button.remove_css_class("danger");
                }
            });
            check.set_active(active);
            dialog.content.append(&check);
            check
        });
        if self.downloads.iter().any(|d| !d.state().is_over()) {
            accept.add_css_class("destructive-text");
        }
        dialog.spacer();
        dialog.actions.append(&accept);
        let keep = dialog.dismiss(self.keep);
        // Enter and Escape are safe when the dialog first opens, even for the explicit trash action.
        dialog.window.set_default_widget(Some(&keep));
        GtkWindowExt::set_focus(&dialog.window, Some(&keep));
        let weak = dialog.window.downgrade();
        accept.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                let trash = check.as_ref().is_some_and(|c| c.is_active());
                glib::idle_add_local_once(move || window.close());
                confirm(trash);
            }
        });
        dialog.window.present();
    }
}

pub fn finished(ferry: &Ferry, d: &DownloadObject) {
    let parent = ferry.window().map(|w| w.window().clone());
    let dialog = Dialog::new(parent.as_ref().map(|w| w.upcast_ref()), &gettext("Download Finished"), 520);
    dialog.window.set_modal(false);
    let status = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    status.append(&picture(Section::Finished, 28));
    let label = gtk::Label::new(Some(&gettext("Download complete")));
    label.add_css_class("heading");
    status.append(&label);
    dialog.content.append(&status);
    dialog.content.append(&file_list(std::slice::from_ref(d)));
    for (label, folder) in [(gettext("_Open"), false), (gettext("Show in _Folder"), true)] {
        let button = dialog.dismiss(&label);
        let (f, id) = (ferry.downgrade(), d.id());
        button.connect_clicked(move |_| {
            if let Some(f) = f.upgrade() {
                f.launch(id, folder);
            }
        });
    }
    dialog.spacer();
    let close = dialog.dismiss(&gettext("_Close"));
    dialog.window.set_default_widget(Some(&close));
    GtkWindowExt::set_focus(&dialog.window, Some(&close));
    dialog.window.present();
}
