//! Confines Chromium in the container. Docker's default seccomp profile blocks Chromium's own sandbox, so a page
//! that exploits it would act as the server's user. Landlock needs no privileges: `ruptime` is started again in
//! place of the browser, gives up access to the server's memory, environment and data, and becomes Chromium.
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use landlock::{
    ABI, Access, AccessFs, CompatLevel, Compatible, Ruleset, RulesetAttr, RulesetCreatedAttr,
    RulesetStatus, Scope, path_beneath_rules,
};

/// Set for the re-started process: the browser to become, and the only directory it may write to.
pub const EXE: &str = "RUPTIME_CONFINED_BROWSER";
pub const DIR: &str = "RUPTIME_CONFINED_DIR";

/// Newest features asked for; an older kernel enforces those it knows.
const FEATURES: ABI = ABI::V6;

/// Whether the kernel has Landlock (5.13 or newer, not switched off).
pub fn supported() -> bool {
    Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(ABI::V1))
        .and_then(Ruleset::create)
        .is_ok()
}

/// Variables Chromium may see; the server's own hold the database password.
fn passed_on(name: &str) -> bool {
    matches!(name, "PATH" | "LANG" | "LANGUAGE" | "TZ" | "CHROMIUM_FLAGS")
        || name.starts_with("LC_")
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "http_proxy" | "https_proxy" | "all_proxy" | "no_proxy"
        )
}

/// First call in `main`: becomes the confined browser when asked to, else returns.
pub fn run_if_requested() -> anyhow::Result<()> {
    let (Some(exe), Some(dir)) = (std::env::var_os(EXE), std::env::var_os(DIR)) else {
        return Ok(());
    };
    // Google Chrome is a link into /opt, and start scripts look for the browser next to themselves.
    // A plain name such as `chromium` stays as it is and is found through PATH.
    let exe = std::fs::canonicalize(&exe).unwrap_or_else(|_| exe.into());
    let read = AccessFs::from_read(FEATURES);
    let all = AccessFs::from_all(FEATURES);
    // Paths that do not exist are skipped. Under /proc, Landlock hides the memory and environment of the server.
    let system = [
        "/bin",
        "/etc",
        "/lib",
        "/lib64",
        "/proc",
        "/sys",
        "/usr",
        "/var/cache/fontconfig",
    ];
    let status = Ruleset::default()
        .handle_access(all)?
        .scope(Scope::from_all(FEATURES))?
        .create()?
        .add_rules(path_beneath_rules(system, read))?
        .add_rules(path_beneath_rules(exe.parent(), read))?
        .add_rules(path_beneath_rules(
            [Path::new("/dev"), Path::new(&dir)],
            all,
        ))?
        .restrict_self()?;
    anyhow::ensure!(
        status.ruleset != RulesetStatus::NotEnforced,
        "Landlock is not available"
    );
    let env = std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(passed_on));
    Err(Command::new(&exe)
        .args(std::env::args_os().skip(1))
        .env_clear()
        .envs(env)
        .env("HOME", &dir)
        .env("TMPDIR", &dir)
        .exec()
        .into())
}
