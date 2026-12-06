//! Token-bucket rate limiters: per-IP login, 10 per minute (upstream better-auth.ts rateLimit: 10 requests / 60 s),
//! and one global bucket for the public API, 60 per minute (upstream rate-limiter.js apiRateLimiter), behind
//! a per-IP API bucket of 30 per minute (not in upstream) so one client cannot drain the global one.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const TOKENS: f64 = 10.0;
const API_TOKENS: f64 = 60.0;
/// Half the global bucket: a single client can never take all of it.
const API_IP_TOKENS: f64 = 30.0;
const INTERVAL: Duration = Duration::from_secs(60);
const MAX_KEYS: usize = 10_000;

pub const MESSAGE: &str = "Too frequently, try again later.";

type Buckets = Mutex<HashMap<String, (f64, Instant)>>;

static LOGIN: LazyLock<Buckets> = LazyLock::new(Default::default);
static API: LazyLock<Buckets> = LazyLock::new(Default::default);
static API_IP: LazyLock<Buckets> = LazyLock::new(Default::default);
static DOCS: LazyLock<Buckets> = LazyLock::new(Default::default);

/// Takes one token for `key`; false when the bucket is empty.
pub fn login_pass(key: &str) -> bool {
    let Ok(mut map) = LOGIN.lock() else {
        return false;
    };
    take(&mut map, key, Instant::now(), TOKENS)
}

/// Public API (`requireApiKey`): one shared bucket, every request takes a token, rejected ones too.
pub fn api_pass() -> bool {
    let Ok(mut map) = API.lock() else {
        return false;
    };
    take(&mut map, "api", Instant::now(), API_TOKENS)
}

/// Public API, per client IP, checked before `api_pass` (requests it rejects take no global token).
pub fn api_ip_pass(ip: &str) -> bool {
    let Ok(mut map) = API_IP.lock() else {
        return false;
    };
    take(&mut map, ip, Instant::now(), API_IP_TOKENS)
}

/// API documentation (`/api/openapi.json`, `/api/docs`): per IP, 60 per minute. Not in upstream; it bounds
/// the argon2 work of API key checks on these unauthenticated-capable routes.
pub fn docs_pass(ip: &str) -> bool {
    let Ok(mut map) = DOCS.lock() else {
        return false;
    };
    take(&mut map, ip, Instant::now(), API_TOKENS)
}

fn take(map: &mut HashMap<String, (f64, Instant)>, key: &str, now: Instant, capacity: f64) -> bool {
    if map.len() >= MAX_KEYS {
        // Buckets idle for a full interval are full again, so dropping them changes nothing.
        map.retain(|_, (_, last)| now.duration_since(*last) < INTERVAL);
    }
    let (tokens, last) = map.entry(key.to_string()).or_insert((capacity, now));
    let refill = now.duration_since(*last).as_secs_f64() / INTERVAL.as_secs_f64() * capacity;
    *tokens = (*tokens + refill).min(capacity);
    *last = now;
    if *tokens >= 1.0 {
        *tokens -= 1.0;
        true
    } else {
        tracing::warn!(target: "rate-limit", "rate limit exceeded for {key}");
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_ip_bucket_is_per_client_and_below_the_shared_one() {
        for _ in 0..30 {
            assert!(api_ip_pass("198.51.100.7"));
        }
        assert!(!api_ip_pass("198.51.100.7"));
        assert!(api_ip_pass("198.51.100.8"));
        const { assert!(API_IP_TOKENS < API_TOKENS) };
    }

    #[test]
    fn ten_per_minute_then_refills() {
        let mut map = HashMap::new();
        let t0 = Instant::now();
        for _ in 0..10 {
            assert!(take(&mut map, "a", t0, TOKENS));
        }
        assert!(!take(&mut map, "a", t0, TOKENS));
        assert!(take(&mut map, "b", t0, TOKENS), "buckets are per key");
        assert!(
            take(&mut map, "a", t0 + Duration::from_secs(6), TOKENS),
            "one token back after 6s"
        );
        assert!(!take(&mut map, "a", t0 + Duration::from_secs(6), TOKENS));
        for _ in 0..60 {
            assert!(take(&mut map, "api", t0, API_TOKENS));
        }
        assert!(!take(&mut map, "api", t0, API_TOKENS));
        assert!(take(
            &mut map,
            "api",
            t0 + Duration::from_secs(1),
            API_TOKENS
        ));
    }
}
