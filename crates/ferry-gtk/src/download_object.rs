//! One download as a GObject, so list rows can bind to it.

use std::cell::Cell;
use std::rc::Rc;

use ferry_core::segments::SegmentView;
use gtk::glib;
use gtk::glib::prelude::*;
use gtk::subclass::prelude::*;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, glib::Enum)]
#[enum_type(name = "FerryDownloadState")]
pub enum DownloadState {
    #[default]
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
    /// Stopped by the user; the partial data is gone. Stays in the list until removed, and can be restarted.
    Cancelled,
}

impl DownloadState {
    pub fn is_active(self) -> bool {
        matches!(self, DownloadState::Queued | DownloadState::Downloading)
    }

    pub fn is_finished(self) -> bool {
        self == DownloadState::Completed
    }

    /// Nothing is left to download: finished or given up.
    pub fn is_over(self) -> bool {
        matches!(self, DownloadState::Completed | DownloadState::Cancelled)
    }
}

mod imp {
    use std::cell::{Cell, RefCell};

    use ferry_core::segments::SegmentView;
    use gtk::glib;
    use gtk::glib::prelude::*;
    use gtk::glib::subclass::prelude::*;

    use super::DownloadState;

    #[derive(glib::Properties, Default)]
    #[properties(wrapper_type = super::DownloadObject)]
    pub struct DownloadObject {
        #[property(get, set)]
        pub id: Cell<u64>,
        #[property(get, set)]
        pub url: RefCell<String>,
        #[property(get, set)]
        pub name: RefCell<String>,
        /// Target path, known once the server answered.
        #[property(get, set)]
        pub path: RefCell<String>,
        /// 0 while unknown.
        #[property(get, set)]
        pub size: Cell<u64>,
        #[property(get, set)]
        pub downloaded: Cell<u64>,
        #[property(get, set)]
        pub speed: Cell<u64>,
        #[property(get, set)]
        pub connections: Cell<u32>,
        #[property(get, set, builder(DownloadState::default()))]
        pub state: Cell<DownloadState>,
        #[property(get, set)]
        pub error: RefCell<String>,
        /// Seconds since the Unix epoch.
        #[property(get, set)]
        pub added: Cell<i64>,
        #[property(get, set)]
        pub resumable: Cell<bool>,
        /// The server the data comes from.
        #[property(get, set)]
        pub host: RefCell<String>,
        /// Seconds since the Unix epoch, 0 until finished.
        #[property(get, set)]
        pub finished: Cell<i64>,
        /// Connections chosen for this download, 0 = the default from the settings.
        #[property(get, set)]
        pub wanted_connections: Cell<u32>,
        /// The queue it waits in (0 = the main queue).
        #[property(get, set)]
        pub queue: Cell<u32>,
        /// A video page fetched with yt-dlp: its request as JSON, empty for an ordinary download.
        #[property(get, set)]
        pub video: RefCell<String>,
        /// What the finished file is checked against, as `sha256:<hex>`; empty for none.
        #[property(get, set)]
        pub checksum: RefCell<String>,
        /// The finished file was found to match `checksum`.
        #[property(get, set)]
        pub verified: Cell<bool>,
        /// Fetched in order from the front, so it can be watched while it downloads.
        #[property(get, set)]
        pub sequential: Cell<bool>,
        /// Other links to the same file, one per line.
        #[property(get, set)]
        pub mirrors: RefCell<String>,
        /// What the engine said about the mirrors this session, ready to show; empty until it checked them.
        #[property(get, set)]
        pub mirror_status: RefCell<String>,
        /// The servers data comes from, by [`SegmentView::source`]: the main link's first.
        pub sources: RefCell<Vec<String>>,
        /// Bumped whenever `segments` changes, so views can follow it.
        #[property(get, set)]
        pub segments_serial: Cell<u64>,
        pub segments: RefCell<Vec<SegmentView>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DownloadObject {
        const NAME: &'static str = "FerryDownloadObject";
        type Type = super::DownloadObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for DownloadObject {}
}

glib::wrapper! {
    pub struct DownloadObject(ObjectSubclass<imp::DownloadObject>);
}

impl DownloadObject {
    pub fn new(id: u64, url: &str, name: &str) -> Self {
        glib::Object::builder()
            .property("id", id)
            .property("url", url)
            .property("name", name)
            .property("added", glib::DateTime::now_utc().map(|d| d.to_unix()).unwrap_or_default())
            .build()
    }

    /// One engine event sets several properties. Refresh larger views once after the whole
    /// update, and skip the pending refresh if the view has switched downloads or closed.
    pub fn connect_updated(&self, refresh: impl Fn(&Self) + 'static) -> glib::SignalHandlerId {
        let refresh = Rc::new(refresh);
        let pending = Rc::new(Cell::new(false));
        self.connect_notify_local(None, move |d, _| {
            if pending.replace(true) {
                return;
            }
            let (pending, refresh, d) = (pending.clone(), Rc::downgrade(&refresh), d.downgrade());
            glib::idle_add_local_once(move || {
                pending.set(false);
                if let (Some(refresh), Some(d)) = (refresh.upgrade(), d.upgrade()) {
                    refresh(&d);
                }
            });
        })
    }

    pub fn category(&self) -> ferry_core::Category {
        crate::categories::category_for(&self.name())
    }

    pub fn segments(&self) -> Vec<SegmentView> {
        self.imp().segments.borrow().clone()
    }

    pub fn set_segments(&self, segments: Vec<SegmentView>) {
        *self.imp().segments.borrow_mut() = segments;
        self.set_segments_serial(self.segments_serial().wrapping_add(1));
    }

    /// The mirrors as a list.
    pub fn mirror_list(&self) -> Vec<String> {
        self.mirrors().lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
    }

    pub fn set_sources(&self, hosts: Vec<String>) {
        *self.imp().sources.borrow_mut() = hosts;
    }

    /// The server a busy segment is read from.
    pub fn source_host(&self, source: u16) -> String {
        self.imp().sources.borrow().get(source as usize).cloned().unwrap_or_else(|| self.host())
    }

    /// Fraction for the progress bar, `None` while the size is unknown.
    pub fn fraction(&self) -> Option<f64> {
        let size = self.size();
        (size > 0).then(|| (self.downloaded() as f64 / size as f64).clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_reads_one_consistent_snapshot_and_stops_on_disconnect() {
        let context = glib::MainContext::default();
        let _guard = context.acquire().unwrap();
        let d = DownloadObject::new(1, "https://example.org/file", "file");
        let snapshots = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = snapshots.clone();
        let handler = d.connect_updated(move |d| {
            seen.borrow_mut().push((d.downloaded(), d.size(), d.speed()));
        });
        d.set_downloaded(25);
        d.set_size(100);
        d.set_speed(12);
        while context.iteration(false) {}
        assert_eq!(*snapshots.borrow(), [(25, 100, 12)]);

        d.set_downloaded(50);
        d.disconnect(handler);
        while context.iteration(false) {}
        assert_eq!(snapshots.borrow().len(), 1);
    }
}
