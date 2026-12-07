use super::*;
use std::time::Duration;

#[test]
fn early_tool_observations_survive_progress_eviction_and_resume() {
    let mut review = Review::default();
    for id in [1, 1, 2, 1, 2, 1, 2, 1, 2, 1] {
        review.call([id; 32], "read", None, true, false);
    }
    review.call([0; 32], "edit", None, false, true);
    for id in 10..34 {
        review.call([id; 32], "read", None, true, true);
    }
    assert_eq!(review.calls.len(), WINDOW * 2);
    assert!(review.note(false).is_none());
    assert_eq!(review.report()["critical"], false);

    let mut state = json!({});
    review.save(&mut state);
    let restored = Review::restore(&state);
    let report = restored.report();
    assert_eq!(report, review.report());
    let metrics = &report["metrics"];
    assert_eq!(metrics[1]["score"], 100);
    assert_eq!(metrics[1]["detail"], "Session: 1 actions / 34 reads.");
    assert_eq!(metrics[2]["score"], 76);
    assert_eq!(metrics[2]["prior"], 78);
    assert_eq!(metrics[2]["detail"], "Session: 8 unchanged repeats.");
    assert_eq!(metrics[3]["score"], 45);
}

#[test]
fn reasoning_bar_preserves_earlier_longest_and_previews_live_growth() {
    let mut review = Review::default();
    let mut stream = Stream::default();
    let start = Instant::now();
    stream.reasoning(start, "Start");
    stream.reasoning(start + Duration::from_secs(12), "End");
    review.inference(&stream, 12_100);
    for _ in 0..11 {
        review.inference(&Stream::default(), 200);
    }
    assert_eq!(review.report()["metrics"][0]["score"], 40);
    assert_eq!(
        review.report_with_live(Some(3_000))["metrics"][0]["score"],
        40
    );
    let growing = review.report_with_live(Some(15_000));
    assert_eq!(growing["metrics"][0]["score"], 50);
    assert_eq!(growing["metrics"][0]["prior"], 40);
    assert_eq!(review.report()["metrics"][0]["score"], 40);
}
