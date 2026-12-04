//! One download as a GObject, so list rows can bind to it.

use gtk::glib;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, glib::Enum)]
#[enum_type(name = "FerryDownloadState")]
pub enum DownloadState {
    #[default]
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
}

impl DownloadState {
    pub fn is_active(self) -> bool {
        matches!(self, DownloadState::Queued | DownloadState::Downloading)
    }

    pub fn is_finished(self) -> bool {
        self == DownloadState::Completed
    }
}

mod imp {
    use std::cell::{Cell, RefCell};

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

    /// Fraction for the progress bar, `None` while the size is unknown.
    pub fn fraction(&self) -> Option<f64> {
        let size = self.size();
        (size > 0).then(|| (self.downloaded() as f64 / size as f64).clamp(0.0, 1.0))
    }
}
