//! Reverse proxy for `/plugins/:name/*` -> the pwnghost-plugind sidecar's
//! loopback-only HTTP listener (see docs/superpowers/specs/
//! 004-plugin-sidecar). A sidecar plugin's own page/webhook renders inside
//! this project's one web UI on its one externally-visible port, same as
//! the existing Lua `on_webhook` route already does for built-in plugins.

use axum::{
    body::Body,
    extract::Path,
    http::{Request, StatusCode},
    response::{IntoResponse, Response},
};

const SIDECAR_BASE: &str = "http://127.0.0.1:8765";
const PROXY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub async fn proxy_to_sidecar(
    Path((name, subpath)): Path<(String, String)>,
    req: Request<Body>,
) -> Response {
    let url = format!("{}/plugins/{}/{}", SIDECAR_BASE, name, subpath);
    let method = req.method().clone();
    let body_bytes = match axum::body::to_bytes(req.into_body(), 1_048_576).await {
        Ok(b) => b,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, format!("could not read request body: {e}"))
                .into_response();
        }
    };

    let client = reqwest::Client::new();
    let result = client
        .request(method, &url)
        .body(body_bytes.to_vec())
        .timeout(PROXY_TIMEOUT)
        .send()
        .await;

    match result {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            (status, text).into_response()
        }
        Err(e) if e.is_timeout() => (
            StatusCode::GATEWAY_TIMEOUT,
            format!("plugind did not respond within {:?}", PROXY_TIMEOUT),
        )
            .into_response(),
        Err(e) => {
            (StatusCode::BAD_GATEWAY, format!("plugind unreachable: {e}")).into_response()
        }
    }
}
