//! Queues as the app keeps them: the main queue plus the user's own, each with an optional schedule and an action
//! for when it is done. Stored in `~/.local/share/ferry/queues.json`; the engine only learns ids and limits.

use std::io::Write;
use std::path::PathBuf;

use ferry_core::{MAIN_QUEUE, QueueConfig, QueueId, Schedule};
use gettextrs::gettext;
use gtk::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};

use crate::format::fill;

/// What happens when a queue runs out of downloads (and no other download is running).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhenDone {
    #[default]
    Nothing,
    Quit,
    Suspend,
    PowerOff,
}

impl WhenDone {
    pub const ALL: [WhenDone; 4] = [WhenDone::Nothing, WhenDone::Quit, WhenDone::Suspend, WhenDone::PowerOff];

    pub fn label(self) -> String {
        match self {
            WhenDone::Nothing => gettext("Do Nothing"),
            WhenDone::Quit => gettext("Quit Ferry"),
            WhenDone::Suspend => gettext("Suspend the Computer"),
            WhenDone::PowerOff => gettext("Shut Down the Computer"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    pub id: QueueId,
    /// Not used for the main queue, whose name is translated.
    #[serde(default)]
    pub name: String,
    /// Downloads of this queue at once; 0 = only the overall limit.
    #[serde(default)]
    pub max_active: u32,
    #[serde(default)]
    pub schedule: Option<Schedule>,
    #[serde(default)]
    pub when_done: WhenDone,
}

impl Queue {
    pub fn main() -> Self {
        Self { id: MAIN_QUEUE, name: String::new(), max_active: 0, schedule: None, when_done: WhenDone::Nothing }
    }

    pub fn is_main(&self) -> bool {
        self.id == MAIN_QUEUE
    }

    pub fn title(&self) -> String {
        if self.is_main() || self.name.trim().is_empty() { gettext("Main Queue") } else { self.name.clone() }
    }

    pub fn config(&self) -> QueueConfig {
        QueueConfig { id: self.id, max_active: self.max_active as usize }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct QueueFile {
    version: u32,
    queues: Vec<Queue>,
}

fn file_path() -> PathBuf {
    glib::user_data_dir().join("ferry").join("queues.json")
}

/// The saved queues, the main one first. Before the first save, the old "quit when all downloads are done"
/// preference becomes the main queue's action.
pub fn load(settings: &gio::Settings) -> Vec<Queue> {
    let saved = std::fs::read(file_path()).ok().and_then(|b| serde_json::from_slice::<QueueFile>(&b).ok());
    let mut queues = match saved {
        Some(f) => f.queues,
        None => {
            let mut main = Queue::main();
            if settings.boolean("quit-when-done") {
                main.when_done = WhenDone::Quit;
            }
            vec![main]
        }
    };
    queues.retain(|q| q.schedule.is_none_or(|s| s.is_valid()));
    let main = queues.iter().position(Queue::is_main).map(|i| queues.remove(i)).unwrap_or_else(Queue::main);
    queues.insert(0, Queue { schedule: None, ..main });
    queues
}

pub fn save(queues: &[Queue]) -> std::io::Result<()> {
    let path = file_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        let data = QueueFile { version: 1, queues: queues.to_vec() };
        f.write_all(&serde_json::to_vec_pretty(&data).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
    }
    std::fs::rename(tmp, path)
}

/// The weekday (0 = Monday) and the minute of the day, by the local clock.
pub fn local_now() -> (u8, u16) {
    match glib::DateTime::now_local() {
        Ok(t) => ((t.day_of_week() - 1).clamp(0, 6) as u8, (t.hour() * 60 + t.minute()) as u16),
        Err(_) => (0, 0),
    }
}

/// Short day names in the user's language, Monday first.
pub fn day_names() -> [String; 7] {
    // 1 January 2024 was a Monday.
    std::array::from_fn(|i| {
        glib::DateTime::from_local(2024, 1, 1 + i as i32, 12, 0, 0.0)
            .ok()
            .and_then(|d| d.format("%a").ok())
            .map(|s| s.to_string())
            .unwrap_or_default()
    })
}

pub fn time_text(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// "Weekdays, 23:00–07:00" and the like.
pub fn schedule_summary(s: &Schedule) -> String {
    let days = match s.days & Schedule::EVERY_DAY {
        Schedule::EVERY_DAY => gettext("Every day"),
        0b001_1111 => gettext("Weekdays"),
        0b110_0000 => gettext("Weekends"),
        bits => {
            let names = day_names();
            (0..7).filter(|d| bits & (1 << d) != 0).map(|d| names[d].clone()).collect::<Vec<_>>().join(", ")
        }
    };
    let times = match s.stop {
        Some(stop) if stop == s.start => gettext("all day"),
        // Translators: a time window, e.g. "23:00–07:00"
        Some(stop) => fill(&gettext("{}–{}"), &[&time_text(s.start), &time_text(stop)]),
        // Translators: a start time, e.g. "from 02:00"
        None => fill(&gettext("from {}"), &[&time_text(s.start)]),
    };
    // Translators: days, then times, e.g. "Weekdays, 23:00–07:00"
    fill(&gettext("{}, {}"), &[&days, &times])
}

/// Suspends or shuts down the computer.
#[cfg(windows)]
pub async fn power_action(action: WhenDone) -> Result<(), glib::Error> {
    let result = match action {
        WhenDone::Suspend => crate::win32::suspend(),
        WhenDone::PowerOff => crate::win32::power_off(),
        _ => return Ok(()),
    };
    result.map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e.to_string()))
}

/// Asks logind to suspend or power off the computer. The user's session is allowed to without a password on
/// desktop systems; polkit asks otherwise.
#[cfg(not(windows))]
pub async fn power_action(action: WhenDone) -> Result<(), glib::Error> {
    let method = match action {
        WhenDone::Suspend => "Suspend",
        WhenDone::PowerOff => "PowerOff",
        _ => return Ok(()),
    };
    let bus = gio::bus_get_future(gio::BusType::System).await?;
    bus.call_future(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        method,
        // `interactive`: let polkit ask for a password when it has to.
        Some(&(true,).into()),
        None,
        gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION,
        30_000,
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_text_pads() {
        assert_eq!(time_text(0), "00:00");
        assert_eq!(time_text(23 * 60 + 5), "23:05");
    }

    #[test]
    fn queue_file_reads_partial_entries() {
        let f: QueueFile = serde_json::from_str(r#"{"version":1,"queues":[{"id":3,"name":"Night"}]}"#).unwrap();
        assert_eq!(f.queues[0].when_done, WhenDone::Nothing);
        assert_eq!(f.queues[0].schedule, None);
    }
}
