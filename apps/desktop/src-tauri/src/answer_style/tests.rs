use super::*;

#[test]
fn guidance_follows_the_switches() {
    let both = AnswerStyle::default().guidance().unwrap();
    assert!(both.contains("mermaid") && both.contains("dial-app"));
    let diagrams = AnswerStyle {
        cards: false,
        diagrams: true,
    }
    .guidance()
    .unwrap();
    assert!(diagrams.contains("mermaid") && !diagrams.contains("dial-app"));
    let cards = AnswerStyle {
        cards: true,
        diagrams: false,
    }
    .guidance()
    .unwrap();
    assert!(cards.contains("dial-app") && !cards.contains("xychart"));
    assert_eq!(
        AnswerStyle {
            cards: false,
            diagrams: false
        }
        .guidance(),
        None
    );
}

#[test]
fn local_models_get_a_short_guide_that_follows_the_diagram_switch() {
    let style = AnswerStyle::default();
    let local = style.local_guidance().unwrap();
    assert!(local.contains("mermaid") && !local.contains("dial-app"));
    assert!(local.len() * 10 < style.guidance().unwrap().len());
    let off = AnswerStyle {
        cards: true,
        diagrams: false,
    };
    assert_eq!(off.local_guidance(), None);
}

#[test]
fn explore_cards_must_explain_every_node() {
    let cards = AnswerStyle {
        cards: true,
        diagrams: false,
    }
    .guidance()
    .unwrap();
    let explore = cards
        .lines()
        .find(|l| l.starts_with("- \"explore\""))
        .unwrap();
    assert!(explore.contains("every node and subgraph"));
    assert!(explore.contains("flowchart or stateDiagram-v2"));
}

#[test]
fn rich_answer_guidance_distinguishes_static_from_interactive_and_limits_clutter() {
    let diagrams = AnswerStyle {
        cards: false,
        diagrams: true,
    }
    .guidance()
    .unwrap();
    assert!(diagrams.contains("A Mermaid diagram is static"));
    assert!(diagrams.contains("parallel arrows in opposite directions"));
    assert!(diagrams.contains("label edges only when their meaning is otherwise unclear"));
    let cards = AnswerStyle {
        cards: true,
        diagrams: false,
    }
    .guidance()
    .unwrap();
    assert!(cards.contains("instead of duplicating"));
    assert!(cards.contains("put detail in the node explanations"));
}

#[test]
fn animation_guidance_says_what_plays_by_itself_and_how_demos_stay_valid() {
    let full = AnswerStyle::default().guidance().unwrap();
    assert!(full.contains("Playback starts by itself when the card scrolls into view"));
    assert!(full.contains("starts when the card scrolls into view"));
    assert!(full.contains("`-x**2` is a syntax error"));
    assert!(full.contains("prefers-reduced-motion: reduce"));
    assert!(full.contains("GIFs play inline when scrolled into view"));
    assert!(!full.contains("The reader explicitly runs"));
}

#[test]
fn saved_switches_round_trip_and_bad_files_fall_back() {
    let dir = std::env::temp_dir().join(format!("dial-answer-style-{}", std::process::id()));
    let path = dir.join("answer-style.json");
    assert_eq!(load(Some(&path)), AnswerStyle::default());
    let off = AnswerStyle {
        cards: false,
        diagrams: true,
    };
    save(&path, off).unwrap();
    assert_eq!(load(Some(&path)), off);
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(load(Some(&path)), AnswerStyle::default());
    // A file from a build that only knew one switch keeps the other's default.
    std::fs::write(&path, r#"{"cards":false}"#).unwrap();
    assert_eq!(
        load(Some(&path)),
        AnswerStyle {
            cards: false,
            diagrams: true
        }
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn only_engines_that_know_the_flag_get_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("dial-answer-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let engine = |name: &str, script: &str| {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let new = engine(
        "new",
        r#"[ "$1 $2" = "rpc --append-system-prompt" ] && exit 0; exit 2"#,
    );
    let old = engine("old", "exit 2");
    let support = Support::default();
    assert!(support.accepts(&new, FLAG));
    assert!(!support.accepts(&old, FLAG));
    // An engine that knows only the first flag still starts, without the second.
    assert!(!support.accepts(&new, LOCAL_FLAG));
    assert!(!support.accepts(&dir.join("missing"), FLAG));
    let _ = std::fs::remove_dir_all(dir);
}
