//! The dashboard's login: one username and password, asked for with HTTP Basic auth, on top of the tailnet
//! (ADR-0005). The health endpoint stays open, as Kubernetes' probes carry no credentials.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};

/// The path left open without credentials.
const OPEN_PATH: &str = "/health";

/// What the browser is told to ask for.
const CHALLENGE: &str = "Basic realm=\"homelab\", charset=\"UTF-8\"";

/// The one username and password that open the dashboard. Holds only the `Authorization` value a browser sends for
/// them, and has no `Debug`, so the password is never printed.
pub struct Login {
    expected: Vec<u8>,
}

impl Login {
    /// A login for `username` and `password`. Neither may be empty, and the username may not contain `:`, where
    /// Basic auth splits the two.
    pub fn new(username: &str, password: &str) -> Result<Self, String> {
        if username.is_empty() || password.is_empty() {
            return Err("the username and password must both be set".into());
        }
        if username.contains(':') {
            return Err("the username must not contain ':'".into());
        }
        let credentials = format!("{username}:{password}");
        Ok(Self {
            expected: format!("Basic {}", base64(credentials.as_bytes())).into_bytes(),
        })
    }

    /// Whether `authorization` is this login's.
    fn allows(&self, authorization: Option<&HeaderValue>) -> bool {
        authorization.is_some_and(|value| constant_time_eq(value.as_bytes(), &self.expected))
    }
}

/// `router` with every path but [`OPEN_PATH`] behind `login`.
pub(crate) fn guard(router: Router, login: Arc<Login>) -> Router {
    router.layer(middleware::from_fn_with_state(login, check))
}

async fn check(State(login): State<Arc<Login>>, request: Request, next: Next) -> Response {
    if request.uri().path() == OPEN_PATH
        || login.allows(request.headers().get(header::AUTHORIZATION))
    {
        return next.run(request).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, CHALLENGE)],
        "username and password required",
    )
        .into_response()
}

/// Equal bytes, compared in a time that doesn't depend on where they first differ, so response times give away
/// nothing about the password. (The length may show; Basic auth's value is no secret in length.)
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// Standard Base64 with padding, as Basic auth encodes credentials.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
