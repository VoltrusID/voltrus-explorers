//! Events waiting to be delivered, in the order they were made. Kept in memory with a cap: while OEE Line
//! or the broker cannot be reached they pile up here, and when the cap is reached the oldest go first.
//! Losing old events costs little, because counters are sent as running totals and every heartbeat
//! repeats the machine's current state. Nothing survives a restart; the first reading after a start is a
//! full report.

use crate::machine::Event;
use std::collections::VecDeque;

pub struct Outbox {
    queue: VecDeque<Event>,
    max: usize,
    dropped: u64,
}

impl Outbox {
    pub fn new(max: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            max: max.max(1),
            dropped: 0,
        }
    }

    pub fn push(&mut self, e: Event) {
        if self.queue.len() >= self.max {
            self.queue.pop_front();
            self.dropped += 1;
        }
        self.queue.push_back(e);
    }

    /// The oldest `n` events, still queued (remove them with [`Outbox::confirm`] once delivered).
    pub fn peek(&self, n: usize) -> Vec<Event> {
        self.queue.iter().take(n).cloned().collect()
    }

    /// Removes the `n` oldest events after they were delivered.
    pub fn confirm(&mut self, n: usize) {
        for _ in 0..n.min(self.queue.len()) {
            self.queue.pop_front();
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(n: u64) -> Event {
        Event {
            machine: "M".into(),
            ts: n,
            uid: format!("u{n}"),
            run: None,
            shots_total: Some(n),
            reject_total: None,
            state: None,
            reason: None,
        }
    }

    #[test]
    fn keeps_order_and_only_removes_what_was_confirmed() {
        let mut o = Outbox::new(10);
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
        assert_eq!(
            o.peek(10).iter().map(|e| e.ts).collect::<Vec<_>>(),
            vec![4, 5]
        );
    }

    #[test]
    fn drops_the_oldest_when_full() {
        let mut o = Outbox::new(3);
        for n in 1..=5 {
            o.push(ev(n));
        }
        assert_eq!(
            o.peek(10).iter().map(|e| e.ts).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        assert_eq!(o.dropped(), 2);
    }
}
