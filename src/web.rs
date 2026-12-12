//! Pages rendered on the server, and the read-only JSON API their charts get data from.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::series::{CPU_PERCENT, MEMORY_TOTAL_BYTES, MEMORY_USED_BYTES, Unit};
use crate::store::{MACHINE, RAW_FOR, Round};
use crate::{COLLECT_EVERY, Shared};

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/", get(overview))
        .route("/health", get(health))
        .route("/api/series/{subject}/{metric}", get(series))
        .route("/static/uplot.js", get(uplot_js))
        .route("/static/uplot.css", get(uplot_css))
        .route("/static/uplot.LICENSE.txt", get(uplot_licence))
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

/// `GET /api/series/{subject}/{metric}?from=&to=&step=`: one Series over a time range, read-only.
///
/// - `subject` is what was measured (`machine`), `metric` the Series within it (`cpu_percent`); see
///   [`crate::series`] for the Series there are.
/// - `from` and `to` are RFC 3339 times, both inclusive; they default to the 24 hours up to now. Write UTC times
///   with `Z`, or URL-encode the `+` of an offset.
/// - The resolution follows the age of the data: raw readings (every 10 s) for the last 24 hours (up to a minute
///   more, as only whole minutes are averaged), 1-minute averages timed at the minute's start before that, up to 7
///   days back. Nothing older is kept.
/// - `step`, in seconds, optionally averages the points further into buckets of that length, each timed at the
///   bucket's start; sparklines ask for `step=60` to stay small.
///
/// Answers `{"subject", "metric", "label", "unit", "t": [ms, ...], "v": [value, ...]}`, where `t` holds Unix
/// milliseconds, oldest first, and `unit` is `percent` or `bytes`; 404 for a Series never recorded, 400 for a bad
/// range.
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
         <meta http-equiv=\"refresh\" content=\"{refresh}\"><title>Homelab</title>\
         <link rel=\"stylesheet\" href=\"/static/uplot.css\"><style>{STYLE}</style></head><body>\
         <h1>Homelab</h1><section><h2>Machine</h2>{machine}</section>\
         <script src=\"/static/uplot.js\"></script><script>{SPARKLINES_JS}</script></body></html>"
    ))
}

const STYLE: &str = "\
    .sparklines{display:flex;flex-wrap:wrap;gap:1rem;margin:0}\
    .sparkline{margin:0;width:15rem}\
    .sparkline figcaption{display:flex;justify-content:space-between;font-size:.85rem}\
    .sparkline .chart{height:48px}";

/// Draws every `.sparkline .chart` on the page from the series its `data-src` points at, over the window between
/// its `data-from` and `data-to`. Percent series use a fixed 0–100 scale so a quiet CPU looks quiet.
const SPARKLINES_JS: &str = r##"
for (const chart of document.querySelectorAll(".sparkline .chart")) {
  const from = Date.parse(chart.dataset.from), to = Date.parse(chart.dataset.to);
  fetch(chart.dataset.src).then(r => r.json()).then(s => {
    new uPlot({
      width: chart.clientWidth || 240, height: 48, ms: 1,
      legend: {show: false}, cursor: {show: false},
      axes: [{show: false}, {show: false}],
      scales: {x: {time: true, range: () => [from, to]},
               y: s.unit === "percent" ? {range: () => [0, 100]} : {}},
      series: [{}, {stroke: "#2563eb", width: 1.5, fill: "rgba(37,99,235,0.12)", points: {show: false}}],
    }, [s.t, s.v], chart);
  }).catch(() => chart.classList.add("failed"));
}
"##;

/// The sparklines of every series of `subject`, over the 24 hours up to now: one labelled chart each, with the
/// value from the latest round. Data comes from the JSON API, one 1-minute point per minute.
fn sparklines(shared: &Shared, subject: &str, latest: Option<&Round>) -> String {
    // Whole seconds: Safari's Date.parse rejects more than 3 fractional digits.
    let to = shared
        .clock
        .now()
        .round(jiff::Unit::Second)
        .expect("now rounds to a second");
    let from = to - RAW_FOR;
    let mut out = String::from("<div class=\"sparklines\">");
    for series in shared.store.series_of(subject).unwrap() {
        let value = latest
            .and_then(|round| round.value(&series.metric))
            .map_or(NO_VALUE.to_string(), |v| series.unit.format(v));
        let src = format!(
            "/api/series/{subject}/{}?from={from}&to={to}&step=60",
            series.metric
        );
        out.push_str(&format!(
            "<figure class=\"sparkline\"><figcaption><span class=\"label\">{}</span>\
             <span class=\"value\">{}</span></figcaption>\
             <div class=\"chart\" data-src=\"{}\" data-from=\"{from}\" data-to=\"{to}\"></div></figure>",
            escape(&series.label),
            escape(&value),
            escape(&src),
        ));
    }
    out.push_str("</div>");
    out
}

fn machine_card(shared: &Shared) -> String {
    let latest = shared.store.latest_round(MACHINE).unwrap();
    let read_at = latest
        .as_ref()
        .map_or("never".to_string(), |round| round.at.to_string());
    let read_at = format!("<p class=\"read-at\">Last read {read_at}</p>");
    let sparklines = sparklines(shared, MACHINE, latest.as_ref());

    if let Some(reason) = shared.store.source_error(MACHINE).unwrap() {
        return format!(
            "<p class=\"unavailable\">Machine unavailable: {}</p>{read_at}{sparklines}",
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
        round.value(MEMORY_TOTAL_BYTES),
        round.value(MEMORY_USED_BYTES),
    ) {
        (Some(total), Some(used)) => Unit::Bytes.format(total - used),
        _ => NO_VALUE.to_string(),
    };
    format!(
        "<p>CPU {}</p><p>Memory {} used, {available} available, {} total</p>{read_at}{sparklines}",
        shown(CPU_PERCENT, Unit::Percent),
        shown(MEMORY_USED_BYTES, Unit::Bytes),
        shown(MEMORY_TOTAL_BYTES, Unit::Bytes),
    )
}

/// uPlot (MIT), vendored in `static/vendor/uplot/` and built into the binary so the image needs no other files.
const UPLOT_JS: &str = include_str!("../static/vendor/uplot/uPlot.iife.min.js");
const UPLOT_CSS: &str = include_str!("../static/vendor/uplot/uPlot.min.css");
const UPLOT_LICENCE: &str = include_str!("../static/vendor/uplot/LICENSE");

/// A file built into the binary. It may be cached for an hour; the page refreshes every 10 s and need not fetch
/// uPlot each time.
fn static_file(content_type: &'static str, body: &'static str) -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        body,
    )
}

async fn uplot_js() -> impl IntoResponse {
    static_file("text/javascript; charset=utf-8", UPLOT_JS)
}

async fn uplot_css() -> impl IntoResponse {
    static_file("text/css; charset=utf-8", UPLOT_CSS)
}

async fn uplot_licence() -> impl IntoResponse {
    static_file("text/plain; charset=utf-8", UPLOT_LICENCE)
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
