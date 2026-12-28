use super::*;

struct Fixture {
    _home: tempfile::TempDir,
    project: tempfile::TempDir,
    layout: Layout,
    index: Index,
}

impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let layout = Layout::with_user_dir(project.path(), home.path().join("state")).unwrap();
        let index = Index::open(&layout).unwrap();
        let fixture = Self {
            _home: home,
            project,
            layout,
            index,
        };
        for (path, text) in files {
            fixture.write(path, text);
        }
        fixture.refresh();
        fixture
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.project.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn refresh(&self) -> Synced {
        self.index
            .refresh(
                &Workspace::new(self.project.path()).unwrap(),
                &AtomicBool::new(false),
            )
            .unwrap()
    }
    fn impact(&self) -> String {
        self.index.edit_impact(3000, &|| false).unwrap().0
    }
}

const QUEUE: &str =
    "/// Waits between attempts.\npub fn backoff(n: u32) -> u32 { n }\npub fn idle() {}\n";
const WORKER: &str = "use crate::queue::backoff;\nfn run() {\n    backoff(1);\n}\n";

#[test]
fn refresh_rereads_only_changed_files_and_drops_missing_ones() {
    let fixture = Fixture::new(&[("src/queue.rs", QUEUE), ("src/worker.rs", WORKER)]);
    let settled = fixture.refresh();
    assert_eq!(
        (settled.indexed, settled.reused, settled.complete),
        (0, 2, true)
    );
    fixture.write("src/worker.rs", "fn run() {}\n");
    fs::remove_file(fixture.project.path().join("src/queue.rs")).unwrap();
    let changed = fixture.refresh();
    assert_eq!(
        (changed.indexed, changed.reused, changed.removed),
        (1, 0, 1)
    );
    assert!(
        fixture
            .index
            .search("backoff", "", 5, 2000)
            .unwrap()
            .is_empty()
    );
    // Rows survive a restart.
    let reopened = Index::open(&fixture.layout).unwrap();
    assert!(
        reopened
            .search("run", "", 5, 2000)
            .unwrap()
            .contains("src/worker.rs:1-1")
    );
}

#[test]
fn an_older_database_is_rebuilt() {
    let fixture = Fixture::new(&[("a.rs", QUEUE)]);
    fixture
        .index
        .conn
        .lock()
        .pragma_update(None, "user_version", 0)
        .unwrap();
    let reopened = Index::open(&fixture.layout).unwrap();
    assert!(!reopened.complete().unwrap());
    assert!(reopened.stored("a.rs").unwrap().symbols.is_empty());
}

#[test]
fn search_finds_declarations_by_comment_words_and_names_their_users() {
    let fixture = Fixture::new(&[("src/queue.rs", QUEUE), ("src/worker.rs", WORKER)]);
    let found = fixture
        .index
        .search("waiting between attempts", "", 5, 2000)
        .unwrap();
    assert!(
        found.contains("src/queue.rs:2-2 function backoff"),
        "{found}"
    );
    assert!(found.contains("[used in 1 file: src/worker.rs]"), "{found}");
    assert!(
        fixture
            .index
            .search("backoff", "docs", 5, 2000)
            .unwrap()
            .is_empty()
    );
    assert!(
        fixture
            .index
            .search("unrelated phrase entirely", "", 5, 2000)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_edit_reports_users_of_what_it_changed_until_delivered() {
    let fixture = Fixture::new(&[
        ("src/queue.rs", QUEUE),
        ("src/worker.rs", WORKER),
        ("tests/queue.rs", "fn waits() {\n    backoff(2);\n}\n"),
    ]);
    let path = vec!["src/queue.rs".to_owned()];
    fixture.write("src/queue.rs", &QUEUE.replace("n: u32", "n: u64"));
    fixture.index.edited(&path);
    // A refresh that wins the race must not swallow the comparison.
    fixture.refresh();
    let report = fixture.impact();
    assert!(
        report.contains("- backoff (src/queue.rs) signature changed: used in 2 files"),
        "{report}"
    );
    assert!(
        report.contains("    src/worker.rs:3 in run, 1\n"),
        "{report}"
    );
    assert!(
        report.contains("    test tests/queue.rs:2 in waits\n"),
        "{report}"
    );
    assert!(!report.contains("idle"), "{report}");
    // Not delivered: a cancelled or superseded hint is reported again, combined with new edits.
    fixture.write("src/queue.rs", "pub fn idle() {}\n");
    fixture.index.edited(&path);
    assert!(
        fixture
            .impact()
            .contains("removed or renamed: used in 2 files")
    );
    fixture.index.delivered(&path);
    assert!(fixture.impact().is_empty());
}

#[test]
fn comment_only_and_unused_changes_report_nothing() {
    let fixture = Fixture::new(&[("src/queue.rs", QUEUE), ("src/worker.rs", WORKER)]);
    let edited = QUEUE
        .replace("Waits", "Sleeps")
        .replace("idle() {}", "idle() { stop() }");
    fixture.write("src/queue.rs", &edited);
    fixture.index.edited(&["src/queue.rs".into()]);
    assert_eq!(fixture.impact(), "");
}

#[test]
fn users_of_a_common_name_must_also_name_its_owner() {
    let fixture = Fixture::new(&[
        ("a.rs", "struct Queue;\nimpl Queue { fn build() {} }\n"),
        ("b.rs", "struct Stack;\nimpl Stack { fn build() {} }\n"),
        ("uses_a.rs", "fn one() { Queue::build(); }\n"),
        ("uses_b.rs", "fn two() { Stack::build(); }\n"),
        ("other.py", "build()\n"),
    ]);
    let report = fixture
        .index
        .users(Some("Queue::build"), &[], 3000)
        .unwrap();
    assert!(report.contains("uses_a.rs:1 in one"), "{report}");
    assert!(!report.contains("uses_b.rs"), "{report}");
    assert!(report.contains("1 more use this common name"), "{report}");
    assert!(!report.contains("other.py"), "{report}");
}

#[test]
fn a_private_rust_item_is_used_only_below_its_own_module() {
    let fixture = Fixture::new(&[
        (
            "src/a.rs",
            "mod tests;\nfn check() {}\nfn go() { check(); }\n",
        ),
        ("src/a/tests.rs", "fn covers() { check(); }\n"),
        ("src/b.rs", "pub fn check() {}\nfn a() { check(); }\n"),
    ]);
    let found = fixture
        .index
        .users(None, &["src/a.rs".into()], 3000)
        .unwrap();
    assert!(found.contains("test src/a/tests.rs:1 in covers"), "{found}");
    assert!(!found.contains("src/b.rs"), "{found}");
}

#[test]
fn uses_beside_the_owner_come_before_incidental_ones() {
    let fixture = Fixture::new(&[
        ("a.rs", "struct Queue;\nimpl Queue { fn build() {} }\n"),
        ("b.rs", "struct Stack;\nimpl Stack { fn build() {} }\n"),
        ("m.rs", "fn one(q: Queue) {\n    other.build();\n}\n"),
        ("z.rs", "fn two() { Queue::build(); }\n"),
    ]);
    let found = fixture
        .index
        .users(Some("Queue::build"), &[], 3000)
        .unwrap();
    assert!(
        found.find("z.rs").unwrap() < found.find("m.rs").unwrap(),
        "{found}"
    );
}

#[test]
fn results_follow_files_changed_outside_dial() {
    let fixture = Fixture::new(&[("src/queue.rs", QUEUE), ("src/worker.rs", WORKER)]);
    fixture.write("src/worker.rs", &format!("// moved down\n\n{WORKER}"));
    let report = fixture
        .index
        .users(None, &["src/queue.rs".into()], 3000)
        .unwrap();
    assert!(report.contains("src/worker.rs:5 in run, 3"), "{report}");
}

#[test]
fn ignored_files_never_enter_the_index() {
    let fixture = Fixture::new(&[(".gitignore", "secret.rs\n"), ("a.rs", QUEUE)]);
    fixture.write("secret.rs", "fn hidden_thing() {}\n");
    fixture.index.edited(&["secret.rs".into()]);
    fixture.impact();
    fixture.refresh();
    assert!(
        fixture
            .index
            .search("hidden_thing", "", 5, 2000)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn unused_lists_only_unreferenced_code_with_the_evidence_against_it() {
    let fixture = Fixture::new(&[
        (
            "src/queue.rs",
            "pub fn called() {}\npub fn dead() {}\nfn looping(n: u32) { looping(n) }\npub fn tested() {}\npub fn from_view() {}\nfn fallback() -> u32 { 1 }\nstruct Limits {\n    #[serde(default = \"fallback\")]\n    size: u32,\n}\nfn load() -> Limits { load_inner() }\n",
        ),
        (
            "src/worker.rs",
            "#[test]\nfn checks() { called(); load(); }\n",
        ),
        ("tests/queue.rs", "fn uses() { tested(); }\n"),
        ("src/App.vue", "<button @click=\"from_view\" />\n"),
        ("lib/other.rs", "pub fn elsewhere() {}\n"),
    ]);
    let ws = Workspace::new(fixture.project.path()).unwrap();
    let report = |scopes: &[&str]| {
        let scopes: Vec<String> = scopes.iter().map(ToString::to_string).collect();
        fixture.index.unused(&ws, &scopes, 6000).unwrap()
    };
    let all = report(&[]);
    let (none, tests) = all.split_once("Used only by tests (1):").unwrap();
    assert!(none.contains("No use found (4):"), "{all}");
    for row in [
        "src/queue.rs:2-2 function dead (public)\n",
        "src/queue.rs:3-3 function looping\n",
        "function from_view (public); name also in text at src/App.vue:1\n",
        "lib/other.rs:1-1 function elsewhere",
    ] {
        assert!(none.contains(row), "{row}: {all}");
    }
    assert!(tests.contains("function tested (public)\n"), "{all}");
    for used in ["called", "fallback", "Limits", "checks"] {
        assert!(!all.contains(&format!(" {used}")), "{used}: {all}");
    }
    assert!(all.contains("1 declarations were not judged"), "{all}");

    let scoped = report(&["./src/"]);
    assert!(
        scoped.contains("dead") && !scoped.contains("elsewhere"),
        "{scoped}"
    );
    assert!(
        fixture
            .index
            .unused(&ws, &["missing".into()], 6000)
            .is_err()
    );

    // A caller written since the last refresh counts.
    fixture.write("src/new.rs", "fn main() { dead(); }\n");
    assert!(!report(&[]).contains("function dead"));
}

#[test]
fn a_long_unused_report_stays_in_budget_and_counts_the_rest() {
    let source: String = (0..200)
        .map(|n| format!("fn orphan_{n}() {{}}\n"))
        .collect();
    let fixture = Fixture::new(&[("src/a.rs", &source)]);
    let ws = Workspace::new(fixture.project.path()).unwrap();
    let report = fixture.index.unused(&ws, &[], 2000).unwrap();
    assert!(report.len() <= 2000, "{}", report.len());
    let shown = report.matches("function orphan_").count();
    assert!(
        shown > 0 && report.contains(&format!("{} more not listed", 200 - shown)),
        "{report}"
    );
}

#[test]
fn ranked_search_and_the_impact_action_use_the_index() {
    let fixture = Fixture::new(&[("src/queue.rs", QUEUE), ("src/worker.rs", WORKER)]);
    let cache = Arc::new(super::super::Codebase::open(&fixture.layout).unwrap());
    let plain = Workspace::new(fixture.project.path()).unwrap();
    let ws = plain.clone().with_symbols(&cache);
    let config = crate::config::Config::default();
    let call = |ws: &Workspace, args: serde_json::Value| {
        let tool = super::super::tool(cache.clone(), "session".into());
        let output = tool.call(
            &crate::tools::integrations::ext::ToolContext {
                workspace: ws,
                config: &config,
                mutation_authorizer: None,
                confirm: None,
            },
            &args,
        );
        assert!(!output.is_error, "{}", output.text);
        output.text
    };
    let query = serde_json::json!({"query": "waits between attempts"});
    let found = navigation::find(&ws, &query).unwrap();
    assert!(found.contains("function backoff"), "{found}");
    assert!(
        !navigation::find(&plain, &query)
            .unwrap()
            .contains("Matching declarations")
    );
    for args in [
        serde_json::json!({"action": "impact", "query": "backoff"}),
        serde_json::json!({"action": "impact", "sources": ["src/queue.rs"]}),
    ] {
        let text = call(&ws, args);
        assert!(text.contains("src/worker.rs:3 in run"), "{text}");
    }
    let text = call(
        &ws,
        serde_json::json!({"action": "unused", "sources": ["src"]}),
    );
    assert!(text.contains("src/queue.rs:3-3 function idle"), "{text}");
    assert!(!text.contains("function backoff"), "{text}");
}

#[test]
fn text_search_for_a_name_says_where_it_is_declared() {
    let many: String = (0..30)
        .map(|n| format!("fn call_{n}() {{ backoff({n}); }}\n"))
        .collect();
    let mut files = vec![
        ("src/queue.rs".to_owned(), QUEUE.to_owned()),
        ("src/worker.rs".to_owned(), WORKER.to_owned()),
        ("src/calls.rs".to_owned(), many),
    ];
    for n in 0..5 {
        files.push((
            format!("src/common_{n}.rs"),
            "pub fn common() {}\n".to_owned(),
        ));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let fixture = Fixture::new(&files);
    let cache = super::super::Codebase::open(&fixture.layout).unwrap();
    let plain = Workspace::new(fixture.project.path()).unwrap();
    let ws = plain.clone().with_symbols(&cache);
    let grep = |ws: &Workspace, args: serde_json::Value| {
        crate::tools::fs::search::grep_tool(ws, &args).unwrap()
    };
    let row = "src/queue.rs:2-2 function backoff";
    for (label, args, declared) in [
        (
            "capped result",
            serde_json::json!({"pattern": "backoff"}),
            true,
        ),
        (
            "call syntax",
            serde_json::json!({"pattern": "\\bbackoff\\("}),
            true,
        ),
        (
            "module path",
            serde_json::json!({"pattern": "queue::backoff"}),
            true,
        ),
        (
            "no match here",
            serde_json::json!({"pattern": "fn backoff", "path": "src/worker.rs"}),
            true,
        ),
        (
            "one of several",
            serde_json::json!({"pattern": "missing_name|backoff"}),
            true,
        ),
        (
            "already listed",
            serde_json::json!({"pattern": "fn backoff"}),
            false,
        ),
        (
            "prose",
            serde_json::json!({"pattern": "wait backoff"}),
            false,
        ),
        (
            "wildcards",
            serde_json::json!({"pattern": "back.*off"}),
            false,
        ),
        (
            "common name",
            serde_json::json!({"pattern": "common"}),
            false,
        ),
        (
            "counts",
            serde_json::json!({"pattern": "backoff", "output": "count"}),
            false,
        ),
    ] {
        let found = grep(&ws, args.clone());
        assert_eq!(found.contains(row), declared, "{label}: {found}");
        assert_eq!(found.contains("Declared in"), declared, "{label}: {found}");
        assert!(!grep(&plain, args).contains("Declared in"), "{label}");
    }
    // Rows follow the file as it is now, and an index being updated never holds up the search.
    fixture.write("src/queue.rs", &format!("\n\n{QUEUE}"));
    let query = serde_json::json!({"pattern": "backoff"});
    assert!(grep(&ws, query.clone()).contains("src/queue.rs:4-4 function backoff"));
    let index = cache.symbols().unwrap();
    let busy = index.conn.lock();
    assert!(!grep(&ws, query).contains("Declared in"));
    drop(busy);
}

/// `DIAL_SYMBOL_REPO=<path> cargo test --release … -- --ignored --nocapture measure_repository`
#[test]
#[ignore = "manual measurement over a real repository; no model calls"]
fn measure_repository() {
    let root = PathBuf::from(std::env::var("DIAL_SYMBOL_REPO").unwrap());
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(&root, home.path().join("state")).unwrap();
    let index = Index::open(&layout).unwrap();
    let ws = Workspace::new(&root).unwrap();
    let timed = |label: &str, work: &dyn Fn() -> String| {
        let start = std::time::Instant::now();
        let result = work();
        println!("== {label} [{:?}]\n{result}", start.elapsed());
    };
    let refresh = || format!("{:?}", index.refresh(&ws, &AtomicBool::new(false)).unwrap());
    timed("first build", &refresh);
    timed("unchanged", &refresh);
    let size = fs::metadata(layout.state_dir.join("symbols.sqlite3"))
        .unwrap()
        .len();
    println!("== database {} MiB", size / 1024 / 1024);
    timed("unused", &|| {
        let scopes = std::env::var("DIAL_SYMBOL_UNUSED").unwrap_or_default();
        let scopes: Vec<String> = scopes.split_terminator(';').map(str::to_owned).collect();
        index.unused(&ws, &scopes, 24_000).unwrap()
    });
    for query in std::env::var("DIAL_SYMBOL_QUERIES")
        .unwrap_or_default()
        .split(';')
    {
        timed(&format!("search {query}"), &|| {
            index.search(query, "", 6, 2048).unwrap()
        });
        timed(&format!("users {query}"), &|| {
            index.users(Some(query), &[], 3000).unwrap()
        });
    }
}
