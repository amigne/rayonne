use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// Attempts allowed for a key within the window.
const MAX_ATTEMPTS: u32 = 5;
/// Length of the window, from the first attempt.
const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Keys in memory. Beyond, the oldest half is forgotten.
const MAX_KEYS: usize = 200_000;
/// Keys to have before looking for those that do not count any more.
const MANY_KEYS: usize = 1000;

struct Attempt {
    count: u32,
    first: Instant,
}

/// Limits the attempts for each key, such as an account, in memory.
#[derive(Default)]
pub struct RateLimiter {
    inner: Mutex<Attempts>,
}

#[derive(Default)]
struct Attempts {
    /// By the hash of their key, which can be anything that people send.
    all: HashMap<[u8; 32], Attempt>,
    /// How many there were after the last cleaning.
    kept: usize,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Counts one more attempt for this key, unless there were too many. It is counted
    /// before anything is checked: many can come at the same time.
    pub fn take(&self, key: &str) -> bool {
        self.take_at(key, Instant::now())
    }

    fn take_at(&self, key: &str, now: Instant) -> bool {
        let is_over = |a: &Attempt| now.saturating_duration_since(a.first) >= WINDOW;
        let mut attempts = self.inner.lock().unwrap();
        if attempts.all.len() >= MANY_KEYS.max(2 * attempts.kept).min(MAX_KEYS) {
            attempts.all.retain(|_, a| !is_over(a));
            if attempts.all.len() > MAX_KEYS / 2 {
                let mut starts: Vec<Instant> = attempts.all.values().map(|a| a.first).collect();
                let (_, middle, _) = starts.select_nth_unstable(attempts.all.len() / 2);
                let middle = *middle;
                attempts.all.retain(|_, a| a.first > middle);
            }
            attempts.kept = attempts.all.len();
        }
        let attempt = attempts.all.entry(hash(key)).or_insert(Attempt {
            count: 0,
            first: now,
        });
        if is_over(attempt) {
            *attempt = Attempt {
                count: 0,
                first: now,
            };
        }
        if attempt.count >= MAX_ATTEMPTS {
            return false;
        }
        attempt.count += 1;
        true
    }

    /// The last attempt was not a failure, but does not end the count either.
    pub fn give_back(&self, key: &str) {
        if let Some(attempt) = self.inner.lock().unwrap().all.get_mut(&hash(key)) {
            attempt.count = attempt.count.saturating_sub(1);
        }
    }

    /// Starts the count again, after a success.
    pub fn reset(&self, key: &str) {
        self.inner.lock().unwrap().all.remove(&hash(key));
    }
}

fn hash(key: &str) -> [u8; 32] {
    Sha256::digest(key.as_bytes()).into()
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

    /// Whether something is left, for what is only counted once it is done.
    pub fn check(&self, token: &str) -> Result<(), u64> {
        self.spend_at(token, 0.0, Instant::now())
    }

    /// Counts what was done, also beyond what was left: the next ones wait longer.
    pub fn charge(&self, token: &str, amount: usize) {
        self.count(token, amount as f64, Instant::now(), true).ok();
    }

    fn spend_at(&self, token: &str, amount: f64, now: Instant) -> Result<(), u64> {
        self.count(token, amount, now, false)
    }

    fn count(&self, token: &str, amount: f64, now: Instant, is_done: bool) -> Result<(), u64> {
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
        if left < 1.0 && !is_done {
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
    fn attempts_are_counted_before_they_are_checked() {
        let limiter = RateLimiter::new();
        let start = Instant::now();
        for _ in 0..MAX_ATTEMPTS {
            assert!(limiter.take_at("a", start));
        }
        assert!(!limiter.take_at("a", start));
        assert!(limiter.take_at("b", start));
        assert!(!limiter.take_at("a", start + WINDOW / 2));
        assert!(limiter.take_at("a", start + WINDOW));

        limiter.reset("a");
        // An attempt that is given back costs nothing.
        for _ in 0..20 {
            assert!(limiter.take_at("a", start));
            limiter.give_back("a");
        }
    }

    #[test]
    fn what_was_done_is_always_counted() {
        let rate = TokenRate::of(100.0, Duration::from_secs(100));
        let start = Instant::now();
        for _ in 0..3 {
            rate.count("a", 100.0, start, true).unwrap();
        }
        assert!(rate
            .spend_at("a", 0.0, start + Duration::from_secs(150))
            .is_err());
        assert!(rate
            .spend_at("a", 0.0, start + Duration::from_secs(202))
            .is_ok());
    }

    #[test]
    fn keys_do_not_fill_the_memory() {
        let limiter = RateLimiter::new();
        let start = Instant::now();
        let count = || limiter.inner.lock().unwrap().all.len();
        for i in 0..MANY_KEYS {
            limiter.take_at(&format!("old {i}"), start);
        }
        limiter.take_at("new", start + WINDOW);
        assert_eq!(count(), 1);
        for i in 0..2 * MAX_KEYS {
            let at = start + WINDOW + Duration::from_micros(i as u64);
            limiter.take_at(&i.to_string(), at);
            assert!(count() <= MAX_KEYS);
        }
        assert!(count() >= MAX_KEYS / 4);
    }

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
