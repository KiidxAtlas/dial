use super::*;
use crate::stats::{SessionTotals, Totals, TurnTotals};

fn report(models: usize) -> Report {
    let totals = Totals {
        requests: 100,
        subscription_requests: 97,
        priced_requests: 3,
        cost_usd: 0.36,
        input: 1_500_000,
        ..Totals::default()
    };
    Report {
        generated_ms: 0,
        since_ms: None,
        overall: totals.clone(),
        by_model: (0..models)
            .map(|i| Group {
                key: i.to_string(),
                label: format!("provider/a-long-model-name-{i}"),
                totals: totals.clone(),
            })
            .collect(),
        by_project: Vec::new(),
        by_tool: Vec::new(),
        tool_outcomes: Vec::new(),
        turns: TurnTotals::default(),
        daily: Vec::new(),
        sessions: SessionTotals::default(),
        transcript_tools: Vec::new(),
        transcript_models: Vec::new(),
    }
}

#[test]
fn the_summary_fits_one_screen_and_does_not_mislead_about_cost() {
    let style = Style {
        color: false,
        ascii: false,
        width: Some(80),
    };
    let text = summary(&style, &report(40));
    assert!(text.lines().count() < 20, "{text}");
    assert!(
        text.contains("mostly subscription, $0.3600 for 3 priced"),
        "{text}"
    );
    assert!(
        text.lines().all(|line| crate::ui::text::width(line) < 80),
        "{text}"
    );
    let all = breakdown(&style, &report(40), By::Model);
    assert_eq!(all.lines().count(), 41, "{all}");
}
