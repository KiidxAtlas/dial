use super::*;
use crate::storage::artifact::{ArtifactStore, uris};
use sha2::{Digest, Sha256};

fn target(e: &Env, project: &Path) -> Layout {
    Layout::with_user_dir(project, e._home.path().join("dial")).unwrap()
}

fn feedback(store: &Path, uri: &str, text: &str) {
    let id = uri.strip_prefix("artifact://").unwrap();
    let dir = store.parent().unwrap().join("annotations").join(id);
    crate::platform::atomic::private_dir(&dir).unwrap();
    let bytes = serde_json::to_vec(&json!({"schema_version":1,"artifact":uri,"sha256":id,
        "start":null,"end":null,"note":text,"created_at_unix_ms":1,"origin":"human_cli"}))
    .unwrap();
    crate::platform::atomic::write_private(
        &dir.join(format!("{:x}.json", Sha256::digest(&bytes))),
        &bytes,
    )
    .unwrap();
}

#[test]
fn manifest_only_reference_relocates_parent_chain_and_missing_child_refuses_move() {
    let e = env();
    let mut session = new_session(&e);
    let store = ArtifactStore::new(&artifact_root(session.path().unwrap()).unwrap()).unwrap();
    let mut parents = Vec::new();
    for bytes in [b"parent".as_slice(), b"child".as_slice()] {
        let evidence = serde_json::from_value(json!({
            "source":"file:///not-fetched", "location":{"kind":"whole"},
            "method":"read", "producer":"move-test", "kind":"observation",
            "summary":"retained", "representation":{"media_type":"text/plain",
            "sha256":format!("{:x}", Sha256::digest(bytes))}, "limitations":[],
            "context":{"parents":parents}
        }))
        .unwrap();
        parents = vec![store.retain_evidence(&evidence, bytes).unwrap()];
    }
    let citation = &parents[0];
    session.append(user(citation)).unwrap();
    let project = tempfile::tempdir().unwrap();
    let moved = session.relocate_to(&target(&e, project.path())).unwrap();
    let destination = ArtifactStore::new(&artifact_root(moved.path().unwrap()).unwrap()).unwrap();
    let record = destination.evidence_record(citation).unwrap();
    let parent = destination
        .evidence_record(&record.evidence.context.parents[0])
        .unwrap();
    assert_eq!(destination.evidence_bytes(&parent, 64).unwrap(), b"parent");
    assert_eq!(destination.evidence_bytes(&record, 64).unwrap(), b"child");
    fs::remove_file(store.blob_path(&parent.representation_uri).unwrap()).unwrap();
    let another = tempfile::tempdir().unwrap();
    assert!(session.relocate_to(&target(&e, another.path())).is_err());
    assert!(session.path().unwrap().exists());
}

#[test]
fn moved_text_artifacts_and_feedback_survive_source_retirement_and_reopen() {
    let e = env();
    let mut session = new_session(&e);
    let root = artifact_root(session.path().unwrap()).unwrap();
    let store = ArtifactStore::new(&root).unwrap();
    let uri = store.retain("retained tool output α").unwrap();
    let unrelated = store.retain("private unrelated output").unwrap();
    feedback(&root, &uri, "source feedback");
    session.append(assistant(&format!("output {uri}"))).unwrap();
    session.append(user(&"x".repeat(MAX_LINE * 2))).unwrap();
    let oversized = uris(&session.messages().last().unwrap().to_string())[0].to_owned();
    let project = tempfile::tempdir().unwrap();
    let target = target(&e, project.path());
    let target_root = artifact_root(&target.sessions_dir().join("placeholder.jsonl")).unwrap();
    let destination = ArtifactStore::new(&target_root).unwrap();
    destination.retain("retained tool output α").unwrap();
    feedback(&target_root, &uri, "existing target feedback");
    let moved = session.relocate_to(&target).unwrap();
    let path = moved.path().unwrap().to_owned();
    session.remove_file().unwrap();
    fs::remove_dir_all(&root).unwrap();
    drop(moved);
    let reopened = Session::open(&path).unwrap();
    assert!(!reopened.messages().is_empty());
    assert!(
        destination
            .call(&json!({"uri":uri}))
            .text
            .contains("retained tool output α")
    );
    assert!(
        !destination
            .call(&json!({"uri":oversized,"offset":0,"bytes":32}))
            .is_error
    );
    assert_eq!(destination.info(&uri).unwrap()["state"], "retained");
    let notes = destination.call(&json!({"uri":uri,"annotations":true}));
    assert!(!notes.is_error, "{}", notes.text);
    assert_eq!(notes.data.unwrap()["total"], 2);
    assert!(destination.retrieve(&unrelated, 1, 1).is_err());
}

#[test]
fn missing_reference_refuses_move_and_preserves_source() {
    let e = env();
    let mut session = new_session(&e);
    let uri = format!("artifact://{}", "a".repeat(64));
    session
        .append(json!({"role":"tool","content":"retained output is absent",
        "dial_evidence":{"artifact":uri}}))
        .unwrap();
    let src = session.path().unwrap().to_owned();
    let before = fs::read(&src).unwrap();
    let project = tempfile::tempdir().unwrap();
    let target = target(&e, project.path());
    let error = session.relocate_to(&target).err().unwrap();
    assert!(format!("{error:#}").contains("unavailable in this project's retained store"));
    assert_eq!(fs::read(&src).unwrap(), before);
    assert!(
        !target
            .sessions_dir()
            .join(src.file_name().unwrap())
            .exists()
    );
}

#[test]
fn failed_reopen_keeps_source_artifacts_and_metadata() {
    let e = env();
    let mut session = new_session(&e);
    let store = ArtifactStore::new(&artifact_root(session.path().unwrap()).unwrap()).unwrap();
    let uri = store.retain("still available").unwrap();
    session.append(user(&uri)).unwrap();
    let key = RunSubmission::new("before-move", &json!({"text":"saved work"})).unwrap();
    let run = session
        .begin_run_with_submission(Some(&key))
        .unwrap()
        .unwrap();
    session
        .settle_run(json!({"run_id":run,"outcome":"completed",
        "effects_unknown":false,"step_limit":false}))
        .unwrap();
    let path = session.path().unwrap().to_owned();
    let bytes = fs::read(&path).unwrap();
    let before = store.info(&uri).unwrap();
    let project = tempfile::tempdir().unwrap();
    let target = target(&e, project.path());
    assert!(
        session
            .relocate_with(&target, |_, _| anyhow::bail!("injected reopen failure"))
            .is_err()
    );
    assert!(session.path().unwrap().exists());
    assert!(
        store
            .retrieve(&uri, 1, 1)
            .unwrap()
            .contains("still available")
    );
    assert_eq!(store.info(&uri).unwrap(), before);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(
        session
            .submission_status("before-move")
            .unwrap()
            .unwrap()
            .run_id,
        run
    );
    assert_eq!(session.run_outbox(&run, 0).unwrap().len(), 2);
}

#[test]
fn reference_classification_ignores_prose_examples_and_nonexact_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let uri = format!("artifact://{}", "b".repeat(64));
    let mut references = HashSet::new();
    crate::storage::artifact::transfer::collect_references(
        &json!({"content":format!("For example `{uri}`; not a reference: {uri}f")}),
        dir.path(),
        &mut references,
    );
    assert!(references.is_empty());
    crate::storage::artifact::transfer::collect_references(
        &json!({"dial_evidence":{"artifact":uri}}),
        dir.path(),
        &mut references,
    );
    assert!(references.contains(&uri));
}

#[test]
fn stream_only_artifact_references_move_with_the_observation() {
    let e = env();
    let session = new_session(&e);
    let store = ArtifactStore::new(&artifact_root(session.path().unwrap()).unwrap()).unwrap();
    let uri = store.retain("stream-only output").unwrap();
    let tree = session.runtime();
    let observation = tree.start("assistant", "stream", None);
    observation.append(&uri[..30]);
    observation.append(&uri[30..]);
    let project = tempfile::tempdir().unwrap();
    let target = target(&e, project.path());
    let moved = session.relocate_to(&target).unwrap();
    let destination = ArtifactStore::new(&artifact_root(moved.path().unwrap()).unwrap()).unwrap();
    assert!(
        destination
            .retrieve(&uri, 1, 1)
            .unwrap()
            .contains("stream-only output")
    );
}

#[test]
fn corrupt_reference_aborts_without_retiring_source() {
    let e = env();
    let mut session = new_session(&e);
    let root = artifact_root(session.path().unwrap()).unwrap();
    let store = ArtifactStore::new(&root).unwrap();
    let uri = store.retain("original").unwrap();
    session.append(user(&uri)).unwrap();
    fs::write(
        root.join(uri.strip_prefix("artifact://").unwrap()),
        "corrupt",
    )
    .unwrap();
    let project = tempfile::tempdir().unwrap();
    let target = target(&e, project.path());
    assert!(
        format!("{:#}", session.relocate_to(&target).err().unwrap()).contains("corrupt content")
    );
    assert!(session.path().unwrap().exists());
    assert!(
        !target
            .sessions_dir()
            .join(session.path().unwrap().file_name().unwrap())
            .exists()
    );
}

#[test]
fn the_moved_journal_stays_hidden_until_complete_and_is_published_locked() {
    let e = env();
    let mut session = new_session(&e);
    session.append(user("move me")).unwrap();
    let src = session.path().unwrap().to_owned();
    let listed = |layout: &Layout| -> Vec<String> {
        fs::read_dir(layout.sessions_dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };

    // The reopen step runs right after publication: the journal is whole and listed, and the
    // mover still holds its writer lock, so no other process can claim it.
    let project = tempfile::tempdir().unwrap();
    let published = target(&e, project.path());
    let moved = session
        .relocate_with(&published, |path, writer| {
            assert_eq!(
                contents(&Session::read(path).unwrap().messages()),
                ["move me"]
            );
            assert_eq!(Session::list(&published, 10).unwrap().len(), 1);
            assert!(Session::open_elsewhere(path));
            Session::adopt_claimed(path, writer)
        })
        .unwrap();
    assert!(Session::open_elsewhere(moved.path().unwrap()));
    assert!(listed(&published).iter().all(|name| !name.starts_with('.')));

    // A move refused after the journal copy was written leaves no file of any name behind.
    session
        .append(json!({"role":"tool","content":"retained output is absent",
        "dial_evidence":{"artifact":format!("artifact://{}", "a".repeat(64))}}))
        .unwrap();
    let project = tempfile::tempdir().unwrap();
    let refused = target(&e, project.path());
    assert!(session.relocate_to(&refused).is_err());
    assert_eq!(listed(&refused), Vec::<String>::new());
    assert!(Session::list(&refused, 10).unwrap().is_empty());
    assert!(src.exists());
}

#[test]
fn foreign_root_image_and_prose_examples_do_not_block_relocation() {
    let e = env();
    let mut session = new_session(&e);
    let foreign = tempfile::tempdir().unwrap();
    let foreign_store = ArtifactStore::new(foreign.path()).unwrap();
    let uri = foreign_store.retain("foreign image payload").unwrap();
    let snapshot = foreign_store.image_reference(&uri).unwrap();
    let example = format!("artifact://{}", "a".repeat(64));
    session
        .append(
            json!({"role":"user","content":format!("Example `{example}`, nonexact {example}f"),
        "dial_images":[{"sha256":snapshot["sha256"],"snapshot":snapshot}]}),
        )
        .unwrap();
    let project = tempfile::tempdir().unwrap();
    let target = target(&e, project.path());
    let moved = session.relocate_to(&target).unwrap();
    let path = moved.path().unwrap().to_owned();
    session.remove_file().unwrap();
    drop(moved);
    let reopened = Session::open(&path).unwrap();
    assert_eq!(
        reopened.messages()[0]["dial_images"][0]["snapshot"]["root"],
        json!(foreign.path().canonicalize().unwrap())
    );
    assert!(
        foreign_store
            .retrieve(&uri, 1, 1)
            .unwrap()
            .contains("foreign image payload")
    );
}

#[test]
fn admitted_inactive_and_compacted_rows_keep_their_dependencies() {
    let e = env();
    let session = new_session(&e);
    let root = artifact_root(session.path().unwrap()).unwrap();
    let store = ArtifactStore::new(&root).unwrap();
    let inactive = store.retain("inactive branch output").unwrap();
    let compacted = store.retain("compacted output").unwrap();
    // Extra rows need not be active/reachable to own their retained evidence. The normal
    // session loader may skip them; relocation must inspect every admitted JSONL value.
    let mut file = OpenOptions::new()
        .append(true)
        .open(session.path().unwrap())
        .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"message","id":"inactive", "parent":"absent",
        "message":{"role":"tool","dial_evidence":{"artifact":inactive}}})
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"compaction","id":"compacted", "parent":"absent",
        "summary":format!("[complete output: {compacted}]"),"prefix":[]})
    )
    .unwrap();
    // A torn tail containing a non-reference example is copied but not interpreted.
    file.write_all(b"{\"content\":\"artifact://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    file.sync_all().unwrap();
    let project = tempfile::tempdir().unwrap();
    let target = target(&e, project.path());
    let moved = session.relocate_to(&target).unwrap();
    let destination = ArtifactStore::new(&artifact_root(moved.path().unwrap()).unwrap()).unwrap();
    assert!(
        destination
            .retrieve(&inactive, 1, 1)
            .unwrap()
            .contains("inactive branch output")
    );
    assert!(
        destination
            .retrieve(&compacted, 1, 1)
            .unwrap()
            .contains("compacted output")
    );
}
