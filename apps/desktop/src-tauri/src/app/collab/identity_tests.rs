use super::{Chat, Command, text_command};
use crate::identities::{MetaPatch, Store};
use dial_desktop_companion::mind::{PERSONA, PROTOCOL};

#[test]
fn companion_voice_sends_a_short_description_and_preserves_alignment() {
    let mut chat = Chat::default();
    let mut voice = Command::LiveListen {
        client_context: None,
        identity_context: None,
    };
    chat.attach_identity(&mut voice, true, None, None);
    let params = voice.request().2;
    let context = &params["identity_context"];
    let description = context["description"].as_str().unwrap();
    assert!(!description.is_empty() && description.len() <= 1024);
    let alignment = context["agents_md"].as_str().unwrap();
    assert_eq!(alignment, format!("{PERSONA}\n\n{PROTOCOL}"));
    assert!(alignment.len() <= 64 * 1024);
}

#[test]
fn companion_voice_prompt_requests_spoken_progress() {
    let mut voice = Command::LiveListen {
        client_context: None,
        identity_context: None,
    };
    Chat::default().attach_identity(&mut voice, true, None, None);
    let params = voice.request().2;
    let prompt = params["identity_context"]["agents_md"].as_str().unwrap();
    for instruction in [
        "Before tools or a handoff on a user turn",
        "If the user enabled spoken replies and `speech` (`action: speak`) is offered, make that your first and only call in the batch",
        "without waiting for playback",
        "it stays text-only when the speaker is off",
        "For an immediate conversational answer, lead with the answer instead",
        "Only when the speech tool is offered, use it for new delegated completions or failures",
        "200 characters",
        "send at most one every five seconds",
        "Do not repeat the acknowledgment in your final reply",
    ] {
        assert!(prompt.contains(instruction), "missing {instruction:?}");
    }
}

#[test]
fn companion_persona_is_a_cofounder_that_stays_honest() {
    for (trait_name, instruction) in [
        ("draws ideas out", "stay with it before planning it"),
        ("remembers why", "Hold on to why they started"),
        ("never invents history", "never make up a shared past"),
        ("disagrees", "Never agree just to be nice"),
        ("yields the decision", "Then it's their call"),
        ("admits being an AI", "You're an AI, and you say so plainly"),
        ("never manipulates", "never use guilt or neediness"),
    ] {
        assert!(PERSONA.contains(instruction), "{trait_name}");
    }
    assert!(PROTOCOL.contains("with the reason they gave"));
}

fn fixture() -> (tempfile::TempDir, Store, Chat) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(Some(dir.path().join("identities")));
    let chat = Chat {
        session: Some("companion-chat".into()),
        ..Chat::default()
    };
    (dir, store, chat)
}

fn turns() -> [Command; 3] {
    [
        text_command("Hello".into()),
        Command::Retry {
            client_context: None,
            identity_context: None,
        },
        Command::LiveListen {
            client_context: None,
            identity_context: None,
        },
    ]
}

#[test]
fn companion_turns_merge_the_saved_identity_with_the_briefing() {
    let (_dir, store, mut chat) = fixture();
    let root = "/project";
    let alignment = "Great strategic thinker, makes occasional jokes too";
    let identity = store
        .create("Companion", Some("A strategic partner"), None, None)
        .unwrap();
    let id = &identity.def.id;
    store
        .update_meta(
            id,
            MetaPatch {
                name: Some("Strategic Companion".into()),
                agents_md: Some(alignment.into()),
                ..MetaPatch::default()
            },
        )
        .unwrap();
    store
        .import_file_bytes(id, "reference.txt", b"Reference text", None)
        .unwrap();
    store
        .add_link(id, "https://example.com/", Some("Reference link"), None)
        .unwrap();
    store
        .add_doc(id, "Reference doc", None, "Doc text")
        .unwrap();
    store
        .select(root, "companion-chat", Some(id.clone()), false)
        .unwrap();

    for mut turn in turns() {
        chat.attach_identity(
            &mut turn,
            true,
            Some("Live briefing".into()),
            Some((&store, root)),
        );
        let params = turn.request().2;
        let context = &params["identity_context"];
        assert_eq!(context["id"], "companion");
        assert_eq!(context["name"], "Strategic Companion");
        assert_eq!(context["description"], "A strategic partner");
        assert_eq!(
            context["agents_md"],
            format!(
                "{PROTOCOL}\n\nUse the selected Identity's role and voice while following the Companion workflow above.\n\n## Selected Identity (AGENTS.md)\n\n{alignment}"
            )
        );
        assert_eq!(context["resources_dir"], identity.resources_dir);
        assert_eq!(context["files"][0]["name"], "reference.txt");
        assert_eq!(context["links"][0]["url"], "https://example.com/");
        assert_eq!(context["docs"][0]["content"], "Live briefing");
        assert_eq!(context["docs"][1]["title"], "Reference doc");
        assert_eq!(context["docs"][1]["content"], "Doc text");
    }
}

#[test]
fn companion_turns_keep_the_builtin_identity_for_unset_and_default_dial() {
    let (_dir, store, mut chat) = fixture();
    let root = "/project";
    let other = store.create("Other", None, None, None).unwrap();
    store
        .select(root, "other-chat", Some(other.def.id), false)
        .unwrap();

    let builtin = serde_json::json!({
        "id": "collab",
        "name": "Companion",
        "description": "A cofounder and friend for this project.",
        "agents_md": format!("{PERSONA}\n\n{PROTOCOL}"),
        "docs": [{"title": "What's happening in Dial right now", "content": "Live briefing"}]
    });
    for explicit_default in [false, true] {
        if explicit_default {
            store.select(root, "companion-chat", None, false).unwrap();
        }
        for mut turn in turns() {
            chat.attach_identity(
                &mut turn,
                true,
                Some("Live briefing".into()),
                Some((&store, root)),
            );
            assert_eq!(turn.request().2["identity_context"], builtin);
        }
    }
}

#[test]
fn companion_alignment_reserves_room_for_the_protocol_at_the_rpc_limit() {
    let (_dir, store, mut chat) = fixture();
    let root = "/project";
    let identity = store.create("Companion", None, None, None).unwrap();
    let id = &identity.def.id;
    store
        .update_meta(
            id,
            MetaPatch {
                agents_md: Some("😀".repeat(16 * 1024)),
                ..MetaPatch::default()
            },
        )
        .unwrap();
    store
        .select(root, "companion-chat", Some(id.clone()), false)
        .unwrap();

    let mut turn = text_command("Hello".into());
    chat.attach_identity(&mut turn, true, None, Some((&store, root)));
    let params = turn.request().2;
    let alignment = params["identity_context"]["agents_md"].as_str().unwrap();
    let prefix = format!(
        "{PROTOCOL}\n\nUse the selected Identity's role and voice while following the Companion workflow above.\n\n## Selected Identity (AGENTS.md)\n\n"
    );
    let custom = alignment.strip_prefix(&prefix).unwrap();
    assert!(custom.starts_with('😀'));
    assert!((64 * 1024 - 3..=64 * 1024).contains(&alignment.len()));
}
