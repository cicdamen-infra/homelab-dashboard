//! Pages rendered on the server, and the read-only JSON API their charts get data from.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::level::Level;
use crate::series::{
    CPU_PERCENT, MEMORY_TOTAL_BYTES, MEMORY_USED_BYTES, Section, Unit, series_own_source,
};
use crate::sources::{KubernetesReading, SelfAssessment, VmState};
use crate::store::{
    APPS_SNAPSHOT, KUBERNETES, MACHINE, MINUTES_FOR, RAW_FOR, Round, SMART, SeriesInfo,
    app_subject, section_source,
};
use crate::vms::{LIBVIRT, VMS_SNAPSHOT, VmListing, vm_subject};
use crate::{COLLECT_EVERY, Shared};

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/", get(overview))
        .route("/apps/{name}", get(app_page))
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
/// milliseconds, oldest first, and `unit` is `percent`, `bytes`, `bytes_per_second`, `number`, `seconds`,
/// `celsius`, `watts`, `cores`, `hours` or `count`; 404 for a Series never recorded, 400 for a bad range.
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
    let apps = apps_section(&shared);
    let vms = vms(&shared);
    Html(format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta http-equiv=\"refresh\" content=\"{refresh}\"><title>Homelab</title>\
         <link rel=\"stylesheet\" href=\"/static/uplot.css\"><style>{STYLE}</style></head><body>\
         <h1>Homelab</h1><section><h2>Machine</h2>{machine}</section>\
         <section class=\"apps\"><h2>Apps</h2>{apps}</section>\
         <section class=\"vms\"><h2>VMs</h2>{vms}</section>\
         <script src=\"/static/uplot.js\"></script><script>{SPARKLINES_JS}</script></body></html>"
    ))
}

const STYLE: &str = "\
    body{font-family:system-ui,sans-serif;margin:0 auto;padding:0 .75rem;max-width:72rem}\
    .group h3{font-size:1rem;margin:1.25rem 0 .5rem;border-bottom:1px solid #e5e7eb}\
    .group .note{font-size:.8rem;color:#6b7280;margin:0 0 .5rem}\
    .sparklines{display:flex;flex-wrap:wrap;gap:1rem;margin:0}\
    .sparkline{margin:0;flex:1 1 14rem;max-width:22rem}\
    .sparkline figcaption{display:flex;justify-content:space-between;font-size:.85rem}\
    .sparkline .chart{height:48px}\
    .week-chart{margin:1rem 0 0;max-width:44rem}\
    .week-chart figcaption{font-size:.85rem}\
    .week-chart .chart{height:160px}\
    .unavailable{color:#b91c1c}\
    .vm h3{font-size:1rem;margin:1.25rem 0 .5rem;border-bottom:1px solid #e5e7eb}\
    .vm .state{font-weight:400;margin-left:.5rem}\
    .level-amber{color:#b45309;font-weight:600}\
    .level-red{color:#b91c1c;font-weight:700}\
    table{border-collapse:collapse;width:100%;font-size:.9rem}\
    .pods-table{overflow-x:auto}\
    th,td{text-align:left;padding:.3rem .5rem;border-bottom:1px solid #e5e7eb;white-space:nowrap}\
    tr.level-red th,tr.level-red td{color:#b91c1c}\
    .weeks{display:flex;flex-wrap:wrap;gap:1rem}\
    .week{margin:0;flex:1 1 20rem;min-width:0}\
    .week .chart{height:180px}";

/// Draws every `.sparkline .chart` and `.week-chart .chart` on the page from the series its `data-src` points at,
/// over the window between its `data-from` and `data-to`. Sparklines are bare; week charts get axes. Percent series
/// use a fixed 0–100 scale so a quiet CPU looks quiet.
const SPARKLINES_JS: &str = r##"
for (const chart of document.querySelectorAll(".sparkline .chart, .week-chart .chart")) {
  const from = Date.parse(chart.dataset.from), to = Date.parse(chart.dataset.to);
  const week = chart.closest(".week-chart") !== null, height = week ? 160 : 48;
  fetch(chart.dataset.src).then(r => r.json()).then(s => {
    new uPlot({
      width: chart.clientWidth || 240, height, ms: 1,
      legend: {show: false}, cursor: {show: week},
      axes: [{show: week}, {show: week}],
      scales: {x: {time: true, range: () => [from, to]},
               y: s.unit === "percent" ? {range: () => [0, 100]} : {}},
      series: [{}, {stroke: "#2563eb", width: 1.5, fill: "rgba(37,99,235,0.12)", points: {show: false}}],
    }, [s.t, s.v], chart);
  }).catch(() => chart.classList.add("failed"));
}
"##;

/// The 24-hour window sparklines are drawn over, ending now. Whole seconds: Safari's Date.parse rejects more than
/// 3 fractional digits.
fn sparkline_window(shared: &Shared) -> (Timestamp, Timestamp) {
    let to = shared
        .clock
        .now()
        .round(jiff::Unit::Second)
        .expect("now rounds to a second");
    (to - RAW_FOR, to)
}

/// A 7-day chart of the series `metric` of `subject`, captioned `caption`, ending now. It gets its data from the
/// JSON API, one 10-minute point per 10 minutes, so a week is about a thousand points.
fn week_chart(shared: &Shared, subject: &str, metric: &str, caption: &str) -> String {
    let (_, to) = sparkline_window(shared);
    let from = to - MINUTES_FOR;
    let src = format!("/api/series/{subject}/{metric}?from={from}&to={to}&step=600");
    format!(
        "<figure class=\"week-chart\"><figcaption>{}</figcaption>\
         <div class=\"chart\" data-src=\"{}\" data-from=\"{from}\" data-to=\"{to}\"></div></figure>",
        escape(caption),
        escape(&src),
    )
}

/// One labelled sparkline of a series of `subject`, with its value from the latest round, or "unavailable" when
/// `source_error` says the Series' own Source failed. Its chart gets its data from the JSON API, one 1-minute point
/// per minute.
fn sparkline(
    subject: &str,
    series: &SeriesInfo,
    latest: Option<&Round>,
    source_error: Option<&str>,
    (from, to): (Timestamp, Timestamp),
) -> String {
    let value = latest
        .filter(|_| source_error.is_none())
        .and_then(|round| round.value(&series.metric));
    let level = match (series.threshold, value) {
        (Some(threshold), Some(v)) => threshold.level(v),
        _ => Level::Normal,
    };
    let shown = match (value, source_error) {
        (Some(v), _) => series.unit.format(v),
        (None, Some(_)) => "unavailable".to_string(),
        (None, None) => NO_VALUE.to_string(),
    };
    let src = format!(
        "/api/series/{}/{}?from={from}&to={to}&step=60",
        path_segment(subject),
        series.metric
    );
    format!(
        "<figure class=\"sparkline\"><figcaption><span class=\"label\">{}</span>\
         <span class=\"value {}\" data-level=\"{}\">{}</span></figcaption>\
         <div class=\"chart\" data-src=\"{}\" data-from=\"{from}\" data-to=\"{to}\"></div></figure>",
        escape(&series.label),
        level.css_class(),
        level.key(),
        escape(&shown),
        escape(&src),
    )
}

/// The sections of `subject`'s card, in [`Section::ALL`] order: each with the sparklines of its series over the 24
/// hours up to now, and "unavailable" with the reason when that section failed on its own in the latest round
/// (see [`section_source`]), or when its own Source failed ([`Section::own_source`]). A section with neither is left
/// out. `whole_source_answered` is false when the whole Source failed, which the card already says; the sections'
/// own reasons would be from an older round. A section with a Source of its own still says why that failed.
fn sections(
    shared: &Shared,
    subject: &str,
    latest: Option<&Round>,
    whole_source_answered: bool,
) -> String {
    let window = sparkline_window(shared);
    let series = shared.store.series_of(subject).unwrap();
    let mut out = String::new();
    for section in Section::ALL {
        let error = match section.own_source() {
            Some(source) => shared.store.source_error(source).unwrap(),
            None if whole_source_answered => shared
                .store
                .source_error(&section_source(subject, section))
                .unwrap(),
            None => None,
        };
        let in_section: Vec<_> = series.iter().filter(|s| s.section == section).collect();
        if in_section.is_empty() && error.is_none() {
            continue;
        }
        out.push_str(&format!(
            "<section class=\"group {}\"><h3>{}</h3>",
            section.key(),
            section.title()
        ));
        if let Some(note) = section.note() {
            out.push_str(&format!("<p class=\"note\">{note}</p>"));
        }
        if let Some(reason) = &error {
            out.push_str(&format!(
                "<p class=\"unavailable\">{} unavailable: {}</p>",
                section.title(),
                escape(reason)
            ));
        } else if section == Section::DriveHealth {
            out.push_str(&self_assessment(shared));
        }
        out.push_str("<div class=\"sparklines\">");
        for series in &in_section {
            // A Series from a Source other than its section's says on its own when that Source failed.
            let source_error = series_own_source(&series.metric)
                .and_then(|source| shared.store.source_error(source).unwrap());
            out.push_str(&sparkline(
                subject,
                series,
                latest,
                source_error.as_deref(),
                window,
            ));
        }
        out.push_str("</div>");
        for (metric, caption) in section.week_charts() {
            if in_section.iter().any(|s| s.metric == *metric) {
                out.push_str(&week_chart(shared, subject, metric, caption));
            }
        }
        out.push_str("</section>");
    }
    out
}

/// The drive's self-assessment, red when FAILED. Shown only while SMART answers: an old verdict is not current.
fn self_assessment(shared: &Shared) -> String {
    let Some((_, verdict)) = shared.store.snapshot::<SelfAssessment>(SMART).unwrap() else {
        return String::new();
    };
    let level = match verdict {
        SelfAssessment::Passed => Level::Normal,
        SelfAssessment::Failed => Level::Red,
    };
    format!(
        "<p class=\"self-assessment\">Self-assessment \
         <span class=\"value {}\" data-level=\"{}\">{}</span></p>",
        level.css_class(),
        level.key(),
        verdict.as_str()
    )
}

fn machine_card(shared: &Shared) -> String {
    let latest = shared.store.latest_round(MACHINE).unwrap();
    // When the Machine source last answered: its memory is in every reading. (The latest round may hold only the
    // SMART source's Series.)
    let read_at = shared
        .store
        .last_recorded(MACHINE, MEMORY_TOTAL_BYTES)
        .unwrap()
        .map_or("never".to_string(), |at| at.to_string());
    let read_at = format!("<p class=\"read-at\">Last read {read_at}</p>");

    if let Some(reason) = shared.store.source_error(MACHINE).unwrap() {
        let sections = sections(shared, MACHINE, latest.as_ref(), false);
        return format!(
            "<p class=\"unavailable\">Machine unavailable: {}</p>{read_at}{sections}",
            escape(&reason)
        );
    }
    let sections = sections(shared, MACHINE, latest.as_ref(), true);
    let Some(round) = latest else {
        return format!("{read_at}{sections}");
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
        "<p>CPU {}</p><p>Memory {} used, {available} available, {} total</p>{read_at}{sections}",
        shown(CPU_PERCENT, Unit::Percent),
        shown(MEMORY_USED_BYTES, Unit::Bytes),
        shown(MEMORY_TOTAL_BYTES, Unit::Bytes),
    )
}

/// Every App with its Status, its Pod count and its CPU and memory sparklines, then the Pods no App owns. When the
/// Kubernetes source failed in the latest round, only that and when the Apps were last read.
fn apps_section(shared: &Shared) -> String {
    let mut out = String::new();
    let snapshot = shared
        .store
        .snapshot::<KubernetesReading>(APPS_SNAPSHOT)
        .unwrap();
    let read_at = snapshot
        .as_ref()
        .map_or("never".to_string(), |(at, _)| at.to_string());
    let read_at = format!("<p class=\"read-at\">Last read {read_at}</p>");
    // The last good round's Statuses would look current, so only say when that was.
    if let Some(reason) = shared.store.source_error(KUBERNETES).unwrap() {
        return format!(
            "<p class=\"unavailable\">Apps unavailable: {}</p>{read_at}",
            escape(&reason)
        );
    }
    if let Some(reason) = shared
        .store
        .source_error(&section_source(KUBERNETES, Section::AppUsage))
        .unwrap()
    {
        out.push_str(&format!(
            "<p class=\"unavailable\">{} unavailable: {}</p>",
            Section::AppUsage.title(),
            escape(&reason)
        ));
    }
    out.push_str(&read_at);
    let Some((at, reading)) = snapshot else {
        return out;
    };

    let window = sparkline_window(shared);
    for app in &reading.apps {
        let subject = app_subject(&app.name);
        let latest = shared.store.latest_round(&subject).unwrap();
        // Only this round's values: an App whose metrics are missing now shows none rather than old ones.
        let latest = latest.filter(|round| round.at == at);
        let level = app.level();
        out.push_str(&format!(
            "<section class=\"group app\"><h3><a href=\"{}\">{}</a></h3>\
             <p class=\"status {}\" data-level=\"{}\">{}, {}</p><p class=\"pods\">{}</p>\
             <div class=\"sparklines\">",
            escape(&app_path(&app.name)),
            escape(&app.name),
            level.css_class(),
            level.key(),
            escape(&app.sync),
            escape(&app.health),
            count(app.pods.len(), "Pod"),
        ));
        for series in shared.store.series_of(&subject).unwrap() {
            out.push_str(&sparkline(&subject, &series, latest.as_ref(), None, window));
        }
        out.push_str("</div></section>");
    }

    let unowned = &reading.unowned_pods;
    if !unowned.is_empty() {
        let total = |of: fn(&crate::sources::Pod) -> Option<f64>| -> f64 {
            unowned.iter().filter_map(of).sum()
        };
        out.push_str(&format!(
            "<p class=\"unowned\">Not in any App: {}, using {} and {}</p>",
            count(unowned.len(), "Pod"),
            Unit::Cores.format(total(|p| p.cpu_cores)),
            Unit::Bytes.format(total(|p| p.memory_bytes)),
        ));
    }
    out
}

/// Where an App's detail page is.
fn app_path(name: &str) -> String {
    format!("/apps/{}", path_segment(name))
}

/// `GET /apps/{name}`: one App's detail page, with its Pods. 404 for an App the last reading doesn't have.
async fn app_page(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> Response {
    let snapshot = shared
        .store
        .snapshot::<KubernetesReading>(APPS_SNAPSHOT)
        .unwrap();
    let Some(app) = snapshot
        .as_ref()
        .and_then(|(_, reading)| reading.apps.iter().find(|a| a.name == name))
    else {
        return (StatusCode::NOT_FOUND, "no such App").into_response();
    };
    let refresh = COLLECT_EVERY.as_secs();
    let title = escape(&app.name);
    let read_at = snapshot
        .as_ref()
        .map_or("never".to_string(), |(at, _)| at.to_string());
    let read_at = format!("<p class=\"read-at\">Last read {read_at}</p>");
    // As on the overview: the last good round's Status and Pods would look current, so only say when that was.
    let current = match shared.store.source_error(KUBERNETES).unwrap() {
        Some(reason) => format!(
            "<p class=\"unavailable\">Apps unavailable: {}</p>{read_at}",
            escape(&reason)
        ),
        None => {
            let level = app.level();
            let usage_error = shared
                .store
                .source_error(&section_source(KUBERNETES, Section::AppUsage))
                .unwrap()
                .map_or(String::new(), |reason| {
                    format!(
                        "<p class=\"unavailable\">{} unavailable: {}</p>",
                        Section::AppUsage.title(),
                        escape(&reason)
                    )
                });
            format!(
                "<p class=\"status {}\" data-level=\"{}\">{}, {}</p>{usage_error}{read_at}\
                 <section class=\"pods\"><h2>Pods</h2>{}</section>",
                level.css_class(),
                level.key(),
                escape(&app.sync),
                escape(&app.health),
                pods_table(&app.pods),
            )
        }
    };
    let charts = week_charts(&shared, &app_subject(&app.name));
    Html(format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta http-equiv=\"refresh\" content=\"{refresh}\"><title>{title} · Homelab</title>\
         <link rel=\"stylesheet\" href=\"/static/uplot.css\"><style>{STYLE}</style></head><body>\
         <p><a href=\"/\">Homelab</a></p><h1>{title}</h1>{current}\
         <section class=\"history\"><h2>Last 7 days</h2>{charts}</section>\
         <script src=\"/static/uplot.js\"></script><script>{WEEK_CHARTS_JS}</script></body></html>"
    ))
    .into_response()
}

/// How far apart the points of a 7-day chart are: 10 minutes, about a thousand points a week.
const WEEK_STEP_SECONDS: u32 = 600;

/// A 7-day chart of each of `subject`'s Series, from the history the store keeps (1-minute points past the last 24
/// hours), averaged further into [`WEEK_STEP_SECONDS`] points.
fn week_charts(shared: &Shared, subject: &str) -> String {
    let to = shared
        .clock
        .now()
        .round(jiff::Unit::Second)
        .expect("now rounds to a second");
    let from = to - MINUTES_FOR;
    let mut out = String::from("<div class=\"weeks\">");
    for series in shared.store.series_of(subject).unwrap() {
        let src = format!(
            "/api/series/{}/{}?from={from}&to={to}&step={WEEK_STEP_SECONDS}",
            path_segment(subject),
            series.metric
        );
        out.push_str(&format!(
            "<figure class=\"week\"><figcaption>{}</figcaption>\
             <div class=\"chart\" data-src=\"{}\" data-from=\"{from}\" data-to=\"{to}\"></div></figure>",
            escape(&series.label),
            escape(&src),
        ));
    }
    out.push_str("</div>");
    out
}

/// Draws every `.week .chart` on the page like [`SPARKLINES_JS`] does sparklines, but larger and with axes, as the
/// owner reads values and days off them.
const WEEK_CHARTS_JS: &str = r##"
const formats = {
  cores: v => v < 1 ? Math.round(v * 1000) + "m" : v.toFixed(2),
  bytes: v => { const u = ["B", "KiB", "MiB", "GiB", "TiB"]; let i = 0;
                while (Math.abs(v) >= 1024 && i < u.length - 1) { v /= 1024; i++; }
                return v.toFixed(i ? 1 : 0) + " " + u[i]; },
};
for (const chart of document.querySelectorAll(".week .chart")) {
  const from = Date.parse(chart.dataset.from), to = Date.parse(chart.dataset.to);
  fetch(chart.dataset.src).then(r => r.json()).then(s => {
    const format = formats[s.unit] || (v => String(v));
    new uPlot({
      width: chart.clientWidth || 320, height: 180, ms: 1,
      legend: {show: false},
      scales: {x: {time: true, range: () => [from, to]}},
      axes: [{}, {size: 64, values: (u, vals) => vals.map(format)}],
      series: [{}, {stroke: "#2563eb", width: 1.5, fill: "rgba(37,99,235,0.12)", points: {show: false}}],
    }, [s.t, s.v], chart);
  }).catch(() => chart.classList.add("failed"));
}
"##;

/// A table of Pods: each with its phase, restarts, CPU and memory, red when crash-looping or not ready.
fn pods_table(pods: &[crate::sources::Pod]) -> String {
    let mut out = String::from(
        "<div class=\"pods-table\"><table><thead><tr><th>Pod</th><th>Phase</th><th>Restarts</th><th>CPU</th><th>Memory</th></tr></thead><tbody>",
    );
    for pod in pods {
        let level = pod.level();
        // Why a container waits says more than the phase: a crash-looping Pod is still `Running`.
        let phase = match &pod.waiting_reason {
            Some(reason) => format!("{} ({reason})", pod.phase),
            None => pod.phase.clone(),
        };
        let cpu = pod
            .cpu_cores
            .map_or(NO_VALUE.to_string(), |v| Unit::Cores.format(v));
        let memory = match (pod.memory_bytes, pod.memory_limit_bytes) {
            (Some(used), Some(limit)) if limit > 0 => format!(
                "{} of {} ({:.0}%)",
                Unit::Bytes.format(used),
                Unit::Bytes.format(limit as f64),
                used / limit as f64 * 100.0
            ),
            (Some(used), _) => Unit::Bytes.format(used),
            (None, _) => NO_VALUE.to_string(),
        };
        out.push_str(&format!(
            "<tr class=\"pod {}\" data-pod=\"{}/{}\" data-level=\"{}\">\
             <th>{}/{}</th><td class=\"phase\">{}</td><td class=\"restarts\">{}</td>\
             <td class=\"cpu\">{}</td><td class=\"memory\">{}</td></tr>",
            level.css_class(),
            escape(&pod.namespace),
            escape(&pod.name),
            level.key(),
            escape(&pod.namespace),
            escape(&pod.name),
            escape(&phase),
            pod.restarts,
            escape(&cpu),
            escape(&memory),
        ));
    }
    out.push_str("</tbody></table></div>");
    out
}

/// `1 Pod`, `2 Pods`.
fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// Every VM with its state, red unless running, in the order libvirt lists them; running ones with sparklines of
/// their Usage. Only "unavailable" when libvirt failed in the latest round: an older list could be wrong.
fn vms(shared: &Shared) -> String {
    if let Some(reason) = shared.store.source_error(LIBVIRT).unwrap() {
        return format!(
            "<p class=\"unavailable\">VMs unavailable: {}</p>",
            escape(&reason)
        );
    }
    let Some((read_at, vms)) = shared
        .store
        .snapshot::<Vec<VmListing>>(VMS_SNAPSHOT)
        .unwrap()
    else {
        return "<p>Not read yet.</p>".to_string();
    };
    if vms.is_empty() {
        return format!("<p>No VMs.</p><p class=\"read-at\">Last read {read_at}</p>");
    }
    let window = sparkline_window(shared);
    let mut out = String::new();
    for vm in vms {
        let level = vm.state.level();
        out.push_str(&format!(
            "<article class=\"vm\" data-vm=\"{name}\"><h3>{name}<span class=\"state {}\" data-level=\"{}\">{}</span></h3>",
            level.css_class(),
            level.key(),
            vm.state.label(),
            name = escape(&vm.name),
        ));
        if vm.state == VmState::Running {
            let subject = vm_subject(&vm.name);
            let latest = shared.store.latest_round(&subject).unwrap();
            out.push_str("<div class=\"sparklines\">");
            for series in shared.store.series_of(&subject).unwrap() {
                out.push_str(&sparkline(&subject, &series, latest.as_ref(), None, window));
            }
            out.push_str("</div>");
        }
        out.push_str("</article>");
    }
    out.push_str(&format!(
        "<p class=\"note\">CPU is a share of the VM's own vCPUs; memory used is what it holds on the Machine.</p>\
         <p class=\"read-at\">Last read {read_at}</p>"
    ));
    out
}

/// Text as one segment of a URL path: anything but ASCII letters, digits, `-`, `_`, `.` and `~` percent-encoded, so
/// a subject such as `app/agents` stays one segment.
fn path_segment(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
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
