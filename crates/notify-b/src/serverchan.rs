//! Notification provider `ServerChan`. Upstream: server/notification-providers/serverchan.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, cfg_str, post_json, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::api;

pub struct Serverchan;

/// Upstream `/^sctp(\d+)t/i`: ServerChan3 keys carry the numeric uid, which selects the ft07.com host.
fn sc3_uid(key: &str) -> Option<&str> {
    let rest = key
        .get(..4)
        .filter(|p| p.eq_ignore_ascii_case("sctp"))
        .map(|_| &key[4..])?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let tail = rest[digits..].chars().next()?;
    (digits > 0 && tail.eq_ignore_ascii_case(&'t')).then(|| &rest[..digits])
}

#[async_trait]
impl Notifier for Serverchan {
    fn id(&self) -> &'static str {
        "ServerChan"
    }
    fn name(&self) -> &'static str {
        "ServerChan (Server酱)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::password("serverChanSendKey", "SendKey").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let key = cfg_str(config, "serverChanSendKey");
        let url = match sc3_uid(&key) {
            Some(uid) => format!("https://{uid}.push.ft07.com/send/{key}.send"),
            None => format!("https://sctapi.ftqq.com/{key}.send"),
        };
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or_default();
        let title = match status(ctx) {
            Some(Status::Up) => format!("UptimeKuma Monitor Up {name}"),
            Some(Status::Down) => format!("UptimeKuma Monitor Down {name}"),
            _ => "UptimeKuma Message".into(),
        };
        post_json(
            &ctx.http,
            &api(&url),
            &json!({"title": title, "desp": ctx.msg}),
        )
        .await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn uid() {
        assert_eq!(sc3_uid("sctp123tabc"), Some("123"));
        assert_eq!(sc3_uid("SCTP9Txyz"), Some("9"));
        assert_eq!(sc3_uid("sctptabc"), None);
        assert_eq!(sc3_uid("SCT123abc"), None);
        assert_eq!(sc3_uid("sctp12"), None);
    }

    #[tokio::test]
    async fn test_and_down() {
        let m = mock(200, r#"{"code":0}"#).await;
        Serverchan
            .send(&cfg(json!({"serverChanSendKey": "SCTabc"})), &ctx_test())
            .await
            .ok();
        Serverchan
            .send(
                &cfg(json!({"serverChanSendKey": "sctp42tkey"})),
                &ctx_down(),
            )
            .await
            .ok();
        let r = m.reqs();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/SCTabc.send")
        );
        assert_eq!(
            r[0].json(),
            json!({"title": "UptimeKuma Message", "desp": "Uptime Kuma Testing"})
        );
        assert_eq!(r[1].path(), "/send/sctp42tkey.send");
        assert_eq!(r[1].json()["title"], "UptimeKuma Monitor Down My Site");
    }
}
