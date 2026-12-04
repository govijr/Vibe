use std::{
    convert::Infallible,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{Arc, Mutex},
    time::Duration,
};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{net::TcpListener, sync::Semaphore};

use super::{Result, State};

struct Tailnet(Child);
impl Drop for Tailnet {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn serve(
    port: u16,
    dir: PathBuf,
    state: Arc<Mutex<State>>,
    tailnet: Option<PathBuf>,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async move {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(|e| e.to_string())?;
        let _tailnet = tailnet
            .map(|helper| {
                let child = Command::new(helper)
                    .arg("-port")
                    .arg(port.to_string())
                    .arg("-state")
                    .arg(dir.join("tailnet"))
                    .arg("-parent")
                    .arg(std::process::id().to_string())
                    .spawn()?;
                Ok::<_, std::io::Error>(Tailnet(child))
            })
            .transpose()
            .map_err(|e| format!("Could not start embedded Tailscale: {e}"))?;
        let connections = Arc::new(Semaphore::new(32));
        let dir = Arc::new(dir);
        super::LISTENING.store(true, std::sync::atomic::Ordering::Release);
        eprintln!("Vibe Host is listening on 127.0.0.1:{port}");
        loop {
            let (stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let Ok(permit) = connections.clone().try_acquire_owned() else {
                continue;
            };
            let state = state.clone();
            let dir = dir.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let service =
                    service_fn(move |request| handle(request, dir.clone(), state.clone()));
                let _ = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .keep_alive(false)
                    .header_read_timeout(Duration::from_secs(5))
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    })
}

async fn handle(
    request: Request<Incoming>,
    dir: Arc<PathBuf>,
    state: Arc<Mutex<State>>,
) -> std::result::Result<Response<Full<Bytes>>, Infallible> {
    let Some(device) = authenticate(&request, &dir) else {
        return Ok(error(
            StatusCode::UNAUTHORIZED,
            "Pair this device with Vibe Host.",
        ));
    };
    if request.method() == Method::GET && request.uri().path() == "/v1/file" {
        let args: std::collections::HashMap<_, _> =
            url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        let result = tokio::task::spawn_blocking(move || {
            let project = state
                .lock()
                .unwrap()
                .project(args.get("project").map(String::as_str).unwrap_or_default())?;
            project.read(args.get("path").map(String::as_str).unwrap_or_default())
        })
        .await;
        return Ok(match result {
            Ok(Ok(bytes)) => response(StatusCode::OK, "application/octet-stream", bytes),
            Ok(Err(message)) => error(StatusCode::BAD_REQUEST, &message),
            Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "File request failed."),
        });
    }
    if request.method() != Method::POST || request.uri().path() != "/v1/call" {
        return Ok(error(StatusCode::NOT_FOUND, "Unknown endpoint."));
    }
    let Ok(Ok(body)) = tokio::time::timeout(
        Duration::from_secs(5),
        Limited::new(request.into_body(), 65536).collect(),
    )
    .await
    else {
        return Ok(error(
            StatusCode::BAD_REQUEST,
            "Request body is too large or incomplete.",
        ));
    };
    let Ok(params) = serde_json::from_slice::<Value>(&body.to_bytes()) else {
        return Ok(error(StatusCode::BAD_REQUEST, "Invalid JSON."));
    };
    let result = tokio::task::spawn_blocking(move || super::call(&state, &device, &params)).await;
    Ok(match result {
        Ok(Ok(value)) => response(
            StatusCode::OK,
            "application/json",
            json!({"result": value}).to_string(),
        ),
        Ok(Err(message)) => error(StatusCode::BAD_REQUEST, &message),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Host request failed."),
    })
}

fn authenticate(request: &Request<Incoming>, dir: &Path) -> Option<String> {
    let (device, token) = request
        .headers()
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?
        .split_once('.')?;
    if device.is_empty()
        || device.len() > 48
        || !device
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || token.len() != 64
    {
        return None;
    }
    let expected = fs::read(dir.join(format!("device-{device}"))).ok()?;
    // Compare the fixed length digests without exiting at the first difference.
    let mismatch = Sha256::digest(expected)
        .iter()
        .zip(Sha256::digest(token))
        .fold(0, |acc, (a, b)| acc | (a ^ b));
    (mismatch == 0).then(|| device.to_owned())
}

fn error(status: StatusCode, message: &str) -> Response<Full<Bytes>> {
    response(
        status,
        "application/json",
        json!({"error": message}).to_string(),
    )
}

fn response(
    status: StatusCode,
    content_type: &str,
    body: impl Into<Bytes>,
) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(Full::new(body.into()))
        .unwrap()
}
