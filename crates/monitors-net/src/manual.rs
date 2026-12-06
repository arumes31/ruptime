//! Monitor type `manual`. Upstream: `server/monitor-types/manual.js`.
//! The status set in the form is returned as is (DOWN without the retry path, as upstream).
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, Status};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

use crate::common::cfg_num;

pub struct Manual;

pub fn manual_result(manual_status: Option<f64>) -> CheckResult {
    let status = manual_status.and_then(|v| Status::try_from(v as i16).ok());
    let (status, msg) = match status {
        Some(Status::Up) => (Status::Up, "Up"),
        Some(Status::Down) => (Status::Down, "Down"),
        Some(other) => (other, "Pending"),
        None => (Status::Pending, "Manual monitoring - No status set"),
    };
    CheckResult {
        status,
        msg: msg.into(),
        ..Default::default()
    }
}

#[async_trait]
impl MonitorType for Manual {
    fn id(&self) -> &'static str {
        "manual"
    }
    fn name(&self) -> &'static str {
        "Manual"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::select(
            "manual_status",
            "Status",
            &[("", "Not set"), ("1", "Up"), ("0", "Down")],
        )]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        Ok(manual_result(cfg_num(&ctx.monitor.config, "manual_status")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from upstream test/backend-test/test-manual-monitor.ts
    #[test]
    fn statuses() {
        let r = manual_result(Some(1.0));
        assert_eq!((r.status, r.msg.as_str()), (Status::Up, "Up"));
        let r = manual_result(Some(0.0));
        assert_eq!((r.status, r.msg.as_str()), (Status::Down, "Down"));
        let r = manual_result(Some(3.0));
        assert_eq!((r.status, r.msg.as_str()), (Status::Maintenance, "Pending"));
        let r = manual_result(None);
        assert_eq!(
            (r.status, r.msg.as_str()),
            (Status::Pending, "Manual monitoring - No status set")
        );
    }
}
