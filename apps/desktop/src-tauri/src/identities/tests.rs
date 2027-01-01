use super::*;
use tempfile::TempDir;

fn test_store() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    let store = Store::new(Some(dir.path().to_path_buf()));
    (dir, store)
}

#[test]
fn create_update_duplicate_and_delete_identity() {
    let (_tmp, store) = test_store();
    let created = store
        .create(
            "Rust Lead",
            Some("Systems design"),
            Some("⚡"),
            Some("#5b8def"),
        )
        .unwrap();
    assert_eq!(created.def.id, "rust-lead");
    assert_eq!(created.def.icon, "⚡");
    assert_eq!(created.def.accent, "#5b8def");

    let updated = store
        .update_meta(
            "rust-lead",
            MetaPatch {
                agents_md: Some("Prefer explicit errors and zero-copy parsing.".into()),
                ..MetaPatch::default()
            },
        )
        .unwrap();
    assert!(updated.agents_md.contains("zero-copy"));

    let list = store.list().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].has_agents_md);

    let copy = store.duplicate("rust-lead").unwrap();
    assert_eq!(copy.def.id, "rust-lead-copy");
    assert!(copy.agents_md.contains("zero-copy"));

    store.delete("rust-lead").unwrap();
    assert_eq!(store.list().unwrap().len(), 1);
}

#[test]
fn export_zip_includes_only_saved_resources_and_preserves_prior_export_on_failure() {
    let (tmp, store) = test_store();
    let id = store.create("Reviewer", None, None, None).unwrap().def.id;
    let dir = tmp.path().join(&id);
    fs::write(dir.join("agents.md"), "Review carefully").unwrap();
    let file = store
        .import_file_bytes(&id, "bytes.bin", &[0, 255], None)
        .unwrap();
    fs::write(dir.join("files/orphan"), "omit").unwrap();
    store.add_doc(&id, "Guide", None, "Contents").unwrap();
    store
        .add_link(&id, "https://example.org", None, None)
        .unwrap();
    let path = tmp.path().join("export.zip");
    store.export_zip(&id, &path).unwrap();
    let bytes = fs::read(&path).unwrap();
    let mut archive = zip::ZipArchive::new(io::Cursor::new(&bytes)).unwrap();
    assert_eq!(archive.len(), 4);
    let def: IdentityDef =
        serde_json::from_reader(archive.by_name("identity.json").unwrap()).unwrap();
    assert_eq!(def.name, "Reviewer");
    assert_eq!(def.links[0].url, "https://example.org");
    assert_eq!(
        io::read_to_string(archive.by_name("agents.md").unwrap()).unwrap(),
        "Review carefully"
    );
    let doc = format!("docs/{}.md", def.docs[0].id);
    assert_eq!(
        io::read_to_string(archive.by_name(&doc).unwrap()).unwrap(),
        "Contents"
    );
    let resource = format!("files/{}", file.stored_name);
    let mut data = Vec::new();
    archive
        .by_name(&resource)
        .unwrap()
        .read_to_end(&mut data)
        .unwrap();
    assert_eq!(data, [0, 255]);
    fs::remove_file(dir.join(resource)).unwrap();
    assert!(store.export_zip(&id, &path).is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn import_zip_round_trips_resources_clears_automatic_triggers_and_allocates_unique_id() {
    let (tmp, store) = test_store();
    let created = store
        .create(
            "Reviewer",
            Some("Thorough code review"),
            Some("⚡"),
            Some("#0ea5e9"),
        )
        .unwrap();
    let id = created.def.id;
    store
        .update_meta(
            &id,
            MetaPatch {
                address_name: Some("Rev".into()),
                agents_md: Some("Check edge cases first.".into()),
                project: Some("/work/private-repo".into()),
                ..MetaPatch::default()
            },
        )
        .unwrap();
    store
        .import_file_bytes(&id, "spec.bin", &[1, 2, 3, 255], Some("Binary spec"))
        .unwrap();
    let doc = store
        .add_doc(&id, "Style Guide", Some("Rust"), "Prefer explicit errors.")
        .unwrap();
    store
        .update_doc(
            &id,
            &doc.meta.id,
            DocPatch {
                enabled: Some(false),
                ..DocPatch::default()
            },
        )
        .unwrap();
    let link_with_snap = store
        .add_link(
            &id,
            "https://example.org/docs",
            Some("Docs"),
            Some("API ref"),
        )
        .unwrap();
    store
        .update_link(
            &id,
            &link_with_snap.meta.id,
            LinkPatch {
                content: Some("Cached reference page".into()),
                ..LinkPatch::default()
            },
        )
        .unwrap();
    store
        .add_link(&id, "https://example.org/bare", Some("Bare"), None)
        .unwrap();
    store
        .save_action(
            &id,
            None,
            ActionDraft {
                name: "Morning check".into(),
                prompt: "Review open diffs.".into(),
                on_load: true,
                every_minutes: Some(30),
                scheduled_at: None,
            },
        )
        .unwrap();

    let zip_path = tmp.path().join("dial-identity-reviewer.zip");
    store.export_zip(&id, &zip_path).unwrap();

    let (_dest_tmp, dest_store) = test_store();
    let first = dest_store.import_zip(&zip_path).unwrap();
    assert_eq!(first.def.id, "reviewer");
    assert_eq!(first.def.name, "Reviewer");
    assert_eq!(first.def.address_name.as_deref(), Some("Rev"));
    assert_eq!(first.def.description, "Thorough code review");
    assert_eq!(first.def.icon, "⚡");
    assert_eq!(first.def.accent, "#0ea5e9");
    assert_eq!(first.def.project, "");
    assert!(!first.def.changed_by_agent);
    assert_eq!(first.agents_md, "Check edge cases first.");

    assert_eq!(first.def.files.len(), 1);
    assert_eq!(first.def.files[0].name, "spec.bin");
    assert_eq!(first.def.files[0].note, "Binary spec");
    assert_eq!(first.def.files[0].size, 4);
    let stored_file = dest_store
        .file_path(&first.def.id, &first.def.files[0].id)
        .unwrap();
    assert_eq!(fs::read(stored_file).unwrap(), [1, 2, 3, 255]);

    assert_eq!(first.docs.len(), 1);
    assert_eq!(first.docs[0].meta.title, "Style Guide");
    assert_eq!(first.docs[0].meta.topic, "Rust");
    assert!(!first.docs[0].meta.enabled);
    assert_eq!(first.docs[0].content, "Prefer explicit errors.");

    assert_eq!(first.links.len(), 2);
    assert_eq!(first.links[0].meta.url, "https://example.org/docs");
    assert_eq!(first.links[0].content, "Cached reference page");
    assert_eq!(first.links[1].meta.url, "https://example.org/bare");
    assert_eq!(first.links[1].content, "");

    assert_eq!(first.def.actions.len(), 1);
    assert_eq!(first.def.actions[0].name, "Morning check");
    assert_eq!(first.def.actions[0].prompt, "Review open diffs.");
    assert!(!first.def.actions[0].on_load);
    assert_eq!(first.def.actions[0].every_minutes, None);
    assert_eq!(first.def.actions[0].scheduled_at, None);

    // Re-importing the same archive allocates a fresh ID instead of overwriting.
    let second = dest_store.import_zip(&zip_path).unwrap();
    assert_eq!(second.def.id, "reviewer-2");
    assert_eq!(dest_store.list().unwrap().len(), 2);
}

#[test]
fn import_zip_accepts_single_folder_wrapper_and_rejects_malformed_archives() {
    use zip::write::SimpleFileOptions;

    let (tmp, store) = test_store();
    let write_zip = |name: &str, entries: &[(&str, &[u8])]| -> PathBuf {
        let path = tmp.path().join(name);
        let file = File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        for (entry_name, bytes) in entries {
            zip.start_file(*entry_name, opts).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        path
    };

    // Single top-level folder wrapper + __MACOSX noise succeeds.
    let wrapped_def = serde_json::json!({
        "version": 1,
        "id": "shared",
        "name": "Shared Role",
        "icon": "★",
        "accent": "#10b981",
        "files": [],
        "links": [],
        "docs": [],
        "actions": []
    });
    let wrapped = write_zip(
        "wrapped.zip",
        &[
            (
                "shared-role/identity.json",
                wrapped_def.to_string().as_bytes(),
            ),
            ("shared-role/agents.md", b"Stay concise."),
            ("__MACOSX/shared-role/._identity.json", b"appledouble"),
        ],
    );
    let imported = store.import_zip(&wrapped).unwrap();
    assert_eq!(imported.def.id, "shared-role");
    assert_eq!(imported.agents_md, "Stay concise.");

    type ZipEntries<'a> = &'a [(&'a str, &'a [u8])];
    let cases: &[(&str, ZipEntries<'_>, &str)] = &[
        (
            "missing_manifest.zip",
            &[("readme.txt", b"hello")],
            "missing identity.json",
        ),
        (
            "bad_version.zip",
            &[("identity.json", br#"{"version":99,"name":"Future"}"#)],
            "Unsupported Identity archive version",
        ),
        (
            "traversal.zip",
            &[(
                "identity.json",
                br#"{"version":1,"name":"Evil","files":[{"id":"1","name":"a.txt","storedName":"../escape.txt","size":1}]}"#,
            )],
            "Invalid file name",
        ),
        (
            "bad_url.zip",
            &[(
                "identity.json",
                br#"{"version":1,"name":"BadLink","links":[{"id":"1","url":"javascript:alert(1)"}]}"#,
            )],
            "http",
        ),
        (
            "missing_file.zip",
            &[(
                "identity.json",
                br#"{"version":1,"name":"Incomplete","files":[{"id":"1","name":"a.txt","storedName":"1-a.txt","size":4}]}"#,
            )],
            "Missing file resource",
        ),
    ];

    for (filename, entries, expected_err) in cases {
        let path = write_zip(filename, entries);
        let err = store.import_zip(&path).unwrap_err();
        assert!(
            err.to_lowercase().contains(&expected_err.to_lowercase()),
            "{filename}: expected error containing {expected_err:?}, got {err:?}"
        );
    }

    // Failed imports must leave no leftover folders in the store root.
    assert_eq!(store.list().unwrap().len(), 1);
}

#[test]
fn address_name_is_independent_of_the_title_and_can_be_cleared() {
    let (_tmp, store) = test_store();
    let id = store
        .create("Design Reviewer", None, None, None)
        .unwrap()
        .def
        .id;
    let address = |text, braces| store.addressed_identity(text, braces).map(|ctx| ctx.id);
    let patch =
        |name: &str| serde_json::from_value(serde_json::json!({"addressName": name})).unwrap();

    assert_eq!(
        address("Design Reviewer, check this", false),
        Some(id.clone())
    );
    store.update_meta(&id, patch("  Mira Chen  ")).unwrap();
    let row = store.list().unwrap().pop().unwrap();
    assert_eq!(row.address_name.as_deref(), Some("Mira Chen"));
    assert_eq!(row.name, "Design Reviewer");
    assert_eq!(address("Design Reviewer, check this", false), None);
    assert_eq!(address("{mira chen} check this", true), Some(id.clone()));
    let ctx = store
        .addressed_identity("Mira Chen, check this", false)
        .unwrap();
    assert_eq!(ctx.id, id);
    assert_eq!(ctx.name, "Design Reviewer");
    assert_eq!(ctx.address_name.as_deref(), Some("Mira Chen"));

    let copy = store.duplicate(&id).unwrap();
    assert!(copy.def.address_name.is_none());
    assert_eq!(
        address("{Design Reviewer Copy} check this", true),
        Some(copy.def.id)
    );
    assert_eq!(address("Mira Chen, check this", false), Some(id.clone()));

    store.update_meta(&id, patch("   ")).unwrap();
    assert_eq!(address("{Design Reviewer} check this", true), Some(id));
    assert_eq!(address("Mira Chen, check this", false), None);
}

#[test]
fn project_scope_round_trips_and_rejects_relative_paths() {
    let (_tmp, store) = test_store();
    store.create("Scoped", None, None, None).unwrap();
    let scope = |project: &str| MetaPatch {
        project: Some(project.into()),
        ..MetaPatch::default()
    };
    assert_eq!(store.list().unwrap()[0].project, "");
    let updated = store.update_meta("scoped", scope(" /work/app ")).unwrap();
    assert_eq!(updated.def.project, "/work/app");
    assert_eq!(store.list().unwrap()[0].project, "/work/app");
    assert!(store.update_meta("scoped", scope("work/app")).is_err());
    assert_eq!(store.list().unwrap()[0].project, "/work/app");
    store.update_meta("scoped", scope("")).unwrap();
    assert_eq!(store.list().unwrap()[0].project, "");
}

#[test]
fn files_links_docs_and_rpc_context_round_trip() {
    let (tmp, store) = test_store();
    let created = store.create("Stack Expert", None, None, None).unwrap();
    let id = &created.def.id;

    // Attach a fake PDF and a small markdown file
    let pdf_src = tmp.path().join("architecture.pdf");
    fs::write(&pdf_src, b"%PDF-1.7\nfake pdf bytes").unwrap();
    let pdf = store
        .import_file(id, &pdf_src, Some("Core system diagrams"))
        .unwrap();
    assert_eq!(pdf.kind, "pdf");

    let md = store
        .import_file_bytes(
            id,
            "conventions.md",
            b"# Naming\nUse snake_case.",
            Some("Style"),
        )
        .unwrap();
    assert_eq!(md.kind, "md");

    // Add a link and save fetched page content
    let link = store
        .add_link(
            id,
            "vuejs.org/guide",
            None,
            Some("Follow Composition API idioms"),
        )
        .unwrap();
    assert_eq!(link.meta.url, "https://vuejs.org/guide");
    store
        .save_link_fetch(
            id,
            &link.meta.id,
            Ok(fetch::FetchedPage {
                title: Some("Vue Guide".into()),
                content: "Use <script setup> for components.".into(),
            }),
        )
        .unwrap();

    // Add two docs, disable one
    let doc1 = store
        .add_doc(id, "Tauri IPC", Some("Desktop"), "Use invoke commands.")
        .unwrap();
    let doc2 = store
        .add_doc(id, "Draft Notes", Some("WIP"), "Should be excluded.")
        .unwrap();
    store
        .update_doc(
            id,
            &doc2.meta.id,
            DocPatch {
                enabled: Some(false),
                ..DocPatch::default()
            },
        )
        .unwrap();

    let rpc = store.build_rpc_context(id).unwrap();
    assert_eq!(rpc.id, "stack-expert");
    assert_eq!(rpc.files.len(), 2);
    assert!(rpc.files[0].excerpt.is_none()); // PDF is read via `read`, not inlined as text
    assert!(
        rpc.files[1]
            .excerpt
            .as_deref()
            .unwrap()
            .contains("snake_case")
    );
    assert_eq!(rpc.links.len(), 1);
    assert_eq!(rpc.links[0].title.as_deref(), Some("Vue Guide"));
    assert!(rpc.links[0].cache_path.is_some());
    assert_eq!(rpc.docs.len(), 1);
    assert_eq!(rpc.docs[0].title, doc1.meta.title);

    let turn = store.turn_sources(id).unwrap();
    let kinds: Vec<(&str, &str, bool)> = turn
        .sources
        .iter()
        .map(|s| (s.kind, s.label.as_str(), s.in_context))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("file", "architecture.pdf", false),
            ("file", "conventions.md", true),
            ("link", "vuejs.org/guide", true),
            ("doc", "Tauri IPC", true),
        ]
    );
    assert!(turn.sources[0].path.as_deref().unwrap().ends_with(".pdf"));
}

#[test]
fn busy_identity_keeps_inline_context_for_all_four_sources() {
    let (_tmp, store) = test_store();
    let identity = store.create("Full context", None, None, None).unwrap();
    let id = &identity.def.id;
    let alignment = "a".repeat(MAX_AGENTS_MD_BYTES);
    store
        .update_meta(
            id,
            MetaPatch {
                agents_md: Some(alignment.clone()),
                ..MetaPatch::default()
            },
        )
        .unwrap();
    store
        .import_file_bytes(id, "guide.md", b"File signal", None)
        .unwrap();
    for n in 0..MAX_LINKS {
        let link = store
            .add_link(id, &format!("https://example.com/{n}"), None, None)
            .unwrap();
        store
            .save_link_fetch(
                id,
                &link.meta.id,
                Ok(fetch::FetchedPage {
                    title: None,
                    content: format!("Link signal {n}\n{}", "é".repeat(MAX_RPC_ITEM_BYTES)),
                }),
            )
            .unwrap();
    }
    store
        .add_doc(id, "Protocol", None, "Documentation signal")
        .unwrap();

    let rpc = store.build_rpc_context(id).unwrap();
    assert_eq!(rpc.agents_md.as_deref(), Some(alignment.as_str()));
    assert_eq!(rpc.files[0].excerpt.as_deref(), Some("File signal"));
    assert_eq!(rpc.docs[0].content, "Documentation signal");
    assert!(rpc.links.iter().enumerate().all(|(n, link)| {
        link.cache_path.is_some()
            && link
                .content
                .as_ref()
                .is_some_and(|text| text.starts_with(&format!("Link signal {n}\n")))
    }));
    let bytes = rpc.agents_md.unwrap().len()
        + rpc.files[0].excerpt.as_ref().unwrap().len()
        + rpc
            .links
            .iter()
            .map(|link| link.content.as_ref().unwrap().len())
            .sum::<usize>()
        + rpc.docs[0].content.len();
    assert!(bytes <= MAX_RPC_TOTAL_BYTES);
}

#[test]
fn link_excerpt_deduplicates_prose_without_mutating_the_snapshot() {
    let (_tmp, store) = test_store();
    let identity = store.create("Link excerpts", None, None, None).unwrap();
    let id = &identity.def.id;
    let link = store.add_link(id, "example.com", None, None).unwrap();
    let prose = "A detailed paragraph explaining the source material. ".repeat(4);
    let content = format!("{prose}\n{prose}\n```text\n{prose}\n{prose}\n```");
    store
        .save_link_fetch(
            id,
            &link.meta.id,
            Ok(fetch::FetchedPage {
                title: None,
                content: content.clone(),
            }),
        )
        .unwrap();
    let rpc = store.build_rpc_context(id).unwrap();
    let excerpt = rpc.links[0].content.as_deref().unwrap();
    assert_eq!(excerpt.matches(prose.trim()).count(), 3);
    assert_eq!(
        fs::read_to_string(rpc.links[0].cache_path.as_ref().unwrap()).unwrap(),
        content
    );
}

#[test]
fn html_extractor_strips_scripts_styles_and_decodes_entities() {
    let html = r#"
        <html>
          <head><title>Dial &amp; Docs</title><style>body { color: red; }</style></head>
          <body>
            <script>alert("no")</script>
            <nav>Site navigation</nav>
            <h1>Getting Started</h1>
            <p>Use <code>dial rpc</code> &mdash; fast &amp; clean.</p>
            <ul><li>First item</li><li>Second item</li></ul>
            <footer>Site footer</footer>
          </body>
        </html>
        Trailing text <
    "#;
    let page = fetch::extract_html(html);
    assert_eq!(page.title.as_deref(), Some("Dial & Docs"));
    assert!(page.content.contains("# Getting Started"));
    assert!(page.content.contains("dial rpc — fast & clean."));
    assert!(page.content.contains("- First item"));
    assert!(!page.content.contains("alert"));
    assert!(!page.content.contains("color: red"));
    assert!(!page.content.contains("Site navigation"));
    assert!(!page.content.contains("Site footer"));
    assert!(page.content.contains("Trailing text <"));
}

#[test]
fn html_extractor_keeps_the_first_article_and_skips_related_posts() {
    let body: String = (0..40)
        .map(|n| format!("<p>Paragraph {n} explains the source material in detail.</p>"))
        .collect();
    let html = format!(
        "<html><body><header><a>Courses</a></header><main>\
         <article><h1>Main post</h1><section><article><p>Nested quote</p></article></section>{body}</article>\
         <article><h2>Related post</h2><p>A short teaser for another post.</p></article></main><footer>Footer</footer></body></html>"
    );
    let page = fetch::extract_html(&html);
    assert!(page.content.starts_with("# Main post"));
    assert!(page.content.contains("Nested quote"));
    assert!(!page.content.contains("Related post"));
    assert!(!page.content.contains("Courses"));
    assert_eq!(
        page.content.matches("explains the source material").count(),
        40
    );

    // A teaser card that holds little of main's text loses to main.
    let html = format!(
        "<main><article><p>{}</p></article><h1>Post</h1>{body}</main>",
        "Teaser text for a card. ".repeat(25)
    );
    assert!(fetch::extract_html(&html).content.contains("# Post"));
}

#[test]
fn reference_cleanup_removes_saved_page_chrome_but_keeps_code() {
    let footer = "Courses\n\n- UX Design\n\n- UI Design\nAbout us\n\n- Blog\n\n- Contact us";
    let text = format!(
        "- Courses\n\n-\n\n- Professional diplomas\n- Blog\n- About\n- Login\n&times;\n\
         # Title\nIntro paragraph that is long enough to count as prose.\n\
         ```\nsame line in code\nsame line in code\n```\n\
         ## Repeated heading section\nIntro paragraph that is long enough to count as prose.\n\
         {footer}\n{footer}\n; ?>"
    );
    let cleaned = fetch::clean_reference_text(&text);
    assert!(cleaned.starts_with("# Title"), "{cleaned}");
    assert_eq!(cleaned.matches("Intro paragraph").count(), 1);
    assert_eq!(cleaned.matches("same line in code").count(), 2);
    assert_eq!(cleaned.matches("- UX Design").count(), 1);
    assert!(!cleaned.contains("; ?>") && !cleaned.contains("&times;"));
}

#[test]
fn url_normalizer_accepts_http_https_and_rejects_non_web_schemes() {
    assert_eq!(
        fetch::normalize_url("docs.rs/serde").unwrap(),
        "https://docs.rs/serde"
    );
    assert_eq!(
        fetch::normalize_url("http://localhost:3000/docs").unwrap(),
        "http://localhost:3000/docs"
    );
    assert!(fetch::normalize_url("file:///etc/passwd").is_err());
    assert!(fetch::normalize_url("javascript:alert(1)").is_err());
}
