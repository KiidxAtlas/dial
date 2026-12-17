//! Typed messages, peer relay and launch-time dependencies on the shared team board.
use super::*;
use crate::agent::workers::mailbox::PARENT;

fn team_with(workers: &[(&str, &str)]) -> Team {
    let team = Team::open(8);
    for (id, label) in workers {
        team.enlist(id, label, Box::new(|| {})).unwrap();
    }
    team
}

fn drained(team: &Team, who: &str) -> Vec<String> {
    team.drain(who)
        .into_iter()
        .map(|letter| format!("{}: {}", letter.from, letter.text))
        .collect()
}

/// (label, sender, arguments, letters expected per mailbox)
type RouteCase = (
    &'static str,
    &'static str,
    Value,
    &'static [(&'static str, usize)],
);

#[test]
fn typed_kinds_choose_default_recipients_and_record_board_posts() {
    let team = team_with(&[("task-1", "api"), ("task-2", "ui"), ("task-3", "docs")]);
    let cases: [RouteCase; 4] = [
        (
            "finding only posts",
            "task-1",
            json!({"kind":"finding","text":"parser drops the last line"}),
            &[("parent", 0), ("task-2", 0), ("task-3", 0)],
        ),
        (
            "question goes to parent",
            "task-1",
            json!({"kind":"question","text":"which error type?"}),
            &[("parent", 1), ("task-2", 0)],
        ),
        (
            "blocker with to goes there only",
            "task-2",
            json!({"kind":"blocker","to":"task-1","text":"need the trait first"}),
            &[("task-1", 1), ("parent", 0)],
        ),
        (
            "interface_change reaches everyone else",
            "task-1",
            json!({"kind":"interface_change","text":"Parser::parse now returns Result"}),
            &[("parent", 1), ("task-2", 1), ("task-3", 1), ("task-1", 0)],
        ),
    ];
    for (label, from, args, expected) in cases {
        let reply = route(&team, from, &args).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert!(reply["posted"].as_u64().is_some(), "{label}: {reply}");
        for (who, count) in expected {
            let letters = drained(&team, who);
            assert_eq!(letters.len(), *count, "{label}: {who} got {letters:?}");
            if let Some(letter) = letters.first() {
                assert!(
                    letter.contains(&format!("[{}]", args["kind"].as_str().unwrap())),
                    "{label}: {letter}"
                );
            }
        }
    }
    let board = team.board_view();
    assert_eq!(board["posts"].as_array().unwrap().len(), 4, "{board}");
    assert_eq!(board["open"].as_array().unwrap().len(), 2, "{board}");
    assert_eq!(board["counters"]["task-1"]["posts"], 3, "{board}");
}

#[test]
fn an_answer_requires_a_recipient_and_closes_its_open_questions() {
    let team = team_with(&[("task-1", "api")]);
    route(
        &team,
        "task-1",
        &json!({"kind":"question","text":"ok to rename?"}),
    )
    .unwrap();
    assert_eq!(team.board_view()["open"].as_array().unwrap().len(), 1);
    let missing = route(&team, PARENT, &json!({"kind":"answer","text":"yes"})).unwrap_err();
    assert!(missing.contains("requires to"), "{missing}");
    route(
        &team,
        PARENT,
        &json!({"kind":"answer","to":"task-1","text":"yes, rename it"}),
    )
    .unwrap();
    assert!(team.board_view()["open"].as_array().unwrap().is_empty());
    assert_eq!(
        drained(&team, "task-1"),
        ["parent: [answer] yes, rename it"]
    );
}

#[test]
fn typed_message_arguments_are_validated() {
    let team = team_with(&[("task-1", "api")]);
    for (label, args, needle) in [
        (
            "unknown kind",
            json!({"kind":"chat","text":"x"}),
            "kind must be one of",
        ),
        (
            "kind with progress",
            json!({"kind":"finding","text":"x","progress":true}),
            "progress",
        ),
        (
            "empty text",
            json!({"kind":"finding","text":"  "}),
            "requires text",
        ),
    ] {
        let error = route(&team, "task-1", &args).unwrap_err();
        assert!(error.contains(needle), "{label}: {error}");
    }
    let error = output_action(&json!({"kind":"finding","output":{"publish":"x"}})).unwrap_err();
    assert!(error.contains("kind"), "{error}");
    let schema = message_schema(false);
    let kinds = &schema["function"]["parameters"]["properties"]["kind"]["enum"];
    assert_eq!(kinds, &json!(mailbox::board::KINDS));
}

#[test]
fn a_worker_reaches_a_project_peer_only_through_the_parent() {
    let peer = "0f8ff1c13599ab16e96186a98ae2a128";
    let team = team_with(&[("task-1", "api")]);
    team.set_peers(vec![
        json!({"id": peer, "phase": "working", "scopes": ["src/lib.rs"]}),
    ]);
    let roster = route(&team, "task-1", &json!({})).unwrap();
    assert_eq!(roster["peers"][0]["id"], peer, "{roster}");
    let reply = route(
        &team,
        "task-1",
        &json!({"to": peer, "text": "are you editing lib.rs?"}),
    )
    .unwrap();
    assert_eq!(reply["status"], "relayed_via_parent", "{reply}");
    let letters = drained(&team, PARENT);
    assert_eq!(letters.len(), 1);
    assert!(letters[0].contains(peer) && letters[0].contains("are you editing lib.rs?"));
    assert_eq!(team.board_view()["counters"]["task-1"]["relayed"], 1);
    // The parent itself is not relayed; it addresses peers through its own coordination path.
    assert!(route(&team, PARENT, &json!({"to": peer, "text": "hi"})).is_err());
}

#[test]
fn after_maps_only_earlier_entries_with_bounded_lists() {
    assert_eq!(
        parse_after(&json!({"2":[0,1],"1":[0]}), 3).unwrap(),
        vec![vec![], vec![0], vec![0, 1]]
    );
    for (label, after, needle) in [
        ("not an object", json!([1]), "must map"),
        ("key out of range", json!({"3":[0]}), "below 3"),
        (
            "non-canonical key",
            json!({"01":[0]}),
            "not a tasks[] index",
        ),
        ("self dependency", json!({"1":[1]}), "earlier"),
        ("later dependency", json!({"0":[2]}), "earlier"),
        ("repeat", json!({"2":[0,0]}), "repeats"),
        ("not a list", json!({"2":0}), "must be an array"),
        ("too many", json!({"2":[0,1,0,1,0,1,0,1,0]}), "more than 8"),
    ] {
        let error = parse_after(&after, 3).unwrap_err();
        assert!(error.contains(needle), "{label}: {error}");
    }
}
