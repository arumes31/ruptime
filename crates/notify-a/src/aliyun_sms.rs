//! Notification provider `AliyunSMS`. Upstream: server/notification-providers/aliyun-sms.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct AliyunSms;

#[async_trait]
impl Notifier for AliyunSms {
    fn id(&self) -> &'static str {
        "AliyunSMS"
    }
    fn name(&self) -> &'static str {
        "AliyunSMS"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'AliyunSMS' is not implemented yet")
    }
}
