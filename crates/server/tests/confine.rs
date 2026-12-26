//! The confined browser process, with a shell script in place of Chromium.
#![cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn confined_browser_cannot_reach_the_server() {
    if !ruptime_monitors_svc::confine::supported() {
        assert!(std::env::var_os("CI").is_none(), "CI kernels have Landlock");
        return;
    }
    let base = std::env::temp_dir().join(format!("ruptime-confine-{}", std::process::id()));
    let (bin, opt, profile) = (base.join("bin"), base.join("opt"), base.join("profile"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&opt).unwrap();
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(base.join("secret"), "s3cret").unwrap();
    let script = opt.join("browser");
    std::fs::write(
        &script,
        r#"#!/bin/sh
echo "dir=$(dirname "$0") arg=$1 home=$HOME password=$RUPTIME_TEST_PASSWORD$NOTIFICATION_PROXY"
cat "$HOME/../secret" 2>/dev/null
cat /proc/$PPID/environ >/dev/null 2>&1 && echo "environ readable"
echo x 2>/dev/null > "$HOME/../new" && echo "wrote outside"
kill -0 $PPID 2>/dev/null && echo "can signal"
echo x > "$TMPDIR/ok" && cat "$TMPDIR/ok"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Installed like Google Chrome: a link to another directory.
    let link = bin.join("browser");
    std::os::unix::fs::symlink(&script, &link).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ruptime"))
        .arg("--headless")
        .env("RUPTIME_TEST_PASSWORD", "s3cret")
        .env("NOTIFICATION_PROXY", "http://user:s3cret@proxy")
        .env(ruptime_monitors_svc::confine::EXE, &link)
        .env(ruptime_monitors_svc::confine::DIR, &profile)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap();
    let mut version = kernel.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
    let blocks_signals = (version.next(), version.next()) >= (Some(6), Some(12));
    let expected = format!(
        "dir={} arg=--headless home={} password=\n{}x\n",
        opt.canonicalize().unwrap().display(),
        profile.display(),
        if blocks_signals { "" } else { "can signal\n" },
    );
    assert_eq!(stdout, expected, "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::remove_dir_all(&base).unwrap();
}
