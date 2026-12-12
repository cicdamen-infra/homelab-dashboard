//! Pages rendered on the server.

use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::get;
use jiff::SignedDuration;

use crate::store::MACHINE;
use crate::{COLLECT_EVERY, Shared};

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/", get(overview))
        .route("/health", get(health))
        .with_state(shared)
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

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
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
    let latest = shared.store.latest_machine().unwrap();
    let read_at = latest
        .as_ref()
        .map_or("never".to_string(), |(at, _)| at.to_string());
    let read_at = format!("<p class=\"read-at\">Last read {read_at}</p>");

    if let Some(reason) = shared.store.source_error(MACHINE).unwrap() {
        return format!(
            "<p class=\"unavailable\">Machine unavailable: {}</p>{read_at}",
            escape(&reason)
        );
    }
    let Some((_, reading)) = latest else {
        return read_at;
    };
    let cpu = reading
        .cpu_percent
        .map_or(NO_VALUE.to_string(), |v| format!("{v:.1}%"));
    let gib = |bytes: u64| format!("{:.1} GiB", bytes as f64 / GIB);
    let memory = reading.memory;
    format!(
        "<p>CPU {cpu}</p><p>Memory {} used, {} available, {} total</p>{read_at}",
        gib(memory.used_bytes()),
        gib(memory.available_bytes),
        gib(memory.total_bytes),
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
