use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// When a connection last relayed bytes, shared by both directions.
pub struct Activity {
    start: Instant,
    last_ms: AtomicU64, // ms since `start`
}

impl Activity {
    pub fn new() -> Self {
        Activity { start: Instant::now(), last_ms: AtomicU64::new(0) }
    }

    pub fn touch(&self) {
        self.last_ms.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    pub fn last(&self) -> Duration {
        Duration::from_millis(self.last_ms.load(Ordering::Relaxed))
    }

    pub fn idle_for(&self) -> Duration {
        // now - (start + last)
        (self.start + self.last()).elapsed()
    }
}
