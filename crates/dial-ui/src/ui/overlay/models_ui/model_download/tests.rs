use super::*;
use crate::stats::DecodeSpeed;
use crate::stats::local_models::{Improvement, Memory};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn row(label: &str) -> ModelRow {
    ModelRow {
        label: label.into(),
        path: format!("/models/{label}"),
        source: "test".into(),
        format: Some("MLX"),
        speed: DecodeSpeed::default(),
        memory: Memory {
            weights_bytes: None,
            resident_bytes: None,
            context_tokens: None,
            fit: Fit::Unknown,
        },
        improvement: Improvement {
            store: "no_store",
            store_dir: None,
            version: None,
            kind: None,
            adapter: None,
            last_gate: None,
            verified_turns: None,
            lora_min_examples: 24,
            new_turns: None,
            min_new_turns: 5,
            cooldown_secs: None,
            waiting: Some(vec!["no recorded turns for this model yet".into()]),
        },
    }
}

fn dashboard(models: Vec<ModelRow>) -> Dashboard {
    Dashboard {
        generated_ms: 0,
        memory_bytes: None,
        memory_source: "unknown",
        stats: "missing",
        models,
    }
}

fn text_of(lines: &[Line<'static>]) -> String {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn selection_pane(models: Vec<ModelRow>) -> ModelDownloads {
    let mut group = ModelDownloads::fixed(dashboard(models));
    group.focus = Focus::Results;
    group
}

#[test]
fn arrows_move_the_selection_within_the_list_and_escape_backs_out() {
    let keys = Keymap::defaults();
    let mut group = selection_pane(vec![row("a"), row("b")]);
    group.key(&key(KeyCode::Down), &keys);
    group.key(&key(KeyCode::Down), &keys);
    assert_eq!(group.cursor, 2, "suggestions precede installed models");
    assert!(matches!(group.current(), Some(Pick::Hit(2))));
    let last = group.picks().len() - 1;
    for _ in 0..=last {
        group.key(&key(KeyCode::Down), &keys);
    }
    assert_eq!(group.cursor, last, "the cursor stops at the last result");
    for _ in 1..last {
        group.key(&key(KeyCode::Up), &keys);
    }
    assert_eq!(group.cursor, 1);
    assert!(matches!(group.current(), Some(Pick::Hit(1))));
    group.key(&key(KeyCode::Up), &keys);
    assert_eq!(group.cursor, 0);
    assert_eq!(group.key(&key(KeyCode::Esc), &keys), Step::Back);
    group.paste("qwen");
    assert_eq!(group.key(&key(KeyCode::Esc), &keys), Step::Handled);
    assert!(group.query.is_empty(), "Esc clears a query first");
    assert_eq!(group.focus, Focus::Results);
    assert_eq!(group.key(&key(KeyCode::Esc), &keys), Step::Back);
}

#[test]
fn enter_on_an_installed_model_asks_for_it_as_the_main_model() {
    let keys = Keymap::defaults();
    let mut group = selection_pane(vec![row("a"), row("b")]);
    group.cursor = group
        .picks()
        .iter()
        .position(|pick| matches!(pick, Pick::Installed(1)))
        .unwrap();
    assert_eq!(
        group.key(&key(KeyCode::Enter), &keys),
        Step::UseModel("/models/b".into())
    );
    let mut empty = ModelDownloads::fixed(dashboard(Vec::new()));
    empty.focus = Focus::Results;
    assert_eq!(empty.key(&key(KeyCode::Enter), &keys), Step::Handled);
}

#[test]
fn typing_edits_the_query_and_never_starts_a_search_or_download() {
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(vec![row("a")]));
    assert!(group.curated && !group.hits.is_empty());
    for c in "qwen".chars() {
        group.key(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), &keys);
    }
    group.key(&key(KeyCode::Backspace), &keys);
    assert_eq!(group.query_text(), "qwe");
    assert!(group.idle_now(), "typing never starts a search or download");
}

#[test]
fn an_empty_query_shows_the_curated_list_for_the_chosen_format_without_network() {
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.key(&key(KeyCode::Up), &keys);
    group.key(&key(KeyCode::Enter), &keys);
    assert!(group.search.is_none());
    assert!(group.curated);
    group.key(&key(KeyCode::Tab), &keys);
    assert_eq!(group.shelf, Shelf::Hub(Family::Gguf));
    assert!(group.hits.iter().all(|hit| hit.family == Family::Gguf));
}

#[test]
fn opening_selects_a_visible_row_without_searching() {
    let keys = Keymap::defaults();
    let group = ModelDownloads::idle();
    assert_eq!(group.focus, Focus::Results);
    assert!(matches!(group.current(), Some(Pick::Hit(0))));
    assert!(group.idle_now());
    let shown = text_of(&group.body(100, 8, &Theme::dark()));
    assert!(shown.contains(&group.hits[0].repo), "{shown}");

    let mut installed = ModelDownloads::fixed(dashboard(vec![row("ready")]));
    assert!(matches!(installed.current(), Some(Pick::Hit(_))));
    installed.cursor = installed
        .picks()
        .iter()
        .position(|pick| matches!(pick, Pick::Installed(0)))
        .unwrap();
    assert_eq!(
        installed.key(&key(KeyCode::Enter), &keys),
        Step::UseModel("/models/ready".into())
    );
}

#[test]
fn short_panes_keep_the_first_model_visible_without_a_query() {
    let group = ModelDownloads::fixed(dashboard(Vec::new()));
    for height in 1..=5 {
        let lines = group.body(100, height, &Theme::dark());
        let shown = text_of(&lines);
        assert!(lines.len() <= height);
        assert!(
            shown.contains(&group.hits[0].repo),
            "height {height}: {shown}"
        );
    }
}

#[test]
fn clearing_query_restores_recommendations_and_ignores_old_responses() {
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.paste("x");
    let (tx, rx) = mpsc::channel();
    group.search = Some(rx);
    group.hits.clear();
    group.curated = false;
    tx.send(Ok(Vec::new())).unwrap();
    group.key(&key(KeyCode::Backspace), &keys);
    group.poll();
    assert_eq!(group.query_text(), "");
    assert!(group.curated);
    assert_eq!(group.hits, download::recommended(Family::Mlx));
    assert!(group.idle_now());
}

#[test]
fn completed_search_focuses_results_so_enter_selects_instead_of_searching_again() {
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.paste("qwen");
    let (tx, rx) = mpsc::channel();
    group.search = Some(rx);
    tx.send(Ok(download::recommended(Family::Mlx))).unwrap();
    group.poll();
    assert_eq!(group.focus, Focus::Results);
    assert!(matches!(group.current(), Some(Pick::Hit(0))));
    group.key(&key(KeyCode::Enter), &keys);
    assert!(group.message.contains("Downloads are unavailable"));
    assert!(group.idle_now(), "Enter must not start another search");
}

#[test]
fn enter_on_an_embedding_row_asks_for_its_setup() {
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.shelf = Shelf::Embedding;
    group.focus = Focus::Results;
    let first = embeddings::CATALOG[0].name;
    assert_eq!(
        group.key(&key(KeyCode::Enter), &keys),
        Step::SetupEmbedding(first.into())
    );
    assert_eq!(embeddings::setup_id(first), format!("embeddings:{first}"));
}

fn embedder(provider: &str, model: &str, available: bool) -> ModelEntry {
    ModelEntry {
        selection: ModelSelection::new(provider, model),
        label: model.into(),
        source: provider.into(),
        available,
        metadata: crate::llm::catalog::ModelMetadata {
            kind: crate::llm::catalog::ModelKind::Embedding,
            ..Default::default()
        },
    }
}

#[test]
fn discovered_embedding_models_lead_the_shelf_and_enter_assigns_them() {
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.shelf = Shelf::Embedding;
    group.focus = Focus::Results;
    let mut chat = embedder("ollama", "llama3:latest", true);
    chat.metadata.kind = crate::llm::catalog::ModelKind::Chat;
    group.set_embedding_models(&[
        embedder("ollama", "embeddinggemma:latest", true),
        chat,
        embedder("lm-studio", "text-embedding-qwen3", true),
        embedder("mlx", "/models/bge", false),
    ]);
    let shown = text_of(&group.body(120, 30, &Theme::dark()));
    assert!(shown.contains("ollama/embeddinggemma:latest"), "{shown}");
    assert!(shown.contains("lm-studio/text-embedding-qwen3"), "{shown}");
    assert!(shown.contains("not served"), "{shown}");
    assert!(!shown.contains("llama3"), "chat models stay off the shelf");
    assert!(
        !group
            .catalog_rows()
            .iter()
            .any(|m| m.name == "embeddinggemma"),
        "a curated model already served by Ollama is listed once"
    );
    assert_eq!(
        group.key(&key(KeyCode::Enter), &keys),
        Step::UseEmbedding(ModelSelection::new("ollama", "embeddinggemma:latest"))
    );
    group.cursor = 2;
    assert_eq!(group.key(&key(KeyCode::Enter), &keys), Step::Handled);
    assert!(group.message.contains("cannot be assigned yet"));
    group.cursor = 3;
    assert!(matches!(group.current(), Some(Pick::Embedding(_))));
}

#[test]
fn duplicate_confirm_preserves_live_transfer_and_cancellation_takes_priority() {
    let mut group = selection_pane(vec![]);
    let (cancel, _done) = group.fake_download("org/transfer");
    let Some(Task::Download(download)) = &mut group.task else {
        unreachable!()
    };
    download.expected = 2048;
    download.last = "weights: 55%".into();
    group.confirm();
    let status = group.status_text();
    assert!(
        status.contains("55%") && status.contains("selected"),
        "{status}"
    );
    group.escape();
    assert!(cancel.load(Ordering::SeqCst));
    assert!(!group.status_text().contains("55%"));
}

#[test]
fn escape_cancels_a_running_download_before_it_closes_the_panel() {
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(vec![row("a")]));
    let (cancel, _done) = group.fake_download("org/model");
    assert_eq!(group.key(&key(KeyCode::Esc), &keys), Step::Handled);
    assert!(cancel.load(Ordering::SeqCst), "Esc sets the cancel flag");
    assert!(group.message.contains("Cancelling"), "{}", group.message);
    assert!(
        group.task.is_some(),
        "the worker reports the outcome itself"
    );
    group.task = None;
    assert_eq!(group.key(&key(KeyCode::Esc), &keys), Step::Back);
}

#[test]
fn a_finished_download_reports_its_result_and_keeps_the_group_usable() {
    let mut group = ModelDownloads::fixed(dashboard(vec![row("a")]));
    let (_cancel, done) = group.fake_download("org/model");
    done.send(Err("download cancelled".to_owned())).unwrap();
    group.poll();
    assert!(group.task.is_none());
    assert!(group.message.contains("failed"), "{}", group.message);
    assert!(
        group.message.contains("download cancelled"),
        "{}",
        group.message
    );
    assert!(!group.take_rescan());
}

#[test]
fn a_finished_download_asks_for_a_rescan_once() {
    let mut group = ModelDownloads::fixed(dashboard(vec![row("a")]));
    let (_cancel, done) = group.fake_download("org/model");
    done.send(Ok("/no/such/path".to_owned())).unwrap();
    group.poll();
    assert!(
        !group.status_text().contains("Enter"),
        "{}",
        group.status_text()
    );
    assert_eq!(group.focus, Focus::Query);
    assert!(group.take_rescan());
    assert!(!group.take_rescan());
}

#[test]
fn releasing_the_final_session_owner_cancels_a_download() {
    let session = ModelDownloads::idle().into_shared();
    let view = session.clone();
    let (cancel, _done) = session.borrow_mut().fake_download("org/model");
    drop(view);
    assert!(!cancel.load(Ordering::SeqCst));
    drop(session);
    assert!(cancel.load(Ordering::SeqCst));
}

#[test]
fn hidden_session_downloads_retain_bounded_failure_evidence_without_starting_work() {
    let session = ModelDownloads::idle().into_shared();
    let view = session.clone();
    let (_cancel, done) = session.borrow_mut().fake_download("org/model");
    drop(view);
    assert!(session.borrow().last_failure().is_none());
    done.send(Err("é".repeat(4096))).unwrap();
    session.borrow_mut().poll();
    let failure = session.borrow().last_failure().cloned().unwrap();
    assert_eq!(failure.repo, "org/model");
    assert_eq!(failure.detail.chars().count(), 2048);
    assert!(session.borrow().task.is_none());
    session.borrow_mut().poll();
    assert_eq!(session.borrow().last_failure(), Some(&failure));
    assert!(!session.borrow_mut().take_rescan());
}

#[test]
fn hidden_success_keeps_session_ownership_and_rescans_once_from_a_reopened_view() {
    let session = ModelDownloads::idle().into_shared();
    let view = session.clone();
    let (cancel, done) = view.borrow_mut().fake_download("org/model");
    drop(view);
    assert!(
        !cancel.load(Ordering::SeqCst),
        "closing a view is not cancellation"
    );
    done.send(Ok("/no/such/path".to_owned())).unwrap();
    session.borrow_mut().poll();
    assert!(session.borrow().task.is_none());
    assert!(session.borrow().last_failure().is_none());
    let reopened = session.clone();
    assert!(
        reopened.borrow_mut().take_rescan(),
        "hidden success survives until observed"
    );
    assert!(
        !session.borrow_mut().take_rescan(),
        "the shared owner consumes completion exactly once"
    );
    assert!(
        !cancel.load(Ordering::SeqCst),
        "completed work is not cancelled when a view changes"
    );
}

#[test]
fn task_error_and_disconnect_are_observed_but_cancellation_and_pending_are_not_failures() {
    for (disconnect, cancelled) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut group = ModelDownloads::idle();
        let (cancel, done) = group.fake_download("org/model");
        group.poll();
        assert!(group.last_failure().is_none());
        cancel.store(cancelled, Ordering::SeqCst);
        if !disconnect {
            done.send(Err("fixture error".into())).unwrap();
        }
        drop(done);
        group.poll();
        assert_eq!(group.last_failure().is_some(), !cancelled);
        assert!(group.task.is_none());
    }
    for disconnected in [false, true] {
        let mut group = ModelDownloads::idle();
        let (send, rx) = mpsc::channel();
        group.task = Some(Task::Inspect {
            repo: "org/listing".into(),
            family: Family::Mlx,
            rx,
        });
        if !disconnected {
            send.send(Err("fixture listing error".into())).unwrap();
        }
        drop(send);
        group.poll();
        assert_eq!(group.last_failure().unwrap().repo, "org/listing");
        assert!(group.task.is_none());
    }
}

#[test]
fn same_model_accepts_a_file_inside_the_listed_directory() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("snapshot");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("m-Q4.gguf");
    std::fs::write(&file, b"x").unwrap();
    let other = temp.path().join("other");
    std::fs::create_dir(&other).unwrap();
    assert!(same_model(&dir.to_string_lossy(), &file.to_string_lossy()));
    assert!(same_model(&dir.to_string_lossy(), &dir.to_string_lossy()));
    assert!(!same_model(
        &other.to_string_lossy(),
        &file.to_string_lossy()
    ));
}

#[test]
fn unknown_sources_render_as_unknown_not_as_numbers() {
    let mut group = selection_pane(vec![row("mlx-model")]);
    group.cursor = group
        .picks()
        .iter()
        .position(|pick| matches!(pick, Pick::Installed(0)))
        .unwrap();
    let theme = Theme::dark();
    let shown = text_of(&group.body(120, 30, &theme));
    assert!(shown.contains("stats missing"), "{shown}");
    let line = shown
        .lines()
        .find(|line| line.contains("mlx-model"))
        .unwrap_or_default();
    assert!(
        line.contains("[MLX]") && line.contains("e2e unknown") && line.contains("fit unknown"),
        "{shown}"
    );
    let (_, about) = group.detail(&theme, &Keymap::defaults());
    let about = text_of(&[Line::from(about)]);
    assert!(about.contains("unknown (stats unavailable)"), "{about}");
    assert!(
        about.contains("no recorded turns for this model yet"),
        "{about}"
    );
}

#[test]
fn installed_speed_is_labelled_end_to_end_and_keeps_its_columns() {
    let mut model = row("mlx-model");
    model.speed = crate::stats::speed_summary(&[40.0, 42.0, 44.0]);
    let theme = Theme::dark();
    let line: String = list_spans(&model, &theme, 120)
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(line.contains("42.0 tok/s e2e"), "{line}");
    assert!(!line.contains("decode"), "{line}");
    assert!(
        line.contains("[MLX]") && line.contains("fit unknown"),
        "{line}"
    );
}

#[test]
fn an_empty_or_tiny_dashboard_draws_without_panicking() {
    let theme = Theme::dark();
    let empty = ModelDownloads::fixed(dashboard(Vec::new()));
    assert!(text_of(&empty.body(80, 24, &theme)).contains("None downloaded in MLX yet"));
    let tiny = ModelDownloads::fixed(dashboard(vec![row("a"), row("b"), row("c")]));
    assert!(!tiny.body(40, 4, &theme).is_empty());
}

#[test]
fn the_list_keeps_a_row_on_short_panels() {
    let theme = Theme::dark();
    let group = selection_pane(vec![row("alpha"), row("beta")]);
    for height in [4, 8, 12, 13] {
        let lines = group.body(80, height, &theme);
        assert!(
            text_of(&lines).contains(&group.hits[0].repo),
            "height {height}"
        );
        assert!(lines.len() <= height, "height {height}");
    }
}

#[test]
fn the_fit_verdict_survives_narrow_rows() {
    let theme = Theme::dark();
    let mut long = row("a-very-long-model-name-that-would-crowd-out-the-verdict");
    long.memory.fit = Fit::WontFit;
    let group = selection_pane(vec![long]);
    for width in [48, 60, 80] {
        let lines = group.body(width, 20, &theme);
        let shown = text_of(&lines);
        let line = shown
            .lines()
            .find(|line| line.contains("[MLX]"))
            .unwrap_or_else(|| panic!("installed row missing at width {width}: {shown}"));
        assert!(line.contains("will not fit"), "{width}: {line}");
        assert!(text::width(line) <= width, "{width}: {line}");
    }
}

#[test]
fn find_view_shows_results_with_counts_and_a_list_files_footer() {
    let theme = Theme::dark();
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.focus = Focus::Results;
    group.curated = false;
    group.hits = vec![Hit {
        repo: "mlx-community/Qwen3-4B-4bit".into(),
        family: Family::Mlx,
        downloads: Some(12_345),
        likes: Some(7),
        created_at: Some("2025-01-01T00:00:00.000Z".into()),
        size_bytes: Some(3 << 30),
        parameters: None,
    }];
    let shown = text_of(&group.body(100, 20, &theme));
    assert!(shown.contains("Qwen3-4B-4bit"), "{shown}");
    assert!(shown.contains("4B"), "{shown}");
    assert!(shown.contains("12.3k"), "{shown}");
    assert!(shown.contains("3.0 GiB"), "{shown}");
    assert!(shown.contains("published"), "{shown}");
    assert!(
        group
            .footer(&keys)
            .iter()
            .any(|hint| hint.contains("list files"))
    );
}

#[test]
fn quantization_picker_lists_each_choice_with_its_size() {
    let theme = Theme::dark();
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.picker = Some(Picker {
        repo: "org/gguf".into(),
        quants: vec![
            Quant {
                label: "m-Q4_K_M".into(),
                files: vec!["m-Q4_K_M.gguf".into()],
                bytes: 2 << 30,
            },
            Quant {
                label: "m-Q8_0".into(),
                files: vec!["m-Q8_0.gguf".into(), "mmproj.gguf".into()],
                bytes: 512 << 20,
            },
        ],
        cursor: 0,
    });
    let shown = text_of(&group.body(90, 20, &theme));
    assert!(shown.contains("m-Q4_K_M"), "{shown}");
    assert!(shown.contains("2.0 GiB"), "{shown}");
    assert!(shown.contains("512.0 MiB"), "{shown}");
    assert!(shown.contains("2 files"), "{shown}");
}

#[test]
fn missing_gguf_client_opens_setup_review_instead_of_downloading() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().join("dial")).unwrap();
    let uv = crate::setup::deps::install_dir(&layout.user_dir, "uv")
        .join(crate::setup::deps::prebuilt::UV.binary);
    std::fs::create_dir_all(uv.parent().unwrap()).unwrap();
    std::fs::write(uv, []).unwrap();
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.source = Some(Source {
        layout,
        settings: Settings::from_config(&Default::default()),
        python: home.path().join("missing"),
        program_dirs: Vec::new(),
    });
    group.finish_inspect("org/gguf".into(), Family::Gguf, &[("q4.gguf".into(), 2048)]);
    assert_eq!(
        group.key(&key(KeyCode::Enter), &Keymap::defaults()),
        Step::ReviewSetup(download::HUB_HELPER)
    );
    assert!(group.task.is_none());
    assert!(group.has_picker());
}

#[test]
fn window_and_size_helpers_keep_the_cursor_visible_and_read_plainly() {
    assert_eq!(window_start(0, 3), 0);
    assert_eq!(window_start(2, 3), 0);
    assert_eq!(window_start(5, 3), 3);
    assert_eq!(compact(None), "n/a");
    assert_eq!(compact(Some(812)), "812");
    assert_eq!(compact(Some(34_500)), "34.5k");
    assert_eq!(compact(Some(1_200_000)), "1.2M");
}

#[test]
fn shelves_cycle_through_mlx_gguf_memory_embeddings_and_curated_both_ways() {
    assert_eq!(Shelf::Hub(Family::Mlx).next(), Shelf::Hub(Family::Gguf));
    assert_eq!(Shelf::Hub(Family::Gguf).next(), Shelf::Memory);
    assert_eq!(Shelf::Memory.next(), Shelf::Images);
    assert_eq!(Shelf::Images.next(), Shelf::EmbeddingHub);
    assert_eq!(Shelf::EmbeddingHub.next(), Shelf::Embedding);
    assert_eq!(Shelf::Embedding.next(), Shelf::Hub(Family::Mlx));
    assert_eq!(Shelf::Hub(Family::Mlx).prev(), Shelf::Embedding);
    assert_eq!(Shelf::Embedding.prev(), Shelf::EmbeddingHub);
    assert_eq!(Shelf::EmbeddingHub.prev(), Shelf::Images);
    assert_eq!(Shelf::Images.prev(), Shelf::Memory);
    assert_eq!(Shelf::Memory.prev(), Shelf::Hub(Family::Gguf));
}

#[test]
fn arrows_cycle_shelves_and_preserve_navigation_focus() {
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    let keys = Keymap::defaults();
    for shelf in [
        Shelf::Hub(Family::Gguf),
        Shelf::Memory,
        Shelf::Images,
        Shelf::EmbeddingHub,
        Shelf::Embedding,
        Shelf::Hub(Family::Mlx),
    ] {
        assert_eq!(group.key(&key(KeyCode::Right), &keys), Step::Handled);
        assert_eq!(group.shelf, shelf);
        assert_eq!(group.focus, Focus::Results);
    }
    group.key(&key(KeyCode::Left), &keys);
    assert_eq!(group.shelf, Shelf::Embedding);
    group.key(&key(KeyCode::BackTab), &keys);
    assert_eq!(group.shelf, Shelf::EmbeddingHub);
}

#[test]
fn memory_shelf_offers_small_curated_models_and_every_installed_format_without_network() {
    let keys = Keymap::defaults();
    let mut gguf = row("small-gguf");
    gguf.format = Some("GGUF");
    let mut group = ModelDownloads::fixed(dashboard(vec![row("small-mlx"), gguf]));
    group.show_memory();
    assert_eq!(group.shelf, Shelf::Memory);
    assert!(
        group.search.is_none(),
        "the Memory shelf never browses on its own"
    );
    assert!(group.curated);
    assert_eq!(
        group.hits,
        download::recommended_memory(download::default_family())
    );
    assert_eq!(
        group.installed_rows(),
        vec![0, 1],
        "installed rows of any format"
    );
    group.focus = Focus::Results;
    group.cursor = group
        .picks()
        .iter()
        .position(|pick| matches!(pick, Pick::Installed(1)))
        .unwrap();
    assert_eq!(
        group.key(&key(KeyCode::Enter), &keys),
        Step::UseMemory("/models/small-gguf".into()),
        "Enter on an installed model assigns the memory role, not main"
    );
}

#[test]
fn suggestions_are_visible_before_many_installed_models_and_exclude_duplicates() {
    let recommendations = download::recommended(Family::Mlx);
    let mut installed: Vec<_> = (0..20).map(|i| row(&format!("installed-{i}"))).collect();
    installed.push(row(&recommendations[0].repo));
    let group = ModelDownloads::fixed(dashboard(installed));
    assert_eq!(group.available_hits(), vec![1, 2]);
    assert!(matches!(group.current(), Some(Pick::Hit(1))));
    let shown = text_of(&group.body(100, 8, &Theme::dark()));
    assert!(shown.contains(&recommendations[1].repo), "{shown}");
    assert!(!shown.contains("installed-0"), "{shown}");
    assert!(!shown.contains(&recommendations[0].repo), "{shown}");
}

#[test]
fn browse_failure_preserves_offline_choices_and_surfaces_error() {
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    let (tx, rx) = mpsc::channel();
    group.search = Some(rx);
    group.browse_attempted = true;
    tx.send(Err("network offline".into())).unwrap();
    group.poll();
    assert_eq!(group.hits, download::recommended(Family::Mlx));
    assert!(group.status.contains("network offline"));
    assert!(
        group.browse_attempted,
        "failed requests must not retry on every draw"
    );
    assert!(group.task.is_none());
    group.reload();
    assert!(!group.browse_attempted, "explicit refresh permits a retry");
}

#[test]
fn background_browse_keeps_selected_model_identity() {
    let mut group = ModelDownloads::fixed(dashboard(vec![row("installed")]));
    let chosen = group.hits[0].repo.clone();
    let (tx, rx) = mpsc::channel();
    group.search = Some(rx);
    let mut hit = group.hits[1].clone();
    hit.repo = "org/new-model".into();
    tx.send(Ok(vec![hit])).unwrap();
    group.poll();
    let Some(Pick::Hit(index)) = group.current() else {
        panic!("selected hit lost")
    };
    assert_eq!(group.hits[index].repo, chosen);
    assert!(group.hits.iter().any(|hit| hit.repo == "org/new-model"));
    assert!(group.task.is_none());
}

#[test]
fn metadata_updates_only_its_model_without_losing_counts_or_selection() {
    let mut group = ModelDownloads::fixed(dashboard(Vec::new()));
    group.hits[0].downloads = Some(123);
    let mut details = group.hits[0].clone();
    details.downloads = None;
    details.size_bytes = Some(2 << 30);
    details.created_at = Some("2025-01-02T00:00:00.000Z".into());
    let (tx, rx) = mpsc::channel();
    group.metadata = Some((details.repo.clone(), rx));
    group.cursor = 1;
    tx.send(Ok(details)).unwrap();
    group.poll();
    assert_eq!(group.cursor, 1);
    assert_eq!(group.hits[0].size_bytes, Some(2 << 30));
    assert_eq!(group.hits[0].downloads, Some(123));
    assert_eq!(group.hits[1].size_bytes, None);
    assert!(group.task.is_none());

    let (tx, rx) = mpsc::channel();
    group.metadata = Some((group.hits[0].repo.clone(), rx));
    tx.send(Ok(group.hits[0].clone())).unwrap();
    group.paste("other");
    assert!(
        group.metadata.is_none(),
        "edits invalidate stale metadata requests"
    );
}

#[test]
fn publication_age_uses_valid_utc_dates_and_never_guesses_missing_values() {
    let now = crate::platform::time::parse_utc("2025-02-01T00:00:00").unwrap();
    assert_eq!(
        published_age(Some("2025-01-31T00:00:00.123Z"), now),
        "1d ago"
    );
    assert_eq!(published_age(Some("2025-02-01T00:00:00Z"), now), "today");
    for date in [
        None,
        Some("invalid"),
        Some("2025-02-30T00:00:00Z"),
        Some("2025-01-01T00:00:00.badZ"),
        Some("2025-01-01T00:00:00+01:00"),
        Some("2026-01-01T00:00:00Z"),
        Some("日本語"),
    ] {
        assert_eq!(published_age(date, now), "unknown", "{date:?}");
    }
    let hit = &download::recommended(Family::Mlx)[0];
    let shown = hit_metadata(hit, now);
    assert!(shown.contains("repo unknown"));
    assert!(shown.contains("published unknown"));
}

#[test]
fn image_shelf_uses_metadata_and_never_assigns_downloaded_images_to_chat() {
    let mut group = selection_pane(vec![row("chat"), row("image")]);
    let mut image = ModelEntry {
        selection: ModelSelection::new("mlx", "/models/image"),
        label: "image".into(),
        source: "downloaded".into(),
        available: true,
        metadata: Default::default(),
    };
    image.metadata.kind = crate::llm::catalog::ModelKind::Image;
    image.selection.base_url = Some("http://127.0.0.1:11234/v1".into());
    let image_selection = image.selection.clone();
    group.set_embedding_models(&[image]);
    assert_eq!(group.installed_rows(), [0]);
    group.shelf = Shelf::Memory;
    assert_eq!(group.installed_rows(), [0]);
    group.shelf = Shelf::Images;
    group.hits.clear();
    group.curated = false;
    assert_eq!(group.installed_rows(), [1]);
    assert_eq!(group.confirm(), Step::UseImage(image_selection));
    let shown = text_of(&group.body(140, 20, &Theme::dark()));
    assert!(shown.contains("image"), "{shown}");
    assert!(!shown.contains("/models/chat"), "{shown}");
    assert!(group.task.is_none(), "browsing/assigning never downloads");
}

#[test]
fn image_download_stays_image_after_switching_shelves_before_completion() {
    let mut group = selection_pane(vec![row("image")]);
    group.image_repos.insert("org/image".into());
    group.shelf = Shelf::Memory;
    group.finish_download("org/image", Family::Mlx, "/models/image");
    assert_eq!(group.shelf, Shelf::Images);
    // Not loadable and not from a Hugging Face snapshot: the shelf says what to download instead.
    assert_eq!(group.confirm(), Step::Handled);
    assert!(
        group.message.contains("original Diffusers weights"),
        "{}",
        group.message
    );
    group.shelf = Shelf::Hub(Family::Mlx);
    assert!(group.installed_rows().is_empty());
    group.shelf = Shelf::Memory;
    assert!(group.installed_rows().is_empty());
}

#[test]
fn installed_models_are_classified_when_the_catalog_changes_not_while_drawing() {
    let mut group = selection_pane(vec![row("chat"), row("vectors")]);
    let mut catalog = vec![embedder("mlx", "/models/vectors", true)];
    catalog.extend((0..2000).map(|n| embedder("hosted", &format!("org/chat-{n}"), true)));
    for entry in catalog.iter_mut().skip(1) {
        entry.metadata.kind = crate::llm::catalog::ModelKind::Chat;
    }
    group.set_embedding_models(&catalog);
    assert_eq!(
        group.installed_rows(),
        [0],
        "the embedder is not offered as chat"
    );

    // Drawing and moving read the classification computed above rather than the catalog, which
    // would canonicalize every entry against every installed path on each frame.
    group.known_models.clear();
    assert_eq!(group.installed_rows(), [0]);
    let shown = text_of(&group.body(140, 20, &Theme::dark()));
    assert!(!shown.contains("vectors"), "{shown}");

    group.set_embedding_models(&[]);
    assert_eq!(group.installed_rows(), [0, 1], "a new catalog reclassifies");
}

#[test]
fn backspace_after_moving_to_results_edits_the_query_again() {
    let keys = Keymap::defaults();
    let mut group = ModelDownloads::fixed(dashboard(vec![row("a")]));
    group.paste("qwen");
    group.focus = Focus::Results;
    group.key(&key(KeyCode::Backspace), &keys);
    assert_eq!(group.query_text(), "qwe");
    assert_eq!(group.focus, Focus::Query);
    assert!(group.idle_now(), "editing the query never starts a search");

    let mut empty = ModelDownloads::fixed(dashboard(vec![row("a")]));
    empty.focus = Focus::Results;
    empty.key(&key(KeyCode::Backspace), &keys);
    assert_eq!(empty.query_text(), "");
    assert_eq!(
        empty.focus,
        Focus::Results,
        "nothing to delete leaves the results focused"
    );
}

#[test]
fn retained_download_failure_redacts_credentials_before_truncation() {
    let mut group = ModelDownloads::idle();
    group.record_failure(
        "org/model",
        &format!(
            "Authorization: Bearer abcdefghijklmnopqrstuvwxyz1234567890 {}",
            "é".repeat(4096)
        ),
    );
    let failure = group.last_failure().unwrap();
    assert!(failure.detail.contains("REDACTED"));
    assert!(
        !failure
            .detail
            .contains("abcdefghijklmnopqrstuvwxyz1234567890")
    );
    assert!(failure.detail.chars().count() <= 2048);
}

fn offered(group: &mut ModelDownloads) {
    group.offer = Some(Offer::Ready {
        pack: "Runpod/FLUX.2-klein-4B-mflux-4bit".into(),
        original: Original {
            repo: "black-forest-labs/FLUX.2-klein-4B".into(),
            files: vec!["model_index.json".into()],
            bytes: 16_000_000_000,
        },
    });
}

#[test]
fn image_pack_offer_downloads_the_original_on_yes_and_nothing_on_no() {
    let keys = Keymap::defaults();
    let mut group = selection_pane(vec![row("a")]);
    offered(&mut group);
    assert!(group.has_offer());
    assert!(group.footer(&keys)[0].contains("y download"));
    assert_eq!(group.key(&key(KeyCode::Char('n')), &keys), Step::Handled);
    assert!(!group.has_offer());
    assert!(
        group.message.contains("nothing was downloaded"),
        "{}",
        group.message
    );
    assert!(
        group.query.is_empty(),
        "the answer is not typed into the search"
    );

    offered(&mut group);
    group.key(&key(KeyCode::Esc), &keys);
    assert!(!group.has_offer());

    offered(&mut group);
    group.key(&key(KeyCode::Char('y')), &keys);
    assert!(!group.has_offer());
    // The fixed pane has no download source, so the yes reaches the download and stops there.
    assert!(
        group
            .image_repos
            .contains("black-forest-labs/FLUX.2-klein-4B")
    );
    assert_eq!(group.message, "Downloads are unavailable in this view.");
}

#[test]
fn other_letters_still_search_while_an_offer_waits() {
    let keys = Keymap::defaults();
    let mut group = selection_pane(vec![row("a")]);
    offered(&mut group);
    group.key(&key(KeyCode::Char('f')), &keys);
    assert_eq!(group.query, "f");
    assert!(group.has_offer());
}

fn on_installed(group: &mut ModelDownloads, index: usize) {
    group.cursor = group
        .picks()
        .iter()
        .position(|pick| matches!(pick, Pick::Installed(i) if *i == index))
        .unwrap();
}

#[test]
fn ctrl_d_on_an_installed_model_asks_the_panel_to_delete_it() {
    let keys = Keymap::defaults();
    let mut group = selection_pane(vec![row("a")]);
    on_installed(&mut group, 0);
    assert!(
        group
            .footer(&keys)
            .iter()
            .any(|hint| hint == "Ctrl+D delete")
    );
    let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(group.key(&ctrl_d, &keys), Step::Delete("/models/a".into()));
    assert!(
        group.query.is_empty(),
        "Ctrl+D is not typed into the search"
    );
    // On a suggested download there is nothing to delete.
    group.cursor = 0;
    assert!(matches!(group.current(), Some(Pick::Hit(_))));
    assert!(
        !group
            .footer(&keys)
            .iter()
            .any(|hint| hint == "Ctrl+D delete")
    );
    assert_eq!(group.key(&ctrl_d, &keys), Step::Ignored);
}

#[test]
fn deleting_refuses_unknown_models_and_reports_a_vanished_folder_without_claiming_success() {
    let mut group = selection_pane(vec![row("a")]);
    let error = group.plan_delete("/models/a").unwrap_err();
    assert!(error.contains("not a downloaded local model"), "{error}");
    let gone = LocalRemoval {
        label: "org/a".into(),
        model: "/nowhere/models--org--a/snapshots/r".into(),
        folder: PathBuf::from("/nowhere/models--org--a"),
        bytes: 1,
        source: "test".into(),
    };
    assert!(group.delete(&gone).is_err());
    assert!(
        group.message.starts_with("Did not delete org/a:"),
        "{}",
        group.message
    );
    assert!(!group.take_rescan());
}

#[test]
fn deleting_waits_for_a_running_download() {
    let mut group = selection_pane(vec![row("a")]);
    let (_cancel, _done) = group.fake_download("org/model");
    let error = group.plan_delete("/models/a").unwrap_err();
    assert!(error.contains("wait for the download"), "{error}");
}
