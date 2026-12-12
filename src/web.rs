//! Pages rendered on the server, and the read-only JSON API their charts get data from.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::series::Unit;
use crate::store::{MACHINE, RAW_FOR};
use crate::{COLLECT_EVERY, Shared};

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/", get(overview))
        .route("/health", get(health))
        .route("/api/series/{subject}/{metric}", get(series))
        .with_state(shared)
}

/// The time range and resolution asked of [`series`].
#[derive(Deserialize)]
struct Range {
    from: Option<Timestamp>,
    to: Option<Timestamp>,
    step: Option<u32>,
}

/// One series, as served by [`series`]. `t` and `v` are parallel columns, the shape uPlot draws directly.
#[derive(Serialize)]
struct SeriesResponse {
    subject: String,
    metric: String,
    label: String,
    unit: Unit,
    /// Times of the points, in Unix milliseconds, oldest first.
    t: Vec<i64>,
    /// The values at those times.
    v: Vec<f64>,
}

/// `GET /api/series/{subject}/{metric}?from=&to=&step=`: one series over a time range, read-only.
///
/// - `subject` is what was measured (`machine`), `metric` the series within it (`cpu_percent`); see
///   [`crate::series`] for the series there are.
/// - `from` and `to` are RFC 3339 times, both inclusive; they default to the last 24 hours up to now.
/// - The resolution follows the age of the data: raw readings (every 10 s) within the last 24 hours, 1-minute
///   averages before that, up to 7 days back. Nothing older is kept.
/// - `step`, in seconds, optionally averages the points further into buckets of that length, each timed at the
///   bucket's start; sparklines ask for `step=60` to stay small.
///
/// Answers `{"subject", "metric", "label", "unit", "t": [ms, ...], "v": [value, ...]}`, where `unit` is `percent`
/// or `bytes`; 404 for a series never recorded, 400 for a bad range.
async fn series(
    State(shared): State<Arc<Shared>>,
    Path((subject, metric)): Path<(String, String)>,
    Query(range): Query<Range>,
) -> Response {
    let now = shared.clock.now();
    let to = range.to.unwrap_or(now);
    let from = range.from.unwrap_or_else(|| to - RAW_FOR);
    if from > to || range.step == Some(0) {
        return (
            StatusCode::BAD_REQUEST,
            "from must not be after to, and step must be positive",
        )
            .into_response();
    }
    let Some(info) = shared.store.series_info(&subject, &metric).unwrap() else {
        return (StatusCode::NOT_FOUND, "no such series").into_response();
    };
    let step = range.step.map(|s| SignedDuration::from_secs(s.into()));
    let points = shared
        .store
        .points(&subject, &metric, from, to, step)
        .unwrap();
    Json(SeriesResponse {
        subject: info.subject,
        metric: info.metric,
        label: info.label,
        unit: info.unit,
        t: points.times_ms,
        v: points.values,
    })
    .into_response()
}

/// How many collector rounds may be missed before the dashboard counts as unhealthy.
const MISSED_ROUNDS: u32 = 3;

async fn health(State(shared): State<Arc<Shared>>) -> (StatusCode, &'static str) {
    let healthy_for =
        SignedDuration::try_from(COLLECT_EVERY * MISSED_ROUNDS).expect("small duration");
    let last = *shared.last_round.lock().unwrap();
    match last {
        Some(at) if shared.clock.now().duration_since(at) <= healthy_for => (StatusCode::OK, "ok"),
        Some(_) => (StatusCode::SERVICE_UNAVAILABLE, "collector stalled"),
        None => (StatusCode::SERVICE_UNAVAILABLE, "no collection round yet"),
    }
}

const NO_VALUE: &str = "–";

async fn overview(State(shared): State<Arc<Shared>>) -> Html<String> {
    let refresh = COLLECT_EVERY.as_secs();
    let machine = machine_card(&shared);
    Html(format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta http-equiv=\"refresh\" content=\"{refresh}\"><title>Homelab</title></head><body>\
         <h1>Homelab</h1><section><h2>Machine</h2>{machine}</section></body></html>"
    ))
}

fn machine_card(shared: &Shared) -> String {
    let latest = shared.store.latest_round(MACHINE).unwrap();
    let read_at = latest
        .as_ref()
        .map_or("never".to_string(), |round| round.at.to_string());
    let read_at = format!("<p class=\"read-at\">Last read {read_at}</p>");

    if let Some(reason) = shared.store.source_error(MACHINE).unwrap() {
        return format!(
            "<p class=\"unavailable\">Machine unavailable: {}</p>{read_at}",
            escape(&reason)
        );
    }
    let Some(round) = latest else {
        return read_at;
    };
    let shown = |metric: &str, unit: Unit| {
        round
            .value(metric)
            .map_or(NO_VALUE.to_string(), |v| unit.format(v))
    };
    let available = match (
        round.value("memory_total_bytes"),
        round.value("memory_used_bytes"),
    ) {
        (Some(total), Some(used)) => Unit::Bytes.format(total - used),
        _ => NO_VALUE.to_string(),
    };
    format!(
        "<p>CPU {}</p><p>Memory {} used, {available} available, {} total</p>{read_at}",
        shown("cpu_percent", Unit::Percent),
        shown("memory_used_bytes", Unit::Bytes),
        shown("memory_total_bytes", Unit::Bytes),
    )
}

/// Escape text for HTML element content and attribute values.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}
