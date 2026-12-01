//! Monitor type `group`. Upstream: `server/monitor-types/group.js`.
//! `ctx.children` carries only statuses (no names, no paused flag), so the messages count
//! children instead of naming them; the engine is expected to leave paused children out.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, Status};
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Group;

#[async_trait]
impl MonitorType for Group {
    fn id(&self) -> &'static str {
        "group"
    }
    fn name(&self) -> &'static str {
        "Group"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let pending = |msg: String| CheckResult {
            status: Status::Pending,
            msg,
            ..Default::default()
        };
        if ctx.children.is_empty() {
            return Ok(pending("Group empty".into()));
        }
        let down = ctx.children.iter().filter(|s| **s == Status::Down).count();
        let pend = ctx
            .children
            .iter()
            .filter(|s| **s == Status::Pending)
            .count();
        if down > 0 {
            let mut msg = format!("Child monitors down: {down}");
            if pend > 0 {
                msg += &format!("; pending: {pend}");
            }
            // DOWN goes through the error path for the generic retry handling, as upstream
            anyhow::bail!(msg);
        }
        if pend > 0 {
            return Ok(pending(format!("Pending child monitors: {pend}")));
        }
        Ok(CheckResult::up("All children up and running", None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::ctx;

    async fn run(children: &[Status]) -> anyhow::Result<CheckResult> {
        let mut c = ctx("group", "", serde_json::json!({}));
        c.children = children.to_vec();
        Group.check(&c).await
    }

    #[tokio::test]
    async fn statuses() {
        let r = run(&[]).await.unwrap();
        assert_eq!((r.status, r.msg.as_str()), (Status::Pending, "Group empty"));
        let r = run(&[Status::Up, Status::Maintenance]).await.unwrap();
        assert_eq!(
            (r.status, r.msg.as_str()),
            (Status::Up, "All children up and running")
        );
        let r = run(&[Status::Up, Status::Pending]).await.unwrap();
        assert_eq!(
            (r.status, r.msg.as_str()),
            (Status::Pending, "Pending child monitors: 1")
        );
        let e = run(&[Status::Down, Status::Pending, Status::Down])
            .await
            .unwrap_err();
        assert_eq!(e.to_string(), "Child monitors down: 2; pending: 1");
    }
}
