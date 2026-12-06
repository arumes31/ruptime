//! Leaked-password check against Have I Been Pwned (k-anonymity range API), as better-auth's haveIBeenPwned
//! plugin does upstream. Only the first 5 hex characters of the SHA-1 leave the server.
use std::sync::RwLock;
use std::time::Duration;

use sha1::{Digest, Sha1};

const DEFAULT_BASE: &str = "https://api.pwnedpasswords.com/range/";
pub(crate) const MESSAGE: &str =
    "The password you entered has been compromised. Please choose a different password.";

static BASE: RwLock<Option<String>> = RwLock::new(None);

pub(crate) fn set_base(url: Option<String>) {
    if let Ok(mut b) = BASE.write() {
        *b = url;
    }
}

/// Upstream `isHaveIBeenPwnedEnabled`: any value other than "false"/"0" disables the check.
fn disabled(env: Option<&str>) -> bool {
    env.is_some_and(|v| !v.is_empty() && v != "false" && v != "0")
}

/// (prefix, suffix) of the upper-case SHA-1 hex.
fn split_hash(password: &str) -> (String, String) {
    let hex: String = Sha1::digest(password.as_bytes())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let (p, s) = hex.split_at(5);
    (p.to_string(), s.to_string())
}

/// Range response lines are `SUFFIX:COUNT`; padding entries (`Add-Padding`) have count 0.
fn body_has(body: &str, suffix: &str) -> bool {
    body.lines().any(|l| {
        l.trim().split_once(':').is_some_and(|(s, n)| {
            s.eq_ignore_ascii_case(suffix) && n.trim().parse::<u64>().is_ok_and(|n| n > 0)
        })
    })
}

/// True when the password is known to be leaked. A failed lookup never blocks (upstream leakCheckFailOpen).
pub(crate) async fn is_leaked(http: &reqwest::Client, password: &str) -> bool {
    if disabled(
        std::env::var("RUPTIME_DISABLE_LEAK_PWD_CHECK")
            .ok()
            .as_deref(),
    ) {
        return false;
    }
    let base = BASE
        .read()
        .ok()
        .and_then(|b| b.clone())
        .unwrap_or_else(|| DEFAULT_BASE.to_string());
    let (prefix, suffix) = split_hash(password);
    let res = async {
        http.get(format!("{base}{prefix}"))
            .header("Add-Padding", "true")
            .timeout(Duration::from_secs(5))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await
    };
    match res.await {
        Ok(body) => body_has(&body, &suffix),
        Err(e) => {
            tracing::warn!(
                "Leaked-password service is unreachable, skipping the check: {}",
                e.without_url()
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_split_and_match() {
        // SHA-1("password") = 5BAA61E4C9B93F3F0682250B6CF8331B7EE68FD8
        let (p, s) = split_hash("password");
        assert_eq!(p, "5BAA6");
        assert_eq!(s, "1E4C9B93F3F0682250B6CF8331B7EE68FD8");
        let body =
            "0018A45C4D1DEF81644B54AB7F969B88D65:1\r\n1e4c9b93f3f0682250b6cf8331b7ee68fd8:42\r\n";
        assert!(body_has(body, &s));
        assert!(
            !body_has("1E4C9B93F3F0682250B6CF8331B7EE68FD8:0\r\n", &s),
            "padding entry"
        );
        assert!(!body_has("garbage", &s));
    }

    #[test]
    fn env_switch() {
        assert!(!disabled(None));
        assert!(!disabled(Some("0")));
        assert!(!disabled(Some("false")));
        assert!(disabled(Some("1")));
        assert!(disabled(Some("true")));
    }
}
