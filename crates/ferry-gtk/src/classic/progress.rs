//! A non-modal progress window bound to one download, independent of the table selection.

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::{glib, pango};

use crate::application::Ferry;
use crate::details::Details;
use crate::download_object::{DownloadObject, DownloadState};
use crate::sidebar::Section;
use crate::{format, table};

pub struct Progress {
    pub window: gtk::Window,
    details: Details,
    download: DownloadObject,
    handler: Option<glib::SignalHandlerId>,
}

impl Drop for Progress {
    fn drop(&mut self) {
        if let Some(handler) = self.handler.take() {
            self.download.disconnect(handler);
        }
    }
}

impl Progress {
    pub fn new(ferry: &Ferry, parent: &gtk::ApplicationWindow, d: &DownloadObject) -> Self {
        let window = gtk::Window::builder()
            .transient_for(parent)
            .destroy_with_parent(true)
            .default_width(620)
            .default_height(540)
            .build();
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        body.add_css_class("transfer-window");
        window.set_child(Some(&body));

        let heading = gtk::Box::builder().spacing(10).build();
        heading.add_css_class("transfer-heading");
        let icon = gtk::Image::builder().pixel_size(32).build();
        let name = gtk::Label::builder().hexpand(true).xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
        name.add_css_class("heading");
        let percent = gtk::Label::new(None);
        percent.add_css_class("numeric");
        percent.add_css_class("title-3");
        heading.append(&icon);
        heading.append(&name);
        heading.append(&percent);
        body.append(&heading);

        let grid = gtk::Grid::builder().column_spacing(12).row_spacing(6).build();
        grid.add_css_class("transfer-summary");
        let metric = |title: String, column: i32, row: i32| {
            let key = gtk::Label::builder().label(title).xalign(0.0).build();
            key.add_css_class("dimmed");
            let value = gtk::Label::builder().hexpand(true).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
            value.add_css_class("numeric");
            grid.attach(&key, column, row, 1, 1);
            grid.attach(&value, column + 1, row, 1, 1);
            value
        };
        let status = metric(gettext("Status"), 0, 0);
        let done = metric(gettext("Done"), 0, 1);
        let speed = metric(gettext("Speed"), 2, 0);
        let eta = metric(gettext("Time Left"), 2, 1);
        let bar = gtk::ProgressBar::new();
        bar.update_property(&[gtk::accessible::Property::Label(&gettext("Progress"))]);
        bar.set_margin_top(6);
        grid.attach(&bar, 0, 2, 4, 1);
        body.append(&grid);

        let details = Details::new(ferry);
        details.show(std::slice::from_ref(d));
        details.widget().set_vexpand(true);
        body.append(details.widget());

        let actions = gtk::Box::builder().spacing(8).build();
        actions.add_css_class("transfer-actions");
        let toggle = gtk::Button::new();
        let cancel = gtk::Button::with_mnemonic(&gettext("_Cancel Download"));
        let open = gtk::Button::with_mnemonic(&gettext("_Open"));
        let folder = gtk::Button::with_label(&gettext("Show in Folder"));
        let close = gtk::Button::with_mnemonic(&gettext("_Close"));
        close.set_hexpand(true);
        close.set_halign(gtk::Align::End);
        for button in [&toggle, &cancel, &open, &folder, &close] {
            actions.append(button);
        }
        body.append(&actions);
        let (f, item) = (ferry.clone(), d.clone());
        toggle.connect_clicked(move |_| {
            let target = std::slice::from_ref(&item);
            if item.state().is_active() {
                f.pause_all_of(target);
            } else {
                f.resume_all_of(target);
            }
        });
        let (f, item, parent) = (ferry.clone(), d.clone(), window.downgrade());
        cancel.connect_clicked(move |_| {
            if let Some(parent) = parent.upgrade() {
                f.confirm_cancel(std::slice::from_ref(&item), Some(&parent));
            }
        });
        for (button, show_folder) in [(&open, false), (&folder, true)] {
            let (f, id) = (ferry.clone(), d.id());
            button.connect_clicked(move |_| f.launch(id, show_folder));
        }
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
        });

        let weak = window.downgrade();
        let tabs = details.clone();
        let was_finished = std::cell::Cell::new(d.state().is_finished());
        let update = move |d: &DownloadObject| {
            let Some(window) = weak.upgrade() else { return };
            let state = d.state();
            let finished = state.is_finished();
            if was_finished.replace(finished) != finished {
                if finished {
                    tabs.show_info();
                } else {
                    tabs.show_parts();
                }
            }
            let fraction = if finished { Some(1.0) } else { d.fraction() };
            let pct = fraction.map(|x| format!("{:.0} %", (100.0 * x).floor())).unwrap_or_default();
            let title = if pct.is_empty() { d.name() } else { format!("{pct} – {}", d.name()) };
            if window.title().as_deref() != Some(&title) {
                window.set_title(Some(&title));
            }
            if name.label() != d.name() {
                name.set_label(&d.name());
                name.set_tooltip_text(Some(&d.name()));
                icon.set_paintable(Section::Kind(d.category()).texture().as_ref());
            }
            percent.set_label(&pct);
            let text = table::status_text(d);
            status.set_label(&text);
            status.set_tooltip_text(Some(&text));
            let amount = format::size(d.downloaded());
            done.set_label(&if d.size() > 0 { format!("{amount} / {}", format::size(d.size())) } else { amount });
            let running = state == DownloadState::Downloading;
            speed.set_label(&if running { format::speed(d.speed()) } else { "—".into() });
            eta.set_label(&table::eta_seconds(d).map(format::duration).unwrap_or_else(|| "—".into()));
            if running && fraction.is_none() {
                bar.pulse();
            } else {
                bar.set_fraction(fraction.unwrap_or(0.0));
            }
            toggle.set_label(&if state.is_active() { gettext("Pause") } else { gettext("Resume") });
            toggle.set_visible(!state.is_over());
            cancel.set_visible(!state.is_over());
            open.set_visible(finished);
            folder.set_visible(finished);
            open.set_sensitive(!d.path().is_empty());
            folder.set_sensitive(!d.path().is_empty());
        };
        update(d);
        let handler = d.connect_updated(update);
        Self { window, details, download: d.clone(), handler: Some(handler) }
    }

    pub fn present(&self, info: bool) {
        if info || self.download.state().is_finished() {
            self.details.show_info();
        } else {
            self.details.show_parts();
        }
        self.window.present();
    }
}
