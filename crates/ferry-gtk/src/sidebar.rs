//! The sidebar: download states and file types, each with a count. The selected entry filters the table.

use std::rc::Rc;

use ferry_core::Category;
use gettextrs::{gettext, pgettext};
use gtk::prelude::*;
use gtk::{gio, pango};

use crate::download_object::{DownloadObject, DownloadState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    All,
    Downloading,
    Queued,
    Paused,
    Finished,
    Failed,
    Cancelled,
    Kind(Category),
}

const KINDS: [Category; 7] = [
    Category::Video,
    Category::Audio,
    Category::Document,
    Category::Archive,
    Category::Program,
    Category::Image,
    Category::Other,
];

impl Section {
    pub fn all() -> Vec<Section> {
        let mut v = vec![
            Section::All,
            Section::Downloading,
            Section::Queued,
            Section::Paused,
            Section::Finished,
            Section::Failed,
            Section::Cancelled,
        ];
        v.extend(KINDS.iter().map(|k| Section::Kind(*k)));
        v
    }

    pub fn matches(self, d: &DownloadObject) -> bool {
        let state = d.state();
        match self {
            Section::All => true,
            Section::Downloading => state == DownloadState::Downloading,
            Section::Queued => state == DownloadState::Queued,
            Section::Paused => state == DownloadState::Paused,
            Section::Finished => state == DownloadState::Completed,
            Section::Failed => state == DownloadState::Failed,
            Section::Cancelled => state == DownloadState::Cancelled,
            Section::Kind(k) => d.category() == k,
        }
    }

    pub fn title(self) -> String {
        match self {
            Section::All => gettext("All Downloads"),
            Section::Downloading => pgettext("sidebar", "Downloading"),
            Section::Queued => pgettext("sidebar", "Queued"),
            Section::Paused => pgettext("sidebar", "Paused"),
            Section::Finished => pgettext("sidebar", "Finished"),
            Section::Failed => pgettext("sidebar", "Failed"),
            Section::Cancelled => pgettext("sidebar", "Cancelled"),
            Section::Kind(Category::Video) => gettext("Videos"),
            Section::Kind(Category::Audio) => gettext("Music"),
            Section::Kind(Category::Document) => gettext("Documents"),
            Section::Kind(Category::Archive) => gettext("Archives"),
            Section::Kind(Category::Program) => gettext("Programs & Disk Images"),
            Section::Kind(Category::Image) => gettext("Pictures"),
            Section::Kind(Category::Other) => gettext("Other Files"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Section::All => "folder-download-symbolic",
            Section::Downloading => "media-playback-start-symbolic",
            Section::Queued => "document-open-recent-symbolic",
            Section::Paused => "media-playback-pause-symbolic",
            Section::Finished => "object-select-symbolic",
            Section::Failed => "dialog-warning-symbolic",
            Section::Cancelled => "process-stop-symbolic",
            Section::Kind(Category::Video) => "video-x-generic-symbolic",
            Section::Kind(Category::Audio) => "audio-x-generic-symbolic",
            Section::Kind(Category::Document) => "x-office-document-symbolic",
            Section::Kind(Category::Archive) => "package-x-generic-symbolic",
            Section::Kind(Category::Program) => "application-x-executable-symbolic",
            Section::Kind(Category::Image) => "image-x-generic-symbolic",
            Section::Kind(Category::Other) => "text-x-generic-symbolic",
        }
    }

    /// The empty page shown when this section has nothing.
    pub fn empty_text(self) -> (String, String) {
        match self {
            Section::Downloading => (gettext("Nothing Downloading"), gettext("Running downloads show up here")),
            Section::Queued => (gettext("Nothing Queued"), gettext("Downloads waiting for a free slot show up here")),
            Section::Paused => (gettext("Nothing Paused"), gettext("Paused downloads show up here")),
            Section::Finished => (gettext("Nothing Finished Yet"), gettext("Finished downloads show up here")),
            Section::Failed => {
                (gettext("No Failed Downloads"), gettext("Downloads that could not finish show up here"))
            }
            Section::Cancelled => (gettext("Nothing Cancelled"), gettext("Cancelled downloads show up here")),
            _ => (gettext("No Downloads of This Type"), gettext("Downloads of this file type show up here")),
        }
    }
}

#[derive(Clone)]
pub struct Sidebar {
    list: gtk::ListBox,
    counts: Rc<Vec<(Section, gtk::Label)>>,
}

impl Sidebar {
    pub fn new() -> Self {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).build();
        list.add_css_class("navigation-sidebar");
        list.update_property(&[gtk::accessible::Property::Label(&gettext("Categories"))]);
        let mut counts = Vec::new();
        for section in Section::all() {
            let icon = gtk::Image::from_icon_name(section.icon());
            let title = gtk::Label::builder()
                .label(section.title())
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            let count = gtk::Label::new(Some("0"));
            count.add_css_class("dimmed");
            count.add_css_class("numeric");
            count.add_css_class("caption");
            let row_box = gtk::Box::builder().spacing(12).build();
            row_box.append(&icon);
            row_box.append(&title);
            row_box.append(&count);
            let row = gtk::ListBoxRow::builder().child(&row_box).build();
            list.append(&row);
            counts.push((section, count));
        }
        // A heading above the file types.
        let first_kind = Section::all().iter().position(|s| matches!(s, Section::Kind(_))).unwrap_or(usize::MAX);
        list.set_header_func(move |row, _| {
            if row.index() as usize == first_kind {
                let header = gtk::Label::builder()
                    .label(gettext("File Types"))
                    .xalign(0.0)
                    .margin_top(12)
                    .margin_bottom(6)
                    .margin_start(12)
                    .build();
                header.add_css_class("heading");
                header.add_css_class("dimmed");
                row.set_header(Some(&header));
            } else {
                row.set_header(None::<&gtk::Widget>);
            }
        });
        if let Some(first) = list.row_at_index(0) {
            list.select_row(Some(&first));
        }
        Self { list, counts: Rc::new(counts) }
    }

    pub fn widget(&self) -> &gtk::ListBox {
        &self.list
    }

    /// Calls `f` with the new section whenever the selection changes (mouse or keyboard).
    pub fn connect_changed(&self, f: impl Fn(Section) + 'static) {
        let counts = self.counts.clone();
        self.list.connect_row_selected(move |_, row| {
            if let Some(row) = row
                && let Some((section, _)) = counts.get(row.index() as usize)
            {
                f(*section);
            }
        });
    }

    /// A row was clicked or Enter was pressed on it, also when already selected (opens the list on narrow windows).
    pub fn connect_activated(&self, f: impl Fn() + 'static) {
        self.list.connect_row_activated(move |_, _| f());
    }

    pub fn update_counts(&self, model: &gio::ListStore) {
        let items: Vec<DownloadObject> = (0..model.n_items()).filter_map(|i| model.item(i).and_downcast()).collect();
        for (section, label) in self.counts.iter() {
            let n = items.iter().filter(|d| section.matches(d)).count();
            label.set_label(&n.to_string());
        }
    }
}
