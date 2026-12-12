//! Pages rendered on the server.

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::get;

use crate::{Inner, MACHINE};

pub(crate) fn router(inner: Arc<Inner>) -> Router {
    Router::new()
        .route("/", get(overview))
        .route("/health", get(health))
        .with_state(inner)
}

/// How long after the last collector round the app still counts as healthy: three missed 10-second rounds.
const HEALTHY_FOR: jiff::SignedDuration = jiff::SignedDuration::from_secs(30);

async fn health(State(inner): State<Arc<Inner>>) -> (StatusCode, &'static str) {
    let last = *inner.last_round.lock().unwrap();
    match last {
        Some(at) if inner.clock.now().duration_since(at) <= HEALTHY_FOR => (StatusCode::OK, "ok"),
        Some(_) => (StatusCode::SERVICE_UNAVAILABLE, "collector stalled"),
        None => (StatusCode::SERVICE_UNAVAILABLE, "no collection round yet"),
    }
}

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

async fn overview(State(inner): State<Arc<Inner>>) -> Html<String> {
    let machine = match inner.store.source_error(MACHINE).unwrap() {
        Some(reason) => format!(
            "<p class=\"unavailable\">Machine unavailable: {}</p>",
            escape(&reason)
        ),
        None => machine_card(&inner),
    };
    Html(format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta http-equiv=\"refresh\" content=\"10\"><title>Homelab</title></head><body>\
         <h1>Homelab</h1><section><h2>Machine</h2>{machine}</section></body></html>"
    ))
}

fn machine_card(inner: &Inner) -> String {
    let latest = |metric: &str| inner.store.latest(MACHINE, metric).unwrap().map(|(_, v)| v);
    let cpu = latest("cpu_percent").map_or("–".to_string(), |v| format!("{v:.1}%"));
    let gib =
        |metric: &str| latest(metric).map_or("–".to_string(), |v| format!("{:.1} GiB", v / GIB));
    let read_at = inner
        .store
        .latest(MACHINE, "memory_total_bytes")
        .unwrap()
        .map_or("never".to_string(), |(at, _)| at.to_string());
    format!(
        "<p>CPU {cpu}</p><p>Memory {} used, {} available, {} total</p><p class=\"read-at\">Last read {read_at}</p>",
        gib("memory_used_bytes"),
        gib("memory_available_bytes"),
        gib("memory_total_bytes"),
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
