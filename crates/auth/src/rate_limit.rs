//! Token-bucket rate limiters: per-IP login, 10 per minute (upstream better-auth.ts rateLimit: 10 requests / 60 s),
//! and one global bucket for the public API, 60 per minute (upstream rate-limiter.js apiRateLimiter), behind
//! a per-IP bucket of 30 failed API key checks per minute (not in upstream): an IP that used it up is refused
//! before it reaches the global bucket, so junk keys cannot drain it, while valid keys (even many clients behind
//! one proxy IP) never spend per-IP tokens.
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const TOKENS: f64 = 10.0;
const API_TOKENS: f64 = 60.0;
/// Half the global bucket: one IP's failed keys can never take all of it.
const API_IP_TOKENS: f64 = 30.0;
const INTERVAL: Duration = Duration::from_secs(60);
const MAX_KEYS: usize = 10_000;

pub const MESSAGE: &str = "Too frequently, try again later.";

type Buckets = Mutex<HashMap<String, (f64, Instant)>>;

static LOGIN: LazyLock<Buckets> = LazyLock::new(Default::default);
static API: LazyLock<Buckets> = LazyLock::new(Default::default);
static API_IP: LazyLock<Buckets> = LazyLock::new(Default::default);
static DOCS: LazyLock<Buckets> = LazyLock::new(Default::default);

/// What a client address counts as. One IPv6 client has a whole /64 and can send every request from
/// another address of it, so the network counts; a port some proxies append is new per connection, so it
/// is dropped. Keys that are no address stay as they are.
pub(crate) fn client(key: &str) -> String {
    let ip = key
        .parse::<IpAddr>()
        .or_else(|_| key.parse::<SocketAddr>().map(|a| a.ip()));
    match ip.map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V6(ip)) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
        Ok(ip) => ip.to_string(),
        Err(_) => key.to_string(),
    }
}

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

/// Public API, per client IP, checked before `api_pass`: false once the IP used up its failed-key tokens
/// (requests it rejects take no global token). Takes nothing; `api_key_failed` does.
pub fn api_ip_pass(ip: &str) -> bool {
    let Ok(mut map) = API_IP.lock() else {
        return false;
    };
    *refill(&mut map, ip, Instant::now(), API_IP_TOKENS) >= 1.0
}

/// A missing or invalid API key from `ip`: takes one of its per-IP tokens.
pub fn api_key_failed(ip: &str) {
    if let Ok(mut map) = API_IP.lock() {
        take(&mut map, ip, Instant::now(), API_IP_TOKENS);
    }
}

/// API documentation (`/api/openapi.json`, `/api/docs`): per IP, 60 per minute. Not in upstream; it bounds
/// the argon2 work of API key checks on these unauthenticated-capable routes.
pub fn docs_pass(ip: &str) -> bool {
    let Ok(mut map) = DOCS.lock() else {
        return false;
    };
    take(&mut map, ip, Instant::now(), API_TOKENS)
}

/// Account lockout: this many failed logins for one username from one client IP, each less than
/// [`LOCKOUT`] after the previous one, lock that username for that IP for [`LOCKOUT`] after the last
/// of them. Per IP, so nobody can keep the real admin locked out from elsewhere; attempts spread
/// over many IPs still meet the per-IP login bucket.
const LOCK_AFTER: u32 = 10;
const LOCKOUT: Duration = Duration::from_secs(15 * 60);
static FAILED_LOGINS: LazyLock<Mutex<HashMap<String, (u32, Instant)>>> =
    LazyLock::new(Default::default);

fn account(username: &str, ip: &str) -> String {
    format!("{}|{}", username.trim().to_lowercase(), client(ip))
}

/// Whether `username` is locked out. Any name can be locked, existing or not, so it tells nothing.
pub fn login_locked(username: &str, ip: &str) -> bool {
    locked_at(username, ip, Instant::now())
}

fn locked_at(username: &str, ip: &str, now: Instant) -> bool {
    FAILED_LOGINS.lock().is_ok_and(|m| {
        m.get(&account(username, ip))
            .is_some_and(|(n, last)| *n >= LOCK_AFTER && now.duration_since(*last) < LOCKOUT)
    })
}

/// A failed login for `username`.
pub fn login_failed(username: &str, ip: &str) {
    failed_at(username, ip, Instant::now());
}

fn failed_at(username: &str, ip: &str, now: Instant) {
    if let Ok(mut m) = FAILED_LOGINS.lock() {
        let key = account(username, ip);
        if m.len() >= MAX_KEYS && !m.contains_key(&key) {
            m.retain(|_, (_, last)| now.duration_since(*last) < LOCKOUT);
            // Still full of live entries: stop counting new ones (the login bucket still applies).
            if m.len() >= MAX_KEYS {
                return;
            }
        }
        let e = m.entry(key).or_insert((0, now));
        if now.duration_since(e.1) >= LOCKOUT {
            e.0 = 0;
        }
        e.0 += 1;
        e.1 = now;
        if e.0 == LOCK_AFTER {
            tracing::warn!(target: "rate-limit", "login for {username:?} locked for 15 minutes after {LOCK_AFTER} failures");
        }
    }
}

/// A successful login clears the count.
pub fn login_succeeded(username: &str, ip: &str) {
    if let Ok(mut m) = FAILED_LOGINS.lock() {
        m.remove(&account(username, ip));
    }
}

/// The bucket of `key`, refilled up to `now`.
fn refill<'a>(
    map: &'a mut HashMap<String, (f64, Instant)>,
    key: &str,
    now: Instant,
    capacity: f64,
) -> &'a mut f64 {
    if map.len() >= MAX_KEYS {
        // Buckets idle for a full interval are full again, so dropping them changes nothing.
        map.retain(|_, (_, last)| now.duration_since(*last) < INTERVAL);
    }
    let (tokens, last) = map.entry(client(key)).or_insert((capacity, now));
    let refill = now.duration_since(*last).as_secs_f64() / INTERVAL.as_secs_f64() * capacity;
    *tokens = (*tokens + refill).min(capacity);
    *last = now;
    tokens
}

fn take(map: &mut HashMap<String, (f64, Instant)>, key: &str, now: Instant, capacity: f64) -> bool {
    let tokens = refill(map, key, now, capacity);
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
    fn api_ip_bucket_counts_failed_keys_per_client() {
        // passing never spends a token (valid keys behind one proxy IP share only the global bucket)
        for _ in 0..100 {
            assert!(api_ip_pass("198.51.100.7"));
        }
        for _ in 0..30 {
            api_key_failed("198.51.100.7");
        }
        assert!(!api_ip_pass("198.51.100.7"));
        assert!(api_ip_pass("198.51.100.8"));
        const { assert!(API_IP_TOKENS < API_TOKENS) };
    }

    #[test]
    fn ten_failures_lock_the_account_for_fifteen_minutes() {
        let t0 = Instant::now();
        let ip = "203.0.113.5";
        for i in 0..LOCK_AFTER {
            assert!(!locked_at("Lock-Test", ip, t0), "locked after {i}");
            failed_at(" lock-test ", ip, t0);
        }
        assert!(locked_at("lock-test", ip, t0 + Duration::from_secs(60)));
        assert!(!locked_at("other", ip, t0));
        assert!(
            !locked_at("lock-test", "203.0.113.6", t0),
            "other clients still get in"
        );
        assert!(!locked_at("lock-test", ip, t0 + LOCKOUT));
        login_succeeded("LOCK-TEST", ip);
        assert!(!locked_at("lock-test", ip, t0));
        // failures far apart never add up
        for i in 0..LOCK_AFTER {
            failed_at("slow", ip, t0 + LOCKOUT * i);
        }
        assert!(!locked_at("slow", ip, t0 + LOCKOUT * (LOCK_AFTER - 1)));
    }

    #[test]
    fn an_ipv6_network_and_a_proxy_port_are_one_client() {
        assert_eq!(client("2001:db8:1:2:aaaa::1"), client("2001:db8:1:2::9"));
        assert_ne!(client("2001:db8:1:2::9"), client("2001:db8:1:3::9"));
        assert_eq!(client("[2001:db8:1:2::9]:443"), client("2001:db8:1:2::1"));
        for same in ["203.0.113.9", "203.0.113.9:5123", "::ffff:203.0.113.9"] {
            assert_eq!(client(same), "203.0.113.9");
        }
        assert_eq!(client("reauth:1"), "reauth:1");

        let now = Instant::now();
        let mut map = HashMap::new();
        for i in 0..10 {
            assert!(take(&mut map, &format!("2001:db8::{i:x}"), now, TOKENS));
        }
        assert!(!take(&mut map, "2001:db8::ff", now, TOKENS));
        for i in 0..LOCK_AFTER {
            failed_at("v6-lock", &format!("2001:db8:5::{i:x}"), now);
        }
        assert!(locked_at("v6-lock", "2001:db8:5::ff", now));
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
