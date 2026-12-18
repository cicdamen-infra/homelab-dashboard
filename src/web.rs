//! Pages rendered on the server with their charts' data in them, and the read-only JSON API serving the same data.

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
    CPU_PERCENT, MEMORY_TOTAL_BYTES, MEMORY_USED_BYTES, Section, Unit, VOLUME_USED_BYTES,
    series_own_source,
};
use crate::sources::{KubernetesReading, SelfAssessment, VmState, Volume, VolumeFolder};
use crate::store::{
    APPS_SNAPSHOT, KUBERNETES, MACHINE, MINUTES_FOR, Points, RAW_FOR, Round, SMART, SeriesInfo,
    VOLUME_FOLDERS_SNAPSHOT, app_subject, section_source, volume_subject,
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

/// Runs `work`, which reads the store, on a blocking thread. The store's queries are synchronous and wait on one lock,
/// so on the async workers a slow one would hold up every other request, `/health` included, until probes fail. A
/// panic in `work` is re-raised here, as if it had run in place.
async fn off_runtime<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => value,
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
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
    off_runtime(move || series_response(&shared, &subject, &metric, range)).await
}

fn series_response(shared: &Shared, subject: &str, metric: &str, range: Range) -> Response {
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
    let Some(info) = shared.store.series_info(subject, metric).unwrap() else {
        return (StatusCode::NOT_FOUND, "no such series").into_response();
    };
    let step = range.step.map(|s| SignedDuration::from_secs(s.into()));
    let points = shared
        .store
        .points(subject, metric, from, to, step)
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
    off_runtime(move || overview_page(&shared)).await
}

fn overview_page(shared: &Shared) -> Html<String> {
    let machine = machine_card(shared);
    let apps = apps_section(shared);
    let vms = vms(shared);
    Html(page(
        "Homelab",
        &format!(
            "<h1>Homelab</h1><section><h2>Machine</h2>{machine}</section>\
             <section class=\"apps\"><h2>Apps</h2>{apps}</section>\
             <section class=\"vms\"><h2>VMs</h2>{vms}</section>"
        ),
        SPARKLINES_JS,
    ))
}

/// How often a page fetches itself again and swaps in what changed, in step with the collector. Charts keep their
/// uPlot and only get new data, so nothing blanks.
const PAGE_REFRESH_SECS: u64 = crate::COLLECT_EVERY.as_secs();

/// How often a page reloads itself whole when scripts don't run: rarely, as a reload blanks it.
const NO_SCRIPT_REFRESH_SECS: u64 = 60;

/// A whole page titled `title` (already escaped), with `body` and then uPlot and `script` to draw its charts. It
/// refreshes itself in place every [`PAGE_REFRESH_SECS`] (see [`REFRESH_JS`]), or reloads every
/// [`NO_SCRIPT_REFRESH_SECS`] without scripts.
fn page(title: &str, body: &str, script: &str) -> String {
    let refresh = PAGE_REFRESH_SECS * 1000;
    let no_script_refresh = NO_SCRIPT_REFRESH_SECS;
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <noscript><meta http-equiv=\"refresh\" content=\"{no_script_refresh}\"></noscript><title>{title}</title>\
         <link rel=\"stylesheet\" href=\"/static/uplot.css\"><style>{STYLE}</style></head><body>\
         {body}<script src=\"/static/uplot.js\"></script><script>{script}</script>\
         <script>const REFRESH_MS = {refresh};{REFRESH_JS}</script></body></html>"
    )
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
    tr.level-red th,tr.level-red td{color:#b91c1c}";

/// Draws every `.sparkline .chart` and `.week-chart .chart` in the document from the points in its `data-points`
/// (`{"t": [Unix seconds, ...], "v": [value, ...]}`), over the window between its `data-from` and `data-to`.
/// Sparklines are bare; week charts get axes. Percent series (`data-unit`) use a fixed 0–100 scale so a quiet CPU
/// looks quiet.
///
/// `drawCharts` is called again after each in-place refresh: a chart already drawn (the same Series, by its
/// `data-src` up to the query, and the same kind) moves its uPlot into the new element and only gets new data.
const SPARKLINES_JS: &str = r##"
let plots = new Map();
function drawCharts() {
  const next = new Map();
  for (const chart of document.querySelectorAll(".sparkline .chart, .week-chart .chart")) {
    const week = chart.closest(".week-chart") !== null, height = week ? 160 : 48;
    const key = (week ? "week " : "spark ") + chart.dataset.src.split("?")[0];
    const win = {from: Date.parse(chart.dataset.from) / 1000, to: Date.parse(chart.dataset.to) / 1000};
    const p = JSON.parse(chart.dataset.points), data = [p.t, p.v];
    const old = plots.get(key);
    if (old && !next.has(key)) {
      Object.assign(old.win, win);
      chart.append(old.u.root);
      old.u.setData(data);
      next.set(key, old);
      continue;
    }
    const u = new uPlot({
      width: chart.clientWidth || 240, height,
      legend: {show: false}, cursor: {show: week},
      axes: [{show: week}, {show: week}],
      scales: {x: {time: true, range: () => [win.from, win.to]},
               y: chart.dataset.unit === "percent" ? {range: () => [0, 100]} : {}},
      series: [{}, {stroke: "#2563eb", width: 1.5, fill: "rgba(37,99,235,0.12)", points: {show: false}}],
    }, data, chart);
    if (!next.has(key)) next.set(key, {u, win});
  }
  for (const [key, old] of plots) if (next.get(key) !== old) old.u.destroy();
  plots = next;
}
drawCharts();
"##;

/// Every `REFRESH_MS`, fetches the page again and swaps in its body, then redraws the charts in place with
/// `drawCharts`. Body and charts change in one task, so the browser never paints the page between them. A failed
/// fetch keeps what is shown and tries again next time.
const REFRESH_JS: &str = r##"
setInterval(async () => {
  try {
    const r = await fetch(location.href, {cache: "no-store"});
    if (!r.ok) return;
    const doc = new DOMParser().parseFromString(await r.text(), "text/html");
    for (const s of doc.body.querySelectorAll("script")) s.remove();
    const scrolled = window.scrollY;
    document.body.replaceChildren(...doc.body.childNodes);
    drawCharts();
    window.scrollTo(0, scrolled);
  } catch (e) {}
}, REFRESH_MS);
"##;

/// A chart's points, as its `data-points`: `{"t": [...], "v": [...]}`, times in Unix seconds and values to 4
/// significant digits, which is all a chart a few hundred pixels wide can show and keeps the page small.
fn points_json(points: &Points) -> String {
    let mut out = String::from("{\"t\":[");
    for (i, t) in points.times_ms.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&(t.div_euclid(1000)).to_string());
    }
    out.push_str("],\"v\":[");
    for (i, v) in points.values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&significant(*v, 4));
    }
    out.push_str("]}");
    out
}

/// `v` rounded to `digits` significant digits, without trailing zeros; `null` when it is not a number JSON can hold.
fn significant(v: f64, digits: i32) -> String {
    if !v.is_finite() {
        return "null".to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    let decimals = digits - 1 - v.abs().log10().floor() as i32;
    if decimals <= 0 {
        let scale = 10f64.powi(-decimals);
        return format!("{}", (v / scale).round() * scale);
    }
    let text = format!("{v:.*}", decimals as usize);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// The 24-hour window sparklines are drawn over, ending now. Whole seconds: Safari's Date.parse rejects more than
/// 3 fractional digits.
fn sparkline_window(shared: &Shared) -> (Timestamp, Timestamp) {
    chart_window(shared, RAW_FOR)
}

/// The window of `length` a chart is drawn over, ending now. Whole seconds, as for [`sparkline_window`].
fn chart_window(shared: &Shared, length: SignedDuration) -> (Timestamp, Timestamp) {
    let to = shared
        .clock
        .now()
        .round(jiff::Unit::Second)
        .expect("now rounds to a second");
    (to - length, to)
}

/// Where a chart gets `metric` of `subject` from the JSON API, over `from`..`to` in points `step` seconds apart.
fn series_src(
    subject: &str,
    metric: &str,
    (from, to): (Timestamp, Timestamp),
    step: u32,
) -> String {
    format!(
        "/api/series/{}/{metric}?from={from}&to={to}&step={step}",
        path_segment(subject)
    )
}

/// A 7-day chart of the series `metric` of `subject`, captioned `caption`, ending now, one point per
/// [`WEEK_STEP_SECONDS`], so a week is about a thousand points.
fn week_chart(shared: &Shared, subject: &str, metric: &str, caption: &str) -> String {
    let unit = shared
        .store
        .series_info(subject, metric)
        .unwrap()
        .map(|info| info.unit);
    format!(
        "<figure class=\"week-chart\"><figcaption>{}</figcaption>{}</figure>",
        escape(caption),
        chart(
            shared,
            subject,
            metric,
            unit,
            chart_window(shared, MINUTES_FOR),
            WEEK_STEP_SECONDS
        ),
    )
}

/// The element a chart of `metric` of `subject` is drawn in, over `from`..`to` in points `step` seconds apart, with
/// those points in it. Its `data-src` says where the same points are in the JSON API, and names the Series.
fn chart(
    shared: &Shared,
    subject: &str,
    metric: &str,
    unit: Option<Unit>,
    (from, to): (Timestamp, Timestamp),
    step: u32,
) -> String {
    let src = series_src(subject, metric, (from, to), step);
    let points = shared
        .store
        .points(
            subject,
            metric,
            from,
            to,
            Some(SignedDuration::from_secs(step.into())),
        )
        .unwrap();
    let unit = unit.map_or(String::new(), |unit| {
        format!(" data-unit=\"{}\"", unit_key(unit))
    });
    format!(
        "<div class=\"chart\" data-src=\"{}\" data-from=\"{from}\" data-to=\"{to}\"{unit} data-points=\"{}\"></div>",
        escape(&src),
        escape(&points_json(&points)),
    )
}

/// How `unit` is named in the JSON API.
fn unit_key(unit: Unit) -> String {
    serde_json::to_value(unit)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// One labelled sparkline of a series of `subject`, with its value from the latest round, or "unavailable" when
/// `source_error` says the Series' own Source failed. Its chart gets its data from the JSON API, one 1-minute point
/// per minute.
fn sparkline(
    shared: &Shared,
    subject: &str,
    series: &SeriesInfo,
    latest: Option<&Round>,
    source_error: Option<&str>,
    window: (Timestamp, Timestamp),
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
    format!(
        "<figure class=\"sparkline\"><figcaption><span class=\"label\">{}</span>\
         <span class=\"value {}\" data-level=\"{}\">{}</span></figcaption>{}</figure>",
        escape(&series.label),
        level.css_class(),
        level.key(),
        escape(&shown),
        chart(
            shared,
            subject,
            &series.metric,
            Some(series.unit),
            window,
            SPARKLINE_STEP_SECONDS
        ),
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
                shared,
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
    let snapshot = apps_snapshot(shared);
    let mut out = match apps_header(shared, snapshot.as_ref().map(|(at, _)| *at)) {
        Ok(header) => header,
        Err(unavailable) => return unavailable,
    };
    let Some((at, reading)) = snapshot else {
        return out;
    };

    let window = sparkline_window(shared);
    let usage = VolumeUsage::latest(shared);
    for app in &reading.apps {
        let subject = app_subject(&app.name);
        let latest = shared.store.latest_round(&subject).unwrap();
        // Only this round's values: an App whose metrics are missing now shows none rather than old ones.
        let latest = latest.filter(|round| round.at == at);
        out.push_str(&format!(
            "<section class=\"group app\"><h3><a href=\"{}\">{}</a></h3>\
             {}<p class=\"pods\">{}</p><div class=\"sparklines\">",
            escape(&app_path(&app.name)),
            escape(&app.name),
            app_status(app),
            count(app.pods.len(), "Pod"),
        ));
        for series in shared.store.series_of(&subject).unwrap() {
            out.push_str(&sparkline(
                shared,
                &subject,
                &series,
                latest.as_ref(),
                None,
                window,
            ));
        }
        out.push_str("</div>");
        out.push_str(&volume_total(&app.volumes, &usage));
        out.push_str(&volumes_table(&app.volumes, &usage));
        out.push_str("</section>");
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

    let unowned = unowned_volumes(&reading, &usage);
    if !unowned.is_empty() {
        out.push_str(&format!(
            "<section class=\"group unowned-volumes\"><h3>Volumes not in any App</h3>{}{}</section>",
            volumes_table(&unowned, &usage),
            volume_week_charts(shared, &unowned),
        ));
    }
    out
}

/// Volumes no App owns: claims no App's owner chain reaches, and local-path folders whose claim is gone (data
/// `local-path-retain` kept after its App was deleted), which have no capacity to show.
fn unowned_volumes(reading: &KubernetesReading, usage: &VolumeUsage) -> Vec<Volume> {
    let mut unowned = reading.unowned_volumes.clone();
    let claimed: std::collections::HashSet<(&str, &str)> = reading
        .apps
        .iter()
        .flat_map(|app| &app.volumes)
        .chain(&reading.unowned_volumes)
        .map(|v| (v.namespace.as_str(), v.name.as_str()))
        .collect();
    unowned.extend(
        usage
            .folders()
            .filter(|(namespace, claim)| !claimed.contains(&(namespace, claim)))
            .map(|(namespace, claim)| Volume {
                namespace: namespace.to_string(),
                name: claim.to_string(),
                capacity_bytes: None,
            }),
    );
    unowned.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
    unowned
}

/// How much of each Volume is used, from the last slow measurement of the local-path folders. Empty when that
/// measurement failed or is stale (the Storage section says why), so old numbers never look current.
struct VolumeUsage(std::collections::HashMap<(String, String), u64>);

impl VolumeUsage {
    fn latest(shared: &Shared) -> Self {
        let failed = shared
            .store
            .source_error(&section_source(MACHINE, Section::StorageBreakdown))
            .unwrap()
            .is_some();
        let folders = shared
            .store
            .snapshot::<Vec<VolumeFolder>>(VOLUME_FOLDERS_SNAPSHOT)
            .unwrap()
            .filter(|_| !failed)
            .map(|(_, folders)| folders)
            .unwrap_or_default();
        Self(
            folders
                .into_iter()
                .map(|f| ((f.namespace, f.claim), f.used_bytes))
                .collect(),
        )
    }

    /// Every measured folder, by namespace and claim name.
    fn folders(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .keys()
            .map(|(namespace, claim)| (namespace.as_str(), claim.as_str()))
    }

    /// The used space of `volume`, if its folder was measured.
    fn of(&self, volume: &Volume) -> Option<u64> {
        self.0
            .get(&(volume.namespace.clone(), volume.name.clone()))
            .copied()
    }
}

/// What `volumes` use in all, of their summed capacity; nothing when there are none. Used is "–" while no folder of
/// theirs has been measured.
fn volume_total(volumes: &[Volume], usage: &VolumeUsage) -> String {
    if volumes.is_empty() {
        return String::new();
    }
    let used: Vec<u64> = volumes.iter().filter_map(|v| usage.of(v)).collect();
    let used = if used.is_empty() {
        NO_VALUE.to_string()
    } else {
        Unit::Bytes.format(used.iter().sum::<u64>() as f64)
    };
    let capacity: u64 = volumes.iter().filter_map(|v| v.capacity_bytes).sum();
    format!(
        "<p class=\"volume-usage\">Volumes: {} of {}</p>",
        escape(&used),
        escape(&Unit::Bytes.format(capacity as f64)),
    )
}

/// A page's Volumes section: what they use in all, and each one; nothing when there are none.
fn volumes_section(volumes: &[Volume], usage: &VolumeUsage) -> String {
    if volumes.is_empty() {
        return String::new();
    }
    format!(
        "<section class=\"volumes\"><h2>Volumes</h2>{}{}</section>",
        volume_total(volumes, usage),
        volumes_table(volumes, usage),
    )
}

/// A 7-day chart of each Volume's used space, for those whose used space was ever measured.
fn volume_week_charts(shared: &Shared, volumes: &[Volume]) -> String {
    let mut out = String::new();
    for volume in volumes {
        let subject = volume_subject(&volume.namespace, &volume.name);
        if shared
            .store
            .series_info(&subject, VOLUME_USED_BYTES)
            .unwrap()
            .is_some()
        {
            let caption = format!("{}/{} used", volume.namespace, volume.name);
            out.push_str(&week_chart(shared, &subject, VOLUME_USED_BYTES, &caption));
        }
    }
    out
}

/// A table of Volumes, each with its used space and capacity; nothing when there are none.
fn volumes_table(volumes: &[Volume], usage: &VolumeUsage) -> String {
    if volumes.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "<div class=\"volumes-table\"><table><thead><tr><th>Volume</th><th>Used</th><th>Capacity</th></tr></thead><tbody>",
    );
    for volume in volumes {
        let bytes =
            |b: Option<u64>| b.map_or(NO_VALUE.to_string(), |b| Unit::Bytes.format(b as f64));
        out.push_str(&format!(
            "<tr class=\"volume\" data-volume=\"{ns}/{name}\"><th>{ns}/{name}</th>\
             <td class=\"used\">{}</td><td class=\"capacity\">{}</td></tr>",
            escape(&bytes(usage.of(volume))),
            escape(&bytes(volume.capacity_bytes)),
            ns = escape(&volume.namespace),
            name = escape(&volume.name),
        ));
    }
    out.push_str("</tbody></table></div>");
    out
}

/// Where an App's detail page is.
fn app_path(name: &str) -> String {
    format!("/apps/{}", path_segment(name))
}

/// `GET /apps/{name}`: one App's detail page, with its Pods. 404 for an App the last reading doesn't have.
async fn app_page(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> Response {
    off_runtime(move || app_page_response(&shared, &name)).await
}

fn app_page_response(shared: &Shared, name: &str) -> Response {
    let Some((at, reading)) = apps_snapshot(shared) else {
        return (StatusCode::NOT_FOUND, "no such App").into_response();
    };
    let Some(app) = reading.apps.iter().find(|a| a.name == name) else {
        return (StatusCode::NOT_FOUND, "no such App").into_response();
    };
    let current = match apps_header(shared, Some(at)) {
        Ok(header) => {
            let volumes = volumes_section(&app.volumes, &VolumeUsage::latest(shared));
            format!(
                "{}{header}<section class=\"pods\"><h2>Pods</h2>{}</section>{volumes}",
                app_status(app),
                pods_table(&app.pods),
            )
        }
        Err(unavailable) => unavailable,
    };
    let mut charts = week_charts(shared, &app_subject(&app.name));
    // For the Volumes the App had when last read: history stays history.
    charts.push_str(&volume_week_charts(shared, &app.volumes));
    let title = escape(&app.name);
    Html(page(
        &format!("{title} · Homelab"),
        &format!(
            "<p><a href=\"/\">Homelab</a></p><h1>{title}</h1>{current}\
             <section class=\"history\"><h2>Last 7 days</h2>{charts}</section>"
        ),
        SPARKLINES_JS,
    ))
    .into_response()
}

/// The Apps as last read, and when.
fn apps_snapshot(shared: &Shared) -> Option<(Timestamp, KubernetesReading)> {
    shared
        .store
        .snapshot::<KubernetesReading>(APPS_SNAPSHOT)
        .unwrap()
}

/// What every page showing Apps says first: when they were last read (`read_at`), and whether their CPU and memory
/// could be read. `Err` when the Kubernetes source failed in the latest round: then only that and when the Apps were
/// last read, as the last good round's Statuses and Pods would look current.
fn apps_header(shared: &Shared, read_at: Option<Timestamp>) -> Result<String, String> {
    let read_at = read_at.map_or("never".to_string(), |at| at.to_string());
    let read_at = format!("<p class=\"read-at\">Last read {read_at}</p>");
    if let Some(reason) = shared.store.source_error(KUBERNETES).unwrap() {
        return Err(format!(
            "<p class=\"unavailable\">Apps unavailable: {}</p>{read_at}",
            escape(&reason)
        ));
    }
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
    Ok(format!("{usage_error}{read_at}"))
}

/// An App's Status, coloured.
fn app_status(app: &crate::sources::App) -> String {
    let level = app.level();
    format!(
        "<p class=\"status {}\" data-level=\"{}\">{}, {}</p>",
        level.css_class(),
        level.key(),
        escape(&app.sync),
        escape(&app.health),
    )
}

/// How far apart the points of a sparkline are: 5 minutes, so 24 hours is 288 points, about one per pixel.
const SPARKLINE_STEP_SECONDS: u32 = 300;

/// How far apart the points of a 7-day chart are: 10 minutes.
const WEEK_STEP_SECONDS: u32 = 600;

/// A 7-day chart of each of `subject`'s Series, from the history the store keeps (1-minute points past the last 24
/// hours).
fn week_charts(shared: &Shared, subject: &str) -> String {
    shared
        .store
        .series_of(subject)
        .unwrap()
        .iter()
        .map(|series| week_chart(shared, subject, &series.metric, &series.label))
        .collect()
}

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
                out.push_str(&sparkline(
                    shared,
                    &subject,
                    &series,
                    latest.as_ref(),
                    None,
                    window,
                ));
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

/// A file built into the binary. It may be cached for an hour; the page reloads every minute and need not fetch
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

#[cfg(test)]
mod tests {
    use super::significant;

    #[test]
    fn values_are_rounded_to_significant_digits() {
        assert_eq!(significant(12.345678, 4), "12.35");
        assert_eq!(significant(0.000123456, 4), "0.0001235");
        assert_eq!(significant(2.5, 4), "2.5");
        assert_eq!(significant(100.0, 4), "100");
        assert_eq!(significant(12_345_678_901.0, 4), "12350000000");
        assert_eq!(significant(-0.00001, 1), "-0.00001");
        assert_eq!(significant(0.0, 4), "0");
        assert_eq!(significant(f64::NAN, 4), "null");
    }
}
