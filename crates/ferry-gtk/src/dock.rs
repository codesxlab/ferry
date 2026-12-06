//! Progress on the dock icon, for docks and task bars that show it (Ubuntu Dock, Dash to Dock, Plasma's task
//! manager, Plank): the com.canonical.Unity.LauncherEntry signal on the session bus, naming Ferry's desktop file.
//! Other desktops ignore it; Cinnamon gets the same progress through window hints ([`crate::xapp`]).

use std::cell::Cell;

use gtk::glib;
use gtk::prelude::*;

use crate::config::APP_ID;

const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

/// What the dock shows: how many downloads run and how far they got together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockState {
    pub running: usize,
    /// 0.0–1.0, `None` while no running download knows its size.
    pub progress: Option<f64>,
}

/// Sends the dock what changed since last time (progress in whole percent, so it is not sent every second for
/// nothing).
#[derive(Default)]
pub struct Dock {
    last: Cell<Option<(usize, Option<u32>)>>,
}

impl Dock {
    pub fn update(&self, app: &gtk::Application, state: DockState) {
        let percent = state.progress.map(|p| (p.clamp(0.0, 1.0) * 100.0).round() as u32);
        if self.last.get() == Some((state.running, percent)) {
            return;
        }
        self.last.set(Some((state.running, percent)));
        let Some(connection) = app.dbus_connection() else { return };
        let props = glib::VariantDict::new(None);
        props.insert_value("count", &(state.running as i64).to_variant());
        props.insert_value("count-visible", &(state.running > 0).to_variant());
        props.insert_value("progress", &(f64::from(percent.unwrap_or(0)) / 100.0).to_variant());
        props.insert_value("progress-visible", &(state.running > 0 && percent.is_some()).to_variant());
        let uri = format!("application://{APP_ID}.desktop");
        let path = format!("/com/canonical/unity/launcherentry/{}", fnv1a(uri.as_bytes()));
        let body = (uri, props.end()).to_variant();
        if let Err(e) = connection.emit_signal(None, &path, INTERFACE, "Update", Some(&body)) {
            eprintln!("ferry: cannot update the dock: {e}");
        }
    }

    /// Takes the progress off the dock (Ferry is quitting).
    pub fn clear(&self, app: &gtk::Application) {
        self.update(app, DockState { running: 0, progress: None });
    }
}

/// The usual object path ends in a number made from the desktop file name; snaps only allow such paths.
fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193))
}

/// The dock state for these (running, downloaded, size) triples; a size of 0 is unknown.
pub fn state_of(running: impl Iterator<Item = (u64, u64)>) -> DockState {
    let (mut count, mut done, mut total, mut unknown) = (0usize, 0u64, 0u64, false);
    for (downloaded, size) in running {
        count += 1;
        if size == 0 {
            unknown = true;
        } else {
            done += downloaded.min(size);
            total += size;
        }
    }
    let progress = (total > 0 && !unknown).then(|| done as f64 / total as f64);
    DockState { running: count, progress }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_object_path_number_is_stable() {
        assert_eq!(fnv1a(b""), 0x811c_9dc5);
        assert_eq!(fnv1a(b"a"), 0xe40c_292c);
    }

    #[test]
    fn progress_is_the_share_of_all_running_bytes() {
        assert_eq!(state_of([].into_iter()), DockState { running: 0, progress: None });
        assert_eq!(state_of([(50, 100), (150, 300)].into_iter()), DockState { running: 2, progress: Some(0.5) });
        // One size unknown: no bar, only the count.
        assert_eq!(state_of([(50, 100), (10, 0)].into_iter()), DockState { running: 2, progress: None });
    }
}
