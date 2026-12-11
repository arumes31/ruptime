//! Typed REST helpers. OWNER: web-core agent (may extend; keep these signatures).
use gloo_net::http::{Request, Response};
use ruptime_core::ApiError;
use serde::Serialize;
use serde::de::DeserializeOwned;

async fn finish<T: DeserializeOwned>(r: Result<Response, gloo_net::Error>) -> Result<T, String> {
    let r = r.map_err(|e| e.to_string())?;
    if !r.ok() {
        let status = r.status();
        if status == 401 {
            on_unauthorized();
        }
        return Err(r
            .json::<ApiError>()
            .await
            // Server messages are English; translated when the language file knows them.
            .map(|e| crate::i18n::t(&e.error))
            .unwrap_or_else(|_| format!("HTTP {status}")));
    }
    if r.status() == 204 {
        return serde_json::from_str("null").map_err(|e| e.to_string());
    }
    r.json::<T>().await.map_err(|e| e.to_string())
}

/// Session expired or revoked: send pages behind login back to /login (public pages and the auth forms stay).
fn on_unauthorized() {
    let path = web_sys::window()
        .and_then(|w| w.location().pathname().ok())
        .unwrap_or_default();
    if !["/login", "/setup", "/status/"]
        .iter()
        .any(|p| path.starts_with(p))
    {
        crate::state::go_login();
    }
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    finish(Request::get(path).send().await).await
}

pub async fn post<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    finish(
        Request::post(path)
            .json(body)
            .map_err(|e| e.to_string())?
            .send()
            .await,
    )
    .await
}

pub async fn put<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    finish(
        Request::put(path)
            .json(body)
            .map_err(|e| e.to_string())?
            .send()
            .await,
    )
    .await
}

pub async fn delete(path: &str) -> Result<(), String> {
    finish::<()>(Request::delete(path).send().await).await
}
