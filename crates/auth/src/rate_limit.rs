//! Per-IP login rate limiter: token bucket, 10 tokens per minute (upstream better-auth.ts rateLimit: 10 requests / 60 s).
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const TOKENS: f64 = 10.0;
const INTERVAL: Duration = Duration::from_secs(60);
const MAX_KEYS: usize = 10_000;

pub const MESSAGE: &str = "Too frequently, try again later.";

static LOGIN: LazyLock<Mutex<HashMap<String, (f64, Instant)>>> = LazyLock::new(Default::default);

/// Takes one token for `key`; false when the bucket is empty.
pub fn login_pass(key: &str) -> bool {
    let Ok(mut map) = LOGIN.lock() else {
        return false;
    };
    take(&mut map, key, Instant::now())
}

fn take(map: &mut HashMap<String, (f64, Instant)>, key: &str, now: Instant) -> bool {
    if map.len() >= MAX_KEYS {
        // Buckets idle for a full interval are full again, so dropping them changes nothing.
        map.retain(|_, (_, last)| now.duration_since(*last) < INTERVAL);
    }
    let (tokens, last) = map.entry(key.to_string()).or_insert((TOKENS, now));
    let refill = now.duration_since(*last).as_secs_f64() / INTERVAL.as_secs_f64() * TOKENS;
    *tokens = (*tokens + refill).min(TOKENS);
    *last = now;
    if *tokens >= 1.0 {
        *tokens -= 1.0;
        true
    } else {
        tracing::warn!(target: "rate-limit", "login rate limit exceeded for {key}");
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_per_minute_then_refills() {
        let mut map = HashMap::new();
        let t0 = Instant::now();
        for _ in 0..10 {
            assert!(take(&mut map, "a", t0));
        }
        assert!(!take(&mut map, "a", t0));
        assert!(take(&mut map, "b", t0), "buckets are per key");
        assert!(
            take(&mut map, "a", t0 + Duration::from_secs(6)),
            "one token back after 6s"
        );
        assert!(!take(&mut map, "a", t0 + Duration::from_secs(6)));
    }
}
