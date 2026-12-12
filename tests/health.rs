mod support;

use axum::http::StatusCode;
use jiff::SignedDuration;
use support::*;

#[tokio::test]
async fn unhealthy_before_any_collection_round() {
    let h = harness();
    let (status, _) = get(&h.app, "/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn healthy_right_after_a_collection_round() {
    let h = harness();
    h.app.collect_once().await;
    let (status, _) = get(&h.app, "/health").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn still_healthy_when_a_source_fails_because_the_collector_itself_runs() {
    let h = harness();
    h.machine
        .set(Err(homelab_dashboard::sources::SourceError("boom".into())));
    h.app.collect_once().await;
    let (status, _) = get(&h.app, "/health").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn healthy_up_to_30_seconds_after_the_last_round_and_unhealthy_after() {
    let h = harness();
    h.app.collect_once().await;

    h.clock.advance(SignedDuration::from_secs(30));
    assert_eq!(get(&h.app, "/health").await.0, StatusCode::OK);

    h.clock.advance(SignedDuration::from_secs(1));
    assert_eq!(
        get(&h.app, "/health").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}
