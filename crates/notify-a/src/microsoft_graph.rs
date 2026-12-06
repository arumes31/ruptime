//! Notification provider `MicrosoftGraph`. Upstream: server/notification-providers/microsoft-graph.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_str, encode_uri_component as enc};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct MicrosoftGraph;

const LOGIN: &str = "https://login.microsoftonline.com";
const GRAPH: &str = "https://graph.microsoft.com";

#[async_trait]
impl Notifier for MicrosoftGraph {
    fn id(&self) -> &'static str {
        "MicrosoftGraph"
    }
    fn name(&self) -> &'static str {
        "Email (Microsoft Graph)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("msGraphTenantId", "Tenant ID")
                .required()
                .placeholder("00000000-0000-0000-0000-000000000000")
                .help("Either the Tenant ID or any domain within the tenant (e.g. contoso.onmicrosoft.com)."),
            Field::text("msGraphClientId", "Client ID").required().placeholder("00000000-0000-0000-0000-000000000000"),
            Field::password("msGraphClientSecret", "Client Secret").required(),
            Field::text("msGraphMailbox", "Sender Mailbox")
                .required()
                .placeholder("alerts@example.com")
                .help("User principal name or e-mail address of the mailbox used to send mail."),
            Field::text("msGraphTo", "To Email").placeholder("example2@ruptime.pet, example3@ruptime.pet"),
            Field::text("msGraphCC", "CC"),
            Field::text("msGraphBCC", "BCC"),
            Field::text("customSubject", "Custom Subject").help("leave blank for default subject"),
            Field::textarea("customBody", "Custom Body").help("leave blank for default body"),
            Field::bool("htmlBody", "Use HTML for custom E-mail body"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(LOGIN, GRAPH, config, ctx).await
    }
}

fn parse_recipients(value: &str) -> Vec<Value> {
    value
        .split([',', ';'])
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(|address| json!({"emailAddress": {"address": address}}))
        .collect()
}

async fn send_to(
    login: &str,
    graph: &str,
    config: &JsonMap,
    ctx: &NotifyContext,
) -> anyhow::Result<String> {
    let to = parse_recipients(&cfg_str(config, "msGraphTo"));
    let cc = parse_recipients(&cfg_str(config, "msGraphCC"));
    let bcc = parse_recipients(&cfg_str(config, "msGraphBCC"));
    if to.len() + cc.len() + bcc.len() == 0 {
        anyhow::bail!("At least one recipient (To, CC or BCC) is required");
    }
    let mailbox = cfg_str(config, "msGraphMailbox").trim().to_string();
    if mailbox.is_empty() {
        anyhow::bail!("Sender mailbox is required");
    }

    let msg = &ctx.msg;
    let mut subject = msg.clone();
    let mut body = msg.clone();
    let mut html = false;
    if let Value::Object(hb) = nu::ctx_heartbeat_json(ctx) {
        let s = |k: &str| {
            hb.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        body = format!("{msg}\nTime ({}): {}", s("timezone"), s("localDateTime"));
    }
    if (ctx.monitor.is_some() && ctx.heartbeat.is_some()) || msg.ends_with("Testing") {
        let custom_subject = cfg_str(config, "customSubject").trim().to_string();
        let custom_body = cfg_str(config, "customBody").trim().to_string();
        if !custom_subject.is_empty() {
            subject = nu::render_template(&custom_subject, ctx)?;
        }
        if !custom_body.is_empty() {
            html = cfg_bool(config, "htmlBody");
            body = nu::render_template(&custom_body, ctx)?;
        }
    }

    let tenant = cfg_str(config, "msGraphTenantId").trim().to_string();
    let form = [
        (
            "client_id",
            cfg_str(config, "msGraphClientId").trim().to_string(),
        ),
        ("client_secret", cfg_str(config, "msGraphClientSecret")),
        ("scope", "https://graph.microsoft.com/.default".into()),
        ("grant_type", "client_credentials".into()),
    ];
    let res = nu::send(
        ctx.http
            .post(format!("{login}/{}/oauth2/v2.0/token", enc(&tenant)))
            .form(&form),
    )
    .await?;
    let token = nu::json_body(res).await?;
    let Some(token) = token
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    else {
        anyhow::bail!("Failed to obtain access token from Microsoft Entra ID");
    };

    let data = json!({
        "message": {
            "subject": subject,
            "body": {"contentType": if html { "HTML" } else { "Text" }, "content": body},
            "toRecipients": to,
            "ccRecipients": cc,
            "bccRecipients": bcc,
        },
        "saveToSentItems": false,
    });
    let req = ctx
        .http
        .post(format!("{graph}/v1.0/users/{}/sendMail", enc(&mailbox)))
        .bearer_auth(token)
        .json(&data);
    nu::send(req).await?;
    Ok(nu::SENT.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    fn config(extra: Value) -> JsonMap {
        let mut c = cfg(
            json!({"msGraphTenantId": "tenant", "msGraphClientId": "client", "msGraphClientSecret": "secret",
            "msGraphMailbox": "alerts@example.com"}),
        );
        c.extend(cfg(extra));
        c
    }

    // Port of upstream test-microsoft-graph.js
    #[tokio::test]
    async fn requests_token_and_sends_mail() {
        let login = mock(200, r#"{"access_token":"test-token"}"#).await;
        let graph = mock(202, "").await;
        let c = config(
            json!({"msGraphTo": "a@example.com; b@example.com", "msGraphBCC": "c@example.com"}),
        );
        let ctx = NotifyContext {
            msg: "Hello".into(),
            ..test_ctx()
        };
        assert_eq!(
            send_to(&login.url, &graph.url, &c, &ctx)
                .await
                .ok()
                .as_deref(),
            Some("Sent Successfully.")
        );
        let t = login.one();
        assert_eq!(
            (t.method.as_str(), t.path()),
            ("POST", "/tenant/oauth2/v2.0/token")
        );
        assert_eq!(
            t.header("content-type"),
            "application/x-www-form-urlencoded"
        );
        let f = t.form();
        let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("grant_type"), Some("client_credentials"));
        assert_eq!(get("client_id"), Some("client"));
        assert_eq!(get("client_secret"), Some("secret"));
        assert_eq!(get("scope"), Some("https://graph.microsoft.com/.default"));
        let s = graph.one();
        assert_eq!(s.path(), "/v1.0/users/alerts%40example.com/sendMail");
        assert_eq!(s.header("authorization"), "Bearer test-token");
        assert_eq!(
            s.json(),
            json!({"message": {"subject": "Hello", "body": {"contentType": "Text", "content": "Hello"},
                "toRecipients": [{"emailAddress": {"address": "a@example.com"}}, {"emailAddress": {"address": "b@example.com"}}],
                "ccRecipients": [], "bccRecipients": [{"emailAddress": {"address": "c@example.com"}}]},
                "saveToSentItems": false})
        );
    }

    #[tokio::test]
    async fn renders_custom_subject_and_html_body() {
        let login = mock(200, r#"{"access_token":"test-token"}"#).await;
        let graph = mock(202, "").await;
        let c = config(
            json!({"msGraphTo": "a@example.com", "customSubject": "Subject {{ msg }}", "customBody": "<b>{{ msg }}</b>", "htmlBody": true}),
        );
        let ctx = NotifyContext {
            msg: "ruptime Testing".into(),
            ..test_ctx()
        };
        send_to(&login.url, &graph.url, &c, &ctx).await.ok();
        let m = graph.one().json();
        assert_eq!(m["message"]["subject"], "Subject ruptime Testing");
        assert_eq!(
            m["message"]["body"],
            json!({"contentType": "HTML", "content": "<b>ruptime Testing</b>"})
        );
    }

    #[tokio::test]
    async fn down_body_has_time() {
        let login = mock(200, r#"{"access_token":"test-token"}"#).await;
        let graph = mock(202, "").await;
        send_to(
            &login.url,
            &graph.url,
            &config(json!({"msGraphTo": "a@example.com"})),
            &down_ctx(),
        )
        .await
        .ok();
        let m = graph.one().json();
        assert_eq!(
            m["message"]["body"]["content"],
            "[My Site] [🔴 Down] beat msg\nTime (UTC): 2023-11-14 22:13:20"
        );
    }

    #[tokio::test]
    async fn requires_a_recipient() {
        let login = mock(200, "{}").await;
        let e = send_to(&login.url, &login.url, &config(json!({})), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert!(e.unwrap_or_default().contains("At least one recipient"));
        assert!(login.requests().is_empty());
    }

    #[tokio::test]
    async fn reports_graph_errors() {
        let login = mock(200, r#"{"access_token":"test-token"}"#).await;
        let graph = mock(403, r#"{"error":{"code":"ErrorAccessDenied"}}"#).await;
        let e = send_to(
            &login.url,
            &graph.url,
            &config(json!({"msGraphTo": "a@example.com"})),
            &test_ctx(),
        )
        .await
        .err();
        assert!(
            e.map(|e| e.to_string())
                .unwrap_or_default()
                .contains("ErrorAccessDenied")
        );
    }
}
