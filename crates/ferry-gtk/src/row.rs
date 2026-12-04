//! A row in the download list: file icon, name, progress, status line and two buttons.

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::{gio, glib, pango};

use crate::download_object::{DownloadObject, DownloadState};
use crate::format::{self, fill};

pub fn build(download: &DownloadObject) -> gtk::Widget {
    let icon = gtk::Image::builder().pixel_size(32).valign(gtk::Align::Center).build();
    icon.add_css_class("lowres-icon");

    let name = gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).build();
    name.add_css_class("heading");
    let progress = gtk::ProgressBar::builder().valign(gtk::Align::Center).build();
    let status = gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
    status.add_css_class("caption");
    status.add_css_class("dimmed");
    status.add_css_class("numeric");

    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).hexpand(true).build();
    text.append(&name);
    text.append(&progress);
    text.append(&status);

    let primary = icon_button();
    let secondary = icon_button();

    let content =
        gtk::Box::builder().spacing(12).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build();
    content.append(&icon);
    content.append(&text);
    content.append(&primary);
    content.append(&secondary);

    let row = gtk::ListBoxRow::builder().child(&content).activatable(false).build();
    let parts = RowParts { icon, name, progress, status, primary, secondary, row: row.clone() };
    parts.update(download);
    download.connect_notify_local(None, move |d, _| parts.update(d));
    row.upcast()
}

fn icon_button() -> gtk::Button {
    let b = gtk::Button::builder().valign(gtk::Align::Center).build();
    b.add_css_class("flat");
    b.add_css_class("circular");
    b
}

struct RowParts {
    icon: gtk::Image,
    name: gtk::Label,
    progress: gtk::ProgressBar,
    status: gtk::Label,
    primary: gtk::Button,
    secondary: gtk::Button,
    row: gtk::ListBoxRow,
}

impl RowParts {
    fn update(&self, d: &DownloadObject) {
        let name = d.name();
        if self.name.label() != name {
            self.name.set_label(&name);
            let (content_type, _) = gio::content_type_guess(Some(name.as_str()), None);
            self.icon.set_from_gicon(&gio::content_type_get_icon(&content_type));
        }
        self.name.set_tooltip_text(Some(&name));

        let state = d.state();
        self.progress.set_visible(state != DownloadState::Completed);
        match d.fraction() {
            Some(f) => self.progress.set_fraction(f),
            None if state == DownloadState::Downloading && d.downloaded() > 0 => self.progress.pulse(),
            None => self.progress.set_fraction(0.0),
        }
        let mut line = status_line(d);
        if is_rtl(&self.status) {
            // The line often starts with Latin digits and units ("12 MB of …"), which would make Pango lay it out
            // left to right. A right-to-left mark fixes the paragraph direction for Arabic, Persian and the like.
            line.insert(0, '\u{200F}');
        }
        self.status.set_label(&line);
        if state == DownloadState::Failed {
            self.status.add_css_class("error");
            self.status.remove_css_class("dimmed");
        } else {
            self.status.remove_css_class("error");
            self.status.add_css_class("dimmed");
        }

        let target = d.id().to_variant();
        let (primary, secondary) = match state {
            DownloadState::Queued | DownloadState::Downloading => (
                ("media-playback-pause-symbolic", gettext("Pause"), "app.pause"),
                ("process-stop-symbolic", gettext("Cancel Download"), "app.cancel"),
            ),
            DownloadState::Paused => (
                ("media-playback-start-symbolic", gettext("Resume"), "app.resume"),
                ("process-stop-symbolic", gettext("Cancel Download"), "app.cancel"),
            ),
            DownloadState::Failed => (
                ("view-refresh-symbolic", gettext("Try Again"), "app.resume"),
                ("process-stop-symbolic", gettext("Cancel Download"), "app.cancel"),
            ),
            DownloadState::Completed => (
                ("folder-open-symbolic", gettext("Show in Folder"), "app.show-in-folder"),
                ("window-close-symbolic", gettext("Remove From List"), "app.remove"),
            ),
        };
        set_button(&self.primary, primary, &target);
        set_button(&self.secondary, secondary, &target);

        // A finished file opens on activation (click or Enter).
        self.row.set_activatable(state == DownloadState::Completed);
        self.row.set_action_name(if state == DownloadState::Completed { Some("app.open") } else { None });
        self.row.set_action_target_value(Some(&target));
    }
}

fn is_rtl(widget: &impl IsA<gtk::Widget>) -> bool {
    match widget.direction() {
        gtk::TextDirection::Rtl => true,
        gtk::TextDirection::Ltr => false,
        _ => gtk::Widget::default_direction() == gtk::TextDirection::Rtl,
    }
}

fn set_button(button: &gtk::Button, (icon, label, action): (&str, String, &str), target: &glib::Variant) {
    button.set_icon_name(icon);
    button.set_tooltip_text(Some(&label));
    button.update_property(&[gtk::accessible::Property::Label(&label)]);
    button.set_action_name(Some(action));
    button.set_action_target_value(Some(target));
}

fn status_line(d: &DownloadObject) -> String {
    let size = d.size();
    let done = format::size(d.downloaded());
    let amount = if size > 0 {
        // Translators: progress, for example "12 MB of 100 MB"
        fill(&gettext("{} of {}"), &[&done, &format::size(size)])
    } else {
        done
    };
    match d.state() {
        DownloadState::Queued => gettext("Waiting"),
        DownloadState::Downloading => {
            let speed = d.speed();
            let mut parts = vec![amount, format::speed(speed)];
            if size > 0 && speed > 0 {
                let left = (size.saturating_sub(d.downloaded())) / speed.max(1);
                // Translators: time left, for example "5 min left"
                parts.push(fill(&gettext("{} left"), &[&format::duration(left)]));
            }
            parts.join(" · ")
        }
        // Translators: a paused download, followed by its progress
        DownloadState::Paused => fill(&gettext("Paused · {}"), &[&amount]),
        DownloadState::Completed => format::size(size.max(d.downloaded())),
        DownloadState::Failed => {
            let error = d.error();
            if error.is_empty() { gettext("Failed") } else { error }
        }
    }
}
