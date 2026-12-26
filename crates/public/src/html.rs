//! Server-rendered `index.html` for status pages (upstream `StatusPage.renderHTML`, server.js entry page) and
//! the plain index for the SPA fallback. Only the `<head>` is rewritten; trunk's script and link tags stay.
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ruptime_core::StatusPage;
use ruptime_state::AppState;
use sqlx::Row;

use crate::Fail;
use crate::status_page::{find_page, page_data, request_host, slug_for_request};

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
async fn page_response(state: &AppState, headers: &HeaderMap, slug: &str) -> Response {
    let index = match index_html(state).await {
        Ok(i) => i,
        Err(e) => return index_error(&e),
    };
    let rendered = render_page(state, headers, &index, slug).await;
    match rendered {
        Ok(Some(body)) => {
            let analytics = body.contains("<script id=\"ruptime-analytics\"");
            let mut res = html(StatusCode::OK, "no-store", body);
            if analytics {
                // Part of `analytics_policy`; browsers apply it on HTTPS and localhost only.
                res.headers_mut().insert(
                    "cross-origin-opener-policy",
                    HeaderValue::from_static("same-origin"),
                );
            }
            res
        }
        Ok(None) => html(StatusCode::NOT_FOUND, "no-store", index.to_string()),
        Err(e) => Fail::from(e).into_response(),
    }
}

async fn render_page(
    state: &AppState,
    headers: &HeaderMap,
    index: &str,
    slug: &str,
) -> anyhow::Result<Option<String>> {
    let Some(row) = find_page(&state.db, slug).await? else {
        return Ok(None);
    };
    let icon: Option<String> = row.try_get("icon")?;
    let mut data = page_data(&state.db, &row).await?;
    // No analytics where the policy does not hold:
    // - It cannot name an IPv6 address or a host with `_`.
    // - A window opened by the script starts with a document the script can prepare, so that the policy is never
    //   set. Without analytics, `page_response` sends no opener policy, which separates the two windows.
    let host = request_host(&state.db, headers, false).await?;
    if host.starts_with('[')
        || host.contains('_')
        || headers
            .get("sec-fetch-site")
            .is_some_and(|v| v == "same-origin")
    {
        data.config.analytics_type = None;
    }
    let preload = serde_json::to_string(&data)?;
    Ok(Some(render(index, &data.config, icon.as_deref(), &preload)))
}

/// GET /status/{slug}
pub async fn status_slug(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    page_response(&state, &headers, &slug).await
}

/// GET /status, /status-page
pub async fn status_default(State(state): State<AppState>, headers: HeaderMap) -> Response {
    page_response(&state, &headers, "default").await
}

/// GET /: a mapped domain shows its status page; else redirect to the entry page (upstream server.js).
pub async fn root(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let target = root_target(&state, &headers).await;
    match target {
        Ok(Err(slug)) => page_response(&state, &headers, &slug).await,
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

/// CSP sources the analytics tool of the page sends data to: the directory of its script, plus fixed hosts and
/// endpoints per tool.
fn analytics_sources(cfg: &StatusPage) -> Vec<String> {
    let list = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let kind = cfg.analytics_type.as_deref().unwrap_or_default();
    if kind == "google" {
        // https://developers.google.com/tag-platform/security/guides/csp
        return list(&[
            "https://*.googletagmanager.com",
            "https://*.google-analytics.com",
            "https://*.google.com",
            "https://*.g.doubleclick.net",
            "https://pagead2.googlesyndication.com",
        ]);
    }
    let script = cfg.analytics_script_url.as_deref().unwrap_or("").trim();
    let matomo = kind == "matomo";
    let parsed = if matomo {
        url::Url::parse(&format!("https://{}/", script.trim_end_matches('/')))
    } else {
        url::Url::parse(script)
    };
    let Ok(url) = parsed else {
        return vec![];
    };
    let origin = url.origin().ascii_serialization();
    let dir = url.path().rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut out = vec![format!("{origin}{dir}/")];
    match kind {
        // Umami Cloud's script sends to another host.
        "umami" => out.extend([format!("{origin}/api/send"), "https://*.umami.is".into()]),
        "plausible" => out.push(format!("{origin}/api/event")),
        _ => {}
    }
    for s in &mut out {
        // Separators of the policy syntax. Matomo is loaded with the scheme of the page.
        *s = s.replace(';', "%3B").replace(',', "%2C");
        if matomo {
            *s = s.trim_start_matches("https://").to_string();
        }
    }
    out
}

/// The analytics script runs on the origin of the admin UI, so without limits it could use the session of a
/// logged-in visitor. This script runs before it and adds a policy: requests go only to what the public page
/// needs and to the analytics tool, and there are no frames, workers (WebKit lets them import JSON from anywhere)
/// or forms. Popups are cut off by the `Cross-Origin-Opener-Policy` header. Going back to a page of the admin UI
/// in the same document loads it afresh, without script and policy. Paths are exact (no trailing `/`), as some reverse proxies decode `..%2f`.
/// It is built in the browser because a reverse proxy may send another `Host` than the visitor uses.
fn analytics_policy(index: &str, cfg: &StatusPage) -> String {
    let wasm: Vec<&str> = index
        .split(['"', '\''])
        .filter(|s| s.starts_with('/') && s.ends_with(".wasm"))
        .collect();
    let frames = match cfg.analytics_type.as_deref() {
        Some("google") => "https://www.googletagmanager.com",
        _ => "'none'",
    };
    let json = |v: serde_json::Value| script_safe(&v.to_string());
    format!(
        r#"<script>(function () {{
var slug = (/^\/status\/([\w-]+)/.exec(unescape(location.pathname)) || [0, {slug}])[1], page = '/api/status-page/';
var own = {wasm}.concat('/api/auth/status', '/api/entry-page', page + slug, page + 'heartbeat/' + slug, page + slug + '/incident-history');
var stored;
try {{ stored = localStorage.getItem('locale'); }} catch (e) {{}}
[stored, navigator.language].concat(navigator.languages).forEach(function (l) {{
  if (!l || !/^[\w-]+$/.test(l)) return;
  own.push('/lang/' + l + '.json', '/lang/' + (l.length === 2 ? l + '-' + l.toUpperCase() : l.slice(0, 2)) + '.json');
}});
var tool = {tool}.filter(function (s) {{ return s.replace(/^https?:\/\//, '') !== location.host + '/'; }});
var meta = document.createElement('meta');
meta.httpEquiv = 'Content-Security-Policy';
meta.content = 'connect-src ' + own.map(function (p) {{ return location.host + p; }}).concat(tool).join(' ') + "; frame-src {frames}; worker-src 'none'; form-action 'none'";
document.head.appendChild(meta);
var path = location.pathname;
addEventListener('popstate', function () {{ if (location.pathname !== path) location.reload(); }});
}})();</script>
"#,
        slug = js(&cfg.slug),
        wasm = json(wasm.into()),
        tool = json(analytics_sources(cfg).into()),
    )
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
    let analytics = analytics(cfg);
    if !analytics.is_empty() {
        head += &analytics_policy(index, cfg);
        head += &analytics;
    }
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

    #[test]
    fn analytics_run_after_their_policy() {
        let sources = |kind: &str, url: &str| analytics_sources(&cfg(kind, "x", Some(url)));
        assert_eq!(
            sources("umami", "https://U.example:3000/stats/script.js?a=1"),
            [
                "https://u.example:3000/stats/",
                "https://u.example:3000/api/send",
                "https://*.umami.is"
            ]
        );
        assert_eq!(
            sources("plausible", "https://p.example/js/script.js"),
            ["https://p.example/js/", "https://p.example/api/event"]
        );
        assert_eq!(
            sources("rybbit", "https://r.example/a;b,c/script.js"),
            ["https://r.example/a%3Bb%2Cc/"]
        );
        assert_eq!(sources("matomo", "m.example/matomo"), ["m.example/matomo/"]);
        assert_eq!(sources("matomo", "m.example"), ["m.example/"]);

        let index = INDEX.replace("'/app.js'", "'/app.js'; init('/app_bg.wasm')");
        let out = render(&index, &cfg("matomo", "3", Some("m.example")), None, "{}");
        let policy = out.find("meta.httpEquiv").unwrap();
        assert!(policy < out.find("ruptime-analytics").unwrap());
        assert!(out.contains("var own = [\"/app_bg.wasm\"].concat("));
        assert!(out.contains("|| [0, \"main\"])[1]"));
        assert!(out.contains("var tool = [\"m.example/\"]"));
        assert!(out.contains("frame-src 'none'; worker-src 'none'; form-action 'none'\""));
        let out = render(INDEX, &cfg("google", "G-1", None), None, "{}");
        assert!(out.contains("frame-src https://www.googletagmanager.com; worker-src 'none'"));
    }
}
