use super::*;

fn request() -> QuestionRequest {
    let questions = serde_json::from_value(json!([
        {"id":"a", "question":"Which remote?", "options":[{"label":"origin"}]}
    ]))
    .unwrap();
    QuestionRequest::new("s", questions, 0, false).unwrap()
}

fn submission(request: &QuestionRequest, kind: &str, results: Value) -> Submission {
    serde_json::from_value(json!({
        "question_id": request.question_id,
        "generation": request.generation,
        "session_id": request.session_id,
        "kind": kind,
        "results": results,
    }))
    .unwrap()
}

#[test]
fn skipping_continues_the_turn_and_cancelling_stops_it() {
    let request = request();
    for (kind, stops) in [("skip", false), ("chat", false), ("cancel", true)] {
        let outcome = submission(&request, kind, json!([]))
            .outcome(&request, Path::new("/"))
            .unwrap();
        let interrupt = AtomicBool::new(false);
        let output = output(&request, outcome, &interrupt);
        assert_eq!(interrupt.load(Ordering::SeqCst), stops, "{kind}");
        assert_eq!(output.is_error, stops, "{kind}: {}", output.text);
        assert_eq!(
            output.data.unwrap()["skipped"] == true,
            kind == "skip",
            "{kind}"
        );
    }
}

#[test]
fn a_skip_cannot_carry_answers_or_accept_a_draft() {
    let request = request();
    let answer = json!([{"id":"a", "selectedOptions":["origin"]}]);
    assert!(
        submission(&request, "skip", answer)
            .outcome(&request, Path::new("/"))
            .is_err()
    );
    assert!(
        submission(&request, "skip", json!([]))
            .draft_review_outcome()
            .is_err()
    );
}

#[test]
fn an_interrupt_wins_over_a_skip() {
    let interrupt = AtomicBool::new(true);
    let output = output(&request(), QuestionOutcome::Skipped, &interrupt);
    assert!(output.is_error);
    assert_eq!(output.data.unwrap()["outcome"], "cancelled");
}
