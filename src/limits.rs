use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

const REPORT_EVERY: Duration = Duration::from_secs(1);

/// One place under the global connection cap, given back on drop.
pub struct Slot {
    active: Arc<AtomicUsize>,
}

impl Slot {
    /// Returns None if `max` slots are already taken.
    pub fn acquire(active: &Arc<AtomicUsize>, max: usize) -> Option<Slot> {
        let before = active.fetch_add(1, Ordering::Relaxed);
        let slot = Slot { active: Arc::clone(active) };
        // Over the cap: returning drops `slot`, which undoes the increment
        if before >= max { None } else { Some(slot) }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Events counted by the accept loop and logged by `report`.
#[derive(Default)]
pub struct Stats {
    rejected: AtomicUsize,
}

impl Stats {
    pub fn count_rejection(&self) {
        self.rejected.fetch_add(1, Ordering::Relaxed);
    }

    /// Runs forever, logging at most one line per kind of event per second.
    pub fn report(&self, max_conns: usize) {
        loop {
            thread::sleep(REPORT_EVERY);
            let rejected = self.rejected.swap(0, Ordering::Relaxed);
            if rejected > 0 {
                eprintln!("rejected {rejected} connections (cap: {max_conns})");
            }
        }
    }
}
