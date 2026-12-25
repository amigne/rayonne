use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Failures allowed for a key within the window.
const MAX_ATTEMPTS: u32 = 5;
/// Length of the sliding window.
const WINDOW: Duration = Duration::from_secs(15 * 60);

struct Attempt {
    count: u32,
    first: Instant,
}

/// Limits the attempts for each key, such as the address of an account, in memory.
#[derive(Default)]
pub struct RateLimiter {
    inner: Mutex<HashMap<String, Attempt>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether one more attempt is allowed for this key.
    pub fn check(&self, key: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        match map.get(key) {
            Some(a) if a.first.elapsed() >= WINDOW => {
                map.remove(key);
                true
            }
            Some(a) => a.count < MAX_ATTEMPTS,
            None => true,
        }
    }

    /// Records a failure for this key.
    pub fn record_failure(&self, key: &str) {
        let mut map = self.inner.lock().unwrap();
        let entry = map.entry(key.to_string()).or_insert(Attempt {
            count: 0,
            first: Instant::now(),
        });
        if entry.first.elapsed() >= WINDOW {
            entry.count = 0;
            entry.first = Instant::now();
        }
        entry.count += 1;
    }

    /// Starts the count again, after a success.
    pub fn reset(&self, key: &str) {
        self.inner.lock().unwrap().remove(key);
    }
}
