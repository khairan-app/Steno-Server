//! Turns, given in the order they are asked for.
//!
//! The store has one connection, and every content read writes. A `Mutex` alone lets whoever just
//! released it take it again ahead of those who wait: under fifty readers some waited for half a
//! minute (docs/design.md, section 4).

use std::sync::{Condvar, Mutex, PoisonError};

/// The service lets at most this many calls wait for the store: each then has a signal of its own,
/// and ending a turn wakes the next one only.
const SIGNALS: usize = 64;

#[derive(Debug)]
pub(crate) struct Queue {
    /// The next number to hand out, and the one being served.
    turns: Mutex<(u64, u64)>,
    moved: [Condvar; SIGNALS],
}

impl Default for Queue {
    fn default() -> Self {
        Self { turns: Mutex::default(), moved: std::array::from_fn(|_| Condvar::new()) }
    }
}

/// One turn, over when it is dropped, by a panic too.
pub(crate) struct Turn<'a>(&'a Queue);

impl Queue {
    pub(crate) fn wait(&self) -> Turn<'_> {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = turns.0;
        turns.0 += 1;
        drop(self.signal(mine).wait_while(turns, |turns| turns.1 != mine).unwrap_or_else(PoisonError::into_inner));
        Turn(self)
    }
}

impl Queue {
    #[expect(clippy::cast_possible_truncation, reason = "the remainder is under SIGNALS")]
    fn signal(&self, turn: u64) -> &Condvar {
        &self.moved[(turn % SIGNALS as u64) as usize]
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let next = {
            let mut turns = self.0.turns.lock().unwrap_or_else(PoisonError::into_inner);
            turns.1 += 1;
            turns.1
        };
        // All of them: past SIGNALS waiters, two numbers share one signal.
        self.0.signal(next).notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn turns_come_in_the_order_they_were_asked_for() {
        let queue = Queue::default();
        let (served, order) = mpsc::channel();
        thread::scope(|scope| {
            let first = queue.wait();
            for n in 1..=8 {
                let (queue, served) = (&queue, served.clone());
                scope.spawn(move || {
                    let _turn = queue.wait();
                    served.send(n).unwrap();
                });
                // The next asks only once this one has its number.
                while queue.turns.lock().unwrap().0 <= n {
                    thread::yield_now();
                }
            }
            drop(first);
        });
        drop(served);
        assert_eq!(order.iter().collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn a_turn_that_ends_in_a_panic_lets_the_next_one_in() {
        let queue = Queue::default();
        thread::scope(|scope| {
            let failed = scope.spawn(|| {
                let _turn = queue.wait();
                panic!("made up");
            });
            assert!(failed.join().is_err());
        });
        drop(queue.wait());
    }
}
