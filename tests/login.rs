//! The login: with a username and password set, every page and the JSON API ask for them (HTTP Basic auth), but the
//! health endpoint stays open for Kubernetes' probes. Without them, the dashboard is open as before.

mod support;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use homelab_dashboard::{Dashboard, Login};
use tower::ServiceExt;

/// `owner:secret` and `owner:wrong`, Base64-encoded as a browser sends them.
const RIGHT: &str = "Basic b3duZXI6c2VjcmV0";
const WRONG: &str = "Basic b3duZXI6d3Jvbmc=";

/// A dashboard that asks for `owner` and `secret`, after one collector round.
async fn with_login() -> Dashboard {
    let h = support::harness();
    h.app.collect_once().await;
    h.app.with_login(Login::new("owner", "secret").unwrap())
}

/// GET `path` with `authorization`, if any: the status and the `WWW-Authenticate` header.
async fn get(
    app: &Dashboard,
    path: &str,
    authorization: Option<&str>,
) -> (StatusCode, Option<String>) {
    let mut request = Request::get(path);
    if let Some(value) = authorization {
        request = request.header(header::AUTHORIZATION, value);
    }
    let response = app
        .router()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let challenge = response
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .map(|v| v.to_str().unwrap().to_string());
    (response.status(), challenge)
}

#[tokio::test]
async fn pages_and_the_api_ask_for_the_username_and_password() {
    let app = with_login().await;

    for path in [
        "/",
        "/apps/agents",
        "/api/series/machine/cpu_percent",
        "/static/uplot.js",
    ] {
        let (status, challenge) = get(&app, path, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            challenge.as_deref(),
            Some("Basic realm=\"homelab\", charset=\"UTF-8\""),
            "{path}"
        );
    }
}

#[tokio::test]
async fn the_right_username_and_password_open_the_overview() {
    let app = with_login().await;

    assert_eq!(get(&app, "/", Some(RIGHT)).await.0, StatusCode::OK);
    assert_eq!(
        get(&app, "/api/series/machine/cpu_percent", Some(RIGHT))
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_wrong_password_or_another_scheme_is_refused() {
    let app = with_login().await;

    for authorization in [WRONG, "Bearer b3duZXI6c2VjcmV0", "Basic", "Basic !!!"] {
        assert_eq!(
            get(&app, "/", Some(authorization)).await.0,
            StatusCode::UNAUTHORIZED,
            "{authorization}"
        );
    }
}

#[tokio::test]
async fn the_health_endpoint_stays_open_for_kubernetes_probes() {
    let app = with_login().await;

    assert_eq!(get(&app, "/health", None).await.0, StatusCode::OK);
}

#[test]
fn an_empty_username_or_password_is_not_a_login() {
    assert!(Login::new("", "secret").is_err());
    assert!(Login::new("owner", "").is_err());
    // Basic auth splits at the first colon, so a username can't contain one.
    assert!(Login::new("own:er", "secret").is_err());
}

#[tokio::test]
async fn without_a_login_the_dashboard_is_open() {
    let h = support::harness();
    h.app.collect_once().await;

    assert_eq!(get(&h.app, "/", None).await.0, StatusCode::OK);
}
