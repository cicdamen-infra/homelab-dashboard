//! History: series kept by the store, served by the JSON API, averaged and cleaned up as time passes.

mod support;

use axum::http::StatusCode;
use jiff::SignedDuration;
use serde_json::json;
use support::*;

const TEN_SECONDS: SignedDuration = SignedDuration::from_secs(10);

/// Unix milliseconds of a time on the test day, 2026-12-12 (UTC).
fn ms(time: &str) -> i64 {
    format!("2026-12-12T{time}Z")
        .parse::<jiff::Timestamp>()
        .unwrap()
        .as_millisecond()
}

#[tokio::test]
async fn readings_from_the_last_24_hours_come_back_as_taken() {
    let h = harness();
    for cpu in [10.0, 20.0, 30.0] {
        collect_cpu(&h, cpu, TEN_SECONDS).await;
    }

    let (status, series) = get_json(
        &h.app,
        "/api/series/machine/cpu_percent?from=2026-12-12T18:00:00Z&to=2026-12-12T18:01:00Z",
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        series["t"],
        json!([ms("18:00:00"), ms("18:00:10"), ms("18:00:20")])
    );
    assert_eq!(series["v"], json!([10.0, 20.0, 30.0]));
}

/// Collect a round every 10 s for two minutes, 18:00:00–18:01:50: CPU 10, 20, … 60 in the first minute and 70, 80,
/// … 120 in the second (unrealistic for a %, but easy to average by hand: 35 and 95).
async fn collect_two_minutes(h: &Harness) {
    for round in 1..=12 {
        collect_cpu(h, f64::from(round) * 10.0, TEN_SECONDS).await;
    }
}

const FIRST_TWO_MINUTES: &str =
    "/api/series/machine/cpu_percent?from=2026-12-12T18:00:00Z&to=2026-12-12T18:01:59Z";

#[tokio::test]
async fn readings_older_than_24_hours_come_back_averaged_into_1_minute_points() {
    let h = harness();
    collect_two_minutes(&h).await;

    h.clock.advance(SignedDuration::from_hours(25));
    h.app.collect_once().await;
    let (status, series) = get_json(&h.app, FIRST_TWO_MINUTES).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(series["t"], json!([ms("18:00:00"), ms("18:01:00")]));
    assert_eq!(series["v"], json!([35.0, 95.0]));
}

#[tokio::test]
async fn readings_just_under_24_hours_old_are_still_raw() {
    let h = harness();
    collect_two_minutes(&h).await;

    // The clock is at 18:02:00 after collecting; 18:00:00 becomes 24 hours old one second from now.
    h.clock
        .advance(SignedDuration::from_hours(24) - SignedDuration::from_mins(2));
    h.clock.advance(-SignedDuration::from_secs(1));
    h.app.collect_once().await;
    let (_, series) = get_json(&h.app, FIRST_TWO_MINUTES).await;

    assert_eq!(series["v"].as_array().unwrap().len(), 12, "{series}");
}

#[tokio::test]
async fn one_minute_points_are_kept_for_7_days() {
    let h = harness();
    collect_two_minutes(&h).await;

    // The clock is at 18:02:00 after collecting; move it to 18:00:00 seven days later.
    h.clock
        .advance(SignedDuration::from_hours(7 * 24) - SignedDuration::from_mins(2));
    h.app.collect_once().await;
    let (_, series) = get_json(&h.app, FIRST_TWO_MINUTES).await;

    assert_eq!(series["v"], json!([35.0, 95.0]));
}

#[tokio::test]
async fn readings_older_than_7_days_are_gone() {
    let h = harness();
    collect_two_minutes(&h).await;

    // The clock is at 18:02:00 after collecting; move it to 18:00:30 seven days later.
    h.clock.advance(
        SignedDuration::from_hours(7 * 24) - SignedDuration::from_mins(2)
            + SignedDuration::from_secs(30),
    );
    h.app.collect_once().await;
    let (status, series) = get_json(&h.app, FIRST_TWO_MINUTES).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        series["t"],
        json!([ms("18:01:00")]),
        "18:00 is now over 7 days old"
    );

    h.clock.advance(SignedDuration::from_mins(1));
    h.app.collect_once().await;
    let (_, series) = get_json(&h.app, FIRST_TWO_MINUTES).await;
    assert_eq!(series["t"], json!([]));
    assert_eq!(series["v"], json!([]));
}

#[tokio::test]
async fn a_range_spanning_24_hours_ago_has_1_minute_points_before_and_raw_readings_after() {
    let h = harness();
    collect_two_minutes(&h).await;
    h.clock
        .advance(SignedDuration::from_hours(24) - SignedDuration::from_mins(2));
    // Now 18:00 the next day: the first minute is 24 hours old; the second is not yet.
    h.clock.advance(SignedDuration::from_mins(1));
    h.app.collect_once().await;

    let (_, series) = get_json(&h.app, FIRST_TWO_MINUTES).await;

    let mut expected_t = vec![json!(ms("18:00:00"))];
    let mut expected_v = vec![json!(35.0)];
    for round in 0..6 {
        expected_t.push(json!(ms("18:01:00") + round * 10_000));
        expected_v.push(json!(70.0 + round as f64 * 10.0));
    }
    assert_eq!(series["t"], json!(expected_t));
    assert_eq!(series["v"], json!(expected_v));
}

#[tokio::test]
async fn a_series_says_what_it_is_and_how_to_read_it() {
    let h = harness();
    collect_cpu(&h, 12.5, TEN_SECONDS).await;

    let (_, cpu) = get_json(&h.app, "/api/series/machine/cpu_percent").await;
    let (_, memory) = get_json(&h.app, "/api/series/machine/memory_used_bytes").await;

    assert_eq!(cpu["label"], "CPU");
    assert_eq!(cpu["unit"], "percent");
    assert_eq!(memory["label"], "Memory used");
    assert_eq!(memory["unit"], "bytes");
    assert_eq!(memory["v"], json!([4.0 * GIB as f64]));
}

#[tokio::test]
async fn without_a_range_a_series_covers_the_last_24_hours() {
    let h = harness();
    // At 18:00, 18:30 and 18:15 the next day.
    collect_cpu(&h, 10.0, SignedDuration::from_mins(30)).await;
    collect_cpu(&h, 20.0, SignedDuration::from_mins(23 * 60 + 45)).await;
    collect_cpu(&h, 30.0, SignedDuration::ZERO).await;

    let (_, series) = get_json(&h.app, "/api/series/machine/cpu_percent").await;

    assert_eq!(series["v"], json!([20.0, 30.0]), "{series}");
}

#[tokio::test]
async fn step_averages_points_into_buckets_of_that_many_seconds() {
    let h = harness();
    collect_two_minutes(&h).await;

    let (_, series) = get_json(&h.app, &format!("{FIRST_TWO_MINUTES}&step=60")).await;

    assert_eq!(series["t"], json!([ms("18:00:00"), ms("18:01:00")]));
    assert_eq!(series["v"], json!([35.0, 95.0]));
}

#[tokio::test]
async fn a_series_never_recorded_is_not_found() {
    let h = harness();
    h.app.collect_once().await;

    let (status, _) = get(&h.app, "/api/series/machine/no_such_metric").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_backwards_range_is_a_bad_request() {
    let h = harness();
    h.app.collect_once().await;

    let (status, _) = get(
        &h.app,
        "/api/series/machine/memory_used_bytes?from=2026-12-12T19:00:00Z&to=2026-12-12T18:00:00Z",
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
}
