//! Events waiting to be delivered, in the order they were made, kept on disk so that a restart, a crash or
//! a power cut loses none of them. While OEE Line or the broker cannot be reached they pile up here; when
//! `max` is reached the oldest go first. Losing old events costs little, because counters are sent as
//! running totals and every heartbeat repeats the machine's current state.
//!
//! On disk (`<state_dir>/outbox/`): segment files `<n>.jsonl`, one event per line, at most
//! [`SEGMENT_EVENTS`] per file, and `acked`, the position (`<segment> <line>`) of the first event not yet
//! delivered or dropped. New events are appended and synced to disk by [`Outbox::flush`]; `acked` is
//! replaced atomically after each delivery. Segments wholly before `acked` are deleted.
//!
//! Delivery is at least once: a crash between a delivery and the `acked` update sends those events again,
//! and OEE Line ignores them by their `uid`. A crash can lose only events pushed since the last flush (the
//! sender flushes every time it takes new events in). A line cut short by a crash is dropped on open.
//!
//! [`Outbox::memory`] keeps events in memory only (used when the state directory cannot be written).

use crate::machine::Event;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Events per segment file.
pub const SEGMENT_EVENTS: u64 = 1000;

/// Where an event sits on disk: segment number and line in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Pos {
    seg: u64,
    line: u64,
}

struct Disk {
    dir: PathBuf,
    file: File,
    /// Segment being written and the lines it holds.
    seg: u64,
    lines: u64,
    /// Appended but not synced yet.
    unsynced: bool,
    /// The first not-delivered position changed (drops) and `acked` was not written yet.
    acked_stale: bool,
    /// The last disk error, reported once until writing works again.
    failing: bool,
}

pub struct Outbox {
    queue: VecDeque<(Pos, Event)>,
    max: usize,
    dropped: u64,
    disk: Option<Disk>,
}

fn seg_path(dir: &Path, seg: u64) -> PathBuf {
    dir.join(format!("{seg:016}.jsonl"))
}

fn read_acked(dir: &Path) -> Pos {
    fs::read_to_string(dir.join("acked"))
        .ok()
        .and_then(|s| {
            let mut it = s.split_whitespace().map(|p| p.parse::<u64>().ok());
            Some(Pos {
                seg: it.next()??,
                line: it.next()??,
            })
        })
        .unwrap_or(Pos { seg: 0, line: 0 })
}

/// Replaces `acked` atomically: write a temporary file, sync it, rename it over the old one.
fn write_acked(dir: &Path, p: Pos) -> std::io::Result<()> {
    let tmp = dir.join("acked.tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(format!("{} {}\n", p.seg, p.line).as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, dir.join("acked"))?;
    // The rename itself is durable once the directory is synced (not possible on every platform).
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

fn segments(dir: &Path) -> std::io::Result<Vec<u64>> {
    let mut segs: Vec<u64> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".jsonl")?
                .parse::<u64>()
                .ok()
        })
        .collect();
    segs.sort_unstable();
    Ok(segs)
}

impl Outbox {
    /// In memory only: nothing survives a restart.
    pub fn memory(max: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            max: max.max(1),
            dropped: 0,
            disk: None,
        }
    }

    /// Opens (or creates) the outbox in `dir` and loads the events not delivered before the last stop.
    pub fn open(dir: &Path, max: usize) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let acked = read_acked(dir);
        let mut queue = VecDeque::new();
        let mut skipped = 0u64;
        let segs = segments(dir)?;
        let mut last = None;
        for &seg in &segs {
            let path = seg_path(dir, seg);
            if seg < acked.seg {
                fs::remove_file(&path)?;
                continue;
            }
            let mut f = OpenOptions::new().read(true).write(true).open(&path)?;
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes)?;
            // A last line without its newline was cut short by a crash: cut it off.
            let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
            if complete < bytes.len() {
                f.set_len(complete as u64)?;
                f.sync_all()?;
            }
            let mut lines = 0u64;
            for raw in bytes[..complete].split(|&b| b == b'\n') {
                if raw.is_empty() {
                    continue;
                }
                let pos = Pos { seg, line: lines };
                lines += 1;
                if pos < acked {
                    continue;
                }
                match serde_json::from_slice::<Event>(raw) {
                    Ok(e) => queue.push_back((pos, e)),
                    Err(_) => skipped += 1,
                }
            }
            last = Some((seg, lines));
        }
        if skipped > 0 {
            tracing::warn!("outbox: {skipped} unreadable event(s) skipped");
        }
        // Keep writing the last segment while it has room, else start the next one (never before `acked`).
        let (seg, lines) = match last {
            Some((s, l)) if l < SEGMENT_EVENTS && s >= acked.seg => (s, l),
            Some((s, _)) => (s.max(acked.seg) + 1, 0),
            None => (acked.seg, 0),
        };
        // After a disk error `acked` can point past what was written: start beyond it, or new events would
        // look delivered at the next start.
        let (seg, lines) = if (Pos { seg, line: lines }) < acked {
            (acked.seg + 1, 0)
        } else {
            (seg, lines)
        };
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(seg_path(dir, seg))?;
        let mut o = Self {
            queue,
            max: max.max(1),
            dropped: 0,
            disk: Some(Disk {
                dir: dir.to_path_buf(),
                file,
                seg,
                lines,
                unsynced: false,
                acked_stale: false,
                failing: false,
            }),
        };
        // A smaller `max` than before: the oldest go.
        while o.queue.len() > o.max {
            o.queue.pop_front();
            o.dropped += 1;
        }
        if o.dropped > 0
            && let Some(d) = &mut o.disk
        {
            d.acked_stale = true;
        }
        o.flush();
        Ok(o)
    }

    pub fn push(&mut self, e: Event) {
        if self.queue.len() >= self.max {
            self.queue.pop_front();
            self.dropped += 1;
            if let Some(d) = &mut self.disk {
                d.acked_stale = true;
            }
        }
        let pos = match &mut self.disk {
            None => Pos { seg: 0, line: 0 },
            Some(d) => {
                let r = d.append(&e);
                d.report(r, "cannot write the outbox");
                Pos {
                    seg: d.seg,
                    line: d.lines - 1,
                }
            }
        };
        self.queue.push_back((pos, e));
    }

    /// Makes every pushed event durable (and records drops). Called after each round of pushes.
    pub fn flush(&mut self) {
        let next = self.next_pos();
        if let Some(d) = &mut self.disk {
            let mut r = Ok(());
            if d.unsynced {
                r = d.file.sync_data();
                if r.is_ok() {
                    d.unsynced = false;
                }
            }
            if r.is_ok() && d.acked_stale {
                r = d.set_acked(next);
            }
            d.report(r, "cannot sync the outbox");
        }
    }

    /// The oldest `n` events, still queued (remove them with [`Outbox::confirm`] once delivered).
    pub fn peek(&self, n: usize) -> Vec<Event> {
        self.queue.iter().take(n).map(|(_, e)| e.clone()).collect()
    }

    /// Removes the `n` oldest events after they were delivered, and records that on disk.
    pub fn confirm(&mut self, n: usize) {
        for _ in 0..n.min(self.queue.len()) {
            self.queue.pop_front();
        }
        let next = self.next_pos();
        if let Some(d) = &mut self.disk {
            let r = d.set_acked(next);
            d.report(r, "cannot record delivered events");
        }
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Events dropped because the outbox was full, since start.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Whether events survive a restart.
    pub fn on_disk(&self) -> bool {
        self.disk.is_some()
    }

    /// The position of the first event still waiting, or where the next one will be written.
    fn next_pos(&self) -> Pos {
        match (self.queue.front(), &self.disk) {
            (Some((p, _)), _) => *p,
            (None, Some(d)) => Pos {
                seg: d.seg,
                line: d.lines,
            },
            (None, None) => Pos { seg: 0, line: 0 },
        }
    }
}

impl Disk {
    fn append(&mut self, e: &Event) -> std::io::Result<()> {
        if self.lines >= SEGMENT_EVENTS {
            self.file.sync_data()?;
            self.seg += 1;
            self.lines = 0;
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(seg_path(&self.dir, self.seg))?;
        }
        let mut line = serde_json::to_vec(e).expect("event serializes");
        line.push(b'\n');
        // The line counts as written even if the write fails, so positions stay unique; a short write leaves
        // a cut line that the next open drops (and a later append would make unreadable, then skipped).
        self.lines += 1;
        self.unsynced = true;
        let end = self.file.seek(SeekFrom::End(0))?;
        if let Err(err) = self.file.write_all(&line) {
            let _ = self.file.set_len(end);
            return Err(err);
        }
        Ok(())
    }

    fn set_acked(&mut self, p: Pos) -> std::io::Result<()> {
        write_acked(&self.dir, p)?;
        self.acked_stale = false;
        for seg in segments(&self.dir)? {
            if seg < p.seg {
                fs::remove_file(seg_path(&self.dir, seg))?;
            }
        }
        Ok(())
    }

    fn report(&mut self, r: std::io::Result<()>, what: &str) {
        match r {
            Err(e) if !self.failing => {
                tracing::error!(
                    "{what} in {}: {e} (events are kept in memory meanwhile)",
                    self.dir.display()
                );
                self.failing = true;
            }
            Ok(()) if self.failing => {
                tracing::info!("outbox in {} writable again", self.dir.display());
                self.failing = false;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(n: u64) -> Event {
        Event {
            shots_total: Some(n),
            ..Event::new("M", n, format!("u{n}"))
        }
    }

    fn ts(o: &Outbox) -> Vec<u64> {
        o.peek(usize::MAX).iter().map(|e| e.ts).collect()
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "oee-edge-outbox-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn keeps_order_and_only_removes_what_was_confirmed() {
        let mut o = Outbox::memory(10);
        for n in 1..=5 {
            o.push(ev(n));
        }
        let batch = o.peek(3);
        assert_eq!(
            batch.iter().map(|e| e.ts).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        // Delivery failed: nothing confirmed, the same batch comes again.
        assert_eq!(o.peek(3), batch);
        o.confirm(3);
        assert_eq!(ts(&o), vec![4, 5]);
    }

    #[test]
    fn drops_the_oldest_when_full() {
        let mut o = Outbox::memory(3);
        for n in 1..=5 {
            o.push(ev(n));
        }
        assert_eq!(ts(&o), vec![3, 4, 5]);
        assert_eq!(o.dropped(), 2);
    }

    #[test]
    fn undelivered_events_survive_a_restart() {
        let dir = tmp();
        {
            let mut o = Outbox::open(&dir, 100).unwrap();
            for n in 1..=5 {
                o.push(ev(n));
            }
            o.flush();
            o.confirm(2);
            // Dropped without any shutdown step, as in a crash after the flush.
        }
        let mut o = Outbox::open(&dir, 100).unwrap();
        assert_eq!(ts(&o), vec![3, 4, 5]);
        o.push(ev(6));
        o.flush();
        o.confirm(3);
        drop(o);
        let o = Outbox::open(&dir, 100).unwrap();
        assert_eq!(ts(&o), vec![6]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_line_cut_short_by_a_crash_is_dropped() {
        let dir = tmp();
        {
            let mut o = Outbox::open(&dir, 100).unwrap();
            o.push(ev(1));
            o.push(ev(2));
            o.flush();
        }
        let seg = seg_path(&dir, 0);
        let mut f = OpenOptions::new().append(true).open(&seg).unwrap();
        f.write_all(br#"{"machine":"M","ts":3,"ui"#).unwrap();
        drop(f);
        let mut o = Outbox::open(&dir, 100).unwrap();
        assert_eq!(ts(&o), vec![1, 2]);
        // Writing goes on after the cut, and the new line reads back.
        o.push(ev(4));
        o.flush();
        drop(o);
        assert_eq!(ts(&Outbox::open(&dir, 100).unwrap()), vec![1, 2, 4]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn segments_roll_over_and_delivered_ones_are_deleted() {
        let dir = tmp();
        let total = SEGMENT_EVENTS * 2 + 10;
        let mut o = Outbox::open(&dir, 100_000).unwrap();
        for n in 0..total {
            o.push(ev(n));
        }
        o.flush();
        assert_eq!(segments(&dir).unwrap(), vec![0, 1, 2]);
        o.confirm(SEGMENT_EVENTS as usize + 5);
        assert_eq!(segments(&dir).unwrap(), vec![1, 2]);
        drop(o);
        let mut o = Outbox::open(&dir, 100_000).unwrap();
        assert_eq!(o.len() as u64, total - SEGMENT_EVENTS - 5);
        assert_eq!(o.peek(1)[0].ts, SEGMENT_EVENTS + 5);
        o.confirm(o.len());
        assert_eq!(segments(&dir).unwrap(), vec![2]);
        drop(o);
        assert!(Outbox::open(&dir, 100_000).unwrap().is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn new_events_after_an_acked_position_past_the_end_are_not_lost() {
        let dir = tmp();
        {
            let mut o = Outbox::open(&dir, 100).unwrap();
            o.push(ev(1));
            o.flush();
        }
        // As if a write failed while delivery went on: `acked` points beyond the last written line.
        write_acked(&dir, Pos { seg: 0, line: 5 }).unwrap();
        let mut o = Outbox::open(&dir, 100).unwrap();
        assert!(o.is_empty());
        o.push(ev(2));
        o.flush();
        drop(o);
        assert_eq!(ts(&Outbox::open(&dir, 100).unwrap()), vec![2]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn drops_when_full_are_kept_after_a_restart() {
        let dir = tmp();
        {
            let mut o = Outbox::open(&dir, 3).unwrap();
            for n in 1..=5 {
                o.push(ev(n));
            }
            o.flush();
            assert_eq!(o.dropped(), 2);
        }
        assert_eq!(ts(&Outbox::open(&dir, 3).unwrap()), vec![3, 4, 5]);
        // A smaller limit after a restart keeps the newest.
        let o = Outbox::open(&dir, 2).unwrap();
        assert_eq!((ts(&o), o.dropped()), (vec![4, 5], 1));
        drop(o);
        assert_eq!(ts(&Outbox::open(&dir, 10).unwrap()), vec![4, 5]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
