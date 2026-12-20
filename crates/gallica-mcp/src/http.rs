//! The MCP server over HTTP (the Streamable HTTP transport), for clients on
//! other machines. When a bearer token is set, every request must carry it;
//! without one the server is open to whoever reaches it.
//!
//! The traffic is not encrypted here: a reverse proxy is to add TLS.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use gallica_core::LogLevel;
use gallica_core::log;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::Server;

/// Environment variable holding the bearer token.
pub const TOKEN_ENV: &str = "GALLICA_MCP_TOKEN";

/// Path of the MCP endpoint.
pub const PATH: &str = "/mcp";
/// A token shorter than this is too easy to guess.
pub const MIN_TOKEN_LENGTH: usize = 16;

/// The bearer token to ask of the clients: the content of `file`, else the
/// value of [`TOKEN_ENV`], else none. One that is given must be a good one.
pub fn token(file: Option<&Path>) -> Result<Option<String>, String> {
    let token = match file {
        Some(path) => {
            Some(std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?)
        }
        None => std::env::var(TOKEN_ENV)
            .ok()
            .filter(|token| !token.trim().is_empty()),
    };
    token.as_deref().map(check_token).transpose()
}

/// A server that listens, until it is stopped or dropped.
#[derive(Debug)]
pub struct Running {
    addr: SocketAddr,
    authenticated: bool,
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Running {
    /// The address clients connect to.
    pub fn url(&self) -> String {
        format!("http://{}{PATH}", self.addr)
    }

    /// The address listened on.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Whether clients must send the bearer token.
    pub fn authenticated(&self) -> bool {
        self.authenticated
    }

    /// `true` once the server no longer answers, whatever the reason.
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// Stops the server.
    pub fn stop(&self) {
        self.shutdown.cancel();
    }

    /// Waits for the server to stop.
    pub async fn stopped(&mut self) {
        let _ = (&mut self.task).await;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

/// Starts serving on `addr` and returns once the server listens. The log
/// says where, and what protects it.
pub async fn start(
    server: Server,
    addr: SocketAddr,
    token: Option<String>,
    allowed_hosts: Vec<String>,
) -> Result<Running, String> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    log::emit(
        LogLevel::Info,
        &format!("MCP server listening on http://{addr}{PATH}"),
    );
    match (&token, addr.ip().is_loopback()) {
        (None, true) => log::emit(
            LogLevel::Warn,
            &format!(
                "No bearer token ({TOKEN_ENV} is not set): any program on this machine can \
                 use the server"
            ),
        ),
        (None, false) => log::emit(
            LogLevel::Warn,
            &format!(
                "No bearer token ({TOKEN_ENV} is not set): anyone who can reach {addr} can \
                 use the server and download to this machine"
            ),
        ),
        (Some(_), false) => log::emit(
            LogLevel::Warn,
            "The token and the traffic are not encrypted: reach this address through a TLS \
             reverse proxy only",
        ),
        (Some(_), true) => {}
    }
    let shutdown = CancellationToken::new();
    let authenticated = token.is_some();
    let serving = serve(server, listener, token, allowed_hosts, shutdown.clone());
    let task = tokio::spawn(async move {
        match serving.await {
            Ok(()) => log::emit(LogLevel::Info, "MCP server stopped"),
            Err(e) => log::emit(LogLevel::Error, &format!("MCP server stopped: {e}")),
        }
    });
    Ok(Running {
        addr,
        authenticated,
        shutdown,
        task,
    })
}

/// The token without the surrounding blanks (a file ends with a newline), if
/// it can be sent in a header and is long enough.
pub fn check_token(token: &str) -> Result<String, String> {
    let token = token.trim();
    if token.len() < MIN_TOKEN_LENGTH {
        return Err(format!(
            "the bearer token must be at least {MIN_TOKEN_LENGTH} characters long"
        ));
    }
    if !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("the bearer token can only hold visible ASCII characters".into());
    }
    Ok(token.to_string())
}

/// Serves the clients of `listener` until `shutdown` is cancelled. With a
/// `token`, only the requests that carry it are answered. Clients on another
/// machine name the server by one of `allowed_hosts`; local names are always
/// accepted.
pub async fn serve(
    server: Server,
    listener: TcpListener,
    token: Option<String>,
    allowed_hosts: Vec<String>,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let server = server.remote();
    let mut config =
        StreamableHttpServerConfig::default().with_cancellation_token(shutdown.child_token());
    config.allowed_hosts.extend(allowed_hosts);
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let mut app = Router::new().nest_service(PATH, service);
    if let Some(token) = token {
        let token: Arc<str> = token.into();
        app = app.layer(middleware::from_fn(move |request: Request, next: Next| {
            let token = token.clone();
            async move { authorize(&token, request, next).await }
        }));
    }
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { shutdown.cancelled().await })
        .await
        .map_err(|e| e.to_string())
}

/// Lets through the requests that carry the token.
async fn authorize(token: &str, request: Request, next: Next) -> Response {
    if bearer(request.headers()).is_some_and(|given| same(given.as_bytes(), token.as_bytes())) {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(WWW_AUTHENTICATE, "Bearer")],
            "a bearer token is required\n",
        )
            .into_response()
    }
}

/// The token of `Authorization: Bearer <token>`.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// Compares in a time that depends on the lengths only, so that answers do
/// not tell how much of a guess is right.
fn same(given: &[u8], expected: &[u8]) -> bool {
    let mut diff = given.len() ^ expected.len();
    for (i, byte) in expected.iter().enumerate() {
        diff |= usize::from(byte ^ given.get(i).copied().unwrap_or(0));
    }
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_tokens() {
        assert_eq!(
            check_token("  0123456789abcdef\n").unwrap(),
            "0123456789abcdef"
        );
        assert!(check_token("short").is_err());
        assert!(check_token("0123456789 abcdef").is_err());
        assert!(check_token("0123456789abcdé").is_err());
    }

    #[test]
    fn reads_the_bearer_token() {
        let headers = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, value.parse().unwrap());
            headers
        };
        assert_eq!(bearer(&headers("Bearer abc")), Some("abc"));
        assert_eq!(bearer(&headers("bearer abc")), Some("abc"));
        assert_eq!(bearer(&headers("Basic abc")), None);
        assert_eq!(bearer(&headers("abc")), None);
        assert_eq!(bearer(&HeaderMap::new()), None);
    }

    #[test]
    fn compares_tokens() {
        assert!(same(b"secret", b"secret"));
        assert!(!same(b"secreT", b"secret"));
        assert!(!same(b"secre", b"secret"));
        assert!(!same(b"secrets", b"secret"));
        assert!(!same(b"", b"secret"));
    }
}
