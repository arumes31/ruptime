//! Monitor type `keyword`. Upstream: `server/model/monitor.js` `beat()` (keyword branch).
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

use crate::common::{self, cfg_bool, cfg_str};
use crate::http;

pub struct Keyword;

pub fn keyword_fields() -> Vec<Field> {
    vec![
        Field::text("keyword", "Keyword")
            .required()
            .help("Search keyword in plain HTML or JSON response. The search is case-sensitive."),
        Field::bool("invertKeyword", "Invert Keyword")
            .default_value(false)
            .help("Look for the keyword to be absent rather than present."),
    ]
}

/// Upstream keyword evaluation over `data`, searched verbatim: `Ok(msg)` when UP, `Err(msg)`
/// when DOWN.
pub fn evaluate(
    status_msg: &str,
    data: &str,
    keyword: &str,
    invert: bool,
) -> Result<String, String> {
    let found = data.contains(keyword);
    if found != invert {
        Ok(format!(
            "{status_msg}, keyword {} found",
            if found { "is" } else { "not" }
        ))
    } else {
        Err(format!(
            "{status_msg}, but keyword is {} in [{}]",
            if found { "present" } else { "not" },
            common::keyword_excerpt(data)
        ))
    }
}

#[async_trait]
impl MonitorType for Keyword {
    fn id(&self) -> &'static str {
        "keyword"
    }
    fn name(&self) -> &'static str {
        "HTTP(s) - Keyword"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = keyword_fields();
        f.extend(http::http_fields());
        f
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let cfg = &ctx.monitor.config;
        let r = http::request(ctx).await?;
        // checking only the start of the body could pass a check the whole body would fail
        if r.truncated {
            return Err(r.fail(http::TRUNCATED.into()));
        }
        match evaluate(
            &r.msg,
            // axios has parsed a JSON body, so upstream searches its compact form
            &common::keyword_haystack(&r.body),
            cfg_str(cfg, "keyword").unwrap_or(""),
            cfg_bool(cfg, "invertKeyword"),
        ) {
            Ok(msg) => Ok(r.up(msg)),
            Err(msg) => Err(r.fail(msg)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{ctx, response, serve};
    use serde_json::json;

    #[test]
    fn messages() {
        assert_eq!(
            evaluate("200 - OK", "hello world", "world", false),
            Ok("200 - OK, keyword is found".into())
        );
        assert_eq!(
            evaluate("200 - OK", "hello world", "nope", true),
            Ok("200 - OK, keyword not found".into())
        );
        assert_eq!(
            evaluate(
                "200 - OK",
                "<html><body>hello\nworld</body></html>",
                "nope",
                false
            ),
            Err("200 - OK, but keyword is not in [hello world]".into())
        );
        assert_eq!(
            evaluate("200 - OK", "hello world", "world", true),
            Err("200 - OK, but keyword is present in [hello world]".into())
        );
        let long = "a".repeat(80);
        assert_eq!(
            evaluate("200 - OK", &long, "b", false),
            Err(format!(
                "200 - OK, but keyword is not in [{}...]",
                "a".repeat(47)
            ))
        );
        // the data is searched as given (globalping raw output)
        assert_eq!(
            evaluate("200 - OK", "{ \"a\" : 1 }", "\"a\":1", true),
            Ok("200 - OK, keyword not found".into())
        );
    }

    #[tokio::test]
    async fn check_against_local_server() {
        let url = serve(|_| response("200 OK", "<h1>Welcome</h1>")).await;
        let r = Keyword
            .check(&ctx("keyword", &url, json!({"keyword": "Welcome"})))
            .await
            .unwrap();
        assert_eq!(r.msg, "200 - OK, keyword is found");
        let err = Keyword
            .check(&ctx("keyword", &url, json!({"keyword": "Missing"})))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "200 - OK, but keyword is not in [Welcome]");

        // JSON bodies are searched in their compact form
        let url = serve(|_| response("200 OK", "{ \"a\" : 1 }")).await;
        let r = Keyword
            .check(&ctx("keyword", &url, json!({"keyword": "\"a\":1"})))
            .await
            .unwrap();
        assert_eq!(r.msg, "200 - OK, keyword is found");
    }

    #[tokio::test]
    async fn mismatch_carries_the_saved_response() {
        use ruptime_plugin::CheckFailure;
        let url = serve(|_| response("200 OK", "<h1>Welcome</h1>")).await;
        // upstream stores a success body only with both options on, and keeps it on a mismatch
        let cfg = json!({"keyword": "Missing", "saveResponse": true});
        let err = Keyword.check(&ctx("keyword", &url, cfg)).await.unwrap_err();
        let failure = err.downcast_ref::<CheckFailure>().unwrap();
        assert_eq!(failure.response.as_deref(), Some("<h1>Welcome</h1>"));
        let err = Keyword
            .check(&ctx("keyword", &url, json!({"keyword": "Missing"})))
            .await
            .unwrap_err();
        assert_eq!(err.downcast_ref::<CheckFailure>().unwrap().response, None);
    }
}
