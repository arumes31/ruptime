//! Monitor type `push`. Upstream: `server/model/monitor.js` `beat()` (push branch).
//!
//! Beats are created by `/api/push/:token`; this check only decides whether the last one is
//! too old. An `Ok` result means "the push is still fresh": upstream inserts no heartbeat in
//! that case, so the engine should not record it either. `Err` is the DOWN beat.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, Status};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Push;

/// 1 s buffer to accommodate clock differences (upstream `bufferTime`).
const BUFFER_MS: i64 = 1000;

#[async_trait]
impl MonitorType for Push {
    fn id(&self) -> &'static str {
        "push"
    }
    fn name(&self) -> &'static str {
        "Push"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let Some(prev) = &ctx.last_heartbeat else {
            anyhow::bail!("No heartbeat in the time window");
        };
        let interval_ms = i64::from(m.interval.max(1)) * 1000;
        let since = (ctx.now - prev.time).num_milliseconds();
        // A previous beat that was down or pending also counts as "no heartbeat".
        let up = if m.upside_down {
            Status::Down
        } else {
            Status::Up
        };
        if prev.status != up || since > interval_ms + BUFFER_MS {
            anyhow::bail!("No heartbeat in the time window");
        }
        Ok(CheckResult::up("", None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::ctx;
    use ruptime_plugin::ruptime_core::Heartbeat;

    fn with_beat(status: Status, age_ms: i64) -> CheckContext {
        let mut c = ctx("push", "", serde_json::json!({}));
        c.monitor.interval = 60;
        c.last_heartbeat = Some(Heartbeat {
            status,
            time: c.now - chrono::Duration::milliseconds(age_ms),
            ..Default::default()
        });
        c
    }

    #[tokio::test]
    async fn window() {
        let no_beat = ctx("push", "", serde_json::json!({}));
        assert_eq!(
            Push.check(&no_beat).await.unwrap_err().to_string(),
            "No heartbeat in the time window"
        );
        assert!(Push.check(&with_beat(Status::Up, 30_000)).await.is_ok());
        assert!(Push.check(&with_beat(Status::Up, 61_000)).await.is_ok());
        assert!(Push.check(&with_beat(Status::Up, 61_001)).await.is_err());
        assert!(Push.check(&with_beat(Status::Down, 1_000)).await.is_err());
        assert!(
            Push.check(&with_beat(Status::Pending, 1_000))
                .await
                .is_err()
        );
    }
}
