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

/// Limits how many requests each API token makes, in memory. A token can make all those of
/// a minute at once, then has to wait.
pub struct TokenRate {
    /// At once.
    most: f64,
    each_second: f64,
    inner: Mutex<HashMap<String, Allowance>>,
}

struct Allowance {
    left: f64,
    at: Instant,
}

impl TokenRate {
    /// 0 for no limit.
    pub fn new(per_minute: u32) -> Self {
        Self::of(f64::from(per_minute), Duration::from_secs(60))
    }

    /// Of something else than requests, such as characters.
    pub fn of(most: f64, during: Duration) -> Self {
        Self {
            most,
            each_second: most / during.as_secs_f64(),
            inner: Mutex::default(),
        }
    }

    /// Counts a request. If it is one too many, gives the seconds to wait.
    pub fn spend(&self, token: &str) -> Result<(), u64> {
        self.spend_at(token, 1.0, Instant::now())
    }

    /// Counts what is only known once it is done: something must be left, but it can be less.
    pub fn spend_all(&self, token: &str, amount: usize) -> Result<(), u64> {
        self.spend_at(token, amount as f64, Instant::now())
    }

    fn spend_at(&self, token: &str, amount: f64, now: Instant) -> Result<(), u64> {
        /// Tokens to remember before looking for those that are not used any more.
        const MANY: usize = 1000;

        if self.most == 0.0 {
            return Ok(());
        }
        let (most, each) = (self.most, self.each_second);
        let now_left = |a: &Allowance| {
            let since = now.saturating_duration_since(a.at).as_secs_f64();
            (a.left + since * each).min(most)
        };
        let mut all = self.inner.lock().unwrap();
        if all.len() >= MANY {
            all.retain(|_, allowance| now_left(allowance) < most);
        }
        let left = all.get(token).map_or(most, now_left);
        if left < 1.0 {
            return Err(((1.0 - left) / each).ceil().max(1.0) as u64);
        }
        let allowance = Allowance {
            left: left - amount,
            at: now,
        };
        all.insert(token.to_string(), allowance);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_waits_once_it_has_used_its_minute() {
        let pace = TokenRate::new(120);
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs_f64(seconds);
        for _ in 0..120 {
            assert_eq!(pace.spend_at("a", 1.0, start), Ok(()));
        }
        assert_eq!(pace.spend_at("a", 1.0, start), Err(1));
        assert_eq!(pace.spend_at("b", 1.0, start), Ok(()));
        assert_eq!(pace.spend_at("a", 1.0, after(0.6)), Ok(()));
        assert_eq!(pace.spend_at("a", 1.0, after(0.6)), Err(1));
        // Waiting longer than a minute gives no more.
        for _ in 0..120 {
            assert_eq!(pace.spend_at("a", 1.0, after(600.0)), Ok(()));
        }
        assert!(pace.spend_at("a", 1.0, after(600.0)).is_err());

        let slow = TokenRate::new(1);
        assert_eq!(slow.spend_at("a", 1.0, start), Ok(()));
        assert_eq!(slow.spend_at("a", 1.0, after(15.0)), Err(45));
        let none = TokenRate::new(0);
        assert!((0..1000).all(|_| none.spend_at("a", 1.0, start).is_ok()));
    }
}
