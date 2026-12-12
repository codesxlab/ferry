//! The sidebar: download states, queues and file types, each with a count. The selected entry filters the table.

use std::cell::RefCell;
use std::rc::Rc;

use ferry_core::{Category, QueueId};
use gettextrs::{gettext, pgettext};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};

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
    /// Everything not finished yet: waiting, running, paused or failed (the classic tree).
    Unfinished,
    Queue(QueueId),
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
            Section::Unfinished => !matches!(state, DownloadState::Completed | DownloadState::Cancelled),
            Section::Queue(q) => d.queue() == q,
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
            Section::Unfinished => pgettext("sidebar", "Unfinished"),
            // Queues are named by the user; the sidebar knows their names.
            Section::Queue(_) => gettext("Queue"),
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
            Section::Unfinished => "emblem-synchronizing-symbolic",
            Section::Queue(_) => "view-list-symbolic",
            Section::Kind(Category::Video) => "video-x-generic-symbolic",
            Section::Kind(Category::Audio) => "audio-x-generic-symbolic",
            Section::Kind(Category::Document) => "x-office-document-symbolic",
            Section::Kind(Category::Archive) => "package-x-generic-symbolic",
            Section::Kind(Category::Program) => "application-x-executable-symbolic",
            Section::Kind(Category::Image) => "image-x-generic-symbolic",
            Section::Kind(Category::Other) => "text-x-generic-symbolic",
        }
    }

    /// The colour picture of the classic tree (40 px, shown at 17).
    fn picture(self) -> &'static [u8] {
        match self {
            Section::All => include_bytes!("icons/tree/all.png"),
            Section::Downloading => include_bytes!("icons/tree/downloading.png"),
            Section::Queued => include_bytes!("icons/tree/queued.png"),
            Section::Paused => include_bytes!("icons/tree/paused.png"),
            Section::Finished => include_bytes!("icons/tree/finished.png"),
            Section::Failed => include_bytes!("icons/tree/failed.png"),
            Section::Cancelled => include_bytes!("icons/tree/cancelled.png"),
            Section::Unfinished => include_bytes!("icons/tree/unfinished.png"),
            Section::Queue(_) => include_bytes!("icons/tree/queue.png"),
            Section::Kind(Category::Video) => include_bytes!("icons/tree/video.png"),
            Section::Kind(Category::Audio) => include_bytes!("icons/tree/audio.png"),
            Section::Kind(Category::Document) => include_bytes!("icons/tree/document.png"),
            Section::Kind(Category::Archive) => include_bytes!("icons/tree/archive.png"),
            Section::Kind(Category::Program) => include_bytes!("icons/tree/program.png"),
            Section::Kind(Category::Image) => include_bytes!("icons/tree/image.png"),
            Section::Kind(Category::Other) => include_bytes!("icons/tree/other.png"),
        }
    }

    /// The colour picture as a texture, decoded once per picture.
    pub fn texture(self) -> Option<gdk::Texture> {
        thread_local! {
            static CACHE: RefCell<Vec<(usize, gdk::Texture)>> = const { RefCell::new(Vec::new()) };
        }
        let bytes = self.picture();
        let key = bytes.as_ptr() as usize;
        CACHE.with_borrow_mut(|cache| {
            if let Some((_, t)) = cache.iter().find(|(k, _)| *k == key) {
                return Some(t.clone());
            }
            let t = gdk::Texture::from_bytes(&glib::Bytes::from_static(bytes)).ok()?;
            cache.push((key, t.clone()));
            Some(t)
        })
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
            Section::Unfinished => {
                (gettext("Nothing Unfinished"), gettext("Downloads that are not finished yet show up here"))
            }
            Section::Queue(_) => {
                (gettext("Nothing in This Queue"), gettext("Downloads you put in this queue show up here"))
            }
            _ => (gettext("No Downloads of This Type"), gettext("Downloads of this file type show up here")),
        }
    }
}

/// A queue as the sidebar shows it.
pub struct QueueEntry {
    pub id: QueueId,
    pub title: String,
    pub running: bool,
    pub main: bool,
}

/// The button and the rows it controls are siblings in one list, so keyboard navigation and
/// right-click menus work just as they do in the modern sidebar.
fn branch(list: &gtk::ListBox, parent: &gtk::ListBoxRow, title: &str) -> gtk::ToggleButton {
    let toggle = gtk::ToggleButton::builder().active(true).label("−").valign(gtk::Align::Center).build();
    toggle.add_css_class("tree-toggle");
    toggle.update_property(&[gtk::accessible::Property::Label(title)]);
    toggle.update_state(&[gtk::accessible::State::Expanded(Some(true))]);
    let list = list.downgrade();
    let parent = parent.downgrade();
    toggle.connect_toggled(move |button| {
        let (Some(list), Some(parent)) = (list.upgrade(), parent.upgrade()) else { return };
        let expanded = button.is_active();
        button.update_state(&[gtk::accessible::State::Expanded(Some(expanded))]);
        button.set_label(if expanded { "−" } else { "+" });
        let mut index = parent.index() + 1;
        while let Some(row) = list.row_at_index(index) {
            if !row.has_css_class("tree-child") {
                break;
            }
            // Never leave an invisible filter active. The queues heading itself is not a filter.
            if !expanded && row.is_selected() {
                let fallback = if parent.is_selectable() { Some(parent.clone()) } else { list.row_at_index(0) };
                list.select_row(fallback.as_ref());
            }
            row.set_visible(expanded);
            index += 1;
        }
    });
    toggle
}

struct Row {
    row: gtk::ListBoxRow,
    section: Section,
    count: gtk::Label,
    title: String,
    running: bool,
}

#[derive(Clone)]
pub struct Sidebar {
    list: gtk::ListBox,
    rows: Rc<RefCell<Vec<Row>>>,
    /// Only the classic tree has a persistent queues heading, independent of the queue rows.
    queue_toggle: Option<gtk::ToggleButton>,
}

impl Sidebar {
    pub fn new(classic: bool) -> Self {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).build();
        list.add_css_class(if classic { "classic-tree" } else { "navigation-sidebar" });
        list.update_property(&[gtk::accessible::Property::Label(&gettext("Categories"))]);
        let rows: Rc<RefCell<Vec<Row>>> = Rc::new(RefCell::new(Vec::new()));
        let append = |section: Section| {
            let item = make_row(&list, section, &section.title(), true, classic);
            list.append(&item.row);
            rows.borrow_mut().push(item);
        };
        let queue_toggle = if classic {
            append(Section::All);
            for kind in KINDS {
                append(Section::Kind(kind));
            }
            append(Section::Unfinished);
            for state in [Section::Downloading, Section::Queued, Section::Paused, Section::Failed] {
                append(state);
            }
            append(Section::Finished);
            append(Section::Cancelled);
            let heading = gtk::Box::builder().spacing(5).build();
            let row = gtk::ListBoxRow::builder().child(&heading).selectable(false).activatable(false).build();
            let title = gettext("Queues");
            let toggle = branch(&list, &row, &title);
            heading.append(&toggle);
            let icon = gtk::Image::builder().pixel_size(17).build();
            icon.set_paintable(Section::Queue(ferry_core::MAIN_QUEUE).texture().as_ref());
            heading.append(&icon);
            heading.append(&gtk::Label::new(Some(&title)));
            list.append(&row);
            Some(toggle)
        } else {
            for section in Section::all() {
                append(section);
            }
            Self::add_headings(&list, &rows);
            None
        };
        list.select_row(list.row_at_index(0).as_ref());
        let this = Self { list, rows, queue_toggle };
        this.setup_queue_menu();
        this
    }

    fn add_headings(list: &gtk::ListBox, rows: &Rc<RefCell<Vec<Row>>>) {
        let r = rows.clone();
        list.set_header_func(move |row, before| {
            let rows = r.borrow();
            let section_of = |w: &gtk::ListBoxRow| rows.iter().find(|x| x.row == *w).map(|x| x.section);
            let (this, prev) = (section_of(row), before.and_then(section_of));
            let title = match (this, prev) {
                (Some(Section::Queue(_)), p) if !matches!(p, Some(Section::Queue(_))) => Some(gettext("Queues")),
                (Some(Section::Kind(_)), p) if !matches!(p, Some(Section::Kind(_))) => Some(gettext("File Types")),
                _ => None,
            };
            match title {
                Some(t) => {
                    let header = gtk::Label::builder()
                        .label(t)
                        .xalign(0.0)
                        .margin_top(12)
                        .margin_bottom(6)
                        .margin_start(12)
                        .build();
                    header.add_css_class("heading");
                    header.add_css_class("dimmed");
                    row.set_header(Some(&header));
                }
                None => row.set_header(None::<&gtk::Widget>),
            }
        });
    }

    pub fn widget(&self) -> &gtk::ListBox {
        &self.list
    }

    /// The title of a section as shown in the sidebar (queues by their own name).
    pub fn title(&self, section: Section) -> String {
        self.rows.borrow().iter().find(|r| r.section == section).map(|r| r.title.clone()).unwrap_or(section.title())
    }

    /// Replaces the queue rows. The selection moves to "All Downloads" when its queue is gone.
    pub fn set_queues(&self, queues: &[QueueEntry]) {
        let selected = self.selected();
        // The list is changed only after the borrow ends: removing the selected row selects another one, and the
        // selection and header callbacks read the rows.
        let (old, new, at) = {
            let mut rows = self.rows.borrow_mut();
            let old: Vec<gtk::ListBoxRow> =
                rows.iter().filter(|r| matches!(r.section, Section::Queue(_))).map(|r| r.row.clone()).collect();
            rows.retain(|r| !matches!(r.section, Section::Queue(_)));
            let classic = self.queue_toggle.is_some();
            let at = if classic {
                rows.len()
            } else {
                rows.iter().position(|r| matches!(r.section, Section::Kind(_))).unwrap_or(rows.len())
            };
            let mut new = Vec::new();
            for (i, q) in queues.iter().enumerate() {
                let row = make_row(&self.list, Section::Queue(q.id), &q.title, q.running || q.main, classic);
                if let Some(toggle) = &self.queue_toggle {
                    row.row.set_visible(toggle.is_active());
                }
                new.push(row.row.clone());
                rows.insert(at + i, row);
            }
            (old, new, at)
        };
        for row in &old {
            self.list.remove(row);
        }
        for (i, row) in new.iter().enumerate() {
            if self.queue_toggle.is_some() {
                self.list.append(row);
            } else {
                self.list.insert(row, (at + i) as i32);
            }
        }
        self.list.invalidate_headers();
        let still_there = selected.is_some_and(|s| self.rows.borrow().iter().any(|r| r.section == s));
        if !still_there && let Some(first) = self.list.row_at_index(0) {
            self.list.select_row(Some(&first));
        } else if let Some(s) = selected
            && let Some(r) = self.rows.borrow().iter().find(|r| r.section == s)
        {
            self.list.select_row(Some(&r.row));
        }
    }

    fn selected(&self) -> Option<Section> {
        let row = self.list.selected_row()?;
        self.rows.borrow().iter().find(|r| r.row == row).map(|r| r.section)
    }

    /// Right-click or long press on a queue: start or stop it, or edit the queues.
    fn setup_queue_menu(&self) {
        let show = {
            let (list, rows) = (self.list.clone(), self.rows.clone());
            move |x: f64, y: f64| {
                let Some(row) = list.row_at_y(y as i32) else { return };
                let Some((id, running, main)) =
                    rows.borrow().iter().find(|r| r.row == row).and_then(|r| match r.section {
                        Section::Queue(id) => Some((id, r.running, id == ferry_core::MAIN_QUEUE)),
                        _ => None,
                    })
                else {
                    return;
                };
                let menu = gio::Menu::new();
                if !main {
                    let (label, action) = if running {
                        (gettext("_Stop Queue"), "app.queue-stop")
                    } else {
                        (gettext("_Start Queue"), "app.queue-start")
                    };
                    let item = gio::MenuItem::new(Some(&label), None);
                    item.set_action_and_target_value(Some(action), Some(&id.to_variant()));
                    menu.append_item(&item);
                }
                menu.append(Some(&gettext("_Edit Queues…")), Some("app.queues"));
                let popover = gtk::PopoverMenu::from_model(Some(&menu));
                popover.set_parent(&list);
                popover.set_has_arrow(false);
                popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                popover.connect_closed(|p| {
                    let p = p.clone();
                    glib::idle_add_local_once(move || p.unparent());
                });
                popover.popup();
            }
        };
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let s = show.clone();
        click.connect_pressed(move |_, _, x, y| s(x, y));
        self.list.add_controller(click);
        let long = gtk::GestureLongPress::builder().touch_only(true).build();
        long.connect_pressed(move |_, x, y| show(x, y));
        self.list.add_controller(long);
    }

    /// Calls `f` with the new section whenever the selection changes (mouse or keyboard).
    pub fn connect_changed(&self, f: impl Fn(Section) + 'static) {
        let rows = self.rows.clone();
        self.list.connect_row_selected(move |_, row| {
            let section = row.and_then(|row| rows.borrow().iter().find(|r| r.row == *row).map(|r| r.section));
            if let Some(section) = section {
                f(section);
            }
        });
    }

    /// A row was clicked or Enter was pressed on it, also when already selected (opens the list on narrow windows).
    pub fn connect_activated(&self, f: impl Fn() + 'static) {
        self.list.connect_row_activated(move |_, _| f());
    }

    pub fn update_counts(&self, model: &gio::ListStore) {
        let items: Vec<DownloadObject> = (0..model.n_items()).filter_map(|i| model.item(i).and_downcast()).collect();
        for r in self.rows.borrow().iter() {
            let n = items.iter().filter(|d| r.section.matches(d)).count();
            r.count.set_label(&n.to_string());
            r.count.set_visible(self.queue_toggle.is_none() || n > 0);
        }
    }
}

/// A sidebar row: icon, title and count. A stopped queue is dimmed and says so to screen readers.
fn make_row(list: &gtk::ListBox, section: Section, title: &str, running: bool, classic: bool) -> Row {
    let icon = if classic {
        let image = gtk::Image::builder().pixel_size(17).build();
        image.set_paintable(section.texture().as_ref());
        image
    } else {
        gtk::Image::from_icon_name(section.icon())
    };
    let label =
        gtk::Label::builder().label(title).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build();
    let count = gtk::Label::new(Some("0"));
    count.add_css_class("dimmed");
    count.add_css_class("numeric");
    count.add_css_class("caption");
    let row_box = gtk::Box::builder().spacing(if classic { 5 } else { 12 }).build();
    let row = gtk::ListBoxRow::builder().child(&row_box).build();
    if classic {
        label.set_tooltip_text(Some(title));
        match section {
            Section::All | Section::Unfinished => row_box.append(&branch(list, &row, title)),
            Section::Finished | Section::Cancelled => row_box.set_margin_start(21),
            _ => {
                let guide = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                guide.add_css_class("tree-guide");
                row_box.append(&guide);
                row.add_css_class("tree-child");
                row.update_property(&[gtk::accessible::Property::Level(2)]);
            }
        }
    }
    row_box.append(&icon);
    row_box.append(&label);
    row_box.append(&count);
    if !running {
        label.add_css_class("dimmed");
        icon.add_css_class("dimmed");
        let stopped = gettext("Stopped");
        row.set_tooltip_text(Some(&stopped));
        row.update_property(&[gtk::accessible::Property::Description(&stopped)]);
    }
    Row { row, section, count, title: title.to_string(), running }
}
