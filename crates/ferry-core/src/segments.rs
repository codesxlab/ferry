//! Dynamic segmentation.
//!
//! A file is split into byte ranges that are fetched in parallel. When a connection finishes its range it does not
//! sit idle: it takes over the second half of the largest range that is still being fetched. The connection that owns
//! that range notices its range got shorter and stops at the new end.
//!
//! In order (for watching a video while it downloads) the file is instead fetched in chunks from the front: each
//! connection takes the first chunk nobody has, so the start of the file is complete as early as possible.

use serde::{Deserialize, Serialize};

/// A byte range `[start, end)` of the file; `pos` is the next byte to fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub start: u64,
    pub end: u64,
    pub pos: u64,
}

impl Segment {
    pub fn new(start: u64, end: u64) -> Self {
        Self { start, end, pos: start }
    }

    pub fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.pos)
    }

    pub fn is_done(&self) -> bool {
        self.pos >= self.end
    }
}

/// A segment as the UI sees it: its range, how far it got, whether a connection works on it and how fast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentView {
    pub start: u64,
    /// `u64::MAX` while the end is unknown (a single open-ended stream).
    pub end: u64,
    pub pos: u64,
    pub busy: bool,
    /// Bytes per second over the last progress interval.
    pub speed: u64,
    /// Where a busy segment is read from: 0 the main link, then the download's sources in the order of
    /// [`crate::engine::Event::Mirrors`] `hosts`.
    pub source: u16,
}

/// The segments of one download plus which of them a connection is working on.
#[derive(Clone, Debug, Default)]
pub struct SegmentMap {
    segments: Vec<Segment>,
    busy: Vec<bool>,
}

impl SegmentMap {
    /// Splits `size` bytes into at most `parts` equal ranges, none smaller than `min_size` (except a short file).
    pub fn split(size: u64, parts: usize, min_size: u64) -> Self {
        let parts = parts.max(1) as u64;
        let by_size = (size / min_size.max(1)).max(1);
        let count = parts.min(by_size);
        let base = size / count;
        let mut segments = Vec::with_capacity(count as usize);
        let mut start = 0;
        for i in 0..count {
            let end = if i == count - 1 { size } else { start + base };
            segments.push(Segment::new(start, end));
            start = end;
        }
        Self::from_segments(segments)
    }

    /// One open-ended range, for servers without range support or without a known size.
    pub fn single(size: Option<u64>) -> Self {
        Self::from_segments(vec![Segment::new(0, size.unwrap_or(u64::MAX))])
    }

    /// Rebuilds the map from saved segments (all idle).
    pub fn from_segments(segments: Vec<Segment>) -> Self {
        let busy = vec![false; segments.len()];
        Self { segments, busy }
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub fn get(&self, index: usize) -> Segment {
        self.segments[index]
    }

    /// Bytes fetched so far.
    pub fn downloaded(&self) -> u64 {
        self.segments.iter().map(|s| s.pos - s.start).sum()
    }

    pub fn is_complete(&self) -> bool {
        self.segments.iter().all(Segment::is_done)
    }

    pub fn is_busy(&self, index: usize) -> bool {
        self.busy[index]
    }

    /// Whether another connection would find something to do: an idle unfinished segment, or one big enough to split.
    pub fn has_work(&self, min_split: u64) -> bool {
        let idle = (0..self.segments.len()).any(|i| !self.busy[i] && !self.segments[i].is_done());
        idle || self
            .segments
            .iter()
            .filter(|s| !s.is_done() && s.end != u64::MAX)
            .any(|s| s.remaining() >= min_split.max(1) * 2)
    }

    /// Takes an unfinished segment nobody works on.
    pub fn claim_idle(&mut self) -> Option<usize> {
        let index = (0..self.segments.len()).find(|&i| !self.busy[i] && !self.segments[i].is_done())?;
        self.busy[index] = true;
        Some(index)
    }

    /// Splits the segment with the most bytes left and hands its second half to the caller.
    /// Returns `None` when no segment has at least `2 * min_split` bytes left.
    pub fn steal(&mut self, min_split: u64) -> Option<usize> {
        let (victim, remaining) = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_done() && s.end != u64::MAX)
            .map(|(i, s)| (i, s.remaining()))
            .max_by_key(|&(_, r)| r)?;
        if remaining < min_split.max(1) * 2 {
            return None;
        }
        let old = self.segments[victim];
        let mid = old.pos + remaining / 2;
        self.segments[victim].end = mid;
        self.segments.push(Segment::new(mid, old.end));
        self.busy.push(true);
        Some(self.segments.len() - 1)
    }

    /// When a segment is done and the segment that starts at its end is idle and untouched, absorbs it, so the same
    /// connection keeps reading instead of opening a new request. The absorbed segment becomes empty.
    pub fn extend_into_next(&mut self, index: usize) -> bool {
        let end = self.segments[index].end;
        let next = (0..self.segments.len()).find(|&j| {
            let s = self.segments[j];
            j != index && !self.busy[j] && s.start == end && s.pos == s.start && !s.is_done()
        });
        let Some(j) = next else { return false };
        let new_end = self.segments[j].end;
        self.segments[index].end = new_end;
        self.segments[j] = Segment::new(new_end, new_end);
        true
    }

    /// For downloading in order: claims the idle range that starts first, cut to at most `chunk` bytes (the rest
    /// stays idle as a range of its own).
    pub fn claim_front(&mut self, chunk: u64) -> Option<usize> {
        let index = (0..self.segments.len())
            .filter(|&i| !self.busy[i] && !self.segments[i].is_done())
            .min_by_key(|&i| self.segments[i].pos)?;
        self.cut(index, chunk);
        self.busy[index] = true;
        Some(index)
    }

    /// Ends segment `index` `chunk` bytes after its position; the cut-off rest becomes an idle segment.
    fn cut(&mut self, index: usize, chunk: u64) {
        let s = self.segments[index];
        let chunk = chunk.max(1);
        if s.end != u64::MAX && s.remaining() > chunk {
            let at = s.pos + chunk;
            self.segments[index].end = at;
            self.segments.push(Segment::new(at, s.end));
            self.busy.push(false);
        }
    }

    /// Switches a download to fetching in order while it runs: every unfinished range longer than `chunk` is cut
    /// after its first chunk, so connections far ahead finish soon and come back to the front.
    pub fn make_sequential(&mut self, chunk: u64) {
        for index in 0..self.segments.len() {
            self.cut(index, chunk);
        }
    }

    /// Like [`Self::extend_into_next`], for in order: takes at most `chunk` bytes of the next range, and only when
    /// that range is the front (the first one nobody has); otherwise the connection should go back to the front.
    pub fn extend_into_next_chunk(&mut self, index: usize, chunk: u64) -> bool {
        let end = self.segments[index].end;
        let front = (0..self.segments.len())
            .filter(|&j| j != index && !self.busy[j] && !self.segments[j].is_done())
            .min_by_key(|&j| self.segments[j].pos);
        let Some(j) = front else { return false };
        let s = self.segments[j];
        if s.start != end || s.pos != s.start {
            return false;
        }
        self.cut(j, chunk);
        self.extend_into_next(index)
    }

    /// The segments for the resume file: sorted, with finished ranges folded into the range after them (which keeps
    /// growing in order). Only for saving: indexes of the live map stay as they are.
    pub fn compacted(&self) -> Vec<Segment> {
        let mut sorted: Vec<Segment> = self.segments.iter().copied().filter(|s| s.end > s.start).collect();
        sorted.sort_by_key(|s| s.start);
        let mut out: Vec<Segment> = Vec::with_capacity(sorted.len());
        for s in sorted {
            match out.last_mut() {
                Some(prev) if prev.is_done() && prev.end == s.start => *prev = Segment { start: prev.start, ..s },
                _ => out.push(s),
            }
        }
        out
    }

    /// Marks a segment as no longer worked on.
    pub fn release(&mut self, index: usize) {
        self.busy[index] = false;
    }

    /// Records `len` bytes fetched for a segment, never past its (possibly shortened) end.
    /// Returns how many of them belong to the segment.
    pub fn advance(&mut self, index: usize, len: u64) -> u64 {
        let segment = &mut self.segments[index];
        let allowed = len.min(segment.remaining());
        segment.pos += allowed;
        allowed
    }

    /// Ends an open-ended segment at its current position (the stream finished).
    pub fn close_open_end(&mut self, index: usize) {
        let segment = &mut self.segments[index];
        segment.end = segment.pos;
    }

    /// Restarts a segment from its start (a server that cannot resume).
    pub fn rewind(&mut self, index: usize) {
        let segment = &mut self.segments[index];
        segment.pos = segment.start;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_order_each_connection_takes_the_next_chunk_from_the_front() {
        let mut map = SegmentMap::split(100, 1, 1);
        let a = map.claim_front(10).unwrap();
        let b = map.claim_front(10).unwrap();
        let c = map.claim_front(10).unwrap();
        let starts: Vec<u64> = [a, b, c].iter().map(|&i| map.get(i).start).collect();
        assert_eq!(starts, vec![0, 10, 20]);
        assert!([a, b, c].iter().all(|&i| map.get(i).end - map.get(i).start == 10));
        // The chunk after the first is taken: its connection goes back to the front instead.
        map.advance(a, 10);
        assert!(!map.extend_into_next_chunk(a, 10));
        map.release(a);
        let d = map_claim(&mut map);
        assert_eq!(map.get(d).start, 30);

        // Alone at the front: it goes on with the next chunk only, not the whole rest of the file.
        let mut map = SegmentMap::split(100, 1, 1);
        let a = map.claim_front(10).unwrap();
        map.advance(a, 10);
        assert!(map.extend_into_next_chunk(a, 10));
        assert_eq!((map.get(a).start, map.get(a).end), (0, 20));
        let b = map_claim(&mut map);
        assert_eq!((map.get(b).start, map.get(b).end), (20, 30));
    }

    impl SegmentMap {
        fn claim_specific_for_test(&mut self, index: usize) {
            self.busy[index] = true;
        }
    }

    fn map_claim(map: &mut SegmentMap) -> usize {
        map.claim_front(10).unwrap()
    }

    #[test]
    fn switching_to_in_order_cuts_long_ranges_after_one_chunk() {
        let mut map = SegmentMap::split(1000, 4, 1);
        let first = map.claim_idle().unwrap();
        map.advance(first, 5);
        map.make_sequential(50);
        assert_eq!(map.get(first).end, 55);
        let covered: u64 = map.segments().iter().map(|s| s.end - s.start).sum();
        assert_eq!(covered, 1000);
        // The next claim is the front, right after the busy first chunk, and one chunk long.
        let next = map.claim_front(50).unwrap();
        assert_eq!((map.get(next).start, map.get(next).end), (55, 105));
        // A connection far ahead finishes its chunk and does not go on there: the front is elsewhere.
        let far = (0..map.segments().len()).find(|&i| map.get(i).start == 250).unwrap();
        map.claim_specific_for_test(far);
        map.advance(far, 50);
        assert!(!map.extend_into_next_chunk(far, 50));
    }

    #[test]
    fn the_resume_file_folds_finished_chunks_into_the_next() {
        let mut map = SegmentMap::split(100, 1, 1);
        let a = map.claim_front(30).unwrap();
        let b = map.claim_front(30).unwrap();
        map.advance(a, 30);
        map.advance(b, 12);
        let saved = map.compacted();
        assert_eq!(saved, vec![Segment { start: 0, end: 60, pos: 42 }, Segment { start: 60, end: 100, pos: 60 }]);
        assert_eq!(SegmentMap::from_segments(saved).downloaded(), 42);
    }

    #[test]
    fn split_covers_the_file_without_gaps() {
        let map = SegmentMap::split(1000, 3, 1);
        let s = map.segments();
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].start, 0);
        assert_eq!(s[2].end, 1000);
        assert!(s.windows(2).all(|w| w[0].end == w[1].start));
    }

    #[test]
    fn split_respects_the_minimum_size() {
        assert_eq!(SegmentMap::split(100, 8, 40).segments().len(), 2);
        assert_eq!(SegmentMap::split(10, 8, 40).segments().len(), 1);
    }

    #[test]
    fn steal_takes_the_second_half_of_the_largest_remainder() {
        let mut map = SegmentMap::split(1000, 2, 1);
        let a = map.claim_idle().unwrap();
        let b = map.claim_idle().unwrap();
        map.advance(a, 500); // segment a done
        map.advance(b, 100); // segment b at 600, 400 left
        let c = map.steal(10).unwrap();
        assert_eq!(map.get(b).end, 800);
        assert_eq!(map.get(c), Segment { start: 800, end: 1000, pos: 800 });
        // The owner of b can no longer write past 800.
        assert_eq!(map.advance(b, 1000), 200);
        assert!(map.get(b).is_done());
    }

    #[test]
    fn extend_absorbs_the_idle_untouched_neighbour() {
        let mut map = SegmentMap::split(300, 3, 1);
        let a = map.claim_idle().unwrap(); // [0,100)
        map.advance(a, 100);
        assert!(map.extend_into_next(a));
        assert_eq!(map.get(a).end, 200);
        assert_eq!(map.downloaded(), 100);
        // The neighbour [200,300) is now busy: no extension.
        let c = map.claim_idle().unwrap();
        assert_eq!(map.get(c).start, 200);
        map.advance(a, 100);
        assert!(!map.extend_into_next(a));
        map.advance(c, 100);
        assert!(map.is_complete());
    }

    #[test]
    fn extend_skips_a_started_neighbour() {
        let mut map = SegmentMap::split(200, 2, 1);
        let a = map.claim_idle().unwrap();
        let b = map.claim_idle().unwrap();
        map.advance(b, 10);
        map.release(b);
        map.advance(a, 100);
        assert!(!map.extend_into_next(a));
    }

    #[test]
    fn steal_refuses_small_remainders() {
        let mut map = SegmentMap::split(100, 1, 1);
        let a = map.claim_idle().unwrap();
        map.advance(a, 90);
        assert!(map.steal(10).is_none());
    }

    #[test]
    fn has_work_sees_idle_and_splittable_segments() {
        let mut map = SegmentMap::split(100, 2, 10);
        assert!(map.has_work(10));
        let a = map.claim_idle().unwrap();
        let b = map.claim_idle().unwrap();
        // Both halves are taken but each is still big enough to split.
        assert!(map.has_work(10));
        assert!(!map.has_work(30));
        map.advance(a, 50);
        map.advance(b, 50);
        assert!(!map.has_work(1));
    }

    #[test]
    fn downloaded_counts_every_segment() {
        let mut map = SegmentMap::split(1000, 4, 1);
        let a = map.claim_idle().unwrap();
        let b = map.claim_idle().unwrap();
        map.advance(a, 10);
        map.advance(b, 20);
        assert_eq!(map.downloaded(), 30);
        assert!(!map.is_complete());
    }

    #[test]
    fn open_ended_segment_closes_where_the_stream_ended() {
        let mut map = SegmentMap::single(None);
        let a = map.claim_idle().unwrap();
        map.advance(a, 1234);
        map.close_open_end(a);
        assert!(map.is_complete());
        assert_eq!(map.downloaded(), 1234);
    }
}
