//! Monitor type `group`. Upstream: `server/monitor-types/group.js`.
//! Paused children are left out by the engine; a child without a beat arrives as PENDING.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, Status};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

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
        // paused children are skipped, not counted as missing (upstream filters them after the empty check)
        if ctx.children.is_empty() && ctx.children_paused == 0 {
            return Ok(pending("Group empty".into()));
        }
        let label = |i: usize| {
            ctx.child_names
                .get(i)
                .filter(|n| !n.is_empty())
                .cloned()
                .unwrap_or_else(|| format!("#{}", i + 1))
        };
        let names = |want: Status| -> Vec<String> {
            ctx.children
                .iter()
                .enumerate()
                .filter(|(_, s)| **s == want)
                .map(|(i, _)| label(i))
                .collect()
        };
        let (down, pend) = (names(Status::Down), names(Status::Pending));
        if !down.is_empty() {
            let mut msg = format!("Child monitors down: {}", down.join(", "));
            if !pend.is_empty() {
                msg += &format!("; pending: {}", pend.join(", "));
            }
            // DOWN goes through the error path for the generic retry handling, as upstream
            anyhow::bail!(msg);
        }
        if !pend.is_empty() {
            return Ok(pending(format!(
                "Pending child monitors: {}",
                pend.join(", ")
            )));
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
        c.child_names = (1..=children.len()).map(|i| format!("c{i}")).collect();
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
            (Status::Pending, "Pending child monitors: c2")
        );
        let mut c = ctx("group", "", serde_json::json!({}));
        c.children_paused = 2;
        let r = Group.check(&c).await.unwrap();
        assert_eq!(
            (r.status, r.msg.as_str()),
            (Status::Up, "All children up and running")
        );
        let e = run(&[Status::Down, Status::Pending, Status::Down])
            .await
            .unwrap_err();
        assert_eq!(e.to_string(), "Child monitors down: c1, c3; pending: c2");
    }
}
