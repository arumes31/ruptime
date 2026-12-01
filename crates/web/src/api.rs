//! Typed REST helpers. OWNER: web-core agent (may extend; keep these signatures).
use gloo_net::http::{Request, Response};
use kuma_core::ApiError;
use serde::Serialize;
use serde::de::DeserializeOwned;

async fn finish<T: DeserializeOwned>(r: Result<Response, gloo_net::Error>) -> Result<T, String> {
    let r = r.map_err(|e| e.to_string())?;
    if !r.ok() {
        let status = r.status();
        return Err(r.json::<ApiError>().await.map(|e| e.error).unwrap_or_else(|_| format!("HTTP {status}")));
    }
    if r.status() == 204 {
        return serde_json::from_str("null").map_err(|e| e.to_string());
    }
    r.json::<T>().await.map_err(|e| e.to_string())
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    finish(Request::get(path).send().await).await
}

pub async fn post<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    finish(Request::post(path).json(body).map_err(|e| e.to_string())?.send().await).await
}

pub async fn put<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, String> {
    finish(Request::put(path).json(body).map_err(|e| e.to_string())?.send().await).await
}

pub async fn delete(path: &str) -> Result<(), String> {
    finish::<()>(Request::delete(path).send().await).await
}
