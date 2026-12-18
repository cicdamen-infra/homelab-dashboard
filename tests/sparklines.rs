//! Sparklines: every series on the overview is drawn over the last 24 hours with uPlot, from points in the page
//! itself, the same the JSON API serves.

mod support;

use axum::http::StatusCode;
use jiff::SignedDuration;
use support::*;

/// The points in the page of the chart whose data URL is `src`, unescaped.
fn inline_points(page: &str, src: &str) -> serde_json::Value {
    let escaped = src.replace('&', "&amp;");
    let chart = page
        .split(&format!("data-src=\"{escaped}\""))
        .nth(1)
        .unwrap_or_else(|| panic!("no chart for {src}"));
    let points = chart
        .split("data-points=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    serde_json::from_str(&points.replace("&quot;", "\"").replace("&amp;", "&")).unwrap()
}

/// The data URL of every sparkline on a page, in page order.
fn sparkline_sources(page: &str) -> Vec<String> {
    page.split("data-src=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap().replace("&amp;", "&"))
        .collect()
}

#[tokio::test]
async fn machine_cpu_and_memory_have_sparklines_of_the_last_24_hours() {
    let h = harness();
    h.app.collect_once().await;
    h.clock.advance(SignedDuration::from_mins(5));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;
    let sources = sparkline_sources(&page);

    let window = "from=2026-12-11T18:05:00Z&to=2026-12-12T18:05:00Z";
    for metric in ["cpu_percent", "memory_used_bytes"] {
        let source = sources
            .iter()
            .find(|s| s.starts_with(&format!("/api/series/machine/{metric}?")))
            .unwrap_or_else(|| panic!("no sparkline for {metric}: {page}"));
        assert!(source.contains(window), "{source} is not the last 24 hours");

        let (status, series) = get_json(&h.app, source).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(series["v"].as_array().unwrap().len(), 2, "{series}");

        // The page carries the same points, times in seconds, so the chart draws without asking.
        let inline = inline_points(&page, source);
        let seconds: Vec<i64> = series["t"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_i64().unwrap() / 1000)
            .collect();
        let inline_t: Vec<i64> = inline["t"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_i64().unwrap())
            .collect();
        assert_eq!(inline_t, seconds, "{inline}");
        assert_eq!(inline["v"].as_array().unwrap().len(), 2, "{inline}");
    }
}

#[tokio::test]
async fn each_sparkline_is_labelled_with_its_series() {
    let h = harness();
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    assert!(page.contains(">CPU<"), "{page}");
    assert!(page.contains(">Memory used<"), "{page}");
}

#[tokio::test]
async fn the_overview_loads_uplot_from_the_dashboard_itself() {
    let h = harness();
    let (_, page) = get(&h.app, "/").await;
    assert!(
        page.contains(r#"<script src="/static/uplot.js">"#),
        "{page}"
    );
    assert!(page.contains(r#"href="/static/uplot.css""#), "{page}");

    let (status, js) = get(&h.app, "/static/uplot.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(js.contains("uPlot"), "not uPlot");
    let (status, _) = get(&h.app, "/static/uplot.css").await;
    assert_eq!(status, StatusCode::OK);
    let (status, licence) = get(&h.app, "/static/uplot.LICENSE.txt").await;
    assert_eq!(status, StatusCode::OK);
    assert!(licence.contains("MIT License"), "{licence}");
}
