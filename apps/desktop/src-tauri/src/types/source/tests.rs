use super::*;
use crate::types::{ItemPatch, MAX_LIST, MAX_LONG, MAX_SHORT, Source, TypeDef};
use serde_json::json;

#[test]
fn originals_survive_failed_extraction_but_not_project_switches_or_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(Some(temp.path().join("types")));
    let project = temp.path().join("project");
    store.set_project(Some(&project));
    let workspace = project.to_str().unwrap();
    let id = store
        .create(TypeDef {
            name: "Book".into(),
            ..TypeDef::default()
        })
        .unwrap()
        .id;
    let save = || Original {
        workspace: workspace.to_owned(),
        session_id: Some("session".into()),
        text: format!("  {}\r\n", "🍋".repeat(MAX_LONG)),
        images: vec!["missing.png".into()],
    };
    let receipt = store.preserve(&id, save()).unwrap();
    assert!(store.add_item(&id, Default::default(), None).is_err());
    assert!(store.get(&id).unwrap().items.is_empty());
    assert_eq!(store.originals(&id, workspace).unwrap()[0], receipt);
    assert_eq!(store.original(&id, workspace, &receipt.id).unwrap(), save());
    store.set_project(Some(temp.path()));
    assert!(store.preserve(&id, save()).is_err());
    assert!(store.original(&id, workspace, &receipt.id).is_err());
    assert!(
        store
            .originals(&id, temp.path().to_str().unwrap())
            .unwrap()
            .is_empty()
    );
    store.set_project(Some(&project));
    let dir = store.originals_dir(&id, workspace).unwrap();
    let path = dir.join(format!("{}.jsonl", receipt.id));
    let mut data = std::fs::read(&path).unwrap();
    data.pop();
    std::fs::write(path, data).unwrap();
    assert!(
        store
            .original(&id, workspace, &receipt.id)
            .unwrap_err()
            .contains("checksum")
    );
    store.delete(&id).unwrap();
    assert!(!dir.exists());
}

#[test]
fn oversized_fields_and_sources_do_not_commit_partial_items_or_updates() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(Some(temp.path().to_owned()));
    let id = store
        .create(
            serde_json::from_value(
                json!({"name":"Book","fields":[{"key":"title"},{"key":"tags","kind":"tags"}]}),
            )
            .unwrap(),
        )
        .unwrap()
        .id;
    let valid = json!({"title":"a".repeat(MAX_SHORT), "tags":"2026 leads\n2. second"});
    let fields = valid.as_object().unwrap();
    let source = |n| {
        Some(Source {
            text: " ".repeat(n),
            ..Source::default()
        })
    };
    assert!(
        store
            .add_item(&id, fields.clone(), source(MAX_LONG + 1))
            .is_err()
    );
    let (item, _) = store
        .add_item(&id, fields.clone(), source(MAX_LONG))
        .unwrap();
    assert_eq!(item.source, source(MAX_LONG));
    assert_eq!(item.fields["tags"], json!(["2026 leads", "second"]));
    for invalid in [
        json!({"title":"🍋".repeat(MAX_SHORT/4+1)}),
        json!({"tags":vec!["tag";MAX_LIST+1]}),
        json!({"tags":["x".repeat(MAX_SHORT+1)]}),
        json!({"bad":true}),
    ] {
        let fields = invalid.as_object().unwrap().clone();
        assert!(store.add_item(&id, fields.clone(), None).is_err());
        assert!(
            store
                .update_item(
                    &id,
                    &item.id,
                    ItemPatch {
                        fields: Some(fields),
                        done: Some(true)
                    }
                )
                .is_err()
        );
    }
    assert_eq!(store.get(&id).unwrap().items, [item]);
}

#[test]
fn item_continuation_preserves_unicode_and_rejects_invalid_offsets() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(Some(temp.path().to_owned()));
    let id = store
        .create(TypeDef {
            name: "Book".into(),
            ..TypeDef::default()
        })
        .unwrap()
        .id;
    let text = "🍋".repeat(9_000);
    store
        .add_item(
            &id,
            json!({"title":text}).as_object().unwrap().clone(),
            None,
        )
        .unwrap();
    let full = store.get(&id).unwrap();
    let page = |args: serde_json::Value| crate::types::items_page(&full, args.as_object().unwrap());
    let first = page(json!({})).unwrap();
    let offset: usize = first
        .rsplit_once("byteOffset=")
        .unwrap()
        .1
        .trim_end_matches(".]")
        .parse()
        .unwrap();
    let rest = page(json!({"byteOffset":offset})).unwrap();
    assert_eq!(
        first.matches('🍋').count() + rest.matches('🍋').count(),
        9_000
    );
    assert!(page(json!({"byteOffset":offset+1})).is_err());
    assert!(page(json!({"offset":2})).is_err());
}
