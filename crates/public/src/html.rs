//! Server-rendered `index.html` for status pages (upstream `StatusPage.renderHTML`, server.js entry page) and
//! the plain index for the SPA fallback. Only the `<head>` is rewritten; trunk's script and link tags stay.
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ruptime_core::StatusPage;
use ruptime_state::AppState;
use sqlx::Row;

use crate::Fail;
use crate::status_page::{find_page, page_data, slug_for_request};

/// `<web_dir>/index.html`, cached and read again when its modification time changes (a rebuilt UI
/// bundle has new integrity hashes, so a stale copy would break the page until a restart).
async fn index_html(state: &AppState) -> std::io::Result<std::sync::Arc<str>> {
    type Cached = Option<(std::time::SystemTime, std::sync::Arc<str>)>;
    static INDEX: std::sync::Mutex<Cached> = std::sync::Mutex::new(None);
    let path = std::path::Path::new(&state.config.web_dir).join("index.html");
    let modified = tokio::fs::metadata(&path).await?.modified()?;
    if let Ok(guard) = INDEX.lock()
        && let Some((at, body)) = guard.as_ref()
        && *at == modified
    {
        return Ok(body.clone());
    }
    let body: std::sync::Arc<str> = tokio::fs::read_to_string(&path).await?.into();
    if let Ok(mut guard) = INDEX.lock() {
        *guard = Some((modified, body.clone()));
    }
    Ok(body)
}

fn html(status: StatusCode, cache: &'static str, body: String) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, cache),
        ],
        body,
    )
        .into_response()
}

fn index_error(e: &std::io::Error) -> Response {
    tracing::error!("cannot read index.html: {e}");
    (StatusCode::INTERNAL_SERVER_ERROR, crate::INTERNAL_ERROR).into_response()
}

/// The unmodified `index.html` for the server's SPA fallback.
pub async fn spa_index(State(state): State<AppState>) -> Response {
    match index_html(&state).await {
        Ok(index) => html(StatusCode::OK, "no-cache", index.to_string()),
        Err(e) => index_error(&e),
    }
}

/// The plain index with 404, as upstream's SPA fallback answers routes it does not serve.
pub(crate) async fn not_found_index(state: &AppState) -> Response {
    match index_html(state).await {
        Ok(index) => html(StatusCode::NOT_FOUND, "no-store", index.to_string()),
        Err(e) => index_error(&e),
    }
}

/// upstream `handleStatusPageResponse`: the page's HTML, or the plain index with 404.
async fn page_response(state: &AppState, slug: &str) -> Response {
    let index = match index_html(state).await {
        Ok(i) => i,
        Err(e) => return index_error(&e),
    };
    let rendered = render_page(state, &index, slug).await;
    match rendered {
        Ok(Some(body)) => html(StatusCode::OK, "no-store", body),
        Ok(None) => html(StatusCode::NOT_FOUND, "no-store", index.to_string()),
        Err(e) => Fail::from(e).into_response(),
    }
}

async fn render_page(state: &AppState, index: &str, slug: &str) -> anyhow::Result<Option<String>> {
    let Some(row) = find_page(&state.db, slug).await? else {
        return Ok(None);
    };
    let icon: Option<String> = row.try_get("icon")?;
    let data = page_data(&state.db, &row).await?;
    let preload = serde_json::to_string(&data)?;
    Ok(Some(render(index, &data.config, icon.as_deref(), &preload)))
}

/// GET /status/{slug}
pub async fn status_slug(State(state): State<AppState>, Path(slug): Path<String>) -> Response {
    page_response(&state, &slug).await
}

/// GET /status, /status-page
pub async fn status_default(State(state): State<AppState>) -> Response {
    page_response(&state, "default").await
}

/// GET /: a mapped domain shows its status page; else redirect to the entry page (upstream server.js).
pub async fn root(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let target = root_target(&state, &headers).await;
    match target {
        Ok(Err(slug)) => page_response(&state, &slug).await,
        Ok(Ok(location)) => (StatusCode::FOUND, [(header::LOCATION, location)]).into_response(),
        Err(e) => Fail::from(e).into_response(),
    }
}

/// `Err(slug)` for a mapped domain, else `Ok(redirect location)`.
async fn root_target(
    state: &AppState,
    headers: &HeaderMap,
) -> sqlx::Result<Result<String, String>> {
    if let Some(slug) = slug_for_request(&state.db, headers).await? {
        return Ok(Err(slug));
    }
    let entry = ruptime_state::get_setting(&state.db, "entryPage").await?;
    Ok(Ok(
        match entry
            .as_ref()
            .and_then(|v| v.as_str())
            .and_then(|e| e.strip_prefix("statusPage-"))
        {
            Some(slug) => format!("/status/{slug}"),
            None => "/dashboard".to_string(),
        },
    ))
}

/// GET /.well-known/change-password
pub async fn change_password() -> Response {
    (
        StatusCode::FOUND,
        [(header::LOCATION, "/settings/security")],
    )
        .into_response()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// JS string literal that is safe inside `<script>` (no `</script>`, `<!--` or `&` sequences).
fn js(s: &str) -> String {
    script_safe(&serde_json::Value::from(s).to_string())
}

/// JSON that is safe inside `<script>`: `<`, `>` and `&` only occur inside JSON strings, where `\u` escapes keep them.
fn script_safe(json: &str) -> String {
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

/// Body of a single-quoted JS string literal (upstream `jsesc` default quotes).
fn js_single(s: &str) -> String {
    let quoted = js(s);
    // `js` always wraps in ASCII quotes, so the slice is at char boundaries.
    quoted
        .get(1..quoted.len().saturating_sub(1))
        .unwrap_or_default()
        .replace('\'', "\\'")
}

/// Analytics snippet of the page (upstream server/analytics/*.js); empty when the configuration is incomplete.
/// The first element carries id `ruptime-analytics`, which stops the UI from injecting the snippet again.
fn analytics(cfg: &StatusPage) -> String {
    fn clean(s: &Option<String>) -> Option<&str> {
        s.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    let Some(id) = clean(&cfg.analytics_id) else {
        return String::new();
    };
    let url = clean(&cfg.analytics_script_url);
    // Hosted providers load the given script: only http(s) URLs.
    let hosted = |id_attr: &str| {
        url.filter(|u| {
            let u = u.to_ascii_lowercase();
            u.starts_with("http://") || u.starts_with("https://")
        })
        .map(|u| {
            format!(
                "<script id=\"ruptime-analytics\" defer src=\"{}\" {id_attr}=\"{}\"></script>\n",
                esc(u),
                esc(id)
            )
        })
        .unwrap_or_default()
    };
    match cfg.analytics_type.as_deref() {
        Some("google") => format!(
            "<script id=\"ruptime-analytics\" async src=\"https://www.googletagmanager.com/gtag/js?id={}\"></script>\n<script>window.dataLayer = window.dataLayer || []; function gtag(){{dataLayer.push(arguments);}} gtag('js', new Date());gtag('config', '{}'); </script>\n",
            esc(id),
            js_single(id)
        ),
        Some("umami") => hosted("data-website-id"),
        Some("plausible") => hosted("data-domain"),
        Some("rybbit") => hosted("data-site-id"),
        // upstream takes the Matomo host without a scheme and loads `//host/matomo.js`.
        Some("matomo") => url
            .map(|u| {
                format!(
                    "<script id=\"ruptime-analytics\" type=\"text/javascript\">\nvar _paq = window._paq = window._paq || [];\n_paq.push(['trackPageView']);\n_paq.push(['enableLinkTracking']);\n(function() {{\nvar u={};\n_paq.push(['setTrackerUrl', u+'matomo.php']);\n_paq.push(['setSiteId', {}]);\nvar d=document, g=d.createElement('script'), s=d.getElementsByTagName('script')[0];\ng.type='text/javascript'; g.async=true; g.src=u+'matomo.js'; s.parentNode.insertBefore(g,s);\n}})();\n</script>\n",
                    js(&format!("//{u}/")),
                    js(id)
                )
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The text of a Markdown description, blocks separated by spaces (raw HTML kept for the tag strip).
fn markdown_text(src: &str) -> String {
    use pulldown_cmark::{Event, Parser, TagEnd};
    let mut out = String::new();
    for ev in Parser::new(src) {
        match ev {
            // Entities such as `&lt;us-east&gt;` are text: only raw HTML loses its tags.
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::Html(t) | Event::InlineHtml(t) => out.push_str(&strip_tags(&t)),
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item) => out.push(' '),
            _ => {}
        }
    }
    out
}

/// upstream `description155`: rendered from Markdown (upstream uses `marked`), tags removed, trimmed,
/// first 155 characters.
fn description155(description: Option<&str>) -> String {
    markdown_text(description.unwrap_or(""))
        .trim()
        .chars()
        .take(155)
        .collect()
}

/// upstream's `<[^>]+>` removal.
fn strip_tags(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        text.push_str(&rest[..start]);
        match rest[start + 1..].find('>') {
            // `<[^>]+>`: an empty `<>` is no tag.
            Some(len) if len > 0 => rest = &rest[start + len + 2..],
            _ => {
                text.push('<');
                rest = &rest[start + 1..];
            }
        }
    }
    text.push_str(rest);
    text
}

/// Copy of `head` without the tags `drop` matches; it sees each tag lowercased and without quotes.
fn drop_tags(head: &str, drop: impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(head.len());
    let mut rest = head;
    while let Some(start) = rest.find('<') {
        let Some(len) = rest[start..].find('>') else {
            break;
        };
        let end = start + len + 1;
        out.push_str(&rest[..start]);
        let tag = &rest[start..end];
        if !drop(&tag.to_ascii_lowercase().replace(['"', '\''], "")) {
            out.push_str(tag);
        }
        rest = &rest[end..];
    }
    out + rest
}

/// Text of `<title>` replaced; `false` when the head has none.
fn set_title(head: &mut String, title: &str) -> bool {
    let lower = head.to_ascii_lowercase();
    let range = lower.find("<title").and_then(|open| {
        let start = open + lower[open..].find('>')? + 1;
        Some(start..start + lower[start..].find("</title>")?)
    });
    match range {
        Some(r) => {
            head.replace_range(r, title);
            true
        }
        None => false,
    }
}

/// `index` with the head of this status page: title, description, Open Graph, icon, manifest, analytics and
/// `window.preloadData` (`preload` = the JSON of GET /api/status-page/{slug}).
fn render(index: &str, cfg: &StatusPage, icon: Option<&str>, preload: &str) -> String {
    // ASCII lowercasing keeps byte offsets.
    let Some(head_end) = index.to_ascii_lowercase().find("</head>") else {
        return index.to_string();
    };
    let (head, rest) = index.split_at(head_end);
    let icon = icon.filter(|i| !i.is_empty());
    let mut head = drop_tags(head, |t| {
        let link = t.starts_with("<link");
        (t.starts_with("<meta") && t.contains("name=description"))
            || (link && t.contains("rel=manifest"))
            || (link
                && icon.is_some()
                && ["rel=icon", "rel=shortcut icon", "rel=apple-touch-icon"]
                    .iter()
                    .any(|rel| t.contains(rel)))
    });
    let title = esc(&cfg.title);
    if !set_title(&mut head, &title) {
        head += &format!("<title>{title}</title>\n");
    }
    let description = esc(&description155(cfg.description.as_deref()));
    head += &format!("<meta name=\"description\" content=\"{description}\">\n");
    if let Some(icon) = icon {
        head += &format!("<link rel=\"icon\" href=\"{}\">\n", esc(icon));
    }
    head += &format!(
        "<link rel=\"manifest\" href=\"/api/status-page/{}/manifest.json\">\n",
        esc(&cfg.slug)
    );
    head += &analytics(cfg);
    head += &format!(
        "<meta property=\"og:title\" content=\"{title}\">\n<meta property=\"og:description\" content=\"{description}\">\n<meta property=\"og:type\" content=\"website\">\n"
    );
    head += &format!(
        "<script id=\"preload-data\" data-json=\"{{}}\">window.preloadData = {};</script>\n",
        script_safe(preload)
    );
    head + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn description_is_markdown_text() {
        assert_eq!(
            description155(Some(
                "# Status\n\n**All** systems [go](https://x.example) <b>now</b>"
            )),
            "Status All systems go now"
        );
        assert_eq!(
            description155(Some("Region: &lt;us-east&gt;")),
            "Region: <us-east>"
        );
    }

    const INDEX: &str = "<!doctype html><html><head>\n<meta name=\"description\" content=\"old\">\n<title>ruptime</title>\n<link rel=\"icon\" href=\"/favicon.ico\">\n<link rel=\"icon\" type=\"image/svg+xml\" href=\"/icon.svg\">\n<link rel=\"apple-touch-icon\" href=\"/icon.png\">\n<link rel=\"stylesheet\" href=\"/style-abc.css\">\n<link rel=\"modulepreload\" href=\"/app.js\">\n</head><body><script type=\"module\">import init from '/app.js';</script></body></html>";

    fn cfg(kind: &str, id: &str, url: Option<&str>) -> StatusPage {
        StatusPage {
            slug: "main".into(),
            title: "A <b> & \"C\"".into(),
            description: Some("  Hello <b>big</b> world 1 < 2 ".into()),
            analytics_type: Some(kind.into()),
            analytics_id: Some(id.into()),
            analytics_script_url: url.map(String::from),
            ..Default::default()
        }
    }

    #[test]
    fn head_is_rewritten_and_escaped() {
        let out = render(
            INDEX,
            &cfg("none", "", None),
            None,
            r#"{"t":"</script><!--&"}"#,
        );
        assert!(out.contains("<title>A &lt;b&gt; &amp; &quot;C&quot;</title>"));
        assert!(out.contains("<meta name=\"description\" content=\"Hello big world 1 &lt; 2\">"));
        assert!(!out.contains("content=\"old\""));
        assert!(
            out.contains(
                "<meta property=\"og:title\" content=\"A &lt;b&gt; &amp; &quot;C&quot;\">"
            )
        );
        assert!(
            out.contains("<meta property=\"og:description\" content=\"Hello big world 1 &lt; 2\">")
        );
        assert!(out.contains(
            "<meta property=\"og:type\" content=\"website\">\n<script id=\"preload-data\" data-json=\"{}\">window.preloadData = {\"t\":\"\\u003c/script\\u003e\\u003c!--\\u0026\"};</script>\n</head>"
        ));
        assert!(
            out.contains("<link rel=\"manifest\" href=\"/api/status-page/main/manifest.json\">")
        );
        // Without a page icon the default icons stay; the SPA assets always stay.
        assert!(out.contains("href=\"/favicon.ico\""));
        assert!(out.contains("<link rel=\"stylesheet\" href=\"/style-abc.css\">"));
        assert!(out.contains("<link rel=\"modulepreload\" href=\"/app.js\">"));
        assert!(out.ends_with(
            "<script type=\"module\">import init from '/app.js';</script></body></html>"
        ));
        assert!(!out.contains("ruptime-analytics"));
    }

    #[test]
    fn page_icon_replaces_the_default_icons() {
        let out = render(INDEX, &cfg("none", "", None), Some("/upload/a\".png"), "{}");
        assert!(out.contains("<link rel=\"icon\" href=\"/upload/a&quot;.png\">"));
        assert!(!out.contains("favicon.ico"));
        assert!(!out.contains("apple-touch-icon"));
        assert!(out.contains("style-abc.css"));
    }

    #[test]
    fn description_is_cut_at_155_characters() {
        assert_eq!(description155(Some(&"ä".repeat(200))).chars().count(), 155);
        assert_eq!(description155(Some("a <> b <i")), "a <> b <i");
        assert_eq!(description155(None), "");
    }

    #[test]
    fn analytics_snippets() {
        let g = analytics(&cfg("google", " G-1 ", None));
        assert_eq!(
            g,
            "<script id=\"ruptime-analytics\" async src=\"https://www.googletagmanager.com/gtag/js?id=G-1\"></script>\n<script>window.dataLayer = window.dataLayer || []; function gtag(){dataLayer.push(arguments);} gtag('js', new Date());gtag('config', 'G-1'); </script>\n"
        );
        let evil = analytics(&cfg("google", "');alert(1)//\"</script>", None));
        assert!(evil.contains("id=&#39;);alert(1)//&quot;&lt;/script&gt;\""));
        assert!(evil.contains("gtag('config', '\\');alert(1)//\\\"\\u003c/script\\u003e');"));
        assert_eq!(evil.matches("</script>").count(), 2);

        assert_eq!(
            analytics(&cfg(
                "umami",
                "abc",
                Some("https://u.example/script.js?a=1&b=2")
            )),
            "<script id=\"ruptime-analytics\" defer src=\"https://u.example/script.js?a=1&amp;b=2\" data-website-id=\"abc\"></script>\n"
        );
        assert!(
            analytics(&cfg(
                "plausible",
                "a.example",
                Some("HTTP://p.example/js/script.js")
            ))
            .contains("data-domain=\"a.example\"")
        );
        assert!(
            analytics(&cfg("rybbit", "7", Some("https://r.example/api/script.js")))
                .contains("data-site-id=\"7\"")
        );
        let m = analytics(&cfg("matomo", "3", Some("matomo.example")));
        assert!(m.starts_with("<script id=\"ruptime-analytics\" type=\"text/javascript\">"));
        assert!(m.contains("var u=\"//matomo.example/\";"));
        assert!(m.contains("_paq.push(['setSiteId', \"3\"]);"));

        // Only http(s) script URLs; incomplete or unknown configurations give nothing.
        assert_eq!(
            analytics(&cfg("umami", "abc", Some("javascript:alert(1)"))),
            ""
        );
        assert_eq!(
            analytics(&cfg("umami", "abc", Some("//u.example/s.js"))),
            ""
        );
        assert_eq!(analytics(&cfg("umami", "abc", None)), "");
        assert_eq!(analytics(&cfg("matomo", "3", None)), "");
        assert_eq!(analytics(&cfg("google", " ", None)), "");
        assert_eq!(analytics(&cfg("other", "x", Some("https://y"))), "");
        assert_eq!(analytics(&StatusPage::default()), "");
    }
}
