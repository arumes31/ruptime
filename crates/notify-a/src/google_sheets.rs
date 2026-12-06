//! Notification provider `GoogleSheets`. Upstream: server/notification-providers/google-sheets.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct GoogleSheets;

/// Upstream's "Quick Setup Guide" and Apps Script snippet (GoogleSheets.vue); the generic form has no copy button.
const SETUP_HELP: &str = "Deploy a Google Apps Script as a web app and paste the URL here. Quick Setup Guide: \
1. Open your Google Spreadsheet. 2. Go to Extensions → Apps Script. 3. Paste the script code (see below). \
4. Click Deploy → New deployment → Web app. 5. Set 'Execute as: Me' and 'Who has access: Anyone'. \
6. Copy the web app URL and paste it above.
Google Apps Script Code:
function doPost(e) {
  var sheet = SpreadsheetApp.getActiveSpreadsheet().getActiveSheet();
  var data = JSON.parse(e.postData.contents);
  // Add header row if sheet is empty
  if (sheet.getLastRow() === 0) {
    sheet.appendRow(['Timestamp', 'Status', 'Monitor Name', 'URL', 'Message', 'Response Time', 'Status Code']);
  }
  // Add data row
  sheet.appendRow([data.timestamp, data.status, data.monitorName, data.monitorUrl, data.message, data.responseTime, data.statusCode]);
  return ContentService.createTextOutput(JSON.stringify({result: 'success'}))
    .setMimeType(ContentService.MimeType.JSON);
}";

#[async_trait]
impl Notifier for GoogleSheets {
    fn id(&self) -> &'static str {
        "GoogleSheets"
    }
    fn name(&self) -> &'static str {
        "Google Sheets"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("googleSheetsWebhookUrl", "Google Apps Script Webhook URL")
                .required()
                .placeholder("https://script.google.com/macros/s/YOUR_SCRIPT_ID/exec")
                .help(SETUP_HELP),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let na = || Value::from("N/A");
        let (monitor_name, monitor_url) = match &ctx.monitor {
            Some(m) => {
                let url = nu::extract_address(Some(m));
                (
                    if m.name.is_empty() {
                        na()
                    } else {
                        m.name.clone().into()
                    },
                    if url.is_empty() { na() } else { url.into() },
                )
            }
            None => (na(), na()),
        };
        let (status, response_time) = match &ctx.heartbeat {
            Some(h) => (
                match h.status {
                    Status::Down => "DOWN",
                    Status::Up => "UP",
                    _ => "UNKNOWN",
                },
                // `heartbeatJSON.ping || "N/A"`
                h.ping
                    .filter(|p| *p != 0.0)
                    .map(Value::from)
                    .unwrap_or_else(na),
            ),
            None => ("N/A", na()),
        };
        let data = json!({
            "timestamp": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
            "status": status,
            "monitorName": monitor_name,
            "monitorUrl": monitor_url,
            "message": ctx.msg,
            "responseTime": response_time,
            // shortcut: heartbeats carry no HTTP status code here, so this is always "N/A" like upstream for non-HTTP beats
            "statusCode": "N/A",
        });
        nu::post_json(&ctx.http, &cfg_str(config, "googleSheetsWebhookUrl"), &data).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn test_and_down() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"googleSheetsWebhookUrl": format!("{}/macros/s/x/exec", m.url)}));
        assert_eq!(
            GoogleSheets.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        GoogleSheets.send(&c, &down_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/macros/s/x/exec")
        );
        assert_eq!(r[0].header("content-type"), "application/json");
        let b = r[0].json();
        assert_eq!(
            (
                b["status"].as_str(),
                b["monitorName"].as_str(),
                b["responseTime"].as_str()
            ),
            (Some("N/A"), Some("N/A"), Some("N/A"))
        );
        assert!(b["timestamp"].as_str().is_some_and(|t| t.ends_with('Z')));
        let b = r[1].json();
        assert_eq!(b["status"], "DOWN");
        assert_eq!(b["monitorUrl"], "https://example.com");
        assert_eq!(b["responseTime"], 42.0);
        assert_eq!(b["message"], "[My Site] [🔴 Down] beat msg");
    }
}
