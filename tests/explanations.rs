//! Explanations: an ⓘ beside each shown value opens what it means in plain words.

mod support;

use support::*;

/// The keys of the explanations the ⓘ buttons in `markup` open.
fn buttons(markup: &str) -> Vec<&str> {
    markup
        .split("<button type=\"button\" class=\"info\" popovertarget=\"info-")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect()
}

#[tokio::test]
async fn every_value_on_the_overview_has_an_info_button_that_opens_its_explanation_once() {
    let h = harness();
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let headline = page.split("</nav>").next().unwrap();
    assert_eq!(buttons(headline).len(), 7, "{headline}");

    let figures: Vec<&str> = page
        .split("<figure class=\"sparkline")
        .skip(1)
        .map(|f| f.split("</figure>").next().unwrap())
        .collect();
    assert!(!figures.is_empty());
    for figure in figures {
        assert_eq!(buttons(figure).len(), 1, "no explanation: {figure}");
    }

    for key in buttons(&page) {
        let popover = format!("<div class=\"explain\" id=\"info-{key}\" popover>");
        assert_eq!(page.matches(&popover).count(), 1, "{key}: {page}");
    }
}

#[tokio::test]
async fn full_is_explained_with_where_it_turns_amber_and_red() {
    let h = harness();
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let explanation = page
        .split("id=\"info-headline_root_full\" popover>")
        .nth(1)
        .unwrap()
        .split("</div>")
        .next()
        .unwrap();
    assert!(
        explanation.contains("How much of the main disk is used"),
        "{explanation}"
    );
    assert!(
        explanation.contains("Amber from 80%, red from 90%."),
        "{explanation}"
    );
}
