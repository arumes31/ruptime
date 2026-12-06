//! Notification provider `apprise`. Upstream: server/notification-providers/apprise.js
//! Shells out to the `apprise` CLI like upstream.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

pub struct Apprise;

#[async_trait]
impl Notifier for Apprise {
    fn id(&self) -> &'static str {
        "apprise"
    }
    fn name(&self) -> &'static str {
        "Apprise (Support 50+ Notification services)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("appriseURL", "Apprise URL")
                .required()
                .help("Example: twilio://AccountSid:AuthToken@FromPhoneNo. Read more: https://github.com/caronc/apprise/wiki#notification-services"),
            Field::text("title", "Title"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut args = vec!["-vv".to_string(), "-b".into(), ctx.msg.clone()];
        if let Some(title) = cfg_opt(config, "title") {
            args.extend(["-t".into(), title]);
        }
        args.extend(["--".into(), cfg_str(config, "appriseURL")]);
        let out = tokio::process::Command::new("apprise")
            .args(&args)
            .kill_on_drop(true)
            .output()
            .await?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        // Unlike upstream (execFile's "Command failed: <cmd line>"), errors never echo the arguments or raw
        // output: the Apprise URL carries credentials and -vv output can repeat it.
        if !out.status.success() {
            anyhow::bail!("apprise failed ({})", out.status);
        }
        // A successful run may print nothing; only "ERROR" in stdout is a failure (#5547).
        if stdout.contains("ERROR") {
            anyhow::bail!("apprise reported an error while sending");
        }
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use serde_json::json;

    fn installed() -> bool {
        std::process::Command::new("apprise")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    // Port of upstream test-apprise.js; skipped when the CLI is not installed.
    #[tokio::test]
    async fn delivers_to_custom_json_endpoint() {
        if !installed() {
            return;
        }
        let m = mock(200, r#"{"ok":true}"#).await;
        let url = m.url.replace("http://", "json://") + "/notify";
        let r = Apprise
            .send(
                &cfg(json!({"appriseURL": url, "title": "The Title"})),
                &NotifyContext {
                    msg: "the body text".into(),
                    ..test_ctx()
                },
            )
            .await;
        assert_eq!(r.ok().as_deref(), Some("Sent Successfully."));
        assert_eq!(
            m.one().json(),
            json!({"version": "1.0", "title": "The Title", "message": "the body text", "attachments": [], "type": "info"})
        );
    }

    #[tokio::test]
    async fn rejects_when_unreachable() {
        if !installed() {
            return;
        }
        assert!(
            Apprise
                .send(
                    &cfg(json!({"appriseURL": "json://127.0.0.1:1/notify"})),
                    &test_ctx()
                )
                .await
                .is_err()
        );
    }
}
