//! When a queue runs: days of the week and a time window, read against the local clock the caller passes in.
//!
//! The engine has no clock of its own on purpose (no time-zone database): the app asks [`Schedule::is_open`] every
//! minute or so and starts or stops the queue with [`crate::Command::SetQueueRunning`].

use serde::{Deserialize, Serialize};

/// Minutes in a day.
const DAY: u16 = 24 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    /// Bit 0 is Monday … bit 6 is Sunday: the days the window starts on.
    pub days: u8,
    /// Minutes after midnight.
    pub start: u16,
    /// Minutes after midnight; earlier than `start` means the window runs past midnight (23:00–07:00).
    /// `None`: the queue runs from `start` until it is empty.
    pub stop: Option<u16>,
}

impl Schedule {
    pub const EVERY_DAY: u8 = 0b111_1111;

    /// Whether the queue should run at `minute` (after midnight) on `weekday` (0 = Monday).
    pub fn is_open(&self, weekday: u8, minute: u16) -> bool {
        let starts_on = |day: u8| self.days & (1 << (day % 7)) != 0;
        let yesterday = (weekday + 6) % 7;
        match self.stop {
            // Open-ended: from the start time to the end of that day; the app keeps the queue going until it is done.
            None => starts_on(weekday) && minute >= self.start,
            Some(stop) if stop == self.start => starts_on(weekday),
            Some(stop) if stop > self.start => starts_on(weekday) && (self.start..stop).contains(&minute),
            // Past midnight: tonight's window, or the tail of last night's.
            Some(stop) => (starts_on(weekday) && minute >= self.start) || (starts_on(yesterday) && minute < stop),
        }
    }

    /// Whether the window is valid: at least one day, times within a day.
    pub fn is_valid(&self) -> bool {
        self.days & Self::EVERY_DAY != 0 && self.start < DAY && self.stop.is_none_or(|s| s < DAY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: u8 = 0;
    const TUE: u8 = 1;
    const SUN: u8 = 6;

    fn at(h: u16, m: u16) -> u16 {
        h * 60 + m
    }

    #[test]
    fn daytime_window() {
        let s = Schedule { days: 1 << MON, start: at(9, 0), stop: Some(at(17, 30)) };
        assert!(!s.is_open(MON, at(8, 59)));
        assert!(s.is_open(MON, at(9, 0)));
        assert!(s.is_open(MON, at(17, 29)));
        assert!(!s.is_open(MON, at(17, 30)));
        assert!(!s.is_open(TUE, at(12, 0)));
    }

    #[test]
    fn overnight_window_belongs_to_the_day_it_starts() {
        let s = Schedule { days: 1 << SUN, start: at(23, 0), stop: Some(at(7, 0)) };
        assert!(s.is_open(SUN, at(23, 30)));
        // Monday morning is the tail of Sunday night.
        assert!(s.is_open(MON, at(6, 59)));
        assert!(!s.is_open(MON, at(7, 0)));
        assert!(!s.is_open(MON, at(23, 30)));
        assert!(!s.is_open(SUN, at(6, 0)));
    }

    #[test]
    fn open_ended_and_all_day() {
        let open = Schedule { days: Schedule::EVERY_DAY, start: at(2, 0), stop: None };
        assert!(!open.is_open(TUE, at(1, 59)));
        assert!(open.is_open(TUE, at(23, 59)));
        let all_day = Schedule { days: 1 << TUE, start: 0, stop: Some(0) };
        assert!(all_day.is_open(TUE, 0) && all_day.is_open(TUE, at(23, 59)));
        assert!(!all_day.is_open(MON, at(12, 0)));
    }

    #[test]
    fn validity() {
        assert!(Schedule { days: 1, start: 0, stop: None }.is_valid());
        assert!(!Schedule { days: 0, start: 0, stop: None }.is_valid());
        assert!(!Schedule { days: 1, start: DAY, stop: None }.is_valid());
        assert!(!Schedule { days: 1, start: 0, stop: Some(DAY) }.is_valid());
    }
}
