//! Microsoft Entra ID sign-in (as in HookWise): OpenID Connect authorization code flow with PKCE.
//!
//! Configured only through the environment. The ID token comes straight from the token endpoint over
//! TLS, so, as OpenID Connect Core 3.1.3.7 allows, its signature is not checked; nonce, issuer,
//! audience, tenant, expiry and not-before are. Sign-in needs the admin App Role in the `roles` claim.
//! No tokens are stored: an account keeps only its `tid`/`oid` binding.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use ruptime_state::AppState;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::{ClientIp, audit, create_session, random_token, rate_limit, secure_request};

const FLOW_COOKIE: &str = "ruptime_entra";
const FLOW_TTL: Duration = Duration::from_secs(600);
/// Allowed clock difference for exp and nbf, in seconds.
const CLOCK_SKEW: i64 = 300;
/// Password hash of accounts created by Entra: never verifies, so they have no local password.
pub(crate) const NO_PASSWORD: &str = "!entra";

#[derive(Debug, Clone)]
pub struct Config {
    pub tenant: String,
    pub client: String,
    pub secret: String,
    pub redirect: String,
    pub scopes: String,
    pub admin_role: String,
    /// `https://login.microsoftonline.com`; tests point it at a local stand-in.
    pub authority: String,
}

static OVERRIDE: Mutex<Option<Config>> = Mutex::new(None);

pub(crate) fn set_override(cfg: Option<Config>) {
    if let Ok(mut o) = OVERRIDE.lock() {
        *o = cfg;
    }
}

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_default().trim().to_string()
}

/// The active configuration, or None when Entra sign-in is off or incomplete.
/// The client secret comes only from a mounted file, read on each use (so it can rotate).
pub fn config() -> Option<Config> {
    if let Some(c) = OVERRIDE.lock().ok().and_then(|o| o.clone()) {
        return Some(c);
    }
    if !env("ENTRA_ENABLED").eq_ignore_ascii_case("true") {
        return None;
    }
    let file = env("ENTRA_CLIENT_SECRET_FILE");
    let secret = match std::fs::read_to_string(&file) {
        Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => {
            tracing::error!("Entra: client secret file {file:?} is missing or empty");
            return None;
        }
    };
    let cfg = Config {
        tenant: env("ENTRA_TENANT_ID"),
        client: env("ENTRA_CLIENT_ID"),
        secret,
        redirect: env("ENTRA_REDIRECT_URL"),
        scopes: Some(env("ENTRA_SCOPES"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "openid profile email".into()),
        admin_role: Some(env("ENTRA_ADMIN_APP_ROLE"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Ruptime.Admin".into()),
        authority: "https://login.microsoftonline.com".into(),
    };
    if cfg.tenant.is_empty() || cfg.client.is_empty() || cfg.redirect.is_empty() {
        tracing::error!(
            "Entra: ENTRA_TENANT_ID, ENTRA_CLIENT_ID and ENTRA_REDIRECT_URL are required"
        );
        return None;
    }
    Some(cfg)
}

/// Start value of the `entraAutoProvision` setting.
pub(crate) fn auto_provision_default() -> bool {
    env("ENTRA_AUTO_PROVISION").eq_ignore_ascii_case("true")
}

/// One sign-in, kept in the browser's HttpOnly cookie (no server state to fill up): state and nonce
/// are compared with Microsoft's answer, the verifier proves the code was requested here (PKCE).
struct Flow {
    state: String,
    verifier: String,
    nonce: String,
    /// Unix seconds.
    created: i64,
}

impl Flow {
    fn new() -> Flow {
        Flow {
            state: random_token(),
            verifier: random_token(),
            nonce: random_token(),
            created: chrono::Utc::now().timestamp(),
        }
    }

    /// `state.verifier.nonce.created` (the tokens are base64url, without dots).
    fn encode(&self) -> String {
        format!(
            "{}.{}.{}.{}",
            self.state, self.verifier, self.nonce, self.created
        )
    }

    /// None when malformed or older than `FLOW_TTL`.
    fn decode(raw: &str) -> Option<Flow> {
        let mut p = raw.split('.');
        let (state, verifier, nonce) = (p.next()?, p.next()?, p.next()?);
        let created: i64 = p.next()?.parse().ok()?;
        let age = chrono::Utc::now().timestamp() - created;
        (p.next().is_none()
            && [state, verifier, nonce].iter().all(|t| t.len() >= 32)
            && (0..FLOW_TTL.as_secs() as i64).contains(&age))
        .then(|| Flow {
            state: state.into(),
            verifier: verifier.into(),
            nonce: nonce.into(),
            created,
        })
    }
}

async fn discovery(http: &reqwest::Client, cfg: &Config) -> anyhow::Result<Value> {
    let url = format!(
        "{}/{}/v2.0/.well-known/openid-configuration",
        cfg.authority, cfg.tenant
    );
    let resp = http.get(&url).send().await?.error_for_status()?;
    Ok(resp.json().await?)
}

fn endpoint<'a>(d: &'a Value, key: &str) -> anyhow::Result<&'a str> {
    d.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("{key} missing from the OpenID configuration"))
}

/// The authorization URL for a new flow.
fn auth_url(cfg: &Config, authorize: &str, flow: &Flow) -> anyhow::Result<String> {
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(flow.verifier.as_bytes()));
    let url = reqwest::Url::parse_with_params(
        authorize,
        [
            ("client_id", cfg.client.as_str()),
            ("response_type", "code"),
            ("redirect_uri", cfg.redirect.as_str()),
            ("response_mode", "query"),
            ("scope", cfg.scopes.as_str()),
            ("state", flow.state.as_str()),
            ("nonce", flow.nonce.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ],
    )?;
    Ok(url.into())
}

fn claims_of(id_token: &str) -> anyhow::Result<Map<String, Value>> {
    let payload = id_token
        .split('.')
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("malformed id_token"))?;
    let raw = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .or_else(|_| URL_SAFE.decode(payload))?;
    match serde_json::from_slice(&raw)? {
        Value::Object(m) => Ok(m),
        _ => anyhow::bail!("id_token claims are not an object"),
    }
}

/// OIDC ID token validation without the signature: nonce, iss, aud, tid, exp and nbf.
fn check_claims(
    claims: &Map<String, Value>,
    cfg: &Config,
    issuer: &str,
    nonce: &str,
    now: i64,
) -> anyhow::Result<()> {
    let s = |k: &str| claims.get(k).and_then(Value::as_str);
    anyhow::ensure!(s("nonce") == Some(nonce), "nonce mismatch");
    anyhow::ensure!(
        s("iss") == Some(issuer.replace("{tenantid}", &cfg.tenant).as_str()),
        "issuer mismatch"
    );
    let aud_ok = match claims.get("aud") {
        Some(Value::String(a)) => *a == cfg.client,
        Some(Value::Array(a)) => a.iter().any(|v| v.as_str() == Some(cfg.client.as_str())),
        _ => false,
    };
    anyhow::ensure!(aud_ok, "audience mismatch");
    // Single tenant: also verified on every login.
    anyhow::ensure!(s("tid") == Some(cfg.tenant.as_str()), "tenant mismatch");
    let exp = claims
        .get("exp")
        .and_then(Value::as_f64)
        .ok_or_else(|| anyhow::anyhow!("id token has no exp"))?;
    anyhow::ensure!(exp >= (now - CLOCK_SKEW) as f64, "id token expired");
    if let Some(nbf) = claims.get("nbf") {
        anyhow::ensure!(
            nbf.as_f64().is_some_and(|n| n <= (now + CLOCK_SKEW) as f64),
            "id token not yet valid"
        );
    }
    Ok(())
}

pub(crate) fn has_role(claims: &Map<String, Value>, role: &str) -> bool {
    claims
        .get("roles")
        .and_then(Value::as_array)
        .is_some_and(|r| r.iter().any(|v| v.as_str() == Some(role)))
}

/// Code for the ID token claims (validated). `Err` carries the reason shown to the user.
async fn exchange(
    http: &reqwest::Client,
    cfg: &Config,
    flow: &Flow,
    code: &str,
) -> anyhow::Result<Map<String, Value>> {
    let disc = discovery(http, cfg).await?;
    let resp = http
        .post(endpoint(&disc, "token_endpoint")?)
        .header(header::ACCEPT, "application/json")
        .form(&[
            ("client_id", cfg.client.as_str()),
            ("client_secret", cfg.secret.as_str()),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", cfg.redirect.as_str()),
            ("code_verifier", flow.verifier.as_str()),
            ("scope", cfg.scopes.as_str()),
        ])
        .send()
        .await?;
    let body: Value = resp.json().await?;
    if let Some(e) = body.get("error") {
        let text = body
            .get("error_description")
            .and_then(Value::as_str)
            .filter(|d| !d.is_empty())
            .or(e.as_str())
            .unwrap_or("token request refused");
        anyhow::bail!("{text}");
    }
    let id_token = body
        .get("id_token")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("token response has no id_token"))?;
    let claims = claims_of(id_token)?;
    check_claims(
        &claims,
        cfg,
        endpoint(&disc, "issuer")?,
        &flow.nonce,
        chrono::Utc::now().timestamp(),
    )?;
    Ok(claims)
}

/// How an Entra identity maps to an account.
#[derive(Debug, PartialEq)]
pub(crate) enum Account {
    Found(i64),
    /// No account: an `entra_error` code for the login page.
    Refused(&'static str),
}

/// The account bound to `tid`/`oid`; else the unbound account whose username is the UPN (bound now);
/// else, with `auto`, a new account without a local password.
pub(crate) async fn resolve_account(
    db: &sqlx::PgPool,
    tid: &str,
    oid: &str,
    upn: &str,
    auto: bool,
) -> sqlx::Result<Account> {
    if tid.is_empty() || oid.is_empty() {
        // Without both, every identity would share one binding.
        return Ok(Account::Refused("no_identity"));
    }
    let bound = |db| async move {
        sqlx::query_as::<_, (i64, bool)>(
            "SELECT id, active FROM users WHERE entra_tid = $1 AND entra_oid = $2",
        )
        .bind(tid)
        .bind(oid)
        .fetch_optional(db)
        .await
    };
    let found = |row: (i64, bool)| {
        if row.1 {
            Account::Found(row.0)
        } else {
            Account::Refused("disabled")
        }
    };
    if let Some(row) = bound(db).await? {
        return Ok(found(row));
    }
    if upn.is_empty() {
        return Ok(Account::Refused("no_name"));
    }
    // Bind on first sign-in, never onto an account protected by 2FA (the Microsoft name alone must
    // not bypass it); the WHERE also keeps a concurrent binding from being overwritten.
    let pre: Option<(i64, bool)> = sqlx::query_as(
        "UPDATE users SET entra_tid = $1, entra_oid = $2 \
         WHERE id = (SELECT id FROM users WHERE lower(trim(username)) = lower($3) ORDER BY id LIMIT 1) \
         AND entra_oid IS NULL AND NOT twofa_enabled RETURNING id, active",
    )
    .bind(tid)
    .bind(oid)
    .bind(upn)
    .fetch_optional(db)
    .await?;
    if let Some(row) = pre {
        return Ok(found(row));
    }
    // (bound to another identity, 2FA) of the account with this name
    let taken: Option<(bool, bool)> = sqlx::query_as(
        "SELECT entra_oid IS NOT NULL, twofa_enabled FROM users WHERE lower(trim(username)) = lower($1) \
         ORDER BY id LIMIT 1",
    )
    .bind(upn)
    .fetch_optional(db)
    .await?;
    match taken {
        Some((true, _)) => return Ok(Account::Refused("bound_other")),
        Some((false, _)) => return Ok(Account::Refused("twofa")),
        None if !auto => return Ok(Account::Refused("no_account")),
        None => {}
    }
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO users (username, password_hash, entra_tid, entra_oid) VALUES ($1, $2, $3, $4) \
         ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(upn)
    .bind(NO_PASSWORD)
    .bind(tid)
    .bind(oid)
    .fetch_optional(db)
    .await?;
    if let Some(id) = id {
        return Ok(Account::Found(id));
    }
    // A concurrent first sign-in of the same identity created it.
    Ok(bound(db)
        .await?
        .map_or(Account::Refused("no_account"), found))
}

fn flow_cookie(secure: bool, value: &str, max_age: u64) -> HeaderValue {
    let mut c = format!(
        "{FLOW_COOKIE}={value}; HttpOnly; SameSite=Lax; Path=/auth/entra; Max-Age={max_age}"
    );
    if secure {
        c.push_str("; Secure");
    }
    HeaderValue::from_str(&c).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// Back to the login page with an `entra_error` code (translated there; details go to the log).
fn to_login(error: &str) -> Response {
    let url = reqwest::Url::parse_with_params("http://x/login", [("entra_error", error)])
        .map(|u| format!("/login?{}", u.query().unwrap_or_default()))
        .unwrap_or_else(|_| "/login".into());
    redirect(&url)
}

fn redirect(to: &str) -> Response {
    (
        StatusCode::FOUND,
        [(
            header::LOCATION,
            HeaderValue::from_str(to).unwrap_or_else(|_| HeaderValue::from_static("/login")),
        )],
    )
        .into_response()
}

/// GET /auth/entra/login: starts the flow and sends the browser to Microsoft.
pub(crate) async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let Some(cfg) = config() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !rate_limit::login_pass(&ip) {
        return to_login("rate_limited");
    }
    let flow = Flow::new();
    let url = match discovery(&state.http, &cfg)
        .await
        .and_then(|d| auth_url(&cfg, endpoint(&d, "authorization_endpoint")?, &flow))
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("Entra: discovery failed: {e:#}");
            return to_login("unavailable");
        }
    };
    let secure = secure_request(&state, &headers).await.unwrap_or(true);
    let mut res = redirect(&url);
    res.headers_mut().insert(
        header::SET_COOKIE,
        flow_cookie(secure, &flow.encode(), FLOW_TTL.as_secs()),
    );
    res
}

/// GET /auth/entra/callback: checks Microsoft's answer and signs the account in.
pub(crate) async fn callback(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    jar: axum_extra::extract::CookieJar,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(cfg) = config() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let secure = secure_request(&state, &headers).await.unwrap_or(true);
    let flow = jar.get(FLOW_COOKIE).and_then(|c| Flow::decode(c.value()));
    // Its own bucket: a sign-in already took a token from the shared login limit on /auth/entra/login.
    let mut res = if !rate_limit::login_pass(&format!("entra-callback:{}", rate_limit::client(&ip)))
    {
        to_login("rate_limited")
    } else if let Some(flow) = flow {
        match finish(&state, &cfg, &ip, &headers, flow, &q).await {
            Ok(session_cookie) => {
                let mut r = redirect("/dashboard");
                r.headers_mut().insert(header::SET_COOKIE, session_cookie);
                r
            }
            Err((code, detail)) => {
                tracing::warn!("Entra sign-in from {ip} refused ({code}): {detail}");
                audit::record(
                    &state.db,
                    None,
                    "",
                    "login.failed",
                    "",
                    json!({"method": "entra", "reason": code, "detail": detail}),
                    Some(&ip),
                )
                .await;
                to_login(code)
            }
        }
    } else {
        // No sign-in of this browser to finish: nothing to audit.
        to_login("expired")
    };
    res.headers_mut()
        .append(header::SET_COOKIE, flow_cookie(secure, "", 0));
    res
}

async fn finish(
    state: &AppState,
    cfg: &Config,
    ip: &str,
    headers: &HeaderMap,
    flow: Flow,
    q: &HashMap<String, String>,
) -> Result<HeaderValue, (&'static str, String)> {
    if q.get("state").map(String::as_str) != Some(flow.state.as_str()) {
        return Err(("expired", "state mismatch".into()));
    }
    if let Some(e) = q.get("error") {
        let text = q
            .get("error_description")
            .filter(|d| !d.is_empty())
            .unwrap_or(e);
        return Err((
            "denied",
            text.lines().next().unwrap_or_default().to_string(),
        ));
    }
    let code = q
        .get("code")
        .filter(|c| !c.is_empty())
        .ok_or(("failed", "no authorization code".to_string()))?;
    let claims = exchange(&state.http, cfg, &flow, code)
        .await
        .map_err(|e| ("failed", format!("{e:#}")))?;
    let s = |k: &str| claims.get(k).and_then(Value::as_str).unwrap_or_default();
    if !has_role(&claims, &cfg.admin_role) {
        return Err((
            "no_role",
            format!(
                "{} lacks the App Role {}",
                s("preferred_username"),
                cfg.admin_role
            ),
        ));
    }
    // Not `email`: it is not verified by Microsoft and must not pick an account.
    let upn = [s("preferred_username"), s("upn")]
        .into_iter()
        .find(|v| !v.is_empty())
        .unwrap_or_default()
        .trim();
    let db_err = |e: sqlx::Error| ("failed", format!("database: {e}"));
    // Fails closed: an unreadable setting must not fall back to an env default that provisions.
    let auto = ruptime_state::get_setting(&state.db, "entraAutoProvision")
        .await
        .map_err(|e| ("failed", format!("database: {e:#}")))?
        .and_then(|v| v.as_bool())
        .unwrap_or_else(auto_provision_default);
    let id = match resolve_account(&state.db, s("tid"), s("oid"), upn, auto)
        .await
        .map_err(db_err)?
    {
        Account::Found(id) => id,
        Account::Refused(code) => return Err((code, upn.to_string())),
    };
    audit::record(
        &state.db,
        Some(id),
        upn,
        "login",
        "",
        json!({"method": "entra"}),
        Some(ip),
    )
    .await;
    create_session(state, id, false, headers, ip)
        .await
        .map_err(|e| ("failed", e.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(claims: &Value) -> String {
        let h = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        format!("{h}.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    fn cfg(authority: &str) -> Config {
        Config {
            tenant: "tid-1".into(),
            client: "client-1".into(),
            secret: "s3cret".into(),
            redirect: "https://h/auth/entra/callback".into(),
            scopes: "openid profile email".into(),
            admin_role: "Ruptime.Admin".into(),
            authority: authority.into(),
        }
    }

    #[test]
    fn auth_url_has_pkce_state_and_nonce() {
        let nonce = random_token();
        let flow = Flow {
            state: "st".into(),
            verifier: "ver".into(),
            nonce: nonce.clone(),
            created: chrono::Utc::now().timestamp(),
        };
        let u = auth_url(&cfg("x"), "https://login/t/oauth2/v2.0/authorize", &flow).unwrap();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(b"ver"));
        assert_eq!(
            u,
            format!(
                "https://login/t/oauth2/v2.0/authorize?client_id=client-1&response_type=code&redirect_uri=https%3A%2F%2Fh%2Fauth%2Fentra%2Fcallback&response_mode=query&scope=openid+profile+email&state=st&nonce={nonce}&code_challenge={challenge}&code_challenge_method=S256"
            )
        );
    }

    #[test]
    fn claims_are_checked() {
        let c = cfg("x");
        let iss = "https://login.microsoftonline.com/{tenantid}/v2.0";
        let now = 1_000_000;
        let n = random_token();
        let good = json!({"iss": "https://login.microsoftonline.com/tid-1/v2.0", "aud": "client-1", "tid": "tid-1",
            "exp": now + 600, "nbf": now - 10, "nonce": n, "roles": ["Ruptime.Admin"]});
        let m = |v: &Value| v.as_object().unwrap().clone();
        assert!(check_claims(&m(&good), &c, iss, &n, now).is_ok());
        assert!(has_role(&m(&good), "Ruptime.Admin"));
        assert!(!has_role(
            &m(&json!({"roles": "Ruptime.Admin"})),
            "Ruptime.Admin"
        ));
        for (field, value) in [
            ("nonce", json!("other")),
            ("iss", json!("https://evil/v2.0")),
            ("aud", json!("other-client")),
            ("tid", json!("tid-2")),
            ("exp", json!(now - 3600)),
            ("nbf", json!(now + 3600)),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            assert!(check_claims(&m(&bad), &c, iss, &n, now).is_err(), "{field}");
        }
        assert_eq!(claims_of(&token(&good)).unwrap(), m(&good));
        assert!(claims_of("nodots").is_err());
    }

    /// The token leg against a local stand-in for login.microsoftonline.com.
    #[tokio::test]
    async fn exchange_against_local_authority() {
        use axum::routing::{get, post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let answer = std::sync::Arc::new(Mutex::new(Value::Null));
        let seen = std::sync::Arc::new(Mutex::new(String::new()));
        let (a2, s2, b2) = (answer.clone(), seen.clone(), base.clone());
        let app = axum::Router::new()
            .route(
                "/tid-1/v2.0/.well-known/openid-configuration",
                get(move || {
                    let b = b2.clone();
                    async move {
                        axum::Json(json!({"issuer": "https://login.microsoftonline.com/{tenantid}/v2.0",
                            "authorization_endpoint": format!("{b}/authorize"), "token_endpoint": format!("{b}/token")}))
                    }
                }),
            )
            .route(
                "/token",
                post(move |body: String| {
                    let (a, s) = (a2.clone(), s2.clone());
                    async move {
                        *s.lock().unwrap() = body;
                        axum::Json(a.lock().unwrap().clone())
                    }
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let c = cfg(&base);
        let http = reqwest::Client::new();
        let flow = Flow {
            state: "st".into(),
            verifier: "ver".into(),
            nonce: random_token(),
            created: chrono::Utc::now().timestamp(),
        };
        let now = chrono::Utc::now().timestamp();
        let claims = json!({"iss": "https://login.microsoftonline.com/tid-1/v2.0", "aud": "client-1", "tid": "tid-1",
            "oid": "o1", "exp": now + 600, "nonce": flow.nonce});
        *answer.lock().unwrap() = json!({"id_token": token(&claims), "access_token": "a"});
        let got = exchange(&http, &c, &flow, "abc").await.unwrap();
        assert_eq!(got.get("oid"), Some(&json!("o1")));
        let body = seen.lock().unwrap().clone();
        assert!(
            body.contains("client_secret=s3cret")
                && body.contains("code=abc")
                && body.contains("code_verifier=ver"),
            "{body}"
        );

        *answer.lock().unwrap() =
            json!({"error": "invalid_grant", "error_description": "AADSTS70000: bad code"});
        let e = exchange(&http, &c, &flow, "abc").await.unwrap_err();
        assert_eq!(e.to_string(), "AADSTS70000: bad code");
        let mut wrong = claims.clone();
        wrong["nonce"] = json!("x");
        *answer.lock().unwrap() = json!({"id_token": token(&wrong)});
        assert!(exchange(&http, &c, &flow, "abc").await.is_err(), "nonce");
        *answer.lock().unwrap() = json!({"access_token": "a"});
        assert!(
            exchange(&http, &c, &flow, "abc").await.is_err(),
            "no id_token"
        );
    }

    #[test]
    fn flow_cookie_round_trip_and_expiry() {
        let f = Flow::new();
        let back = Flow::decode(&f.encode()).expect("fresh");
        assert_eq!(
            (back.state, back.verifier, back.nonce),
            (f.state.clone(), f.verifier.clone(), f.nonce.clone())
        );
        let old = Flow {
            created: f.created - FLOW_TTL.as_secs() as i64,
            ..Flow::new()
        };
        assert!(Flow::decode(&old.encode()).is_none(), "expired");
        assert!(Flow::decode("a.b.c.1").is_none(), "short tokens");
        assert!(
            Flow::decode(&format!("{}.x", f.encode())).is_none(),
            "extra part"
        );
    }
}
