//! The Tauri application: wires the engines, the models and the web UI together.
//!
//! One pump thread folds engine updates into each tab's [`Model`] and publishes a fresh
//! [`Snapshot`] of the tab on screen as the `snapshot` event (coalesced to about one per frame
//! while text streams) and short-lived messages as `toast` events. The UI sends requests back
//! through the commands below; none of them talks to an engine directly.
//!
//! Each project keeps its own session tabs; only the selected project's snapshot is published.

pub(crate) mod collab;
mod commands_workspace;
#[cfg(not(target_os = "windows"))]
mod demo;
mod live;
mod privacy;
mod pump;
mod session_host;
#[cfg(test)]
mod session_tests;
#[cfg(any(target_os = "macos", windows))]
mod tray;
mod type_generation;
mod watch;
mod window;

use crate::attachments::{self, ImageFile};
use crate::browser::{self, Browser};
use crate::cli::Preview;
use crate::engine::LiveImage;
use crate::engine::{self, APPROVAL_MODES, Command, Engine};
use crate::files;
use crate::launcher::{self, Recents};
use crate::model::{Answer, Model, Reply};
use crate::notifications::{self, Notifications};
use crate::preview;
use crate::settings::SettingsView;
use crate::tabs::{Activity, ActivityState, Route, Tab, Tabs};
use crate::terminal::{self, Terminals};
use crate::time;
use crate::updates;
use crate::view::{EntryViews, Published, Snapshot, SnapshotAt, Workspace};
use dial_client::{Diagnostics, Launch};
use session_host::{RestartDecision, SessionHost};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};

/// Updates arriving within one frame are published together.
const FRAME: Duration = Duration::from_millis(16);
/// Republish this often without engine activity, so relative times stay current.
const TICK: Duration = Duration::from_secs(30);
const PREVIEW_NOTICE: &str = "Design preview: nothing is sent to an engine";
const OPEN_ELSEWHERE: &str = "That session is open in another Dial process (a terminal or another window). Finish it there, or duplicate it to work on a copy.";

/// What the app connects to.
pub enum Source {
    /// A live engine: this binary, run as `dial rpc` plus `args` in the workspace.
    Engine {
        program: PathBuf,
        origin: launcher::EngineOrigin,
        args: Vec<OsString>,
    },
    /// The built-in design preview.
    Preview(Preview),
}

impl Source {
    fn project_window_args(&self, workspace: &Path) -> Vec<OsString> {
        let mut argv = Vec::new();
        match self {
            Self::Engine {
                program,
                origin,
                args,
            } => {
                // Only an actual --dial flag should override the new window's settings. It
                // inherits DIAL_BIN and resolves saved choices and automatic installs itself.
                if *origin == launcher::EngineOrigin::Flag {
                    argv.extend([OsString::from("--dial"), program.as_os_str().to_owned()]);
                }
                argv.extend([workspace.as_os_str().to_owned(), OsString::from("--")]);
                argv.extend(args.iter().cloned());
            }
            Self::Preview(kind) => {
                argv.push(
                    match kind {
                        Preview::Empty => "--preview=empty",
                        Preview::Question => "--preview=question",
                        Preview::Session => "--preview",
                        Preview::Demo => "--preview=demo",
                    }
                    .into(),
                );
                argv.push(workspace.as_os_str().to_owned());
            }
        }
        argv
    }
}

/// Ready to publish for new launches: registration was attempted using this exact engine. A
/// missing or older engine is still selectable, with its diagnostic replaced on the next retry.
struct SelectedEngine {
    program: PathBuf,
    browser_warning: Option<String>,
}

impl SelectedEngine {
    fn prepare(program: PathBuf) -> Self {
        Self::prepare_for_desktop(program, std::env::current_exe())
    }

    fn prepare_for_desktop(program: PathBuf, exe: std::io::Result<PathBuf>) -> Self {
        let browser_warning = exe
            .map_err(|error| error.to_string())
            .and_then(|exe| crate::agent_browser::register(&program, &exe))
            .err()
            .map(|error| {
                format!(
                    "Could not register the agent's browser tools with {}: {error}",
                    program.display()
                )
            });
        if let Some(warning) = &browser_warning {
            eprintln!("dial-desktop: {warning}");
        }
        Self {
            program,
            browser_warning,
        }
    }
}

struct Inner {
    capture_paused: bool,
    /// Saved preference, distinct from a confirmed open microphone.
    wake_enabled: bool,
    island: collab::island::Island,
    sessions: SessionHost,
    /// The on-screen tab's transcript rows, reused by the next snapshot where unchanged.
    entry_views: EntryViews,
    companion_views: collab::CompanionViews,
    /// Saved conversations shown while their session opens, and the copies kept for that.
    previews: crate::session_preview::Previews,
    preview_views: EntryViews,
    /// Most recent UI focus snapshot from the main webview, reused for hands-free voice turns.
    last_ui_focus: Option<UiFocus>,
    collab_chats: std::collections::HashMap<String, collab::chats::Chats>,
}

/// State shared by the pump thread and the commands.
struct Shared {
    inner: Mutex<Inner>,
    /// May wait on another window's file lock. Never nest with the pump lock.
    recents: Mutex<Recents>,
    /// Starts not yet visible in the quit inventory. Reservation takes the write side before
    /// checking it; a subsequent reader must pass the reserved-tabs gate before starting work.
    service_starts: std::sync::RwLock<()>,
    source: Source,
    dial_home: Option<PathBuf>,
    home: Option<String>,
    /// Wakes the pump; every engine gets a clone.
    wake: Mutex<Sender<()>>,
    /// The Terminal panel's shells, all running in the open workspace.
    terminals: Mutex<Terminals>,
    /// The account connection, then the connectors-and-skills one ([`SETUP_TOOLS`]). They are
    /// separate so that opening Providers never cuts off a running install.
    provider_setup: Mutex<[Option<ProviderSetup>; 2]>,
    /// The selection used for the next launch, never an engine already running in a tab.
    selected: Mutex<Option<SelectedEngine>>,
    /// The snapshot the UI has, so each `snapshot` event carries only what changed.
    published: Mutex<Published>,
    /// The Appearance switches for what answers may draw; each new engine is told (`answer_style`).
    answer_style: Mutex<crate::answer_style::AnswerStyle>,
    answer_support: Arc<crate::answer_style::Support>,
    /// Collaboration relay process managed by this app instance.
    relay: Arc<crate::engine_cli::RelayManager>,
    /// Active `git_sync` operations by workspace root, for UI cancellation.
    git_syncs: Arc<files::GitSyncCanceller>,
}

#[cfg(test)]
mod project_tests {
    use super::*;

    pub(super) fn test_shared(source: Source) -> Shared {
        Shared {
            recents: Mutex::new(Recents::load(None)),
            inner: Mutex::new(Inner {
                capture_paused: false,
                island: Default::default(),
                sessions: SessionHost::default(),
                entry_views: EntryViews::default(),
                companion_views: Default::default(),
                previews: Default::default(),
                preview_views: EntryViews::default(),
                last_ui_focus: None,
                collab_chats: Default::default(),
                wake_enabled: false,
            }),
            service_starts: Default::default(),
            source,
            home: None,
            dial_home: None,
            wake: Mutex::new(mpsc::channel().0),
            terminals: Default::default(),
            provider_setup: Default::default(),
            selected: Default::default(),
            published: Default::default(),
            answer_style: Default::default(),
            answer_support: Default::default(),
            relay: Default::default(),
            git_syncs: Default::default(),
        }
    }

    #[test]
    fn delegated_sidebar_respects_turn_identity_and_continuing_children() {
        use ActivityState::*;
        for (board, live, run, expected) in [
            ("done", Queued, Some("a"), Queued),
            ("done", Running, None, Running),
            ("done", Running, Some("b"), Running),
            ("done", Running, Some("a"), Done),
            ("idle", Running, Some("a"), Running),
            ("failed", NeedsApproval, Some("a"), NeedsApproval),
            ("running", Done, Some("a"), Running),
            ("needs_answer", Idle, None, NeedsAnswer),
        ] {
            assert_eq!(delegated_activity(board, Some("a"), live, run), expected);
        }
    }

    #[test]
    fn collab_image_request_rejects_another_project_and_an_unshown_uri() {
        let dir = tempfile::tempdir().unwrap();
        let shared = test_shared(Source::Preview(Preview::Empty));
        shared.open(dir.path()).unwrap();
        let root = shared.root().unwrap();
        let root = root.to_str().unwrap();
        let uri = format!("artifact://{}", "a".repeat(64));
        let error = |root, uri| collab::image_request(&shared, root, uri).err().unwrap();

        assert_eq!(error("/different/project", &uri), "The project changed");
        assert_eq!(
            error(root, &uri),
            "That image is no longer shown by Companion"
        );
    }

    #[cfg(unix)]
    #[test]
    fn engine_stall_during_probe_does_not_block_project_navigation() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("engine");
        fs::write(&program, "#!/bin/sh\ncase \"$*\" in *--help) touch \"$0.probing\"; while [ ! -e \"$0.release\" ]; do sleep 0.02; done;; esac\nexit 1\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let shared = test_shared(Source::Engine {
            program: program.clone(),
            origin: launcher::EngineOrigin::Flag,
            args: vec![],
        });
        *shared.selected.lock().unwrap() = Some(SelectedEngine {
            program: program.clone(),
            browser_warning: None,
        });
        thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            let (shared, path) = (&shared, dir.path());
            scope.spawn(move || {
                let _ = tx.send(shared.open(path));
            });
            let deadline = Instant::now() + Duration::from_secs(3);
            while !program.with_extension("probing").exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            let opened = rx.recv_timeout(Duration::from_secs(1));
            fs::write(program.with_extension("release"), "").unwrap();
            assert!(
                program.with_extension("probing").exists(),
                "engine probe did not run"
            );
            assert_eq!(
                opened,
                Ok(Ok(true)),
                "opening the project waited for the probe"
            );
        });
    }

    #[test]
    fn an_opening_session_shows_its_saved_conversation_read_only() {
        let shared = test_shared(Source::Preview(Preview::Empty));
        shared.open(Path::new("/projects/first")).unwrap();
        let mut inner = shared.lock();
        let root = inner.sessions.workspace().unwrap().root.clone();
        let messages = [
            serde_json::json!({"role":"user","content":"hi"}),
            serde_json::json!({"role":"assistant","content":"hello"}),
        ];
        inner.previews.update(&root, "s1", &messages);
        inner.previews.begin(&root, "s1");
        inner.sessions.tabs_mut().active_mut().opening = Some(("s1".into(), None));
        let shown = snapshot_of(&mut inner);
        assert_eq!(shown.entries.len(), 2);
        assert_eq!(shown.session_id.as_deref(), Some("s1"));
        assert!(shown.history_loading && !shown.can_send && shown.startup_draft_key.is_none());
        // Resume acknowledges the id before the separate recovery RPC brings its rows.
        let tab = inner.sessions.tabs_mut().active_mut();
        tab.opening = None;
        tab.model.conversation.load_history(Some("s1"), &[]);
        tab.model.recovering = true;
        let recovering = snapshot_of(&mut inner);
        assert_eq!(
            recovering.entries, shown.entries,
            "resume ack must not blank the preview"
        );
        assert!(recovering.history_loading && !recovering.can_send);
        // Even an authoritative empty history replaces a stale, nonempty preview.
        inner.sessions.tabs_mut().active_mut().model.recovering = false;
        assert!(snapshot_of(&mut inner).entries.is_empty());
    }

    #[test]
    fn a_late_preview_cannot_replace_the_next_opening_session() {
        let shared = test_shared(Source::Preview(Preview::Empty));
        shared.open(Path::new("/projects/first")).unwrap();
        let mut inner = shared.lock();
        let root = inner.sessions.workspace().unwrap().root.clone();
        let tab = inner.sessions.tabs_mut().active_mut();
        tab.model.conversation.load_history(Some("current"), &[]);
        tab.model.conversation.push_user("old transcript", 0);
        tab.opening = Some(("first".into(), None));
        inner.previews.begin(&root, "first");
        inner.sessions.tabs_mut().active_mut().opening = Some(("second".into(), None));
        inner.previews.begin(&root, "second");
        inner.previews.update(
            &root,
            "first",
            &[serde_json::json!({"role":"user","content":"late preview"})],
        );
        let opening = snapshot_of(&mut inner);
        assert_eq!(opening.session_id.as_deref(), Some("second"));
        assert!(opening.entries.is_empty() && opening.history_loading && !opening.can_send);
    }

    #[test]
    fn recent_workspace_checks_release_locks_and_exclude_the_current_folder() {
        let shared = test_shared(Source::Preview(Preview::Empty));
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let missing = dir.path().join("missing");
        std::fs::create_dir(&first).unwrap();
        shared.open(&first).unwrap();
        shared.open(&missing).unwrap();
        shared.open(dir.path()).unwrap();
        let visible = shared.recent_workspaces(|path| {
            assert!(shared.inner.try_lock().is_ok());
            assert!(shared.recents.try_lock().is_ok());
            path.is_dir()
        });
        assert_eq!(visible, [shared.workspace(&first)]);
    }

    #[test]
    fn switching_projects_keeps_the_original_running_session_in_this_window() {
        let shared = test_shared(Source::Preview(Preview::Empty));
        let a = Path::new("/projects/first");
        let b = Path::new("/projects/second");
        shared.open(a).unwrap();
        shared
            .lock()
            .sessions
            .tabs_mut()
            .active_mut()
            .model
            .conversation
            .push_user("still working", 0);
        shared.open(b).unwrap();
        assert_eq!(shared.root().unwrap(), b);
        assert!(
            !shared
                .lock()
                .sessions
                .tabs()
                .active()
                .model
                .conversation
                .turn_running()
        );
        shared.open(a).unwrap();
        assert_eq!(shared.root().unwrap(), a);
        let inner = shared.lock();
        let conversation = &inner.sessions.tabs().active().model.conversation;
        assert!(conversation.turn_running());
        assert!(
            matches!(conversation.entries().last(), Some(dial_client::Entry::User(u)) if u.text == "still working")
        );
    }

    #[test]
    fn new_project_windows_only_replay_a_real_dial_flag() {
        use launcher::EngineOrigin::*;
        for origin in [Flag, Env, Choice, Desktop, Path, Fallback, Missing] {
            let program = PathBuf::from("engine with spaces");
            let source = Source::Engine {
                program: program.clone(),
                origin,
                args: vec!["--model".into(), "local".into()],
            };
            let cli =
                crate::cli::parse(source.project_window_args(std::path::Path::new("project 2")))
                    .unwrap();
            assert_eq!(cli.dial, (origin == Flag).then(|| program.into_os_string()));
            assert_eq!(cli.workspace, Some("project 2".into()));
            assert_eq!(cli.rpc_args, ["--model", "local"]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn selecting_an_engine_retries_browser_registration_without_overwriting_an_unreadable_or_disabled_entry()
     {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let dial = dir.path().join("new engine");
        // The test harness itself can run from a disposable Cargo target directory.
        let exe = dir.path().join("installed/dial-desktop");
        let prepare = || SelectedEngine::prepare_for_desktop(dial.clone(), Ok(exe.clone()));
        assert!(prepare().browser_warning.is_some()); // No engine on first launch.
        fs::write(
            &dial,
            r#"#!/bin/sh
case "$1:$2:$3" in
  config:get:mcp) pwd > "$0.cwd"; cat "$0.reply" ;;
  config:set:mcp.dial_desktop) printf '%s' "$4" > "$0.written" ;;
  *) exit 2 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&dial, fs::Permissions::from_mode(0o700)).unwrap();

        let written = dial.with_extension("written");
        for (reply, warning, write) in [
            (None, true, false), // Config command exits unsuccessfully.
            (Some("not JSON"), true, false),
            (Some(r#"{"key":"mcp","value":null}"#), true, false),
            (
                Some(r#"{"key":"mcp","value":{"dial_desktop":{"enabled":false}}}"#),
                false,
                false,
            ),
            (
                Some(
                    r#"{"key":"mcp","value":{"dial_desktop":{"program":"/old/.tmp/cargo-target/session/debug/dial-desktop","args":["--browser-mcp"]}}}"#,
                ),
                false,
                true,
            ),
            (Some(r#"{"key":"mcp","value":{}}"#), false, true),
        ] {
            if let Some(reply) = reply {
                fs::write(dial.with_extension("reply"), reply).unwrap();
            }
            assert_eq!(prepare().browser_warning.is_some(), warning, "{reply:?}");
            assert_eq!(written.exists(), write, "{reply:?}");
            if written.exists() {
                assert_eq!(
                    fs::read_to_string(&written).unwrap(),
                    crate::agent_browser::mcp_entry(&exe)
                );
                fs::remove_file(&written).unwrap();
            }
        }
        let project = fs::read_to_string(dial.with_extension("cwd")).unwrap();
        assert!(
            !Path::new(project.trim_end()).exists(),
            "the temporary config project was cleaned up"
        );
    }
}

/// Cover the gap between beginning a service start and publishing it in the exit inventory.
/// The guard holds no session or service mutex while an external program starts.
pub(crate) fn starting_service(app: &AppHandle) -> Result<impl Drop + '_, String> {
    let shared = app.state::<Shared>().inner();
    let guard = shared
        .service_starts
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    shared.lock().sessions.allow_work()?;
    Ok(guard)
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn workspace(&self, path: &Path) -> Workspace {
        Workspace::new(&path.to_string_lossy(), self.home.as_deref())
    }

    /// The open workspace's folder.
    fn root(&self) -> Result<PathBuf, String> {
        self.lock()
            .sessions
            .workspace()
            .map(|w| PathBuf::from(&w.root))
            .ok_or_else(|| "Open a folder first".to_owned())
    }

    fn recents(&self) -> MutexGuard<'_, Recents> {
        self.recents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn recent_workspaces(&self, is_dir: impl Fn(&Path) -> bool) -> Vec<Workspace> {
        let paths = {
            let mut recents = self.recents();
            recents.refresh();
            recents.paths.clone()
        };
        let mut workspaces: Vec<_> = paths
            .iter()
            .filter(|path| is_dir(path))
            .map(|path| self.workspace(path))
            .collect();
        // A slow network mount may have delayed this result across a project switch.
        if let Some(current) = self.lock().sessions.root() {
            workspaces.retain(|w| w.root != current);
        }
        workspaces
    }

    fn terminals(&self) -> MutexGuard<'_, Terminals> {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Select a project in this window, reusing its live tabs on return.
    fn open(&self, path: &Path) -> Result<bool, String> {
        let workspace = self.workspace(path);
        let mut inner = self.lock();
        let root = workspace.root.clone();
        let previous_root = inner.sessions.root().map(str::to_owned);
        if !inner.sessions.select(workspace, || match &self.source {
            Source::Preview(kind) => Tab::new(preview::model(*kind, &root), None),
            Source::Engine { .. } => {
                let engine = self.launch(path).map(|launch| {
                    Engine::spawn_primary(
                        move || {
                            launch()
                                .env("DIAL_COMPANION_SESSION", "chat")
                                .env("DIAL_DEFER_SESSION", "1")
                        },
                        self.engine_waker(),
                    )
                });
                Tab::new(Model::starting(), engine)
            }
        })? {
            return Ok(false);
        }
        if let Some(previous) = previous_root {
            collab::wake::leave_locked(&mut inner, &previous);
        }
        inner.collab_chats.entry(root.clone()).or_insert_with(|| {
            collab::chats::Chats::load(self.home.as_deref().map(Path::new), &root)
        });
        if matches!(self.source, Source::Engine { .. })
            && let Err(error) = collab::wake::arm_locked(self, &mut inner, &root)
        {
            inner.sessions.tabs_mut().active_mut().model.toast = Some(error);
        }
        inner.entry_views = EntryViews::default();
        drop(inner);
        self.poke();
        self.recents().touch(path);
        Ok(true)
    }

    fn reconnect(
        &self,
        expected: Option<(&str, &SessionScope)>,
    ) -> Result<Option<mpsc::Receiver<Result<(), String>>>, String> {
        let mut inner = self.lock();
        inner.sessions.allow_work()?;
        if let Some((root, scope)) = expected {
            check_scope(&inner, root, scope)
                .map_err(|_| "The active session changed; restart from that session".to_owned())?;
        }
        let root = inner
            .sessions
            .workspace()
            .ok_or("Open a folder first")?
            .root
            .clone();
        let (old, target, reply) = inner.sessions.tabs_mut().reconnect_active(
            |previous| self.spawn_after(Path::new(&root), previous, true),
            expected.is_some(),
            PREVIEW_NOTICE,
        )?;
        if let Some(id) = &target {
            inner.previews.begin(&root, id);
        }
        drop(inner);
        retire(vec![old], self);
        self.poke();
        Ok(reply)
    }

    /// The engine binary in use; `None` in the design preview.
    fn program(&self) -> Option<PathBuf> {
        self.selected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|engine| engine.program.clone())
    }
    /// Capture the selection now, but run any compatibility probe on the engine worker.
    fn launch(&self, path: &Path) -> Option<impl FnOnce() -> Launch + Send + use<>> {
        self.launch_program(path, self.program()?)
    }

    fn launch_program(
        &self,
        path: &Path,
        program: PathBuf,
    ) -> Option<impl FnOnce() -> Launch + Send + use<>> {
        let Source::Engine { args, .. } = &self.source else {
            return None;
        };
        let style = *self
            .answer_style
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let support = Arc::clone(&self.answer_support);
        // First, so the variables Desktop sets itself win.
        let launch = launcher::engine_launch(Launch::new(program.clone()))
            .args(args.iter().cloned())
            .current_dir(path)
            .diagnostics(Diagnostics::Inherit)
            .interactive(true);
        let launch = match privacy::marker(self) {
            Some(path) => launch.env("DIAL_DESKTOP_CAPTURE_PAUSE", path.as_os_str()),
            None => launch,
        };
        let launch = match &self.dial_home {
            Some(home) => launch.env("DIAL_HOME", home.as_os_str()),
            None => launch,
        };
        Some(move || {
            // Older engines refuse the flag; don't pass it unless the probe succeeds.
            use crate::answer_style::{CHAT_MOVE, FLAG, LOCAL_FLAG};
            let with_move = |style: Option<&str>| {
                style.map_or_else(
                    || CHAT_MOVE.to_owned(),
                    |style| format!("{style}\n\n{CHAT_MOVE}"),
                )
            };
            let mut launch = launch;
            if support.accepts(&program, FLAG) {
                launch = launch.arg(FLAG).arg(with_move(style.guidance().as_deref()));
            }
            if support.accepts(&program, LOCAL_FLAG) {
                launch = launch
                    .arg(LOCAL_FLAG)
                    .arg(with_move(style.local_guidance()));
            }
            launch
        })
    }

    /// A new engine in `path`; `None` in the design preview.
    fn spawn(&self, path: &Path) -> Option<Engine> {
        self.spawn_after(path, None, false)
    }

    fn spawn_companion(&self, path: &Path, kind: &'static str) -> Option<Engine> {
        let launch = self.launch(path)?;
        Some(Engine::spawn_with(
            move || {
                if kind == "research" {
                    launch()
                        .env("DIAL_COMPANION_SESSION", "worker")
                        .args(["--approval", "readonly"])
                } else if matches!(kind, "resume-conversation" | "cleanup" | "replacement") {
                    // Each of these opens another session as soon as it connects.
                    let role = match kind {
                        "resume-conversation" => "conversation",
                        "replacement" => "worker",
                        _ => kind,
                    };
                    launch()
                        .env("DIAL_COMPANION_SESSION", role)
                        .env("DIAL_DEFER_SESSION", "1")
                } else {
                    launch().env("DIAL_COMPANION_SESSION", kind)
                }
            },
            self.engine_waker(),
            None,
            true,
        ))
    }

    fn spawn_after(
        &self,
        path: &Path,
        previous: Option<std::sync::Weak<std::sync::atomic::AtomicBool>>,
        defer_session: bool,
    ) -> Option<Engine> {
        let launch = self.launch(path)?;
        Some(Engine::spawn_with(
            move || {
                launch()
                    .env("DIAL_COMPANION_SESSION", "chat")
                    .env("DIAL_DEFER_SESSION", if defer_session { "1" } else { "0" })
            },
            self.engine_waker(),
            previous,
            true,
        ))
    }

    fn engine_waker(&self) -> engine::Waker {
        let wake = self
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Arc::new(move || {
            let _ = wake.send(());
        })
    }

    /// Show a fresh worker in the open project; the busy tab keeps going.
    fn open_tab(&self, inner: &mut Inner, resume: Option<String>) -> Result<(), String> {
        inner.sessions.allow_work()?;
        let root = inner
            .sessions
            .workspace()
            .map(|w| PathBuf::from(&w.root))
            .ok_or("Open a folder first")?;
        let restoring = resume.is_some();
        inner.sessions.tabs_mut().open_worker(
            &|| self.spawn_after(&root, None, restoring),
            resume,
            PREVIEW_NOTICE,
        )
    }

    /// Republish now.
    fn poke(&self) {
        let _ = self
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(());
    }
}

/// Send `commands` to the engine; in the preview, say that nothing was sent.
fn dispatch<R: tauri::Runtime>(
    app: &AppHandle<R>,
    engine: Option<&Engine>,
    commands: Vec<Command>,
) {
    for command in commands {
        match engine {
            Some(engine) => engine.send(command),
            None => toast(app, PREVIEW_NOTICE),
        }
    }
}

fn toast<R: tauri::Runtime>(app: &AppHandle<R>, message: &str) {
    let _ = app.emit("toast", message);
}

/// Shut closed tabs' engines down gracefully (bounded) off the UI path.
fn retire(tabs: Vec<Tab>, shared: &Shared) {
    if !tabs.is_empty() {
        let wake = shared
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        thread::spawn(move || {
            drop(tabs);
            let _ = wake.send(());
        });
    }
}

/// Companion may still be tracking child work after the tab's turn has ended, or have
/// a durable result before its matching RPC settles. Project that observation onto
/// the hidden sidebar row, never onto a subsequent or unconfirmed running turn.
fn delegated_activity(
    state: &str,
    turn: Option<&str>,
    live: ActivityState,
    run: Option<&str>,
) -> ActivityState {
    use ActivityState::*;
    if live.waiting()
        || matches!(live, Queued | WaitingForBackground)
        || (run.is_some() && turn != run)
        || (live == Running && run.is_none())
    {
        return live;
    }
    match state {
        "needs_approval" => NeedsApproval,
        "needs_answer" => NeedsAnswer,
        "queued" => Queued,
        "running" | "stopping" => Running,
        "done" if turn.is_some() => Done,
        "failed" if turn.is_some() => Failed,
        "cancelled" if turn.is_some() => Cancelled,
        "unknown" if live == Idle => Unknown,
        _ => live,
    }
}

/// The tab on screen, with what the other tabs are doing marked in its sidebar.
fn snapshot_of(inner: &mut Inner) -> Snapshot {
    let tab = inner.sessions.tabs().active();
    let workspace = inner.sessions.workspace();
    // Resume and history recovery are separate RPCs. Keep a matching preview until the
    // authoritative conversation is ready, never across a different session (including a fork).
    let preview_id = tab.preview_target();
    let shown = workspace.and_then(|w| inner.previews.shown(&w.root, preview_id));
    let opening_id = tab
        .opening_id()
        .or_else(|| shown.map(|shown| shown.id.as_str()));
    let tab_opening = opening_id.is_some();
    let now = time::now();
    let mut snapshot = if tab_opening {
        Snapshot::without_transcript(&tab.model, workspace, now)
    } else {
        Snapshot::reusing(&tab.model, workspace, now, &mut inner.entry_views)
    };
    snapshot.engine_id = Some(tab.id);
    snapshot.history_loading |= tab.opening_session();
    if snapshot.history_loading {
        snapshot.settings_page = None;
    }
    snapshot.startup_draft_key = tab.startup_draft_key().map(str::to_owned);
    // On a miss, don't leave the previous chat's transcript under the opening chat.
    if let (Some(w), Some(id)) = (workspace, opening_id) {
        snapshot.entries =
            shown.map_or_else(Vec::new, |shown| inner.preview_views.build(&shown.model, w));
        snapshot.title = shown.map_or_else(
            || "Opening conversation…".into(),
            |shown| shown.model.title(),
        );
        for session in &mut snapshot.sessions {
            session.selected = session.id == id;
            if session.selected {
                snapshot.title.clone_from(&session.title);
            }
        }
        snapshot.session_id = Some(id.to_owned());
        snapshot.startup_draft_key = snapshot.startup_draft_key.filter(|key| key == id);
        snapshot.turn_running = false;
        snapshot.turn_started_at_ms = None;
        snapshot.waiting_for_background = false;
        snapshot.waiting_jobs.clear();
        snapshot.plan.clear();
        snapshot.approvals.clear();
        snapshot.question = None;
        snapshot.can_send = false;
    }
    snapshot.loading_local_model = inner.sessions.tabs().active().loading_local_model();
    if !tab_opening {
        snapshot.pending_changes = inner.sessions.tabs().active().pending_changes();
    }
    snapshot.voice.wake_enabled = inner.wake_enabled;
    snapshot.local_load_failure = inner.sessions.tabs().active().local_load_failure().cloned();
    snapshot.can_send &= !inner.sessions.tabs().active().transitioning();
    let mut activity = inner.sessions.tabs().activity();
    if let Some(chats) = workspace.and_then(|w| inner.collab_chats.get(&w.root)) {
        for (chat, item) in chats.iter().flat_map(|chat| {
            chat.shown_delegations()
                .iter()
                .map(move |item| (chat, item))
        }) {
            let Some(id) = item.session_id.as_deref() else {
                continue;
            };
            let live = activity
                .get(id)
                .map_or(ActivityState::Idle, |row| row.state);
            let owner = inner
                .sessions
                .tabs()
                .iter()
                .find(|t| t.session() == Some(id));
            let state = chat.project_activity(item, owner, live);
            if state != live {
                activity
                    .entry(id.to_owned())
                    .and_modify(|row| row.state = state)
                    .or_insert_with(|| Activity {
                        title: item.goal.clone(),
                        state,
                    });
            }
        }
        snapshot.collab_sessions = chats
            .iter()
            .flat_map(collab::Chat::hidden_sessions)
            .collect();
        snapshot.collab_sessions.sort_unstable();
        snapshot.collab_sessions.dedup();
        snapshot.collab_session_id.clone_from(&chats.session);
        snapshot.collab_chats = Some(chats.catalog().clone());
        // Share only live feedback, not the recorder's controls, queue or sent text.
        if let Some(owner) = inner.sessions.tabs().iter().find(|owner| {
            let voice = &owner.model.voice;
            voice.wake_word && voice.listening && chats.matches(owner)
        }) {
            let voice = &owner.model.voice;
            snapshot.voice.companion_wake = Some(if voice.wake_active {
                "active"
            } else {
                "standby"
            });
            if owner.id != tab.id && voice.wake_active && !tab.model.voice.active() {
                snapshot.voice.wake_preview = voice.wake_preview().map(str::to_owned);
                snapshot.voice.level = voice.level;
            }
        }
        if chats.matches(tab) {
            snapshot.voice.spoken_replies = chats.spoken_replies();
            snapshot.title = chats.title().into();
            snapshot.collab_mind = chats.last_mind_view();
            inner.companion_views.apply(chats, &mut snapshot.entries);
        } else {
            inner.companion_views = Default::default();
        }
    } else {
        inner.companion_views = Default::default();
    }
    snapshot.show_activity(&activity);
    snapshot
}

/// A native destructive confirmation may finish after the originating chat has gone away.
pub(crate) fn with_running_identity_chat(
    app: &AppHandle,
    root: &str,
    tab_id: u64,
    session: &str,
    run: impl FnOnce(&Engine),
) {
    let state = app.state::<Shared>();
    let mut inner = state.lock();
    if let Some(tabs) = inner.sessions.project_mut(root)
        && let Some(tab) = tabs.iter_mut().find(|tab| tab.id == tab_id)
        && tab.session() == Some(session)
        && tab.model.conversation.turn_running()
        && let Some(engine) = tab.engine.as_ref()
    {
        run(engine);
    }
}

fn register_identity_tools(tab: &mut Tab, is_research: bool) {
    // Research is unattended and read-only. Registering these tools also occupies the
    // engine's actor slot, even though the concurrent state read can already report readonly.
    if !is_research
        && let Some(reply) = tab
            .engine
            .as_ref()
            .and_then(crate::identities::agent::register)
    {
        tab.registering_host_tools(reply);
    }
}

type ProjectDrain = (
    Option<collab::wake::Destination>,
    Vec<String>,
    Vec<Tab>,
    Vec<crate::tabs::SessionNotice>,
    Option<collab::Update>,
);

/// Run the same reducer and follow-up commands for visible and hidden projects.
fn drain_project(
    host: &collab::Host<'_>,
    tabs: &mut Tabs,
    ui_focus: Option<&UiFocus>,
    browser_state: Option<&crate::browser::BrowserState>,
    identity_host: Option<(&AppHandle, &str)>,
    mut chats: Option<&mut collab::chats::Chats>,
    mut island: Option<&mut collab::island::Island>,
) -> ProjectDrain {
    let deliver_collab_notices = island.is_some();
    let before = tabs.busy_states();
    let mut messages = Vec::new();
    let mut wake = None;
    if let Some(chats) = chats.as_deref() {
        chats.prepare_work(tabs, deliver_collab_notices);
    }
    let summaries: Vec<_> = chats
        .as_deref()
        .into_iter()
        .flat_map(|chats| chats.iter())
        .map(|chat| chat.live_sessions_summary(tabs))
        .collect();
    for tab in tabs.iter_mut() {
        for update in tab.engine.as_ref().map(Engine::drain).unwrap_or_default() {
            let previous_session = tab.session().map(str::to_owned);
            let connected = matches!(&update, engine::Update::Connected(_));
            let is_companion = chats
                .as_deref()
                .is_some_and(|chats| chats.iter().any(|chat| chat.matches(tab)));
            if let Some(island) = island.as_deref_mut()
                && host.allow_work
                && wake.is_none()
                && let Some(chats) = chats.as_deref()
            {
                island.observe(chats, tab, &update);
                wake = collab::wake::destination(chats, tab, &update);
            }
            if let Some((app, root)) = identity_host {
                if !is_companion {
                    crate::identities::address_voice(app, tab, &update);
                }
                // Handling a host call doesn't consume its place in the engine event stream.
                crate::identities::agent::handle(app, tab, root, &update);
                crate::overlay::observe_engine_update(app, &update);
            }
            if let Some(chats) = chats.as_deref_mut() {
                for chat in chats.iter_mut() {
                    chat.engine_update(tab, &update);
                }
            }
            let mut follow = tab.apply(update);
            if identity_host.is_some()
                && (connected
                    || (tab.session().is_some() && tab.session() != previous_session.as_deref()))
            {
                let is_research = chats
                    .as_deref()
                    .is_some_and(|chats| chats.iter().any(|chat| chat.is_research_tab(tab.id)));
                register_identity_tools(tab, is_research);
            }
            if let Some(browser) = browser_state {
                let active_identity = || {
                    let (app, root) = identity_host?;
                    let store = app.state::<crate::identities::Store>();
                    let id = store
                        .selected_identity(root, tab.session()?)
                        .ok()
                        .flatten()
                        .flatten()?;
                    store.build_rpc_context(&id)
                };
                attach_turn_contexts(
                    &mut follow,
                    tab.model.client_context_supported,
                    ui_focus,
                    browser,
                    tab.model.identity_context_supported && !is_companion,
                    tab.model.live_identity_address_supported,
                    &active_identity,
                );
            }
            if let Some((chat, live_summary)) = chats.as_deref_mut().and_then(|chats| {
                chats
                    .iter_mut()
                    .zip(&summaries)
                    .find(|(chat, _)| chat.matches(tab))
            }) {
                for command in &mut follow {
                    collab::attach_context(command, tab.model.client_context_supported);
                    let reported = chat.attach_identity(
                        command,
                        tab.model.identity_context_supported,
                        live_summary.clone(),
                        host.identity_scope,
                    );
                    chat.mark_delivered(&reported);
                }
            }
            for command in follow {
                if matches!(
                    command,
                    Command::SetModel { .. }
                        | Command::SetThinking { .. }
                        | Command::ChangeSession { .. }
                ) {
                    if let Err(error) = tab.dispatch_edit(command) {
                        messages.push(error);
                    }
                } else if let Some(engine) = &tab.engine {
                    engine.send(command);
                } else {
                    messages.push(PREVIEW_NOTICE.into());
                }
            }
        }
        messages.extend(tab.model.toast.take());
    }
    let reply = chats.as_deref_mut().and_then(|chats| {
        // Newly connected sessions and turns can now contribute to the overview.
        chats.prepare_work(tabs, deliver_collab_notices);
        let slot = chats.selected_id().to_owned();
        let (catalog, selected, parked) = chats.selected_and_parked();
        let mut observe = |chat: &mut collab::Chat, deliver, catalog| match chat
            .observe_with_catalog(tabs, host, deliver, catalog)
        {
            Ok(update) => update,
            Err(error) => {
                messages.push(error);
                None
            }
        };
        for chat in parked {
            observe(chat, false, None);
        }
        observe(selected, deliver_collab_notices, Some(catalog)).map(|mut update| {
            if deliver_collab_notices
                && !selected.matches(tabs.active())
                && let Some(problem) = update
                    .voice
                    .as_ref()
                    .and_then(|voice| voice.problem.as_ref())
            {
                messages.push(format!("Companion microphone: {problem}"));
            }
            update.chat_id = Some(slot);
            update
        })
    });
    tabs.sync_deletions();
    // Companion's own research and delegated sessions report inside the Companion chat, not as chats.
    let owners = || chats.as_deref().into_iter().flat_map(|chats| chats.iter());
    let quiet: Vec<_> = owners().flat_map(collab::Chat::background_tabs).collect();
    messages.extend(tabs.background_news(&before, &quiet));
    let mut notices = tabs.session_notices();
    let hidden: std::collections::HashSet<_> =
        owners().flat_map(collab::Chat::hidden_sessions).collect();
    notices.retain(|notice| {
        notice.kind != crate::tabs::NoticeKind::Finished || !hidden.contains(&notice.session_id)
    });
    let retained: Vec<_> = owners().flat_map(collab::Chat::retained_tabs).collect();
    let closed = tabs.close_idle_except(&retained);
    // A project can be parked before its resume reply arrives. Retry against its own active
    // tab, not whichever project is visible when the response is reduced. The Companion observer
    // above has already handled refusals for its own queued prompts.
    if let Some(error) = tabs.retry_busy_refusal(
        &|| (host.spawn)("replacement"),
        host.allow_work,
        PREVIEW_NOTICE,
    ) {
        messages.push(error);
    }
    (wake, messages, closed, notices, reply)
}

type SessionDrain = (
    Vec<String>,
    Vec<Tab>,
    Vec<(String, Vec<crate::tabs::SessionNotice>)>,
    Option<(String, collab::Update)>,
);

impl Shared {
    /// Drain every project under the window lock. A restart only suspends starting Companion work;
    /// it does not suspend worker replies or their normal reducer follow-ups.
    fn drain_sessions(
        &self,
        inner: &mut Inner,
        ui_focus: Option<&UiFocus>,
        browser: Option<&crate::browser::BrowserState>,
        app: Option<&AppHandle>,
        wake_at: &dyn Fn(u64),
    ) -> SessionDrain {
        let allow_work = inner.sessions.allow_work().is_ok();
        let root = inner.sessions.root().map(str::to_owned);
        let identities = app.map(|app| app.state::<crate::identities::Store>());
        let identities = identities.as_ref().map(|state| state.inner());
        let spawn = |kind| {
            root.as_deref()
                .and_then(|root| self.spawn_companion(Path::new(root), kind))
        };
        let host = collab::Host {
            spawn: &spawn,
            wake_at,
            allow_work,
            identity_scope: identities.zip(root.as_deref()),
        };
        let chat = root
            .as_ref()
            .and_then(|root| inner.collab_chats.get_mut(root));
        let (wake, mut messages, mut closed, alerts, reply) = drain_project(
            &host,
            inner.sessions.tabs_mut(),
            ui_focus,
            browser,
            app.zip(root.as_deref()),
            chat,
            Some(&mut inner.island),
        );
        if let (Some(app), Some(root), Some(wake)) = (app, root.as_deref(), wake)
            && let Err(error) = collab::wake::begin_handoff(app, self, inner, root, wake)
        {
            messages.push(error);
        }

        let mut notices = Vec::new();
        let reply = reply
            .zip(root.as_ref())
            .map(|(reply, root)| (root.clone(), reply));
        if let Some(root) = root {
            inner
                .previews
                .ingest_reads(&root, inner.sessions.tabs_mut());
            notices.push((root, alerts));
        }
        for (root, tabs) in inner.sessions.parked_mut() {
            let spawn = |kind| self.spawn_companion(Path::new(root), kind);
            let host = collab::Host {
                spawn: &spawn,
                wake_at,
                allow_work,
                identity_scope: identities.map(|store| (store, root)),
            };
            let (_, news, idle, alerts, _) = drain_project(
                &host,
                tabs,
                None,
                None,
                app.map(|app| (app, root)),
                inner.collab_chats.get_mut(root),
                None,
            );
            messages.extend(news.into_iter().map(|message| format!("{root}: {message}")));
            closed.extend(idle);
            if !alerts.is_empty() {
                notices.push((root.to_owned(), alerts));
            }
            inner.previews.ingest_reads(root, tabs);
        }
        (messages, closed, notices, reply)
    }
}

/// Fold queued engine updates into the models and publish the tab on screen.
fn publish(app: &AppHandle) {
    let shared = app.state::<Shared>();
    let (snapshot, messages, closed, notices, collab_reply, island) = {
        let mut inner = shared.lock();
        let browser_state = app.state::<crate::browser::Browser>().current();
        let ui_focus = inner.last_ui_focus.clone();
        let wake_at = |at| collab::wake_at(app, at);
        let (messages, closed, notices, collab_reply) = shared.drain_sessions(
            &mut inner,
            ui_focus.as_ref(),
            Some(&browser_state),
            Some(app),
            &wake_at,
        );
        // Setup owns a separate RPC connection. Its prompts never enter a chat transcript.
        {
            let mut slots = shared
                .provider_setup
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let workspace = inner.sessions.workspace().map(|w| w.root.as_str());
            if let Some(setup) =
                slots[SETUP_ACCOUNTS].take_if(|s| s.workspace.as_deref() != workspace)
            {
                let _ = setup.output.send(serde_json::json!({"event":"failed", "message":"The project changed; reopen provider setup."}));
                setup.retire();
            }
            for setup in slots.iter().flatten() {
                for event in setup
                    .engine
                    .drain()
                    .into_iter()
                    .filter_map(engine::provider_setup::panel_event)
                {
                    let _ = setup.output.send(event);
                }
            }
        }
        let active = inner.sessions.tabs_mut().active_mut();
        if let Some(scan) = active
            .model
            .discover_if_due(Instant::now(), Duration::from_secs(300))
        {
            dispatch(app, active.engine.as_ref(), vec![scan]);
        }
        (
            snapshot_of(&mut inner),
            messages,
            closed,
            notices,
            collab_reply,
            collab::island::refresh(&mut inner),
        )
    };
    if let Some(view) = island {
        collab::island::present(app, view);
    }
    collab::deliver(app, collab_reply);
    retire(closed, &shared);
    for (root, alerts) in notices {
        notifications::publish(app, &root, alerts);
    }
    let event = shared
        .published
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .advance(snapshot);
    if let Some(event) = event {
        let _ = app.emit("snapshot", event);
    }
    for message in messages {
        toast(app, &message);
    }
}

fn pump(app: &AppHandle, wake: &Receiver<()>) {
    pump::pump_loop(
        wake,
        FRAME,
        TICK,
        || publish(app),
        || {
            privacy::sync(app);
            collab::web::sync_capture(app);
        },
    );
}

/// Queue one request for the engine on screen.
fn request(app: &AppHandle, shared: &Shared, command: Command) {
    let inner = shared.lock();
    dispatch(
        app,
        inner.sessions.tabs().active().engine.as_ref(),
        vec![command],
    );
}

#[tauri::command]
fn snapshot(shared: State<'_, Shared>) -> SnapshotAt {
    shared
        .published
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .current(|| snapshot_of(&mut shared.lock()))
}

/// Await this particular saved-value read. The reply carries its wire revision; the page
/// still arrives only through the snapshot stream, never through the command response.
#[tauri::command]
async fn refresh_settings(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
) -> Result<serde_json::Value, engine::RpcFailure> {
    let reply = {
        let inner = shared.lock();
        check_settings_destination(&inner, &workspace_root, &expect_session)?;
        request_settings(inner.sessions.tabs().active())?
    };
    rpc_reply_coded(reply, Some(Duration::from_secs(5))).await
}

fn request_settings(tab: &Tab) -> Result<engine::RpcReply, engine::RpcFailure> {
    let Some(engine) = &tab.engine else {
        return Err("Dial is not connected".into());
    };
    if tab.model.settings_schema.is_none() {
        engine.enqueue(Command::SettingsSchema)?;
    }
    // Asked each time the page opens: a `/models` refresh or a download can add image models.
    engine.enqueue(Command::ListImageModels)?;
    Ok(engine.submit(Command::GetSettings)?)
}

/// The agent reads the selected tab's settings, never another tab's page after a switch.
pub(crate) fn agent_settings(
    app: &AppHandle,
    timeout: Duration,
) -> Result<(SettingsView, String, SessionScope), String> {
    let shared = app.state::<Shared>();
    let (root, session, mut view) = {
        let inner = shared.lock();
        let root = inner
            .sessions
            .workspace()
            .ok_or("Open a folder first")?
            .root
            .clone();
        let tab = inner.sessions.tabs().active();
        let session = SessionScope {
            session_id: tab.session().map(str::to_owned),
            engine_id: Some(tab.id),
        };
        check_scope(&inner, &root, &session).map_err(|e| e.to_string())?;
        let _ = request_settings(tab).map_err(|e| e.to_string())?;
        (root, session, tab.model.settings_view.clone())
    };
    let start = Instant::now();
    loop {
        if let Some(view) = view {
            return Ok((view.as_ref().clone(), root, session));
        }
        if start.elapsed() >= timeout {
            return Err("The engine has not sent its settings; is it connected?".into());
        }
        thread::sleep(Duration::from_millis(150));
        let inner = shared.lock();
        check_scope(&inner, &root, &session).map_err(|e| e.to_string())?;
        view = inner.sessions.tabs().active().model.settings_view.clone();
    }
}

/// Save or reset for the Desktop tool, which runs off the UI thread. The engine can serve
/// settings writes during a turn; applying them waits for that turn to end.
pub(crate) fn agent_save_setting(
    app: &AppHandle,
    key: &str,
    value: Option<serde_json::Value>,
    scope: engine::SettingScope,
    workspace_root: &str,
    session: &SessionScope,
) -> Result<(), String> {
    let reply = {
        let shared = app.state::<Shared>();
        let mut inner = shared.lock();
        check_settings_destination(&inner, workspace_root, session).map_err(|e| e.to_string())?;
        let write = match value {
            Some(value) => engine::SettingsWrite::Set {
                key: key.into(),
                value,
                linked: Default::default(),
            },
            None => engine::SettingsWrite::Reset { key: key.into() },
        };
        inner
            .sessions
            .tabs_mut()
            .active_mut()
            .write_settings(write, scope)?
    };
    setting_write_reply(reply)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn setting_write_reply(reply: engine::RpcReply) -> Result<serde_json::Value, engine::RpcFailure> {
    reply
        .recv_timeout(Duration::from_secs(30))
        .map_err(|_| engine::unconfirmed_settings_write())?
}

fn check_settings_destination(
    inner: &Inner,
    root: &str,
    session: &SessionScope,
) -> Result<(), engine::RpcFailure> {
    inner.sessions.allow_work()?;
    check_worker_scope(inner, root, session)
}

#[cfg(any(target_os = "macos", test))]
fn requests_screen_access(write: &engine::SettingsWrite) -> bool {
    let engine::SettingsWrite::Set { key, value, linked } = write else {
        return false;
    };
    let enables = |key: &str, value: &serde_json::Value| {
        matches!(key, "replay.enabled" | "replay.audio") && value == true
    };
    enables(key, value) || linked.iter().any(|(key, value)| enables(key, value))
}

#[cfg(any(target_os = "macos", test))]
fn request_missing_screen_access(requested: &std::sync::Once, granted: bool, ask: impl FnOnce()) {
    if !granted {
        requested.call_once(ask);
    }
}

// Only an explicit Desktop opt-in may prompt. Replay workers and status reads
// must stay non-interactive, including when restoring a saved preference.
#[cfg(target_os = "macos")]
fn request_replay_screen_access() {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }
    // Screen and sound share one grant. A denial or a pending restart can
    // leave preflight false across multiple settings writes and projects.
    static REQUESTED: std::sync::Once = std::sync::Once::new();
    // SAFETY: Both argument-free functions are available on supported macOS versions.
    unsafe {
        request_missing_screen_access(&REQUESTED, CGPreflightScreenCaptureAccess(), || {
            CGRequestScreenCaptureAccess();
        });
    }
}

/// Await persistence, not the independent runtime reload that may have to wait for the turn.
#[tauri::command]
async fn write_setting(
    shared: State<'_, Shared>,
    write: engine::SettingsWrite,
    scope: engine::SettingScope,
    workspace_root: String,
    expect_session: SessionScope,
) -> Result<serde_json::Value, engine::RpcFailure> {
    #[cfg(target_os = "macos")]
    let request_screen = requests_screen_access(&write);
    let is_replay_capture_key =
        |key: &str| matches!(key, "replay.enabled" | "replay.audio" | "replay.microphone");
    let refresh_replay = match &write {
        engine::SettingsWrite::Set { key, linked, .. } => {
            is_replay_capture_key(key) || linked.keys().any(|key| is_replay_capture_key(key))
        }
        engine::SettingsWrite::Reset { key } => is_replay_capture_key(key),
    };
    let reply = {
        let mut inner = shared.lock();
        check_settings_destination(&inner, &workspace_root, &expect_session)?;
        inner
            .sessions
            .tabs_mut()
            .active_mut()
            .write_settings(write, scope)?
    };
    let saved = tauri::async_runtime::spawn_blocking(move || setting_write_reply(reply))
        .await
        .map_err(|_| engine::unconfirmed_settings_write())??;
    if refresh_replay
        && (saved["saved"].as_bool() == Some(true) || saved["removed"].as_bool() == Some(true))
    {
        #[cfg(target_os = "macos")]
        if request_screen {
            // Persistence already succeeded. Replay status reports missing access
            // even if the OS prompt cannot be shown.
            let _ = tauri::async_runtime::spawn_blocking(request_replay_screen_access).await;
        }
        // Each worker owns a recorder. Ask it to reconcile the saved config now, including
        // parked workers, instead of waiting for the Settings page or the end of its turn.
        let inner = shared.lock();
        for tab in inner
            .sessions
            .tabs_for_settings_write(&workspace_root, scope)
        {
            if let Some(engine) = &tab.engine {
                let _ = engine.rpc("replay_status", serde_json::json!({}));
            }
        }
    }
    Ok(saved)
}

/// Re-read the saved settings and apply them to the session, after several `set_setting` writes
/// made through `engine_call` (roles, presets) so the session rebuilds once.
#[tauri::command]
fn apply_saved_settings(
    shared: State<'_, Shared>,
    workspace_root: Option<String>,
    expect_session: Option<SessionScope>,
) -> Result<bool, String> {
    let mut inner = shared.lock();
    inner.sessions.allow_work()?;
    if let Some(scope) = &expect_session {
        let root = workspace_root
            .as_deref()
            .ok_or("A scoped settings apply must name its workspace")?;
        check_settings_destination(&inner, root, scope).map_err(|e| e.to_string())?;
    }
    if let Some(root) = workspace_root
        && inner.sessions.root() != Some(root.as_str())
    {
        return Err("The open workspace changed before settings could be applied".into());
    }
    let tab = inner.sessions.tabs_mut().active_mut();
    if !matches!(
        tab.model.connection(),
        crate::model::Connection::Live { .. }
    ) {
        return Err("Dial is not connected".into());
    }
    tab.enqueue_saved_settings()?;
    Ok(true)
}

/// Apply the preset on the selected tab's worker, after any running turn, and wait for the engine's result.
#[tauri::command]
async fn apply_model_preset(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    name: Option<String>,
    roles: serde_json::Value,
    main: Option<engine::PresetModel>,
) -> Result<bool, String> {
    let reply = {
        let mut inner = shared.lock();
        check_settings_destination(&inner, &workspace_root, &expect_session)
            .map_err(|e| e.to_string())?;
        let session_id = expect_session
            .session_id
            .ok_or("Open a session before applying a preset")?;
        inner
            .sessions
            .tabs_mut()
            .active_mut()
            .apply_preset(session_id, name, roles, main)?
    };
    shared.poke();
    // `false`: another preset replaced this one before the turn ended.
    rpc_reply(reply, None)
        .await
        .map(|applied| applied.as_bool() != Some(false))
}

#[tauri::command]
async fn recent_workspaces(app: AppHandle) -> Result<Vec<Workspace>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Shared>().recent_workspaces(Path::is_dir)
    })
    .await
    .map_err(|error| error.to_string())
}

/// Remove a folder from the recent projects list. The folder and its sessions stay on disk.
#[tauri::command]
async fn forget_workspace(app: AppHandle, path: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Shared>().recents().forget(Path::new(&path))
    })
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
fn open_workspace(
    app: AppHandle,
    shared: State<'_, Shared>,
    store: State<'_, crate::types::Store>,
    path: String,
) -> Result<(), String> {
    let path = PathBuf::from(&path);
    let path = path.canonicalize().unwrap_or(path);
    if !path.is_dir() {
        return Err(format!("{} is not a folder", path.display()));
    }
    let previous = shared.root().ok();
    if shared.open(&path)? {
        collab::stop(&app);
        if let Some(root) = previous {
            app.state::<crate::app_runner::AppRunner>()
                .revoke_vm_launch(&root.to_string_lossy());
        }
        crate::types::follow_project(&app, &store, &path);
        app.state::<crate::watcher::WorkspaceWatcher>().watch(&path);
        scheduler_project_opened(&app);
    }
    Ok(())
}

#[tauri::command]
async fn reconnect(
    shared: State<'_, Shared>,
    workspace_root: Option<String>,
    expect_session: Option<SessionScope>,
) -> Result<(), String> {
    let reply = match (workspace_root.as_deref(), expect_session.as_ref()) {
        (None, None) => shared.reconnect(None)?,
        (Some(root), Some(scope)) => shared.reconnect(Some((root, scope)))?,
        _ => return Err("A scoped reconnect must name its workspace and session".into()),
    };
    let Some(reply) = reply else { return Ok(()) };
    tauri::async_runtime::spawn_blocking(move || {
        reply
            .recv_timeout(Duration::from_secs(120))
            .map_err(|_| "Dial did not confirm that the session restarted".to_owned())?
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The Appearance switches changed (or the window reports them at startup). Engines started from
/// now on get the matching guidance; an idle session restarts into itself so it applies at once.
#[tauri::command]
fn set_answer_style(shared: State<'_, Shared>, cards: bool, diagrams: bool) -> Result<(), String> {
    let style = crate::answer_style::AnswerStyle { cards, diagrams };
    {
        let mut current = shared
            .answer_style
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *current == style {
            return Ok(());
        }
        *current = style;
    }
    if let Some(file) = crate::answer_style::file(shared.home.as_deref().map(Path::new)) {
        crate::answer_style::save(&file, style)?;
    }
    let has_engine = {
        let mut inner = shared.lock();
        inner.sessions.workspace().is_some()
            && inner.sessions.tabs_mut().active_mut().engine.is_some()
    };
    if has_engine {
        // A running turn keeps its engine; the next one started picks the switches up.
        let _ = shared.reconnect(None);
    }
    Ok(())
}

/// Which engine binary is in use, how it was chosen, and what went wrong at startup. An engine
/// installed since then (`engine_install`) replaces the one chosen at start.
#[tauri::command]
fn startup_diagnostics(shared: State<'_, Shared>) -> launcher::Startup {
    let mut report = launcher::startup();
    if let Some(engine) = shared
        .selected
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        if Some(&engine.program) != report.engine.as_ref() {
            report.engine = Some(engine.program.clone());
            report.origin = Some(launcher::EngineOrigin::Desktop);
        }
        report
            .warnings
            .extend(engine.browser_warning.iter().cloned());
    }
    report
}

/// The engine binary, or why there is none (the design preview).
fn engine_program(shared: &Shared) -> Result<PathBuf, String> {
    shared
        .program()
        .ok_or_else(|| "The design preview has no engine".to_owned())
}

/// The engine picked in Settings › Updates, and the start-up rule that outranks it, if any.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineChoiceView {
    choice: Option<launcher::EngineChoice>,
    /// `flag` or `env` when `--dial` or `DIAL_BIN` chose the engine instead.
    overridden_by: Option<launcher::EngineOrigin>,
}

fn outranked() -> Option<launcher::EngineOrigin> {
    launcher::startup().origin.filter(|o| {
        matches!(
            o,
            launcher::EngineOrigin::Flag | launcher::EngineOrigin::Env
        )
    })
}

#[tauri::command]
fn engine_choice_get(shared: State<'_, Shared>) -> EngineChoiceView {
    let dir = launcher::app_dir(shared.home.as_deref().map(Path::new));
    EngineChoiceView {
        choice: launcher::load_choice(dir.as_deref()),
        overridden_by: outranked(),
    }
}

/// Save the engine choice (`None`: the usual order) for the next start and, unless `--dial` or
/// `DIAL_BIN` chose the engine, use it for engines started from now on. Running sessions keep
/// theirs until reconnected; the UI offers that.
#[tauri::command]
async fn engine_choice_set(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    choice: Option<launcher::EngineChoice>,
) -> Result<launcher::Startup, String> {
    if webview.label() != "main" {
        return Err("Only the app UI can choose the engine".into());
    }
    engine_program(&shared)?;
    let home = shared.home.clone();
    let dir = launcher::app_dir(home.as_deref().map(Path::new))
        .ok_or("Could not locate the Desktop settings directory")?;
    let selection = tauri::async_runtime::spawn_blocking(move || {
        if let Some(launcher::EngineChoice::Custom { path }) = &choice {
            if !path.is_absolute() {
                return Err("Choose the engine by its full path".to_owned());
            }
            launcher::engine_version(path)?;
        }
        launcher::save_choice(&dir, choice.as_ref())?;
        if outranked().is_some() {
            return Ok(None);
        }
        let path = launcher::search_path();
        let (program, origin) = launcher::locate_dial(
            None,
            None,
            choice.as_ref(),
            path.as_deref(),
            home.as_deref().map(Path::new),
        );
        Ok(Some((SelectedEngine::prepare(program), origin)))
    })
    .await
    .map_err(|error| error.to_string())??;
    if let Some((engine, origin)) = selection {
        launcher::note_engine(&engine.program, origin);
        *shared
            .selected
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(engine);
    }
    Ok(startup_diagnostics(shared))
}

/// `path --version`, so a picked binary is known to run before it is saved.
#[tauri::command]
async fn engine_validate(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || launcher::engine_version(Path::new(&path)))
        .await
        .map_err(|error| error.to_string())?
}

/// Where engine subcommands that need no project run: the open project, else the home folder.
fn cli_cwd(shared: &Shared) -> Option<PathBuf> {
    shared
        .root()
        .ok()
        .or_else(|| shared.home.as_deref().map(PathBuf::from))
}

pub(crate) fn active_workspace(app: &AppHandle) -> Option<PathBuf> {
    app.state::<Shared>().root().ok()
}

pub(crate) fn runtime_cli(app: &AppHandle) -> Result<(PathBuf, Option<PathBuf>), String> {
    let shared = app.state::<Shared>();
    Ok((engine_program(&shared)?, cli_cwd(&shared)))
}

pub(crate) fn main_only(webview: &tauri::Webview, what: &str) -> Result<(), String> {
    if webview.label() == "main" {
        Ok(())
    } else {
        Err(format!("Only the app UI can {what}"))
    }
}
/// Whether an RPC reply error says the connected engine does not implement the method.
fn rpc_method_unsupported(error: &str) -> bool {
    engine::method_unsupported(error)
}

/// Try calling a native `dial rpc` method on the active tab's live engine.
/// Returns `Ok(Some(value))` on success, `Ok(None)` when no engine is connected or the engine is
/// too old to implement `method` (caller should fall back to `engine_cli`), or `Err(error)` on a
/// genuine engine error (caller must not re-run via CLI).
async fn try_active_rpc(
    shared: &Shared,
    method: &'static str,
    params: serde_json::Value,
    timeout: Duration,
) -> Result<Option<serde_json::Value>, String> {
    let reply = {
        let inner = shared.lock();
        let tab = inner.sessions.tabs().active();
        match tab.engine.as_ref() {
            Some(engine) => match engine.rpc(method, params) {
                Ok(reply) => reply,
                Err(_) => return Ok(None),
            },
            None => return Ok(None),
        }
    };
    match rpc_reply(reply, Some(timeout)).await {
        Ok(value) => Ok(Some(value)),
        Err(error) if rpc_method_unsupported(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// `dial doctor --all`: every optional capability and whether it is installed.
/// Prefers the live engine's native `doctor` RPC method and falls back to `dial doctor`.
#[tauri::command]
async fn doctor_report(
    shared: State<'_, Shared>,
) -> Result<crate::engine_cli::DoctorReport, String> {
    if let Some(value) = try_active_rpc(
        &shared,
        "doctor",
        serde_json::json!({ "all": true }),
        Duration::from_secs(60),
    )
    .await?
        && let Ok(report) = serde_json::from_value::<crate::engine_cli::DoctorReport>(value)
    {
        return Ok(report);
    }
    let (program, cwd) = (engine_program(&shared)?, cli_cwd(&shared));
    tauri::async_runtime::spawn_blocking(move || {
        crate::engine_cli::doctor(&program, cwd.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// `dial doctor --fix <id>`: what the setup would run, or with `apply` the setup itself.
#[tauri::command]
async fn doctor_fix(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    id: String,
    apply: bool,
    workspace_root: Option<String>,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<String, String> {
    main_only(&webview, "set up capabilities")?;
    let progress = progress.map(|id| id.channel_on(webview));
    let cwd = if let Some(root) = workspace_root {
        let current = shared.root()?;
        if current != Path::new(&root) {
            return Err("The open workspace changed; review setup again".into());
        }
        Some(current)
    } else {
        cli_cwd(&shared)
    };
    let program = engine_program(&shared)?;
    tauri::async_runtime::spawn_blocking(move || {
        let running = apply.then(|| crate::setups::begin(&id)).transpose()?;
        let cancel = running.as_ref().map(|setup| &*setup.cancel);
        crate::engine_cli::doctor_fix(&program, cwd.as_deref(), &id, apply, progress, cancel)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Ask the running setup `id` (a capability or a local runtime) to stop; `false` when it is not
/// running. The setup's own call reports the outcome.
#[tauri::command]
fn setup_cancel(webview: tauri::Webview, id: String) -> Result<bool, String> {
    main_only(&webview, "cancel a setup")?;
    Ok(crate::setups::cancel(&id))
}

/// `dial doctor --fix <id> --use <path>`: use an existing local model server, or (`None`) stop.
#[tauri::command]
async fn use_executable(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    id: String,
    path: Option<PathBuf>,
) -> Result<String, String> {
    main_only(&webview, "choose an executable")?;
    let (program, cwd) = (engine_program(&shared)?, cli_cwd(&shared));
    tauri::async_runtime::spawn_blocking(move || {
        crate::engine_cli::use_executable(&program, cwd.as_deref(), &id, path.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Scoped voice-only setup, shared by the main window and the current Companion widget.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn voice_setup(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    generation: Option<u32>,
    workspace_root: Option<String>,
    expect_session: Option<SessionScope>,
    kind: String,
    choice: Option<String>,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<serde_json::Value, String> {
    let root = if let Some(generation) = generation {
        collab::web::owner(&webview, webview.app_handle(), generation)?
    } else {
        main_only(&webview, "set up voice")?;
        let root = workspace_root.ok_or("Voice setup requires an open workspace")?;
        let scope = expect_session.ok_or("Voice setup requires an open session")?;
        check_settings_destination(&shared.lock(), &root, &scope).map_err(|err| err.to_string())?;
        root
    };
    let program = engine_program(&shared)?;
    let home = shared.dial_home.clone();
    let progress = progress.map(|id| id.channel_on(webview));
    tauri::async_runtime::spawn_blocking(move || {
        let root = Path::new(&root);
        if !root.is_dir() {
            return Err("The voice setup workspace is no longer available".into());
        }
        crate::engine_cli::voice_setup(
            &program,
            root,
            home.as_deref(),
            &kind,
            choice.as_deref(),
            |event| {
                if let Some(channel) = &progress {
                    let _ = channel.send(event);
                }
            },
        )
    })
    .await
    .map_err(|err| err.to_string())?
}

/// Audio inputs the engine can record from, by the names `voice.stt.input_device` matches,
/// and which one the system uses by default.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Microphones {
    names: Vec<String>,
    default: Option<String>,
}

fn microphone_name(device: &cpal::Device) -> Option<String> {
    use cpal::traits::DeviceTrait;
    Some(device.description().ok()?.name().to_owned())
}

/// Listing devices needs no microphone permission and reads no audio.
#[tauri::command]
async fn list_microphones() -> Result<Microphones, String> {
    tauri::async_runtime::spawn_blocking(|| {
        use cpal::traits::HostTrait;
        let host = cpal::default_host();
        let default = host
            .default_input_device()
            .and_then(|device| microphone_name(&device));
        let mut names: Vec<String> = host
            .input_devices()
            .map_err(|err| format!("Could not list microphones: {err}"))?
            .filter_map(|device| microphone_name(&device))
            .filter(|name| !name.trim().is_empty())
            .collect();
        names.dedup();
        Ok(Microphones { names, default })
    })
    .await
    .map_err(|err| err.to_string())?
}

/// Download/install a local inference runtime on demand when the user selects it.
#[tauri::command]
async fn runtime_setup(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    runtime: String,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<bool, String> {
    main_only(&webview, "set up a local inference runtime")?;
    let progress = progress.map(|id| id.channel_on(webview));
    let (program, cwd) = runtime_cli(&app)?;
    crate::model_library::runtime_setup_with(app, program, cwd, runtime, progress).await
}

/// The stored accounts of an OAuth provider; `action` is `select` or `remove` with `key`.
/// Prefers the live engine's native `auth_accounts` RPC method and falls back to `dial auth accounts`.
#[tauri::command]
async fn auth_accounts(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    provider: String,
    action: Option<String>,
    key: Option<String>,
) -> Result<Vec<crate::engine_cli::Account>, String> {
    main_only(&webview, "manage accounts")?;
    let action_name = match action.as_deref() {
        None | Some("list") => "list",
        Some("select") => "select",
        Some("remove") => "remove",
        Some(other) => return Err(format!("Unknown account action `{other}`")),
    };
    let mut params = serde_json::json!({ "provider": &provider, "action": action_name });
    if let Some(k) = key.as_deref().filter(|s| !s.is_empty()) {
        params["key"] = serde_json::json!(k);
    }
    if let Some(value) =
        try_active_rpc(&shared, "auth_accounts", params, Duration::from_secs(30)).await?
        && let Ok(accounts) = crate::engine_cli::parse_accounts_json(&value.to_string())
    {
        return Ok(accounts);
    }
    let (program, cwd) = (engine_program(&shared)?, cli_cwd(&shared));
    tauri::async_runtime::spawn_blocking(move || {
        use crate::engine_cli::AccountAction;
        let key = key.unwrap_or_default();
        let action = match action.as_deref() {
            None | Some("list") => AccountAction::List,
            Some("select") => AccountAction::Select(&key),
            Some("remove") => AccountAction::Remove(&key),
            Some(other) => return Err(format!("Unknown account action `{other}`")),
        };
        crate::engine_cli::accounts(&program, cwd.as_deref(), &provider, action)
    })
    .await
    .map_err(|error| error.to_string())?
}
fn cli_link_now(shared: &Shared) -> Result<crate::engine_cli::CliLink, String> {
    let engine = engine_program(shared)?;
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let link = crate::engine_cli::link_path(
        std::env::consts::OS,
        shared.home.as_deref().map(Path::new),
        local.as_deref(),
    )
    .ok_or("Could not locate your home folder")?;
    let dirs: Vec<PathBuf> = launcher::search_path()
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let mut status = crate::engine_cli::link_status(&engine, &link, &dirs);
    if let (Some(home), Some(dir)) = (shared.home.as_deref(), link.parent()) {
        let shell = std::env::var("SHELL").unwrap_or_default();
        let zdotdir = std::env::var_os("ZDOTDIR").map(PathBuf::from);
        status.shell = crate::engine_cli::shell_path(
            std::env::consts::OS,
            &shell,
            Path::new(home),
            zdotdir.as_deref(),
            dir,
        );
    }
    Ok(status)
}

/// Whether `dial` in a terminal runs the engine Desktop uses.
#[tauri::command]
fn cli_link_status(shared: State<'_, Shared>) -> Result<crate::engine_cli::CliLink, String> {
    cli_link_now(&shared)
}

/// Add (or with `remove`, take away) the `dial` terminal command for Desktop's engine.
#[tauri::command]
fn cli_link_set(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    remove: bool,
) -> Result<crate::engine_cli::CliLink, String> {
    main_only(&webview, "change the terminal command")?;
    let now = cli_link_now(&shared)?;
    if remove {
        crate::engine_cli::link_remove(&now.link)?;
    } else {
        crate::engine_cli::link_install(&now.engine, &now.link)?;
    }
    cli_link_now(&shared)
}

/// Put the `dial` command's folder on PATH for new terminals: one line appended to the login
/// shell's profile. The UI shows the file and the line before asking for this.
#[tauri::command]
fn cli_path_add(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
) -> Result<crate::engine_cli::CliLink, String> {
    main_only(&webview, "change your shell profile")?;
    let now = cli_link_now(&shared)?;
    let setup = now.shell.as_ref().ok_or("Dial does not know this shell's profile, so it changed nothing. Add the folder to PATH in your shell's own settings.")?;
    crate::engine_cli::shell_path_add(setup)?;
    cli_link_now(&shared)
}

/// Read the login shell's PATH and API keys again. Engines started afterwards get them; the UI
/// restarts the current chat's engine. Returns variable names, never values.
#[tauri::command]
async fn shell_env_reload(webview: tauri::Webview) -> Result<launcher::ShellEnvReload, String> {
    main_only(&webview, "reload the shell environment")?;
    tauri::async_runtime::spawn_blocking(launcher::reload_shell_env)
        .await
        .map_err(|error| error.to_string())?
}

/// One fixed maintenance report from the engine's CLI (`gc`, `images`, `ps`, `rules`), as JSON.
#[tauri::command]
async fn engine_report(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    kind: String,
    apply: Option<bool>,
    target: Option<String>,
) -> Result<serde_json::Value, String> {
    main_only(&webview, "run engine maintenance")?;
    let (program, cwd) = (engine_program(&shared)?, cli_cwd(&shared));
    tauri::async_runtime::spawn_blocking(move || {
        crate::engine_cli::report(
            &program,
            cwd.as_deref(),
            &kind,
            apply.unwrap_or(false),
            target.as_deref(),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Exported and imported settings files are small text; anything larger is not one.
const SETTINGS_FILE_LIMIT: u64 = 1 << 20;

/// Write a settings export to the path the user picked in the save dialog. App UI only.
#[tauri::command]
async fn settings_file_write(
    webview: tauri::Webview,
    path: String,
    text: String,
) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Exporting settings is only available in the app UI".into());
    }
    if text.len() as u64 > SETTINGS_FILE_LIMIT {
        return Err("The export is too large".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::write(&path, text).map_err(|e| format!("Could not write {path}: {e}"))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Read a settings file the user picked in the open dialog. App UI only.
#[tauri::command]
async fn settings_file_read(webview: tauri::Webview, path: String) -> Result<String, String> {
    if webview.label() != "main" {
        return Err("Importing settings is only available in the app UI".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let size = std::fs::metadata(&path)
            .map_err(|e| format!("Could not read {path}: {e}"))?
            .len();
        if size > SETTINGS_FILE_LIMIT {
            return Err(format!("{path} is too large to be a settings file"));
        }
        std::fs::read_to_string(&path).map_err(|e| format!("Could not read {path}: {e}"))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The program paths from an imported settings file that name no file here. App UI only.
#[tauri::command]
async fn settings_missing_programs(
    webview: tauri::Webview,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    main_only(&webview, "check imported settings")?;
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .into_iter()
            .filter(|path| !std::path::Path::new(path).is_file())
            .collect()
    })
    .await
    .map_err(|error| error.to_string())
}

/// Ask the engine whether a newer Dial release exists (`dial update --check --json`).
#[tauri::command]
async fn engine_update_check(
    shared: State<'_, Shared>,
) -> Result<updates::EngineUpdateView, String> {
    let program = engine_program(&shared)?;
    tauri::async_runtime::spawn_blocking(move || updates::check_engine(&program))
        .await
        .map_err(|error| error.to_string())
}

/// Update the engine the way it was installed (`dial update`). Running engines keep the old
/// version until they are reconnected; the UI decides when.
#[tauri::command]
async fn engine_update(
    shared: State<'_, Shared>,
    webview: tauri::Webview,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<String, String> {
    let program = engine_program(&shared)?;
    let progress = progress.map(|id| id.channel_on(webview));
    if launcher::is_bundled(&program) {
        return Err("The engine shipped inside Dial Desktop updates with the app. To run a newer engine now, choose Install Desktop copy.".into());
    }
    tauri::async_runtime::spawn_blocking(move || updates::update_engine(&program, progress))
        .await
        .map_err(|error| error.to_string())?
}

/// Install a separate signed release. Running engines only switch when reconnected.
#[tauri::command]
async fn engine_install(
    shared: State<'_, Shared>,
    webview: tauri::Webview,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<String, String> {
    engine_program(&shared)?;
    let progress = progress.map(|id| id.channel_on(webview));
    let directory = launcher::app_dir(shared.home.as_deref().map(Path::new))
        .ok_or("Could not locate the Desktop settings directory")?;
    let (engine, log) = tauri::async_runtime::spawn_blocking(move || {
        updates::install_engine(&directory, progress)
            .map(|(program, log)| (SelectedEngine::prepare(program), log))
    })
    .await
    .map_err(|error| error.to_string())??;
    *shared
        .selected
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(engine);
    // Let the UI distinguish installation from reconnecting; reconnect itself protects live work.
    Ok(log)
}

/// Whether this build checks for app updates: only release builds, whose config holds the key.
#[tauri::command]
fn app_updates_enabled(app: AppHandle) -> bool {
    updates::updater_configured(app.config().plugins.0.get("updater")) && !cfg!(debug_assertions)
}

#[tauri::command]
fn app_try_reserve_restart(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    confirmed: Vec<u32>,
) -> Result<RestartDecision, String> {
    if webview.label() != "main" {
        return Err("Only the app UI can reserve a restart".into());
    }
    let _starts = match shared.service_starts.try_write() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::WouldBlock) => return Ok(RestartDecision::Busy),
        Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
    };
    window::Inventory::services(webview.app_handle()).allow_update()?;
    let mut inner = shared.lock();
    let mut terminals = shared.terminals();
    let decision = inner
        .sessions
        .reserve_restart(terminals.open_ids(), &confirmed)?;
    if decision == RestartDecision::Reserved {
        terminals.close_all();
    }
    Ok(decision)
}

#[tauri::command]
fn app_release_restart(webview: tauri::Webview, shared: State<'_, Shared>) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Only the app UI can release a restart".into());
    }
    shared.lock().sessions.release_restart();
    shared.poke();
    Ok(())
}

fn check_session(
    inner: &Inner,
    workspace_root: &str,
    session_id: Option<&str>,
) -> Result<(), String> {
    if inner.sessions.root() != Some(workspace_root)
        || inner
            .sessions
            .tabs()
            .active()
            .model
            .conversation
            .session_id()
            != session_id
    {
        return Err("The active session changed; try again from that session".into());
    }
    Ok(())
}

/// The workspace is passed alongside this scope. Mutations tied to a worker also require its ID
/// so a replacement that opens the same journal cannot receive a stale request.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionScope {
    session_id: Option<String>,
    engine_id: Option<u64>,
}

/// Refuses unless `scope`'s session is the one shown in `workspace_root`, with no switch queued.
fn check_scope(
    inner: &Inner,
    workspace_root: &str,
    scope: &SessionScope,
) -> Result<(), engine::RpcFailure> {
    inner
        .sessions
        .check_scope(workspace_root, scope.engine_id, scope.session_id.as_deref())
        .map_err(|message| engine::RpcFailure::Coded {
            code: "scope_changed".into(),
            message,
        })
}

fn check_worker_scope(
    inner: &Inner,
    root: &str,
    scope: &SessionScope,
) -> Result<(), engine::RpcFailure> {
    if scope.engine_id != Some(inner.sessions.tabs().active().id) {
        return Err(engine::RpcFailure::Coded {
            code: "scope_changed".into(),
            message: crate::tabs::SCOPE_CHANGED.into(),
        });
    }
    check_scope(inner, root, scope)
}

fn submit_control(
    shared: &Shared,
    root: &str,
    scope: &SessionScope,
    command: Command,
) -> Result<engine::RpcReply, String> {
    let inner = shared.lock();
    check_worker_scope(&inner, root, scope).map_err(|error| error.to_string())?;
    inner
        .sessions
        .tabs()
        .active()
        .engine
        .as_ref()
        .ok_or("Dial is not connected")?
        .submit(command)
}

async fn control_reply(reply: engine::RpcReply) -> Result<(), String> {
    rpc_reply(reply, Some(Duration::from_secs(15)))
        .await
        .map(|_| ())
}

async fn rpc_reply(
    reply: engine::RpcReply,
    timeout: Option<Duration>,
) -> Result<serde_json::Value, String> {
    rpc_reply_coded(reply, timeout)
        .await
        .map_err(|error| error.to_string())
}

async fn rpc_reply_coded(
    reply: engine::RpcReply,
    timeout: Option<Duration>,
) -> Result<serde_json::Value, engine::RpcFailure> {
    tauri::async_runtime::spawn_blocking(move || match timeout {
        Some(timeout) => reply
            .recv_timeout(timeout)
            .map_err(|e| format!("No reply from Dial: {e}"))?,
        None => reply
            .recv()
            .map_err(|_| "Dial disconnected before confirming the request".to_owned())?,
    })
    .await
    .map_err(|e| e.to_string())?
}

fn workspace_rpc(
    shared: &Shared,
    root: &str,
    method: &'static str,
    params: serde_json::Value,
) -> Result<engine::RpcReply, String> {
    workspace_rpc_scoped(shared, root, None, method, params).map_err(|error| error.to_string())
}

/// Sends `method` to the open tab's engine. With `scope`, the send happens only while that tab still
/// shows the session the call was made for; the check and the send share one lock.
fn workspace_rpc_scoped(
    shared: &Shared,
    root: &str,
    scope: Option<&SessionScope>,
    method: &'static str,
    params: serde_json::Value,
) -> Result<engine::RpcReply, engine::RpcFailure> {
    let inner = shared.lock();
    inner.sessions.allow_work()?;
    if let Some(scope) = scope {
        if matches!(
            method,
            "undo" | "export" | "branch_session" | "pack_session" | "label_session"
        ) {
            check_worker_scope(&inner, root, scope)?;
        } else {
            check_scope(&inner, root, scope)?;
        }
    } else if inner.sessions.root() != Some(root) {
        return Err("The project changed. Try again from the current project.".into());
    }
    let tab = inner.sessions.tabs().active();
    tab.engine
        .as_ref()
        .ok_or("Dial is not connected")?
        .rpc(method, params)
        .map_err(Into::into)
}

/// Engine methods the UI may call directly through [`engine_call`], with how long each may take.
/// Read-only views and small, explicit changes the user starts from a control; anything that
/// starts a turn, contacts a relay or needs an interactive sign-in stays out.
const ENGINE_CALLS: &[(&str, u64)] = &[
    ("auth_providers", 20),
    ("get_available_commands", 20),
    ("platform_capabilities", 15),
    ("get_session_stats", 20),
    ("usage", 60),
    ("stats", 60),
    ("get_modes", 20),
    ("set_mode", 120),
    ("plan", 20),
    ("list_dirs", 20),
    ("add_dir", 20),
    ("remove_dir", 20),
    ("list_jobs", 20),
    ("stop_job", 30),
    ("send_job_input", 20),
    ("list_checks", 30),
    ("add_check", 30),
    ("edit_check", 30),
    ("remove_check", 30),
    // Tests one project check: waits for the owner's approval, then runs for up to ten minutes.
    ("run_shell", 3600),
    // Both wait for the owner's approval, then run in the originating chat.
    ("loop_condition", 3600),
    ("generate_image", 3600),
    ("list_skills", 60),
    ("skill_action", 120),
    ("list_extensions", 30),
    ("memory", 30),
    ("list_schedules", 20),
    ("schedule_log", 20),
    ("schedule_status", 20),
    ("compute_status", 20),
    ("add_schedule", 20),
    ("remove_schedule", 20),
    ("list_checkpoints", 20),
    ("checkpoint_files", 20),
    ("checkpoint_diff", 20),
    ("restore_checkpoint_files", 60),
    ("restore_checkpoint_hunk", 60),
    ("label_session", 20),
    ("save_session", 20),
    ("restart_model", 60),
    ("warm_local_model", 180),
    ("wrap_up_thinking", 10),
    ("background_command", 10),
    ("set_session_review_threshold", 10),
    ("get_settings", 20),
    ("get_default_thinking", 20),
    ("set_default_thinking", 20),
    ("get_model_settings", 20),
    ("set_model_setting", 20),
    ("set_setting", 20),
    ("reset_setting", 20),
    ("extension_action", 180),
    ("list_models", 60),
    ("verify_model_role", 300),
    ("set_role_model", 20),
    ("image_settings", 20),
    // Slash commands typed with their arguments (see `src/commandRunner.ts`).
    ("state", 20),
    ("list_sessions", 20),
    ("resolve_session", 20),
    ("search_sessions", 60),
    ("export", 60),
    ("session_diagnostic", 120),
    ("learning_status", 30),
    ("changelog", 20),
    ("diagnostic_report", 60),
    ("undo_preview", 20),
    ("undo", 120),
    ("goal", 600),
    ("contract", 600),
    ("side_thread", 120),
    ("task_start", 120),
    ("task_status", 20),
    ("task_message", 20),
    ("task_cancel", 30),
    ("archive", 60),
    ("pack_session", 120),
    ("branch_session", 60),
    ("move_saved_session", 300),
    ("evidence", 60),
    ("evidence_correct", 30),
    ("evidence_compare", 300),
    ("policy", 20),
    ("reliability", 20),
    ("code_history", 60),
    ("security_report", 30),
    ("security_disposition", 30),
    // Several reviewer tasks; the sheet offers Stop.
    ("security_scan", 3600),
    ("benchmark", 60),
    ("collaboration_start", 60),
    ("collaboration_status", 20),
    ("collaboration_stop", 30),
    ("collaboration_leave", 30),
    ("collaboration_join", 60),
    ("apply_settings", 180),
    ("mcp_logout", 30),
    ("logout", 60),
    ("list_permission_rules", 20),
    ("add_permission_rule", 30),
    ("remove_permission_rule", 30),
    ("side_promote", 60),
    ("collaboration_invite", 30),
    ("collaboration_answer", 30),
    ("research_status", 30),
    ("runtime_update", 1800),
    ("training_status", 30),
    // Training exports (fuse, GGUF conversion/quantization, EXL3 quantization) can take minutes.
    ("training_action", 1800),
    ("list_hooks", 20),
    ("ssh_hosts", 20),
    ("list_worktrees", 20),
    ("create_worktree", 180),
    ("remove_worktree", 120),
    ("fork_worktree", 120),
    ("project_understanding", 60),
    ("project_experience", 30),
    ("suggest_prompt", 20),
    ("import_candidates", 30),
    ("import_session", 120),
    ("session_tree", 20),
    ("tree_navigate", 60),
    ("reset_provider_stream", 20),
    // Waits for the owner's answer to the plan's approval card.
    ("review_plan", 3600),
    ("computer_status", 30),
    ("mic_test", 20),
    ("replay_status", 20),
    ("replay_save", 30),
    // Held-out evaluation of a learned candidate: unloads the model and can run for a long time.
    ("research_action", 3600),
];

fn engine_call_policy(method: &str, scoped: bool) -> Result<(&'static str, u64), String> {
    let &(method, secs) = ENGINE_CALLS
        .iter()
        .find(|(name, _)| *name == method)
        .ok_or_else(|| format!("Dial Desktop does not call `{method}`"))?;
    if matches!(
        method,
        "side_thread"
            | "learning_status"
            | "memory"
            | "task_start"
            | "task_status"
            | "task_message"
            | "task_cancel"
            | "runtime_update"
            | "set_role_model"
            | "verify_model_role"
            | "move_saved_session"
            | "undo_preview"
            | "undo"
            | "export"
            | "pack_session"
            | "label_session"
            | "save_session"
            | "branch_session"
            | "session_tree"
            | "tree_navigate"
            | "reset_provider_stream"
            | "review_plan"
            | "security_scan"
            | "fork_worktree"
            | "list_jobs"
            | "stop_job"
            | "send_job_input"
            | "contract"
            | "run_shell"
            | "loop_condition"
            | "generate_image"
            | "set_session_review_threshold"
    ) && !scoped
    {
        return Err(format!(
            "`{method}` must name the session it was requested in"
        ));
    }
    Ok((method, secs))
}

#[cfg(test)]
mod engine_call_tests {
    use super::engine_call_policy;

    #[test]
    fn role_assignment_is_allowed_only_from_a_scoped_desktop_call() {
        assert!(engine_call_policy("set_role_model", true).is_ok());
        assert!(engine_call_policy("set_role_model", false).is_err());
        assert!(engine_call_policy("auth_code", true).is_err());
    }

    #[test]
    fn model_role_verification_requires_the_originating_session_scope() {
        assert!(engine_call_policy("verify_model_role", true).is_ok());
        assert!(engine_call_policy("verify_model_role", false).is_err());
    }

    #[test]
    fn typed_session_actions_require_scope() {
        for method in [
            "learning_status",
            "memory",
            "task_start",
            "task_status",
            "task_message",
            "task_cancel",
            "undo_preview",
            "undo",
            "export",
            "pack_session",
            "label_session",
            "save_session",
            "branch_session",
            "session_tree",
            "tree_navigate",
            "reset_provider_stream",
            "review_plan",
            "security_scan",
            "fork_worktree",
            "list_jobs",
            "stop_job",
            "send_job_input",
            "contract",
            "run_shell",
            "loop_condition",
            "generate_image",
            "set_session_review_threshold",
        ] {
            assert!(engine_call_policy(method, false).is_err());
            assert!(engine_call_policy(method, true).is_ok());
        }
    }
}

/// Call one allowed engine method in the open project and return its result. `expect_session` names
/// the originating session; session-scoped methods require one before dispatch.
#[tauri::command]
async fn engine_call(
    shared: State<'_, Shared>,
    workspace_root: String,
    method: String,
    params: Option<serde_json::Value>,
    expect_session: Option<SessionScope>,
) -> Result<serde_json::Value, engine::RpcFailure> {
    let (method, secs) = engine_call_policy(&method, expect_session.is_some())?;
    if matches!(
        method,
        "list_jobs"
            | "stop_job"
            | "send_job_input"
            | "loop_condition"
            | "generate_image"
            | "set_session_review_threshold"
            | "fork_worktree"
    ) && !expect_session.as_ref().is_some_and(|scope| {
        scope.engine_id.is_some() && scope.session_id.as_deref().is_some_and(|id| !id.is_empty())
    }) {
        return Err(if method == "set_session_review_threshold" {
            "Nudge thresholds must name their exact engine and session"
        } else if method == "fork_worktree" {
            "Worktree forks must name their exact engine and session"
        } else if matches!(method, "loop_condition" | "generate_image") {
            "This command must name its exact engine and session"
        } else {
            "Background jobs must name their exact engine and session"
        }
        .into());
    }
    let params = params.unwrap_or_else(|| serde_json::json!({}));
    if method == "move_saved_session"
        && !params["session_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    {
        return Err("Moving a chat must name its exact session ID".into());
    }
    // Target lookup is a view read; the writes must acknowledge their original destination even
    // if the user switches chats while the journal or archive is being synced.
    let transcript_write =
        method == "pack_session" || (method == "label_session" && params.get("action").is_none());
    let reply = workspace_rpc_scoped(
        &shared,
        &workspace_root,
        expect_session.as_ref(),
        method,
        params,
    )?;
    let result = if matches!(
        method,
        "runtime_update"
            | "set_role_model"
            | "move_saved_session"
            | "fork_worktree"
            | "send_job_input"
            | "generate_image"
            | "set_setting"
            | "reset_setting"
            | "apply_settings"
    ) || transcript_write
    {
        // These writes stay in the scope chosen at dispatch. Switching tabs cannot redirect
        // them or obscure their outcome; a later settings apply has its own scope check.
        rpc_reply_coded(reply, Some(Duration::from_secs(secs))).await?
    } else {
        let mut result = rpc_reply(reply, Some(Duration::from_secs(secs))).await?;
        if let Some(scope) = &expect_session {
            // Session-bound views must not act on replies after the user has switched away.
            check_scope(&shared.lock(), &workspace_root, scope)?;
        }
        if method == "checkpoint_diff" {
            files::limit_checkpoint_diff(&mut result);
        }
        result
    };
    if matches!(method, "restart_model" | "warm_local_model") {
        let inner = shared.lock();
        if inner.sessions.root() == Some(workspace_root.as_str())
            && let Some(engine) = &inner.sessions.tabs().active().engine
        {
            engine.send(Command::State);
        }
    }
    Ok(result)
}

/// The chats `chat_prompts` reads at most, each a bounded recent preview.
const PROMPT_CHATS: usize = 12;

/// Recent prompts of other saved chats in this project, newest chat and prompt first, without
/// repeats. A chat that cannot be read is left out.
#[tauri::command]
async fn chat_prompts(
    shared: State<'_, Shared>,
    workspace_root: String,
    session_ids: Vec<String>,
) -> Result<Vec<String>, String> {
    let mut prompts = Vec::new();
    for id in session_ids.iter().take(PROMPT_CHATS) {
        let reply = workspace_rpc(
            &shared,
            &workspace_root,
            "session_messages",
            serde_json::json!({ "session_id": id, "recent": true }),
        )?;
        let Ok(saved) = rpc_reply(reply, Some(Duration::from_secs(10))).await else {
            continue;
        };
        for prompt in crate::session_preview::typed_prompts(saved["messages"].as_array()) {
            if !prompts.contains(&prompt) {
                prompts.push(prompt);
            }
        }
    }
    Ok(prompts)
}

#[tauri::command]
async fn search_transcripts(
    shared: State<'_, Shared>,
    workspace_root: String,
    query: String,
    limit: usize,
) -> Result<serde_json::Value, String> {
    let query = query.trim();
    if query.is_empty() || query.len() > 4096 {
        return Err("Enter a search between 1 and 4096 bytes".into());
    }
    if !(1..=1000).contains(&limit) {
        return Err("Search limit must be between 1 and 1000".into());
    }
    let reply = workspace_rpc(
        &shared,
        &workspace_root,
        "search_sessions",
        serde_json::json!({"query": query, "limit": limit}),
    )?;
    rpc_reply(reply, Some(Duration::from_secs(20))).await
}

#[tauri::command]
async fn local_model_removal(
    shared: State<'_, Shared>,
    workspace_root: String,
    model: String,
    dry_run: bool,
) -> Result<serde_json::Value, String> {
    let reply = {
        let inner = shared.lock();
        if inner.sessions.root() != Some(workspace_root.as_str()) {
            return Err("The project changed. Reopen the model picker and try again.".into());
        }
        let tab = inner.sessions.tabs().active();
        if !tab
            .model
            .models
            .iter()
            .any(|row| row.local && row.model_id == model)
        {
            return Err(
                "Dial no longer lists this downloaded model. Reload the model list.".into(),
            );
        }
        if !dry_run {
            inner.sessions.check_model_removal(&model)?;
        }
        tab.engine.as_ref().ok_or("Dial is not connected")?.rpc(
            "delete_local_model",
            serde_json::json!({"model": model, "dry_run": dry_run}),
        )?
    };
    rpc_reply(reply, Some(Duration::from_secs(60))).await
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiFileFocus {
    path: String,
    lines: Option<(u32, u32)>,
    selection: Option<String>,
    dirty: Option<bool>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiFocus {
    active_panel: Option<String>,
    active_file: Option<UiFileFocus>,
}

fn attach_turn_contexts(
    commands: &mut [Command],
    client_supported: bool,
    ui_focus: Option<&UiFocus>,
    browser: &crate::browser::BrowserState,
    identity_supported: bool,
    voice_address_supported: bool,
    identity: &dyn Fn() -> Option<crate::engine::IdentityContext>,
) {
    for command in commands {
        if let Command::LiveStart {
            resolve_voice_identity,
            ..
        } = command
        {
            *resolve_voice_identity |= identity_supported && voice_address_supported;
        }
        let (client_context, identity_context) = match command {
            Command::LiveListen {
                client_context,
                identity_context,
            }
            | Command::LiveStart {
                client_context,
                identity_context,
                ..
            } => (client_context, identity_context),
            _ => continue,
        };
        {
            if client_supported && client_context.is_none() {
                *client_context = build_client_context(true, ui_focus.cloned(), browser.clone());
            }
            if identity_supported && identity_context.is_none() {
                *identity_context = identity();
            }
        }
    }
}

fn build_client_context(
    voice_active: bool,
    ui_focus: Option<UiFocus>,
    browser: crate::browser::BrowserState,
) -> Option<crate::engine::ClientContext> {
    let (active_panel, active_file) = match ui_focus {
        Some(focus) => {
            let panel = focus
                .active_panel
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty() && s.len() <= 64);
            let file = focus.active_file.and_then(|f| {
                let path = f.path.trim().to_owned();
                if path.is_empty() || path.len() > 512 {
                    return None;
                }
                let lines = f.lines.filter(|&(start, end)| start >= 1 && end >= start);
                let selection = f
                    .selection
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty() && s.len() <= 2048);
                Some(crate::engine::ClientFileFocus {
                    path,
                    lines,
                    selection,
                    dirty: f.dirty,
                })
            });
            (panel, file)
        }
        None => (None, None),
    };
    let url = browser.url.trim();
    let browser_visible = active_panel.as_deref() == Some("browser");
    let browser_focus = if !url.is_empty() && url != "about:blank" && url.len() <= 1024 {
        let title = browser.title.trim();
        Some(crate::engine::ClientBrowserFocus {
            url: url.to_owned(),
            title: (!title.is_empty() && title.len() <= 256).then(|| title.to_owned()),
            visible: Some(browser_visible),
        })
    } else {
        None
    };
    let ctx = crate::engine::ClientContext {
        voice_mode: voice_active,
        collab_mode: false,
        active_panel,
        active_file,
        browser: browser_focus,
    };
    (!ctx.is_empty()).then_some(ctx)
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptReceipt {
    displayed: Option<String>,
    identity_id: Option<String>,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn send_prompt<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    shared: State<'_, Shared>,
    store: State<'_, crate::types::Store>,
    identities: State<'_, crate::identities::Store>,
    browser: State<'_, crate::browser::Browser>,
    workspace_root: String,
    expect_session: SessionScope,
    text: String,
    images: Vec<String>,
    inline_images: Vec<String>,
    live_frame: Option<String>,
    live_guide: Option<bool>,
    live_instruction: Option<String>,
    documents: Option<Vec<attachments::documents::Document>>,
    type_id: Option<String>,
    identity_id: Option<String>,
    ui_focus: Option<UiFocus>,
    identity_action: Option<crate::identities::ActionRun>,
) -> Result<PromptReceipt, String> {
    if webview.label() != "main" {
        return Err("Only the app UI can submit attachments".into());
    }
    let guide = live_guide.unwrap_or_default();
    let instruction = live_instruction.unwrap_or_default();
    if live_frame.is_none() && (guide || !instruction.is_empty()) {
        return Err("Live instructions need a fresh screen frame".into());
    }
    let documents = documents.unwrap_or_default();
    if images.len() + inline_images.len() + documents.len() + usize::from(live_frame.is_some())
        > attachments::MAX_IMAGES
    {
        return Err(format!(
            "Attach at most {} files to one prompt",
            attachments::MAX_IMAGES
        ));
    }
    let text = text.trim().to_owned();
    if text.is_empty() && images.is_empty() && inline_images.is_empty() && documents.is_empty() {
        return Err("The prompt is empty".into());
    }
    // Only user-authored text can address an Identity; staging can extend the prompt.
    let address = identity_action
        .is_none()
        .then_some(text.as_str())
        .and_then(|text| text.strip_prefix('@'))
        .map(str::to_owned);
    let mut frame = if let Some(data) = live_frame {
        live::prompt_tab(
            &shared,
            &shared.lock(),
            &workspace_root,
            &expect_session,
            guide,
        )?;
        Some(live::stage(data).await?)
    } else {
        check_worker_scope(&shared.lock(), &workspace_root, &expect_session)
            .map_err(|error| error.to_string())?;
        None
    };
    attachments::check_paths(&images, inline_images.len())?;
    // Pasted images go by path like chosen files: inline base64 pushed the request past the
    // engine's 1 MiB RPC limit.
    let mut images = images;
    images.extend(save_pasted_images(&inline_images)?);
    let mut media = Vec::new();
    let (text, staged) = if documents.is_empty() {
        (text, None)
    } else {
        let root = PathBuf::from(&workspace_root);
        let batch = tauri::async_runtime::spawn_blocking(move || {
            let home = attachments::media::dial_home();
            attachments::documents::stage_prepared(&root, text, documents, home.as_deref())
        })
        .await
        .map_err(|e| e.to_string())??;
        // Frames of an attached video go to the model as images, like attached pictures.
        images.extend(batch.frames);
        media = batch.media;
        (batch.text, batch.folder)
    };
    let (reply, receipt) = {
        let mut inner = shared.lock();
        if let Some(path) = &frame {
            live::prompt_tab(&shared, &inner, &workspace_root, &expect_session, guide)?;
            if images.len() >= attachments::MAX_IMAGES {
                return Err("Too many images to include a Live screen frame".into());
            }
            images.push(path.to_string_lossy().into_owned());
        } else {
            inner.sessions.allow_work()?;
            check_worker_scope(&inner, &workspace_root, &expect_session)
                .map_err(|error| error.to_string())?;
        }
        inner.last_ui_focus = ui_focus.clone();
        let identity_id = session_identity(
            &identities,
            Some(&workspace_root),
            expect_session.session_id.as_deref(),
            identity_id,
        );
        let collab_mode = collab::is_active(&inner);
        if let Some(action) = identity_action {
            if collab_mode
                || !inner
                    .sessions
                    .tabs()
                    .active()
                    .model
                    .identity_context_supported
            {
                return Err(
                    "Identity actions need a regular chat and an Identity-compatible engine".into(),
                );
            }
            if identity_id.as_deref() != Some(action.identity_id.as_str()) {
                return Err("The active Identity changed. The action was not sent.".into());
            }
            if identities.check_action_run(&action, &text)? {
                crate::identities::changed(webview.app_handle(), Some(&action.identity_id));
            }
        }
        let tab = inner.sessions.tabs_mut().active_mut();
        let type_context =
            crate::types::type_scope(&store, type_id.as_deref(), tab.model.type_context_supported);
        let client_context = if tab.model.client_context_supported {
            build_client_context(tab.model.voice.active(), ui_focus, browser.current())
        } else {
            None
        };
        let identity_context = if !collab_mode && tab.model.identity_context_supported {
            let addressed = address
                .as_deref()
                .and_then(|name| identities.addressed_identity(name, true));
            addressed.or_else(|| {
                identity_id
                    .as_deref()
                    .and_then(|id| identities.build_rpc_context(id))
            })
        } else {
            None
        };
        // File staging can change the displayed prompt. Return that exact text so Desktop can
        // associate the original attachments with the live transcript row, not a replay.
        let displayed = (!images.is_empty() || staged.is_some()).then(|| text.clone());
        let mut command = Command::Send {
            text,
            images,
            live: frame
                .as_ref()
                .map(|_| engine::LivePrompt { guide, instruction }),
            inline_images: Vec::new(),
            media,
            type_context,
            client_context,
            identity_context,
        };
        let reported = if collab_mode {
            collab::sync_active_spoken_replies(&mut inner)?;
            collab::prepare_active_commands(
                &mut inner,
                &identities,
                std::slice::from_mut(&mut command),
                true,
            )
        } else {
            vec![]
        };
        let receipt = match &command {
            Command::Send {
                identity_context, ..
            } => PromptReceipt {
                displayed,
                identity_id: identity_context
                    .as_ref()
                    // Ignore Companion's synthetic persona, which has no Desktop resources.
                    .filter(|context| {
                        !collab_mode || identity_id.as_deref() == Some(context.id.as_str())
                    })
                    .map(|context| context.id.clone()),
            },
            _ => unreachable!("the composer dispatches a send command"),
        };
        let reply = inner
            .sessions
            .tabs_mut()
            .active_mut()
            .submit_prompt(command)?;
        if let Some(path) = &mut frame {
            path.disable_cleanup(true);
        }
        collab::mark_active_delivered(&mut inner, &reported);
        (reply, receipt)
    };
    // Once submitted, keep the copies for tool reads, including later turns and resumed sessions.
    if let Some(folder) = staged {
        let _ = folder.keep();
    }
    rpc_reply(reply, None).await.map(|_| receipt)
}

/// Send `text` to session `session_id` without showing it: to the tab that has it open, or to a
/// new engine behind the one on screen. Saving to a type adds the item in the type's own
/// conversation this way, while the user stays where they are.
#[tauri::command]
fn send_background(
    shared: State<'_, Shared>,
    store: State<'_, crate::types::Store>,
    workspace_root: String,
    session_id: String,
    text: String,
    type_id: Option<String>,
) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("The prompt is empty".into());
    }
    let build = |modern: bool| Command::Send {
        text: text.to_owned(),
        images: Vec::new(),
        live: None,
        inline_images: Vec::new(),
        media: Vec::new(),
        type_context: crate::types::type_scope(&store, type_id.as_deref(), modern),
        client_context: None,
        identity_context: None,
    };
    let mut inner = shared.lock();
    inner.sessions.allow_work()?;
    if inner.sessions.root() != Some(workspace_root.as_str()) {
        return Err("The project changed".into());
    }
    let root = PathBuf::from(&workspace_root);
    inner.sessions.tabs_mut().send_background(
        session_id,
        build,
        &|| shared.spawn_after(&root, None, true),
        PREVIEW_NOTICE,
        OPEN_ELSEWHERE,
    )?;
    drop(inner);
    shared.poke();
    Ok(())
}

/// Send a prompt to a brand-new independent session running in its own background engine,
/// without interrupting or switching away from the conversation on screen.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn send_to_worker(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    text: String,
    images: Vec<String>,
    inline_images: Vec<String>,
    documents: Option<Vec<attachments::documents::Document>>,
) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Only the app UI can submit attachments".into());
    }
    let documents = documents.unwrap_or_default();
    if images.len() + inline_images.len() + documents.len() > attachments::MAX_IMAGES {
        return Err(format!(
            "Attach at most {} files to one prompt",
            attachments::MAX_IMAGES
        ));
    }
    let text = text.trim().to_owned();
    if text.is_empty() && images.is_empty() && inline_images.is_empty() && documents.is_empty() {
        return Err("The prompt is empty".into());
    }
    {
        let inner = shared.lock();
        if inner.sessions.root() != Some(workspace_root.as_str()) {
            return Err("The project changed".into());
        }
    }
    attachments::check_paths(&images, inline_images.len())?;
    let mut images = images;
    images.extend(save_pasted_images(&inline_images)?);
    let (text, staged) = if documents.is_empty() {
        (text, None)
    } else {
        let root = PathBuf::from(&workspace_root);
        // A new engine's model is unknown until it starts: send frames, not native media.
        let documents = documents
            .into_iter()
            .map(|doc| doc.without_native())
            .collect();
        let batch = tauri::async_runtime::spawn_blocking(move || {
            let home = attachments::media::dial_home();
            attachments::documents::stage_prepared(&root, text, documents, home.as_deref())
        })
        .await
        .map_err(|e| e.to_string())??;
        // Frames of an attached video go to the model as images, like attached pictures.
        images.extend(batch.frames);
        (batch.text, batch.folder)
    };
    {
        let mut inner = shared.lock();
        inner.sessions.allow_work()?;
        if inner.sessions.root() != Some(workspace_root.as_str()) {
            return Err("The project changed".into());
        }
        let engine = shared
            .spawn(Path::new(&workspace_root))
            .ok_or(PREVIEW_NOTICE)?;
        let mut tab = Tab::new(Model::starting(), Some(engine));
        tab.enqueue(Command::Send {
            text,
            images,
            live: None,
            inline_images: Vec::new(),
            media: Vec::new(),
            type_context: None,
            client_context: None,
            identity_context: None,
        })?;
        inner.sessions.tabs_mut().add_background(tab);
    }
    if let Some(folder) = staged {
        let _ = folder.keep();
    }
    shared.poke();
    Ok(())
}

#[tauri::command]
async fn validate_attachment(webview: tauri::Webview, path: String) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Attachments are only available in the app UI".into());
    }
    tauri::async_runtime::spawn_blocking(move || attachments::validate_path(Path::new(&path)))
        .await
        .map_err(|e| e.to_string())?
}

/// Check an image chosen or dropped by the user and return its preview. Async, so reading a
/// large file runs off the main thread.
#[tauri::command]
async fn read_image(webview: tauri::Webview, path: String) -> Result<ImageFile, String> {
    if webview.label() != "main" {
        return Err("Images are only available in the app UI".into());
    }
    tauri::async_runtime::spawn_blocking(move || attachments::read_image(Path::new(&path)))
        .await
        .map_err(|e| e.to_string())?
}

/// File-manager copies may have paths on the native pasteboard but no DOM File objects.
#[tauri::command]
fn read_clipboard_file_paths(webview: tauri::Webview) -> Result<Vec<String>, String> {
    if webview.label() != "main" {
        return Err("Clipboard files are only available in the composer".into());
    }
    attachments::clipboard_paths::read()
}

/// Read the native clipboard only for the app UI, never for the integrated browser.
#[tauri::command]
fn read_clipboard_image(webview: tauri::Webview) -> Result<Option<String>, String> {
    if webview.label() != "main" {
        return Err("Clipboard images are only available in the composer".into());
    }
    #[cfg(target_os = "macos")]
    return attachments::clipboard_image();
    #[cfg(not(target_os = "macos"))]
    Ok(None)
}

/// Save an image shown in the app to a path the user picked in the save dialog. Only the app UI
/// may call it; the integrated browser's pages never can.
#[tauri::command]
async fn save_image(webview: tauri::Webview, path: String, data: String) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Saving images is only available in the app UI".into());
    }
    tauri::async_runtime::spawn_blocking(move || attachments::save_image(Path::new(&path), &data))
        .await
        .map_err(|e| e.to_string())?
}

/// Load a relative transcript image from the conversation's project, not the web app bundle.
#[tauri::command]
async fn read_transcript_image(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    path: String,
) -> Result<ImageFile, String> {
    if webview.label() != "main" {
        return Err("Transcript images are only available in the app UI".into());
    }
    if path.starts_with("artifact://") {
        let reply = workspace_rpc(
            &shared,
            &workspace_root,
            "read_image_artifact",
            serde_json::json!({"uri":path}),
        )?;
        return read_image_reply(reply, path).await;
    }
    {
        let inner = shared.lock();
        if inner.sessions.root() != Some(workspace_root.as_str()) {
            return Err("The project changed".into());
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = files::resolve(Path::new(&workspace_root), &path)?;
        attachments::read_image(&resolved)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn check_video_project(
    webview: &tauri::Webview,
    shared: &Shared,
    root: &str,
) -> Result<(), String> {
    if webview.label() != "main" || shared.lock().sessions.root() != Some(root) {
        return Err("Video is unavailable for this project".into());
    }
    Ok(())
}

#[tauri::command]
async fn open_transcript_video(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    path: String,
) -> Result<(), String> {
    check_video_project(&webview, &shared, &workspace_root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = files::resolve(Path::new(&workspace_root), &path)?;
        attachments::transcript_video_type(&resolved)?;
        tauri_plugin_opener::open_path(&resolved, None::<&str>)
            .map_err(|e| format!("Could not open {path}: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_transcript_video(
    app: AppHandle,
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    path: String,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;

    check_video_project(&webview, &shared, &workspace_root)?;
    let destination = tauri::async_runtime::spawn_blocking(move || {
        let file = Path::new(&path);
        let name = file.file_name()?.to_str()?;
        let ext = file.extension()?.to_str()?;
        app.dialog()
            .file()
            .set_title("Save video")
            .set_file_name(name)
            .add_filter("Video", &[ext])
            .blocking_save_file()
            .map(|dest| (path, dest))
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some((path, dest)) = destination else {
        return Ok(false);
    };
    check_video_project(&webview, &shared, &workspace_root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = files::resolve(Path::new(&workspace_root), &path)?;
        let dest = dest.into_path().map_err(|e| e.to_string())?;
        attachments::save_transcript_video(&resolved, &dest)?;
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Bounded video preview from the current project, loaded only when the reader requests it.
#[tauri::command]
async fn read_transcript_video(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    path: String,
) -> Result<String, String> {
    check_video_project(&webview, &shared, &workspace_root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = files::resolve(Path::new(&workspace_root), &path)?;
        attachments::read_transcript_video(&resolved)
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn read_image_reply(reply: engine::RpcReply, path: String) -> Result<ImageFile, String> {
    let result = rpc_reply(reply, Some(Duration::from_secs(20))).await?;
    let mime = result["media_type"].as_str().ok_or("Missing image type")?;
    let extension = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => return Err("Unsupported image type".into()),
    };
    let data = result["data"].as_str().ok_or("Missing image bytes")?;
    Ok(ImageFile {
        name: format!("Tool image.{extension}"),
        url: format!("data:{mime};base64,{data}"),
        path,
    })
}

/// Open an image from the conversation's project in the system's default viewer (Preview on a
/// Mac). Only raster images inside the open project; never anything the transcript names elsewhere.
#[tauri::command]
async fn open_transcript_image(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    path: String,
) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("Transcript images are only available in the app UI".into());
    }
    {
        let inner = shared.lock();
        if inner.sessions.root() != Some(workspace_root.as_str()) {
            return Err("The project changed".into());
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = files::resolve(Path::new(&workspace_root), &path)?;
        if attachments::image_mime(&resolved).is_none() || !resolved.is_file() {
            return Err(format!("{path} is not an image file"));
        }
        tauri_plugin_opener::open_path(&resolved, None::<&str>)
            .map_err(|e| format!("Could not open {path}: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn approve(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    approval_id: String,
    decision: String,
) -> Result<(), String> {
    let decision = engine::parse_decision(&decision)
        .ok_or_else(|| format!("Unknown approval decision `{decision}`"))?;
    control_reply(submit_control(
        &shared,
        &workspace_root,
        &expect_session,
        Command::Approve {
            approval_id,
            decision,
        },
    )?)
    .await
}

#[tauri::command]
async fn abort(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
) -> Result<(), String> {
    control_reply(submit_control(
        &shared,
        &workspace_root,
        &expect_session,
        Command::Abort,
    )?)
    .await
}

/// A fresh session; while the one on screen works, in a new engine beside it. It keeps that
/// session's model; with `same_work` (`/clear`) also its folders, approval mode and `plan_mode`.
#[tauri::command]
async fn new_session(
    shared: State<'_, Shared>,
    workspace_root: String,
    session_id: Option<String>,
    only_if_idle: Option<bool>,
    confirm_created: Option<bool>,
    same_work: Option<bool>,
    plan_mode: Option<bool>,
) -> Result<Option<String>, String> {
    let (reply, receipt) = if confirm_created.unwrap_or(false) {
        let (tx, rx) = mpsc::channel();
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    start_session(
        &shared,
        &workspace_root,
        session_id.as_deref(),
        only_if_idle.unwrap_or(false),
        same_work.unwrap_or(false),
        plan_mode.unwrap_or(false),
        reply,
    )?;
    let Some(receipt) = receipt else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        receipt
            .recv_timeout(Duration::from_secs(60))
            .map_err(|error| format!("No new chat confirmation from Dial: {error}"))?
            .map(Some)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn start_session(
    shared: &Shared,
    workspace_root: &str,
    session_id: Option<&str>,
    only_if_idle: bool,
    same_work: bool,
    plan_mode: bool,
    reply: Option<crate::tabs::NewSessionReply>,
) -> Result<(), String> {
    let mut inner = shared.lock();
    inner.sessions.allow_work()?;
    check_session(&inner, workspace_root, session_id)?;
    let root = inner
        .sessions
        .workspace()
        .map(|w| PathBuf::from(&w.root))
        .ok_or("Open a folder first")?;
    let tabs = inner.sessions.tabs_mut();
    let setup = tabs.active().new_session_setup(same_work, plan_mode);
    tabs.start_new_session(
        only_if_idle,
        setup,
        &|| shared.spawn_after(&root, None, true),
        PREVIEW_NOTICE,
        reply,
    )?;
    drop(inner);
    shared.poke();
    Ok(())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum ResumePlacement {
    Local,
    External,
}

/// Open the exact session locally or hand off to its existing owner.
#[tauri::command]
async fn resume(
    app: AppHandle,
    session_id: String,
    workspace_root: Option<String>,
    wait_for_close: Option<bool>,
) -> Result<ResumePlacement, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let shared = app.state::<Shared>();
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        loop {
            if let Some(placement) =
                resume_once(&app, &shared, &session_id, workspace_root.as_deref())?
            {
                return Ok(placement);
            }
            if wait_for_close != Some(true) || std::time::Instant::now() >= deadline {
                return Err("That session just finished. Try opening it again in a moment.".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

fn resume_once<R: tauri::Runtime>(
    app: &AppHandle<R>,
    shared: &Shared,
    session_id: &str,
    workspace_root: Option<&str>,
) -> Result<Option<ResumePlacement>, String> {
    let mut inner = shared.lock();
    inner.sessions.allow_work()?;
    if let Some(root) = workspace_root
        && inner.sessions.root() != Some(root)
    {
        return Err("That search result belongs to a different project".into());
    }
    let route = inner.sessions.tabs().route_resume(session_id);
    if matches!(route, Route::Spawn | Route::Here)
        && let Some(root) = inner.sessions.workspace().map(|w| w.root.clone())
    {
        let Inner {
            sessions, previews, ..
        } = &mut *inner;
        previews.begin_for_tab(&root, sessions.tabs().active(), session_id);
    }
    match route {
        Route::Switch(index) => {
            if index != inner.sessions.tabs().active_index() {
                inner.sessions.tabs_mut().switch(index);
                dispatch(
                    app,
                    inner.sessions.tabs().active().engine.as_ref(),
                    vec![Command::ListSessions],
                );
            }
        }
        Route::Spawn => shared.open_tab(&mut inner, Some(session_id.to_owned()))?,
        Route::Here => inner
            .sessions
            .tabs_mut()
            .active_mut()
            .enqueue(Command::Resume(session_id.to_owned()))?,
        Route::Closing => return Ok(None),
        Route::Elsewhere => {
            // Refresh the sidebar so a session released meanwhile opens on the next click.
            let tab = inner.sessions.tabs().active();
            dispatch(app, tab.engine.as_ref(), vec![Command::ListSessions]);
            let root = inner
                .sessions
                .workspace()
                .ok_or("Open a project first")?
                .root
                .clone();
            drop(inner);
            app.emit_to(
                "main",
                "attach-session",
                serde_json::json!({"root":root,"session":session_id}),
            )
            .map_err(|error| error.to_string())?;
            return Ok(Some(ResumePlacement::External));
        }
    }
    drop(inner);
    shared.poke();
    Ok(Some(ResumePlacement::Local))
}

/// Delete sessions `session_ids` (one or several selected in the sidebar).
#[tauri::command]
async fn delete_sessions(
    app: AppHandle,
    shared: State<'_, Shared>,
    workspace_root: String,
    session_ids: Vec<String>,
    confirm_removal: Option<bool>,
) -> Result<Vec<Option<String>>, String> {
    if session_ids.is_empty() {
        return Ok(Vec::new());
    }
    let replies = {
        let mut inner = shared.lock();
        if inner.sessions.root() != Some(workspace_root.as_str()) {
            return Err("The project changed. Reopen the original project.".into());
        }
        if let Some(reason) = inner.sessions.tabs().delete_refusal(&session_ids) {
            return Err(reason);
        }
        let tab = inner.sessions.tabs_mut().active_mut();
        // Recently Deleted must not forget a recoverable item on dispatch alone. For a
        // trashed session that was reopened elsewhere, don't redirect or switch it here.
        if confirm_removal == Some(true)
            && tab
                .model
                .conversation
                .session_id()
                .is_some_and(|id| session_ids.iter().any(|s| s == id))
        {
            return Err("Open a different session before deleting this one permanently.".into());
        }
        let commands = tab.model.delete_sessions(&session_ids)?;
        if confirm_removal != Some(true) {
            dispatch(&app, tab.engine.as_ref(), commands);
            return Ok(Vec::new());
        }
        let engine = tab.engine.as_ref().ok_or("Dial is not connected")?;
        commands
            .into_iter()
            .map(|cmd| engine.submit(cmd))
            .collect::<Vec<_>>()
    };
    // Confirmed batches exclude the active session: one reply per requested ID,
    // including dispatch failures. Always drain replies already in flight.
    let mut errors = Vec::with_capacity(replies.len());
    let mut removed = Vec::new();
    for (id, reply) in session_ids.into_iter().zip(replies) {
        let error = match reply {
            Ok(reply) => rpc_reply(reply, None).await.err(),
            Err(error) => Some(error.to_string()),
        };
        if error.is_none() {
            removed.push(id);
        }
        errors.push(error);
    }
    shared.lock().previews.forget(&workspace_root, &removed);
    Ok(errors)
}

/// Rename the exact journal in its owning worker, or via the active project if closed.
#[tauri::command]
async fn rename_session(
    app: AppHandle,
    shared: State<'_, Shared>,
    workspace_root: String,
    session_id: String,
    title: String,
) -> Result<(), String> {
    let reply = {
        let mut inner = shared.lock();
        inner.sessions.allow_work()?;
        if inner.sessions.root() != Some(workspace_root.as_str()) {
            return Err("The project changed. Try again from the current project.".into());
        }
        let tabs = inner.sessions.tabs_mut();
        let index = match tabs.route_resume(&session_id) {
            Route::Switch(index) => index,
            Route::Here | Route::Spawn => tabs.active_index(),
            Route::Closing => {
                return Err("That session is still closing. Try again in a moment.".into());
            }
            Route::Elsewhere => return Err(OPEN_ELSEWHERE.into()),
        };
        let tab = tabs.get_mut(index).ok_or("That session is not open")?;
        if tab.opening_session() || (!tab.model.rename_session_supported && tab.transitioning()) {
            return Err("The chat is still opening. Try again in a moment.".into());
        }
        if !tab.model.rename_session_supported {
            // Compatibility with private engines that only rename their active conversation.
            let commands = tab.model.rename_session(&session_id, &title)?;
            dispatch(&app, tab.engine.as_ref(), commands);
            return Ok(());
        }
        tab.engine.as_ref().ok_or("Dial is not connected")?.rpc(
            "rename_session",
            serde_json::json!({"session_id": session_id, "title": title}),
        )?
    };
    let result = rpc_reply(reply, None).await?;
    let title = result["title"]
        .as_str()
        .filter(|_| result["session_id"].as_str() == Some(&session_id))
        .ok_or("Dial did not confirm the new chat title")?;
    let mut inner = shared.lock();
    if inner.sessions.root() == Some(workspace_root.as_str()) {
        for tab in inner.sessions.tabs_mut().iter_mut() {
            if let Some(row) = tab
                .model
                .sessions
                .iter_mut()
                .find(|row| row.id == session_id)
            {
                row.title = title.to_owned();
            }
        }
        let tab = inner.sessions.tabs().active();
        dispatch(&app, tab.engine.as_ref(), vec![Command::ListSessions]);
    }
    drop(inner);
    shared.poke();
    Ok(())
}

#[tauri::command]
fn pin_session(app: AppHandle, shared: State<'_, Shared>, session_id: String, pinned: bool) {
    request(&app, &shared, Command::PinSession { session_id, pinned });
}

/// Copy the persisted prefix from the active authority; opening the copy is a separate UI action.
#[tauri::command]
async fn fork_before(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    prompt: String,
    occurrence: usize,
    matches: usize,
) -> Result<String, String> {
    let source = expect_session
        .session_id
        .as_deref()
        .ok_or("No active session")?;
    let request = engine::ForkBefore {
        workspace_root,
        session_id: source.to_owned(),
        prompt,
        occurrence,
        matches,
    };
    let reply = {
        let inner = shared.lock();
        inner.sessions.allow_work()?;
        check_worker_scope(&inner, &request.workspace_root, &expect_session)
            .map_err(|error| error.to_string())?;
        let tab = inner.sessions.tabs().active();
        if tab.model.conversation.turn_running() {
            return Err("Wait for the turn to finish".into());
        }
        tab.engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .fork_before(request)?
    };
    let receipt = rpc_reply(reply, None).await?;
    engine::ForkBefore::copied_session(source, &receipt)
}

#[tauri::command]
fn project_window(shared: State<'_, Shared>, path: String) -> Result<(), String> {
    let path = PathBuf::from(path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !path.is_dir() {
        return Err("Choose a project directory".into());
    }
    launch_project_window(&shared, &path)
}

fn launch_project_window(shared: &Shared, path: &Path) -> Result<(), String> {
    launch_desktop_window(shared.source.project_window_args(path))
}

fn launch_desktop_window(args: Vec<OsString>) -> Result<(), String> {
    let mut child = std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(args)
        .spawn()
        .map_err(|e| format!("Could not open window: {e}"))?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// The open project's folder for the Boards panel, which names the project it was drawn for.
pub(crate) fn board_root(app: &AppHandle, expected: &str) -> Result<PathBuf, String> {
    panel_root(&app.state::<Shared>(), expected)
}

/// Bind guest Live approvals to the visible worker and journal, even within one project.
pub(crate) fn live_guest_scope(app: &AppHandle, root: &str) -> Result<(u64, String), String> {
    let shared = app.state::<Shared>();
    let inner = shared.lock();
    let tab = inner.sessions.tabs().active();
    let scope = SessionScope {
        session_id: tab.session().map(str::to_owned),
        engine_id: Some(tab.id),
    };
    live::live_tab(&shared, &inner, root, &scope)?;
    Ok((tab.id, scope.session_id.ok_or(crate::tabs::SCOPE_CHANGED)?))
}

pub(crate) fn browser_project(app: &AppHandle, root: &str) -> bool {
    app.state::<Shared>()
        .root()
        .is_ok_and(|p| p == Path::new(root))
}

/// Copy session `session_id` into a new one and open the copy.
#[tauri::command]
fn fork_session(
    shared: State<'_, Shared>,
    workspace_root: String,
    session_id: String,
) -> Result<(), String> {
    start_duplicate(&shared, &workspace_root, session_id)
}

fn start_duplicate(
    shared: &Shared,
    workspace_root: &str,
    session_id: String,
) -> Result<(), String> {
    let mut inner = shared.lock();
    inner.sessions.allow_work()?;
    if inner.sessions.root() != Some(workspace_root) {
        return Err("The project changed. Reopen the original project.".into());
    }
    inner.sessions.tabs_mut().duplicate_session(
        session_id,
        || shared.spawn_after(Path::new(workspace_root), None, true),
        PREVIEW_NOTICE,
    )?;
    drop(inner);
    shared.poke();
    Ok(())
}

/// Export the session on screen to `path`, which must lie in the project folder: Markdown, or a
/// standalone page when the name ends in `.html`.
#[tauri::command]
fn export_session(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    path: String,
) -> Result<(), String> {
    let root = PathBuf::from(&workspace_root);
    // The dialog may report the folder through a symlink (`/var` and `/private/var` on macOS).
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let chosen = Path::new(&path);
    let parent = chosen.parent().map(real).unwrap_or_default();
    let chosen = parent.join(chosen.file_name().unwrap_or_default());
    let relative = chosen
        .strip_prefix(real(&root))
        .map_err(|_| "Choose a place inside the project folder; Dial exports there".to_owned())?
        .to_string_lossy()
        .into_owned();
    if relative.is_empty() {
        return Err("Choose a file name".into());
    }
    let inner = shared.lock();
    check_worker_scope(&inner, &workspace_root, &expect_session)
        .map_err(|error| error.to_string())?;
    let session_id = expect_session.session_id.ok_or("No session is open")?;
    inner
        .sessions
        .tabs()
        .active()
        .engine
        .as_ref()
        .ok_or("Dial is not connected")?
        .enqueue(Command::Export {
            session_id,
            path: relative,
        })
}

/// Undo the last turn of the session on screen, files included. Refusals before the request are
/// errors for the caller to show. Once the engine has the request, the model notices every outcome
/// and failure (its Undo toast), so the caller gets the reply or `null` and shows nothing more.
#[tauri::command]
async fn undo_turn(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
) -> Result<serde_json::Value, String> {
    let reply = {
        let inner = shared.lock();
        check_worker_scope(&inner, &workspace_root, &expect_session)
            .map_err(|error| error.to_string())?;
        let tab = inner.sessions.tabs().active();
        tab.engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .submit(tab.model.undo()?)?
    };
    Ok(rpc_reply(reply, None)
        .await
        .unwrap_or(serde_json::Value::Null))
}

/// Add guidance to the turn running in the session on screen.
#[tauri::command]
async fn steer(
    shared: State<'_, Shared>,
    store: State<'_, crate::types::Store>,
    workspace_root: String,
    expect_session: SessionScope,
    text: String,
    type_id: Option<String>,
) -> Result<(), String> {
    let reply = {
        let inner = shared.lock();
        check_worker_scope(&inner, &workspace_root, &expect_session)
            .map_err(|error| error.to_string())?;
        let tab = inner.sessions.tabs().active();
        let scope =
            crate::types::type_scope(&store, type_id.as_deref(), tab.model.type_context_supported);
        let command = tab.model.steer(&text, scope)?;
        tab.engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .submit(command)?
    };
    rpc_reply(reply, Some(Duration::from_secs(15)))
        .await
        .map(|_| ())
}

/// Saved choices (including explicit Default Dial) win over a stale UI snapshot. The draft
/// argument is only a fallback for the first send while its startup handoff is being saved.
fn session_identity(
    store: &crate::identities::Store,
    root: Option<&str>,
    session: Option<&str>,
    draft: Option<String>,
) -> Option<String> {
    match root
        .zip(session)
        .map(|(root, session)| store.selected_identity(root, session))
    {
        Some(Ok(Some(selected))) => selected,
        Some(Err(_)) => None,
        _ => draft,
    }
}

#[tauri::command]
async fn identities_select(
    webview: tauri::Webview,
    app: AppHandle,
    shared: State<'_, Shared>,
    root: String,
    session: String,
    id: Option<String>,
    draft: bool,
) -> Result<(), String> {
    main_only(&webview, "select a chat Identity")?;
    let store = app.state::<crate::identities::Store>();
    let reply = {
        // Share the lock with live_start and typed sends so a later request cannot
        // queue before this selection's update.
        let mut inner = shared.lock();
        store.select(&root, &session, id, draft)?;
        sync_live_identity(&mut inner, &store, &root, &session)
    };
    crate::identities::selection_changed(&app);
    if let Some(reply) = reply? {
        rpc_reply(reply, Some(Duration::from_secs(5))).await?;
    }
    Ok(())
}

fn sync_live_identity(
    inner: &mut Inner,
    store: &crate::identities::Store,
    root: &str,
    session: &str,
) -> Result<Option<engine::RpcReply>, String> {
    let Inner {
        sessions,
        collab_chats,
        ..
    } = inner;
    let Some(tabs) = sessions.project_mut(root) else {
        return Ok(None);
    };
    let Some(tab) = tabs.iter().find(|tab| {
        tab.session() == Some(session)
            && !tab.opening_session()
            && tab.model.voice.active()
            && tab.model.live_identity_supported
    }) else {
        return Ok(None);
    };
    let Some(engine) = tab.engine.as_ref() else {
        return Ok(None);
    };
    let context = if let Some(chat) = collab_chats
        .get_mut(root)
        .and_then(|chats| chats.iter_mut().find(|chat| chat.matches(tab)))
    {
        let summary = chat.live_sessions_summary(tabs);
        // Updating a future turn does not mark the briefing as delivered.
        Some(chat.turn_identity(summary, Some((store, root)), None).0)
    } else {
        store
            .selected_identity(root, session)?
            .flatten()
            .and_then(|id| store.build_rpc_context(&id))
    };
    engine
        .rpc(
            "live_identity",
            serde_json::json!({"identity_context":context}),
        )
        .map(Some)
}

/// A renamed Identity can already be listening for its old name. Refresh the
/// affected live sessions without changing their selection or restarting capture.
pub(crate) fn sync_live_identity_name(app: &AppHandle, store: &crate::identities::Store, id: &str) {
    let shared = app.state::<Shared>();
    let mut inner = shared.lock();
    let mut live = Vec::new();
    let mut collect = |root: &str, tabs: &Tabs| {
        live.extend(tabs.iter().filter_map(|tab| {
            let session = tab.session()?;
            (tab.model.voice.active()
                && tab.model.live_identity_supported
                && store
                    .selected_identity(root, session)
                    .ok()
                    .flatten()
                    .flatten()
                    .as_deref()
                    == Some(id))
            .then(|| (root.to_owned(), session.to_owned()))
        }));
    };
    if let Some(root) = inner.sessions.root() {
        collect(root, inner.sessions.tabs());
    }
    for (root, tabs) in inner.sessions.parked_mut() {
        collect(root, tabs);
    }
    for (root, session) in live {
        // A disconnected engine can ignore this best-effort update; the next start reads disk.
        let _ = sync_live_identity(&mut inner, store, &root, &session);
    }
}

/// Send the last unanswered prompt of the session on screen again.
#[tauri::command]
async fn retry_turn(
    shared: State<'_, Shared>,
    identities: State<'_, crate::identities::Store>,
    browser: State<'_, crate::browser::Browser>,
    workspace_root: String,
    expect_session: SessionScope,
    identity_id: Option<String>,
    ui_focus: Option<UiFocus>,
) -> Result<(), String> {
    let reply = {
        let mut inner = shared.lock();
        inner.sessions.allow_work()?;
        check_worker_scope(&inner, &workspace_root, &expect_session)
            .map_err(|error| error.to_string())?;
        let collab_mode = collab::is_active(&inner);
        let tab = inner.sessions.tabs().active();
        let identity_id = session_identity(
            &identities,
            Some(&workspace_root),
            tab.session(),
            identity_id,
        );
        let mut command = tab.model.retry()?;
        if let Command::Retry {
            client_context,
            identity_context,
        } = &mut command
        {
            if tab.model.client_context_supported {
                *client_context = build_client_context(
                    tab.model.voice.active(),
                    ui_focus.clone(),
                    browser.current(),
                );
            }
            if !collab_mode && tab.model.identity_context_supported {
                *identity_context = identity_id
                    .as_deref()
                    .and_then(|id| identities.build_rpc_context(id));
            }
        }
        let reported = if collab_mode {
            collab::sync_active_spoken_replies(&mut inner)?;
            collab::prepare_active_commands(
                &mut inner,
                &identities,
                std::slice::from_mut(&mut command),
                true,
            )
        } else {
            vec![]
        };
        let reply = inner
            .sessions
            .tabs_mut()
            .active_mut()
            .submit_prompt(command)?;
        inner.last_ui_focus = ui_focus;
        collab::mark_active_delivered(&mut inner, &reported);
        reply
    };
    rpc_reply(reply, None).await.map(|_| ())
}

/// Summarize the conversation on screen to free context.
#[tauri::command]
async fn compact_session(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    method: Option<String>,
    instructions: Option<String>,
) -> Result<serde_json::Value, String> {
    let reply = {
        let mut inner = shared.lock();
        inner.sessions.allow_work()?;
        check_worker_scope(&inner, &workspace_root, &expect_session)
            .map_err(|error| error.to_string())?;
        inner
            .sessions
            .tabs_mut()
            .active_mut()
            .submit_compact(method, instructions)?
    };
    rpc_reply(reply, Some(Duration::from_secs(600))).await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VoiceImageInput {
    id: String,
    data: String,
    #[serde(default, deserialize_with = "deserialize_utterance_id")]
    utterance_id: Option<u64>,
}

const MAX_JS_INTEGER: u64 = (1 << 53) - 1;

fn deserialize_utterance_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    let id: u64 = serde::Deserialize::deserialize(deserializer)?;
    if !(1..=MAX_JS_INTEGER).contains(&id) {
        return Err(serde::de::Error::custom("Invalid voice utterance ID"));
    }
    Ok(Some(id))
}

async fn prepare_voice_images(
    images: Vec<VoiceImageInput>,
    limit: usize,
) -> Result<Vec<LiveImage>, String> {
    if images.len() > limit {
        return Err(format!("Attach at most {limit} images"));
    }
    let mut unique = std::collections::HashSet::new();
    if images
        .iter()
        .any(|image| image.id.is_empty() || image.id.len() > 128 || !unique.insert(&image.id))
    {
        return Err("Voice images need unique attachment IDs".into());
    }
    let (ids, data): (Vec<_>, Vec<_>) = images
        .into_iter()
        .map(|image| ((image.id, image.utterance_id), image.data))
        .unzip();
    let paths = tauri::async_runtime::spawn_blocking(move || save_pasted_images(&data))
        .await
        .map_err(|error| format!("Could not stage voice images: {error}"))??;
    Ok(ids
        .into_iter()
        .zip(paths)
        .map(|((id, utterance_id), path)| LiveImage {
            id,
            path,
            utterance_id,
        })
        .collect())
}

fn stage_voice_images(tab: &Tab, images: Vec<LiveImage>) -> Result<(), String> {
    if !tab.model.live_images_supported {
        return if images.is_empty() {
            Ok(())
        } else {
            Err(
                "Update the Dial engine to send images with voice. Your images are still attached."
                    .into(),
            )
        };
    }
    tab.engine
        .as_ref()
        .ok_or("Dial is not connected")?
        .enqueue(Command::LiveImages(images))
}

/// Start voice mode in the session on screen, or talk again while it waits.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn voice_start(
    webview: tauri::Webview,
    app: AppHandle,
    shared: State<'_, Shared>,
    identities: State<'_, crate::identities::Store>,
    browser: State<'_, crate::browser::Browser>,
    identity_id: Option<String>,
    ui_focus: Option<UiFocus>,
    workspace_root: String,
    expect_session: SessionScope,
    images: Vec<VoiceImageInput>,
    update_only: bool,
    live_frame: Option<String>,
    utterance_id: Option<u64>,
) -> Result<(), String> {
    if live_frame.is_some() || utterance_id.is_some() {
        main_only(&webview, "share a screen frame with voice")?;
        let (Some(frame), Some(id @ 1..=MAX_JS_INTEGER)) = (live_frame, utterance_id) else {
            return Err("A Live voice frame needs a valid utterance ID".into());
        };
        if !update_only || !images.is_empty() {
            return Err("Send a Live frame separately from voice attachments".into());
        }
        return live::voice_frame(&shared, &workspace_root, &expect_session, id, frame).await;
    }
    if images.iter().any(|image| image.utterance_id.is_some()) {
        return Err("Use a Live screen frame to target a specific utterance".into());
    }
    let images = prepare_voice_images(images, attachments::MAX_IMAGES).await?;
    let prior_capture = if update_only {
        None
    } else {
        let mut inner = shared.lock();
        inner.sessions.allow_work()?;
        check_scope(&inner, &workspace_root, &expect_session).map_err(|error| error.to_string())?;
        if collab::is_active(&inner) || inner.sessions.tabs().active().transitioning() {
            None
        } else {
            collab::wake::yield_to_chat_locked(&mut inner, &workspace_root)?
        }
    };
    let yielded = if let Some((handoff, reply)) = prior_capture {
        Some((
            handoff,
            rpc_reply(reply, Some(Duration::from_secs(5))).await,
        ))
    } else {
        None
    };
    let mut inner = shared.lock();
    if let Some((handoff, released)) = yielded {
        let resume = handoff.finish(&mut inner, &workspace_root);
        collab::wake::confirm_release(released)?;
        if resume {
            // Queue standby before dropping the lock. The normal voice session takes the
            // microphone first; Companion's observer waits until that session ends.
            if let Err(error) = collab::wake::arm_locked(&shared, &mut inner, &workspace_root) {
                inner.sessions.tabs_mut().active_mut().model.toast = Some(error);
            }
            shared.poke();
        }
    }
    inner.sessions.allow_work()?;
    check_scope(&inner, &workspace_root, &expect_session).map_err(|error| error.to_string())?;
    if !update_only {
        privacy::allow_capture(&shared)?;
    }
    inner.last_ui_focus = ui_focus.clone();
    let identity_id = session_identity(
        &identities,
        inner.sessions.root(),
        inner.sessions.tabs().active().session(),
        identity_id,
    );
    let collab_mode = collab::is_active(&inner);
    let wake_word = collab_mode && collab::wake::enabled(&shared);
    if wake_word && !update_only {
        let tabs = inner.sessions.tabs();
        if tabs.iter().any(|tab| {
            tab.id != tabs.active().id
                && (tab.model.voice.prevents_restart() || tab.model.voice.playback_pending())
        }) {
            return Err(
                "End the other chat's microphone session before starting Companion standby".into(),
            );
        }
    }
    let spoken_replies = collab::active_spoken_replies(&inner)
        .unwrap_or_else(|| inner.sessions.tabs().active().model.spoken_replies());
    let tab = inner.sessions.tabs_mut().active_mut();
    if tab.transitioning() {
        return Err("Wait for the session to finish opening".into());
    }
    if update_only {
        return if tab.model.voice.active() {
            stage_voice_images(tab, images)
        } else {
            Ok(())
        };
    }
    stage_voice_images(tab, images)?;
    let start = if collab_mode {
        tab.model
            .start_companion_chat_voice(spoken_replies, wake_word)?
    } else {
        tab.model.start_chat_voice(spoken_replies)?
    };
    let mut commands: Vec<Command> = start.into_iter().collect();
    let active_identity = || {
        identity_id
            .as_deref()
            .and_then(|id| identities.build_rpc_context(id))
    };
    attach_turn_contexts(
        &mut commands,
        tab.model.client_context_supported,
        ui_focus.as_ref(),
        &browser.current(),
        !collab_mode && tab.model.identity_context_supported,
        tab.model.live_identity_address_supported,
        &active_identity,
    );
    let reported = if collab_mode {
        collab::prepare_active_commands(&mut inner, &identities, &mut commands, true)
    } else {
        vec![]
    };
    dispatch(
        &app,
        inner.sessions.tabs().active().engine.as_ref(),
        commands,
    );
    collab::mark_active_delivered(&mut inner, &reported);
    Ok(())
}

/// Explicit panel controls, or the context-sensitive voice shortcut.
#[tauri::command]
fn voice_tap(
    app: AppHandle,
    shared: State<'_, Shared>,
    identity_id: Option<String>,
    ui_focus: Option<UiFocus>,
    microphone: Option<bool>,
    stop_playback: Option<bool>,
    held_token: Option<String>,
) {
    let identities = app.state::<crate::identities::Store>();
    let mut inner = shared.lock();
    inner.last_ui_focus = ui_focus.clone();
    let identity_id = session_identity(
        &identities,
        inner.sessions.root(),
        inner.sessions.tabs().active().session(),
        identity_id,
    );
    let collab_mode = collab::is_active(&inner);
    let tab = inner.sessions.tabs_mut().active_mut();
    let command = if let Some(token) = held_token {
        tab.model.voice.send_held(token)
    } else if let Some(open) = microphone {
        tab.model.voice.microphone(open)
    } else if stop_playback == Some(true) {
        (tab.model.voice.phase == crate::voice::Phase::Speaking).then_some(Command::LiveSpeak(None))
    } else {
        tab.model.voice_tap()
    };
    let mut commands: Vec<Command> = command.into_iter().collect();
    let active_identity = || {
        identity_id
            .as_deref()
            .and_then(|id| identities.build_rpc_context(id))
    };
    attach_turn_contexts(
        &mut commands,
        tab.model.client_context_supported,
        ui_focus.as_ref(),
        &app.state::<crate::browser::Browser>().current(),
        !collab_mode && tab.model.identity_context_supported,
        tab.model.live_identity_address_supported,
        &active_identity,
    );
    let reported = if collab_mode {
        collab::prepare_active_commands(&mut inner, &identities, &mut commands, false)
    } else {
        vec![]
    };
    dispatch(
        &app,
        inner.sessions.tabs().active().engine.as_ref(),
        commands,
    );
    collab::mark_active_delivered(&mut inner, &reported);
}

/// Stop the turn voice mode started, because Dial misheard.
#[tauri::command]
fn voice_cancel(app: AppHandle, shared: State<'_, Shared>) {
    let mut inner = shared.lock();
    let tab = inner.sessions.tabs_mut().active_mut();
    let command = tab.model.voice_cancel();
    dispatch(&app, tab.engine.as_ref(), command.into_iter().collect());
}

#[tauri::command]
fn voice_mute(
    app: AppHandle,
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    muted: bool,
) -> Result<(), String> {
    {
        let mut inner = shared.lock();
        check_scope(&inner, &workspace_root, &expect_session).map_err(|error| error.to_string())?;
        if collab::is_active(&inner) {
            collab::web::set_spoken_replies(
                &app,
                &shared,
                &mut inner,
                &workspace_root,
                None,
                !muted,
            )?;
        } else {
            let tab = inner.sessions.tabs_mut().active_mut();
            let command = tab.model.set_spoken_replies(!muted);
            dispatch(&app, tab.engine.as_ref(), command.into_iter().collect());
        }
    }
    publish(&app);
    Ok(())
}

/// End voice mode; a turn already running carries on.
#[tauri::command]
fn voice_stop(app: AppHandle, shared: State<'_, Shared>) {
    let mut inner = shared.lock();
    let tab = inner.sessions.tabs_mut().active_mut();
    let mut commands = tab.model.voice.stop();
    if tab.model.spoken_replies_supported || tab.model.companion_ack_supported {
        for command in &mut commands {
            if matches!(command, Command::LiveStop) {
                *command = Command::LiveStopListening;
            }
        }
    }
    dispatch(&app, tab.engine.as_ref(), commands);
}

/// Read a reply aloud; without `text`, stop reading.
#[tauri::command]
fn read_aloud(
    app: AppHandle,
    shared: State<'_, Shared>,
    text: Option<String>,
) -> Result<(), String> {
    let mut inner = shared.lock();
    let tab = inner.sessions.tabs_mut().active_mut();
    let command = tab.model.read_aloud(text)?;
    dispatch(&app, tab.engine.as_ref(), vec![command]);
    Ok(())
}

#[tauri::command]
fn refresh_sessions(app: AppHandle, shared: State<'_, Shared>) {
    request(&app, &shared, Command::ListSessions);
}

#[tauri::command]
fn discover_models(
    app: AppHandle,
    shared: State<'_, Shared>,
    force: Option<bool>,
    workspace_root: Option<String>,
    expect_session: Option<SessionScope>,
) -> Result<(), engine::RpcFailure> {
    let mut inner = shared.lock();
    if let Some(scope) = expect_session {
        let root = workspace_root
            .as_deref()
            .ok_or("Model discovery must name its workspace")?;
        check_settings_destination(&inner, root, &scope)?;
    }
    let tab = inner.sessions.tabs_mut().active_mut();
    let now = Instant::now();
    let scan = if force.unwrap_or(false) {
        tab.model.refresh_models(now)
    } else {
        tab.model.discover_if_due(now, Duration::from_secs(60))
    };
    if let Some(scan) = scan {
        dispatch(&app, tab.engine.as_ref(), vec![scan]);
    }
    Ok(())
}

#[tauri::command]
async fn set_model(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    provider: String,
    model_id: String,
    inventory: bool,
    thinking: Option<String>,
) -> Result<bool, String> {
    let mut receipt = queue_edit(&shared, &workspace_root, &expect_session, |session_id| {
        Command::SetModel {
            session_id,
            provider,
            model_id,
            inventory,
        }
    })?;
    if let Some(level) = thinking {
        // Follows the model edit, which resets effort; a failed model edit drops it.
        queue_edit(&shared, &workspace_root, &expect_session, |session_id| {
            Command::SetThinking { session_id, level }
        })?;
    }
    receipt.recv().await.unwrap_or_else(model_edit_unconfirmed)
}

#[tauri::command]
async fn set_thinking(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    level: String,
) -> Result<bool, String> {
    queue_edit(&shared, &workspace_root, &expect_session, |session_id| {
        Command::SetThinking { session_id, level }
    })?
    .recv()
    .await
    .unwrap_or_else(model_edit_unconfirmed)
}

/// Session changes that wait for the running turn instead of being refused as busy.
const SESSION_CHANGES: &[&str] = &[
    "set_mode",
    "plan",
    "add_dir",
    "remove_dir",
    "add_permission_rule",
    "remove_permission_rule",
    "set_session_review_threshold",
    "restart_model",
];

/// Change the session now, or as soon as its running turn ends; the snapshot shows it meanwhile.
/// Resolves once the engine applied it, or `false` if a later change replaced or withdrew it.
/// `cancel` withdraws an identical change that is still waiting.
#[tauri::command]
async fn change_session(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    method: String,
    params: serde_json::Value,
    cancel: Option<bool>,
) -> Result<bool, String> {
    let method = SESSION_CHANGES
        .iter()
        .copied()
        .find(|name| *name == method)
        .ok_or_else(|| format!("`{method}` is not a session change"))?;
    let build = |session_id| Command::ChangeSession {
        session_id,
        method,
        params,
    };
    if cancel == Some(true) {
        let mut inner = shared.lock();
        check_scope(&inner, &workspace_root, &expect_session).map_err(|e| e.to_string())?;
        let session = expect_session
            .session_id
            .ok_or("Wait for the conversation to open")?;
        let tab = inner.sessions.tabs_mut().active_mut();
        let cancelled = tab.cancel_edit(&build(session));
        drop(inner);
        shared.poke();
        return Ok(cancelled);
    }
    queue_edit(&shared, &workspace_root, &expect_session, build)?
        .recv()
        .await
        .unwrap_or_else(model_edit_unconfirmed)
}

fn model_edit_unconfirmed() -> Result<bool, String> {
    Err("Dial disconnected before confirming the change".into())
}

fn queue_edit(
    shared: &Shared,
    root: &str,
    scope: &SessionScope,
    build: impl FnOnce(String) -> Command,
) -> Result<crate::tabs::EditReceipt, String> {
    let mut inner = shared.lock();
    inner.sessions.allow_work()?;
    let session_id = scope
        .session_id
        .clone()
        .filter(|_| scope.engine_id.is_some())
        .ok_or("Wait for the conversation to open")?;
    check_scope(&inner, root, scope).map_err(|error| error.to_string())?;
    let command = build(session_id);
    let tab = inner.sessions.tabs_mut().active_mut();
    if tab.engine.is_none() {
        return Err("Dial is not connected".into());
    }
    let (next, receipt) = tab.queue_edit(command)?;
    if let Some(command) = next {
        let _ = tab.dispatch_edit(command); // Failure is sent to the waiting caller.
    }
    drop(inner);
    shared.poke();
    Ok(receipt)
}

#[tauri::command]
async fn set_approval(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    mode: String,
) -> Result<(), String> {
    if !APPROVAL_MODES.contains(&mode.as_str()) {
        return Err(format!("Unknown approval mode `{mode}`"));
    }
    control_reply(submit_control(
        &shared,
        &workspace_root,
        &expect_session,
        Command::SetApproval(mode),
    )?)
    .await
}

/// Wait for the engine to acknowledge presentation, which starts the answer timeout.
#[tauri::command]
async fn question_presented(
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    question_id: String,
) -> Result<(), String> {
    let receipt = {
        let mut inner = shared.lock();
        check_worker_scope(&inner, &workspace_root, &expect_session)
            .map_err(|error| error.to_string())?;
        let tab = inner.sessions.tabs_mut().active_mut();
        if matches!(tab.model.connection(), crate::model::Connection::Preview) {
            return Ok(());
        }
        let question = tab
            .open_question()
            .filter(|q| q.question_id == question_id)
            .ok_or("That question is no longer open")?;
        tab.present_question(&question)?
    };
    question_presentation_reply(receipt).await
}

async fn question_presentation_reply(
    receipt: Option<crate::tabs::PresentationReceipt>,
) -> Result<(), String> {
    if let Some(mut receipt) = receipt {
        receipt
            .recv()
            .await
            .ok_or("Dial closed before confirming question presentation")?
    } else {
        Ok(())
    }
}

/// Validate pasted images and save them as private files.
fn save_pasted_images(inline_images: &[String]) -> Result<Vec<String>, String> {
    if inline_images.is_empty() {
        return Ok(Vec::new());
    }
    let home = launcher::home_dir();
    let dir = launcher::app_dir(home.as_deref())
        .ok_or("Could not find a folder to save the pasted image in")?
        .join("pasted-images");
    attachments::save_pasted(&dir, inline_images)
}

#[tauri::command]
async fn answer_question<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    shared: State<'_, Shared>,
    workspace_root: String,
    expect_session: SessionScope,
    question_id: String,
    reply: Reply,
    mut answers: Vec<Answer>,
) -> Result<(), String> {
    if webview.label() != "main"
        && answers
            .iter()
            .any(|a| !a.images.is_empty() || !a.inline_images.is_empty())
    {
        return Err("Only the app UI can attach images".into());
    }
    // Pasted images go by path, like a prompt's: the engine opens only human-supplied files.
    for answer in &mut answers {
        attachments::check_paths(&answer.images, answer.inline_images.len())?;
        let inline = std::mem::take(&mut answer.inline_images);
        answer.images.extend(save_pasted_images(&inline)?);
    }
    let receipt = {
        let inner = shared.lock();
        check_worker_scope(&inner, &workspace_root, &expect_session)
            .map_err(|error| error.to_string())?;
        let tab = inner.sessions.tabs().active();
        tab.submit_answer(tab.model.answer_question(&question_id, reply, &answers)?)?
    };
    control_reply(receipt).await
}

/// `dial share <session>`: an encrypted link to the session's active branch. App UI only.
#[tauri::command]
async fn share_session(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    session_id: String,
    gist: bool,
) -> Result<crate::engine_cli::ShareLink, String> {
    main_only(&webview, "share a session")?;
    let root = panel_root(&shared, &workspace_root)?;
    if let Ok(reply) = workspace_rpc(
        &shared,
        &workspace_root,
        "share_session",
        serde_json::json!({ "session_id": &session_id, "gist": gist }),
    ) {
        match rpc_reply(reply, Some(Duration::from_secs(120))).await {
            Ok(value) => {
                if let Ok(link) = serde_json::from_value::<crate::engine_cli::ShareLink>(value) {
                    return Ok(link);
                }
            }
            Err(error) if rpc_method_unsupported(&error) => {}
            Err(error) => return Err(error),
        }
    }
    let program = engine_program(&shared)?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::engine_cli::share(&program, &root, &session_id, gist)
    })
    .await
    .map_err(|e| e.to_string())?
}
/// The collaboration relay Desktop runs (`dial relay`): `start` with an address, `stop`, or the
/// status. App UI only.
#[tauri::command]
async fn relay(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    action: String,
    bind: Option<String>,
) -> Result<crate::engine_cli::RelayStatus, String> {
    main_only(&webview, "run the collaboration relay")?;
    match action.as_str() {
        "status" => Ok(shared.relay.status()),
        "stop" => Ok(shared.relay.stop()),
        "start" => {
            let (program, cwd) = (engine_program(&shared)?, cli_cwd(&shared));
            let relay = Arc::clone(&shared.relay);
            let bind = bind.unwrap_or_else(|| "127.0.0.1:7331".into());
            tauri::async_runtime::spawn_blocking(move || {
                relay.start(&program, cwd.as_deref(), &bind)
            })
            .await
            .map_err(|e| e.to_string())?
        }
        other => Err(format!("Unknown relay action `{other}`")),
    }
}

/// Whether the Dial Chrome extension is connected to the browser relay on `port`. App UI only.
#[tauri::command]
async fn browser_extension_status(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    port: u16,
) -> Result<crate::browser_extension::ExtensionStatus, String> {
    main_only(&webview, "check the Chrome extension")?;
    let program = engine_program(&shared)?;
    tauri::async_runtime::spawn_blocking(move || crate::browser_extension::status(&program, port))
        .await
        .map_err(|e| e.to_string())?
}

/// Write the Dial Chrome extension and return the folder to load in Chrome. App UI only.
#[tauri::command]
async fn browser_extension_install(
    webview: tauri::Webview,
    shared: State<'_, Shared>,
    port: u16,
) -> Result<PathBuf, String> {
    main_only(&webview, "set up the Chrome extension")?;
    let program = engine_program(&shared)?;
    tauri::async_runtime::spawn_blocking(move || crate::browser_extension::install(&program, port))
        .await
        .map_err(|e| e.to_string())?
}

/// Reload the open conversation from the engine after a change made outside a turn.
#[tauri::command]
async fn reload_session(
    shared: State<'_, Shared>,
    workspace_root: String,
    session_id: Option<String>,
) -> Result<(), String> {
    let reply = {
        let inner = shared.lock();
        check_session(&inner, &workspace_root, session_id.as_deref())?;
        let tab = inner.sessions.tabs().active();
        tab.engine
            .as_ref()
            .ok_or("Dial is not connected")?
            .submit(tab.model.reload()?)?
    };
    rpc_reply(reply, None).await.map(|_| ())
}

/// Runs whose App → VM **Set up SSH** wait the user cancelled.
static SSH_SETUP_CANCELLED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether the user cancelled **Set up SSH** for `run_id`; reading it clears the request.
pub(crate) fn ssh_setup_cancelled(run_id: &str) -> bool {
    let mut runs = SSH_SETUP_CANCELLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let before = runs.len();
    runs.retain(|id| id != run_id);
    runs.len() != before
}

/// Stop waiting for a **Set up SSH** of `run_id`; the wait notices within a few seconds.
#[tauri::command]
fn app_runner_vm_ssh_setup_cancel(run_id: String) {
    SSH_SETUP_CANCELLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(run_id);
}

fn panel_root(shared: &Shared, expected: &str) -> Result<PathBuf, String> {
    let root = shared.root()?;
    if root != Path::new(expected) {
        return Err("The project changed before the file panel could load".into());
    }
    Ok(root)
}

const SETUP_ACCOUNTS: usize = 0;
/// Connectors, skills and the default model without a project. Its changes are for every project,
/// so opening one neither closes it nor stops its running install.
const SETUP_TOOLS: usize = 1;

struct ProviderSetup {
    id: u32,
    workspace: Option<String>,
    engine: Engine,
    output: tauri::ipc::Channel<serde_json::Value>,
}

impl ProviderSetup {
    fn retire(self) {
        self.engine.request_stop();
        thread::spawn(move || drop(self));
    }
}

#[tauri::command]
fn provider_setup_open(
    shared: State<'_, Shared>,
    workspace_root: Option<String>,
    tools: Option<bool>,
    output: tauri::ipc::Channel<serde_json::Value>,
) -> Result<u32, String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let inner = shared.lock();
    if workspace_root.as_deref() != inner.sessions.workspace().map(|w| w.root.as_str()) {
        return Err("The project changed before sign-in could load".into());
    }
    let tools = tools == Some(true);
    if tools && workspace_root.is_some() {
        return Err("The open project's engine handles its connectors and skills".into());
    }
    let root = match workspace_root.as_deref() {
        Some(path) => PathBuf::from(path),
        None => shared
            .home
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .ok_or("Could not locate your home folder")?,
    };
    let program = shared.program().ok_or(PREVIEW_NOTICE)?;
    let legacy = shared
        .launch_program(&root, program.clone())
        .ok_or(PREVIEW_NOTICE)?;
    let workspace = workspace_root.is_some();
    let mut slots = shared
        .provider_setup
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let slot = &mut slots[if tools { SETUP_TOOLS } else { SETUP_ACCOUNTS }];
    let previous = slot.take().map(|old| {
        let lifetime = old.engine.lifetime();
        old.retire();
        lifetime
    });
    let engine = Engine::spawn_checked(
        move || {
            engine::provider_setup::prepare(&program, &root, workspace, || {
                // An older engine would treat the home folder as the project and save there.
                if tools {
                    Err("unknown RPC method: this engine sets up connectors and skills only in a project".into())
                } else {
                    Ok(legacy())
                }
            })
        },
        shared.engine_waker(),
        previous,
        false,
    );
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    *slot = Some(ProviderSetup {
        id,
        workspace: workspace_root,
        engine,
        output,
    });
    Ok(id)
}

#[tauri::command]
async fn provider_setup_call(
    shared: State<'_, Shared>,
    id: u32,
    method: String,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let method = [
        "auth_providers",
        "login",
        "mcp_login",
        "auth_code",
        "auth_cancel",
        "logout",
        "remove_api_key",
        // Custom endpoints without a project; the engine limits these to the user's `providers`.
        "get_settings",
        "set_setting",
        "reset_setting",
        "list_models",
        // Connectors and skills without a project; the engine saves these for every project.
        "list_extensions",
        "extension_action",
        "list_skills",
        "skill_action",
        "mcp_logout",
        "set_settings",
    ]
    .into_iter()
    .find(|m| *m == method)
    .ok_or("Unsupported provider action")?;
    let reply = {
        let inner = shared.lock();
        let workspace = inner.sessions.workspace().map(|w| w.root.as_str());
        let setup = shared
            .provider_setup
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let setup = setup
            .iter()
            .enumerate()
            .filter(|(slot, s)| {
                *slot == SETUP_TOOLS
                    || s.as_ref()
                        .is_some_and(|s| s.workspace.as_deref() == workspace)
            })
            .find_map(|(_, s)| s.as_ref().filter(|s| s.id == id))
            .ok_or("Provider setup has closed")?;
        setup.engine.rpc(method, params)?
    };
    rpc_reply(reply, None).await
}

#[tauri::command]
fn provider_setup_close(shared: State<'_, Shared>, id: u32) {
    let mut slots = shared
        .provider_setup
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    for slot in slots.iter_mut() {
        if let Some(setup) = slot.take_if(|s| s.id == id) {
            setup.retire();
        }
    }
}

/// Open a workspace PTY, streaming output only to the view that requested it.
#[tauri::command]
async fn terminal_open(
    shared: State<'_, Shared>,
    workspace_root: String,
    cols: u16,
    rows: u16,
    task: Option<terminal::Task>,
    persistent: Option<bool>,
    output: tauri::ipc::Channel<terminal::TerminalEvent>,
) -> Result<u32, String> {
    let root = PathBuf::from(&workspace_root);
    let checked_project = || {
        let inner = shared.lock();
        inner.sessions.allow_work()?;
        if inner.sessions.root() != Some(&workspace_root) {
            return Err("The project changed before the terminal could open".to_string());
        }
        Ok(inner)
    };
    let sink = move |event| {
        let _ = output.send(event);
    };
    if persistent == Some(true) {
        if task.is_some() {
            return Err("Only a login shell can be persistent".into());
        }
        #[cfg(not(unix))]
        return Err("Persistent shells require macOS or Linux".into());
        #[cfg(unix)]
        {
            drop(checked_project()?);
            let connection = tauri::async_runtime::spawn_blocking(move || terminal::connect(&root))
                .await
                .map_err(|error| error.to_string())??;
            let _project = checked_project()?;
            return shared.terminals().attach(connection, cols, rows, sink);
        }
    }
    let child = if let Some(task) = task {
        let program = engine_program(&shared)?;
        tauri::async_runtime::spawn_blocking(move || {
            if matches!(task, terminal::Task::Attach { .. }) {
                terminal::check_attach(&program)?;
            }
            task.child(&program, &root)
        })
        .await
        .map_err(|error| error.to_string())??
    } else {
        terminal::login_shell(&root)
    };
    let _project = checked_project()?;
    shared.terminals().open(child, cols, rows, sink)
}

#[tauri::command]
fn terminal_write(shared: State<'_, Shared>, id: u32, data: String) -> Result<(), String> {
    shared.terminals().write(id, &data)
}

#[tauri::command]
fn terminal_resize(shared: State<'_, Shared>, id: u32, cols: u16, rows: u16) -> Result<(), String> {
    shared.terminals().resize(id, cols, rows)
}

#[tauri::command]
fn terminal_close(shared: State<'_, Shared>, id: u32, detach: Option<bool>) {
    if detach == Some(true) {
        shared.terminals().detach(id);
    } else {
        shared.terminals().close(id);
    }
}

/// The open project changed: stop another project's scheduler, start this one's if chosen.
fn scheduler_project_opened(app: &AppHandle) {
    let Ok(_start) = starting_service(app) else {
        return;
    };
    let shared = app.state::<Shared>();
    let root = shared.lock().sessions.workspace().map(|w| w.root.clone());
    // A registered OS service already holds this project's lease; never start a second one.
    if let Some(root) = root.filter(|root| !crate::scheduler::service::installed(root)) {
        app.state::<crate::scheduler::Scheduler>()
            .project_opened(&root, shared.program().as_deref());
    }
}

/// Whether `workspace_root` runs its schedules as an OS service, which outlives the app.
#[tauri::command]
async fn scheduler_service_status(
    workspace_root: String,
) -> Result<crate::scheduler::service::ServiceStatus, String> {
    tauri::async_runtime::spawn_blocking(move || crate::scheduler::service::status(&workspace_root))
        .await
        .map_err(|e| e.to_string())
}

/// Register (`on`) or remove the project's scheduler with the OS service manager. The app's own
/// runner stops first, so the service can take the project's lease.
#[tauri::command]
async fn scheduler_service_set(
    webview: tauri::Webview,
    app: AppHandle,
    shared: State<'_, Shared>,
    scheduler: State<'_, crate::scheduler::Scheduler>,
    workspace_root: String,
    on: bool,
) -> Result<crate::scheduler::service::ServiceStatus, String> {
    main_only(&webview, "manage background services")?;
    scheduler_root(&shared, &workspace_root)?;
    let program = engine_program(&shared)?;
    let scheduler = scheduler.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !on {
            return crate::scheduler::service::remove(&workspace_root);
        }
        let _start = starting_service(&app)?;
        crate::scheduler::service::validate(&program, &workspace_root)?;
        scheduler.stop(&workspace_root, true);
        crate::scheduler::service::install(&program, &workspace_root)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn scheduler_root(shared: &Shared, workspace_root: &str) -> Result<(), String> {
    if shared.lock().sessions.root() != Some(workspace_root) {
        return Err("The project changed; open it again to manage its schedules".into());
    }
    Ok(())
}

/// The app-owned scheduler for `workspace_root` (phase, pid, last exit, recent log).
#[tauri::command]
fn scheduler_status(
    scheduler: State<'_, crate::scheduler::Scheduler>,
    workspace_root: String,
) -> crate::scheduler::Status {
    scheduler.status(&workspace_root)
}

/// Run the open project's saved schedules without a terminal; `background` also remembers
/// whether to start them whenever the project opens.
#[tauri::command]
async fn scheduler_start(
    app: AppHandle,
    shared: State<'_, Shared>,
    scheduler: State<'_, crate::scheduler::Scheduler>,
    workspace_root: String,
    background: Option<bool>,
) -> Result<crate::scheduler::Status, String> {
    scheduler_root(&shared, &workspace_root)?;
    let program = engine_program(&shared)?;
    let scheduler = scheduler.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _start = starting_service(&app)?;
        if let Some(on) = background {
            scheduler.set_background(&workspace_root, on)?;
        }
        Ok(scheduler.start(&workspace_root, &program))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Stop the app-owned scheduler (a no-op when it is not running); `background` as for start.
#[tauri::command]
async fn scheduler_stop(
    scheduler: State<'_, crate::scheduler::Scheduler>,
    workspace_root: String,
    background: Option<bool>,
) -> Result<crate::scheduler::Status, String> {
    if let Some(on) = background {
        scheduler.set_background(&workspace_root, on)?;
    }
    let scheduler = scheduler.inner().clone();
    tauri::async_runtime::spawn_blocking(move || scheduler.stop(&workspace_root, true))
        .await
        .map_err(|e| e.to_string())
}

/// Open the window and run until it closes. With no `workspace` the UI asks for a folder.
pub fn run(
    source: Source,
    workspace: Option<PathBuf>,
    recents: Recents,
    links: crate::links::Links,
) -> tauri::Result<()> {
    run_app(source, workspace, recents, links, None).map(|_| ())
}

type ConfigureWindow = Box<
    dyn for<'a> FnOnce(
            WebviewWindowBuilder<'a, tauri::Wry, tauri::App>,
        ) -> WebviewWindowBuilder<'a, tauri::Wry, tauri::App>
        + Send,
>;
type ReviewSmoke = (PathBuf, ConfigureWindow);

#[cfg(feature = "review-smoke")]
#[doc(hidden)]
pub fn run_review_smoke(
    source: Source,
    workspace: PathBuf,
    app_data: PathBuf,
    configure: ConfigureWindow,
) -> tauri::Result<i32> {
    run_app(
        source,
        Some(workspace),
        Recents::load(None),
        crate::links::Links::default(),
        Some((app_data, configure)),
    )
}

fn run_app(
    source: Source,
    workspace: Option<PathBuf>,
    recents: Recents,
    links: crate::links::Links,
    smoke: Option<ReviewSmoke>,
) -> tauri::Result<i32> {
    let is_review_smoke = smoke.is_some();
    // Overlap the CLI's MCP config checks with webview runtime initialization. The
    // login environment is final by now; registration must finish before Shared::open.
    let registration = match &source {
        Source::Engine { program, .. } => {
            let program = program.clone();
            Some(thread::spawn(move || SelectedEngine::prepare(program)))
        }
        Source::Preview(_) => None,
    };
    let mut context = context();
    let configure = match smoke {
        Some((app_data, configure)) => {
            // Windows resolves known folders independently of the fixture's environment.
            context.config_mut().app.app_directories_override =
                Some(tauri::utils::config::AppDirectoriesOverride::Root(app_data));
            Some(configure)
        }
        None => None,
    };
    let home_path = launcher::home_dir();
    let endpoint = crate::agent_browser::endpoint_file(home_path.as_deref());
    let placement_file = launcher::app_dir(home_path.as_deref()).map(|dir| dir.join("window.json"));
    #[cfg(any(target_os = "macos", windows))]
    let tray_lock = launcher::app_dir(home_path.as_deref())
        .filter(|_| !is_review_smoke)
        .map(|dir| dir.join("menu-bar.lock"));
    let mut placement = window::Placement::load(placement_file.as_deref());
    let initial_placement = placement.clone();
    let quit = window::Quit::default();
    let home = home_path.and_then(|p| p.into_os_string().into_string().ok());
    let endpoint_on_exit = endpoint.clone();

    // Managed before setup: macOS can deliver the link that launched Dial that early.
    let builder = tauri::Builder::default().manage(links);
    #[cfg(target_os = "macos")]
    let builder = builder.menu(window::menu);
    #[cfg(any(target_os = "macos", windows))]
    let builder = builder.on_menu_event(|app, event| window::menu_event(app, event.id().as_ref()));
    #[cfg(not(target_os = "windows"))]
    let builder =
        builder.register_uri_scheme_protocol(demo::SCHEME, |_, request| demo::page(&request));
    let app = builder
        // Links in answers open in the system browser, never in the app window.
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // The app's own signed updates, verified with `plugins.updater.pubkey` from the config;
        // checked only when `app_updates_enabled`.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        // A type's own app (`types::custom_page`), shown in a sandboxed frame.
        .register_uri_scheme_protocol(crate::types::CUSTOM_SCHEME, |ctx, request| {
            use tauri::Manager as _;
            let store = ctx.app_handle().state::<crate::types::Store>();
            crate::types::custom_page(&store, request.uri().path())
        })
        .invoke_handler(collab::web::restrict(tauri::generate_handler![
            collab::collab_status,
            collab::collab_set,
            collab::collab_open_chat,
            collab::collab_chat_change,
            collab::wake::companion_wake_word,
            collab::wake::set_companion_wake_word,
            collab::collab_reset,
            collab::collab_remove_note,
            collab::collab_set_autonomy,
            collab::collab_draft,
            collab::collab_research,
            collab::board_actions::collab_manage,
            collab::island::voice_island_subscribe,
            collab::island::voice_island_action,
            crate::overlay::desktop_overlay_subscribe,
            collab::web::collab_widget_subscribe,
            collab::web::collab_widget_chat_change,
            collab::web::collab_widget_image,
            collab::web::collab_widget_drag,
            collab::web::collab_widget_focus_editor,
            collab::web::collab_widget_send,
            collab::web::collab_widget_expand,
            collab::web::collab_widget_abort,
            collab::web::collab_widget_approve,
            collab::web::collab_widget_answer,
            collab::web::collab_widget_autonomy,
            collab::web::collab_widget_draft,
            collab::web::collab_widget_research,
            collab::web::collab_widget_open,
            collab::web::collab_widget_close,
            collab::web::collab_widget_voice,
            collab::web::collab_widget_ptt,
            collab::web::collab_widget_models,
            collab::web::collab_widget_choose_model,
            collab::web::collab_widget_prefs,
            collab::web::collab_widget_open_url,
            collab::web::collab_widget_capture,
            collab::web::collab_widget_screen_change,
            collab::web::collab_widget_point,
            collab::web::collab_widget_cancel_capture,
            crate::power::on_battery,
            crate::boards::board_ports,
            crate::boards::usb::board_usb_devices,
            crate::boards::android::board_android_battery,
            crate::boards::apple::board_apple_info,
            crate::boards::board_capture,
            crate::boards::board_connect,
            crate::boards::board_write,
            crate::boards::board_reset,
            crate::boards::board_lines,
            crate::boards::board_break,
            crate::boards::board_live,
            crate::boards::board_run,
            crate::boards::board_crash,
            crate::boards::board_put,
            crate::boards::project::board_project,
            crate::boards::project::board_project_set,
            crate::boards::project::board_job_start,
            crate::boards::project::board_job_stop,
            crate::boards::project::board_job,
            crate::boards::board_disconnect,
            notifications::set_notifications,
            notifications::type_reminders_allow,
            notifications::type_reminder,
            type_generation::types_generate,
            type_generation::types_cancel_generation,
            crate::types::types_list,
            crate::types::types_get,
            crate::types::history::type_history,
            crate::types::history::type_restore,
            crate::types::types_originals,
            crate::types::types_original,
            crate::types::types_preserve,
            crate::types::types_location,
            crate::types::types_set_location,
            crate::types::types_create,
            crate::types::types_update,
            crate::types::types_claim_session,
            crate::types::types_delete,
            crate::types::types_add_item,
            crate::types::types_update_item,
            crate::types::types_remove_item,
            crate::types::types_move_item,
            crate::types::types_set_state,
            crate::types::types_import_image_data,
            crate::types::types_open_asset,
            crate::identities::identities_list,
            crate::identities::identities_preferences,
            crate::identities::identities_set_agent_lock,
            identities_select,
            crate::identities::identities_get,
            crate::identities::identities_turn_sources,
            crate::identities::identities_create,
            crate::identities::identities_duplicate,
            crate::identities::identities_export,
            crate::identities::identities_import,
            crate::identities::identities_update,
            crate::identities::identities_delete,
            crate::identities::identities_import_agents_md,
            crate::identities::identities_add_file,
            crate::identities::identities_add_file_data,
            crate::identities::identities_update_file,
            crate::identities::identities_remove_file,
            crate::identities::identities_open_file,
            crate::identities::identities_add_link,
            crate::identities::identities_fetch_link,
            crate::identities::identities_update_link,
            crate::identities::identities_link_excerpts,
            crate::identities::identities_remove_link,
            crate::identities::identities_add_doc,
            crate::identities::identities_import_doc,
            crate::identities::identities_update_doc,
            crate::identities::identities_remove_doc,
            crate::identities::identities_save_action,
            crate::identities::identities_remove_action,
            crate::feedback::submit_feedback,
            snapshot,
            set_answer_style,
            refresh_settings,
            write_setting,
            apply_saved_settings,
            apply_model_preset,
            recent_workspaces,
            forget_workspace,
            open_workspace,
            crate::sample_project::create_sample_project,
            crate::links::take_links,
            reconnect,
            engine_update_check,
            engine_update,
            engine_install,
            startup_diagnostics,
            engine_choice_get,
            engine_choice_set,
            engine_validate,
            doctor_report,
            doctor_fix,
            setup_cancel,
            use_executable,
            voice_setup,
            list_microphones,
            auth_accounts,
            cli_link_status,
            cli_link_set,
            cli_path_add,
            shell_env_reload,
            engine_report,
            settings_file_write,
            settings_file_read,
            settings_missing_programs,
            app_updates_enabled,
            app_try_reserve_restart,
            app_release_restart,
            live::live_screen_snapshot,
            live::live_screen_change,
            send_prompt,
            send_background,
            send_to_worker,
            read_image,
            validate_attachment,
            read_clipboard_file_paths,
            read_clipboard_image,
            save_image,
            read_transcript_image,
            read_transcript_video,
            open_transcript_video,
            save_transcript_video,
            open_transcript_image,
            approve,
            abort,
            new_session,
            resume,
            delete_sessions,
            rename_session,
            pin_session,
            fork_session,
            fork_before,
            project_window,
            export_session,
            undo_turn,
            steer,
            retry_turn,
            compact_session,
            voice_start,
            voice_tap,
            voice_cancel,
            voice_mute,
            voice_stop,
            privacy::capture_paused,
            privacy::set_capture_paused,
            read_aloud,
            refresh_sessions,
            search_transcripts,
            chat_prompts,
            engine_call,
            watch::watch_workers,
            watch::watch_message,
            watch::watch_peers,
            watch::watch_peer_message,
            local_model_removal,
            crate::model_library::model_download_status,
            crate::model_library::model_download_start,
            crate::model_library::model_download_cancel,
            crate::model_library::model_cache_list,
            crate::model_library::model_cache_remove,
            crate::model_library::model_cache_remove_file,
            crate::model_library::model_hub_setup,
            crate::model_library::atomic_engine_setup,
            runtime_setup,
            crate::model_library::model_hub_search,
            crate::model_library::model_hub_files,
            crate::model_library::model_host_memory,
            discover_models,
            set_model,
            set_thinking,
            change_session,
            set_approval,
            question_presented,
            answer_question,
            commands_workspace::list_dir,
            commands_workspace::read_file,
            commands_workspace::write_file,
            commands_workspace::file_create,
            commands_workspace::file_rename,
            commands_workspace::file_delete,
            commands_workspace::file_diff,
            commands_workspace::file_git_status,
            commands_workspace::file_revert,
            commands_workspace::file_revert_hunk,
            commands_workspace::file_stage_hunk,
            commands_workspace::file_unstage_hunk,
            commands_workspace::file_git_branches,
            commands_workspace::file_git_checkout,
            commands_workspace::file_git_sync,
            commands_workspace::file_git_sync_cancel,
            commands_workspace::file_git_stash,
            commands_workspace::file_git_resolve_conflict,
            commands_workspace::file_stage,
            commands_workspace::file_commit_review,
            commands_workspace::file_commit,
            commands_workspace::file_commit_message,
            commands_workspace::file_git_log,
            commands_workspace::review_changes,
            share_session,
            relay,
            browser_extension_status,
            browser_extension_install,
            reload_session,
            commands_workspace::file_git_identity,
            commands_workspace::file_git_identity_set,
            commands_workspace::file_grep,
            commands_workspace::file_open,
            commands_workspace::open_external_file,
            app_runner_vm_ssh_setup_cancel,
            crate::app_disk::app_runner_remove_disk,
            commands_workspace::search_files,
            terminal_open,
            provider_setup_open,
            provider_setup_call,
            provider_setup_close,
            terminal_write,
            terminal_resize,
            terminal_close,
            browser::browser_show,
            browser::browser_tab,
            browser::browser_bounds,
            browser::browser_hide,
            browser::browser_load,
            browser::browser_navigate,
            browser::browser_go,
            browser::browser_inspect,
            browser::browser_state,
            browser::browser_set_search,
            browser::browser_features,
            browser::browser_devtools,
            browser::browser_open_file,
            browser::browser_stop_local,
            browser::browser_local_servers,
            browser::browser_stop_server,
            crate::app_disk::app_runner_import,
            crate::app_disk::app_runner_import_cancel,
            crate::app_runner::app_runner_preferred_target,
            crate::app_runner::host::app_runner_host,
            crate::app_runner::host::app_runner_host_install,
            crate::app_runner::host::app_runner_host_cancel,
            crate::app_runner::installed::app_runner_vms,
            crate::app_runner::app_runner_frame_bytes,
            crate::app_runner::installed::app_runner_vm_grant,
            crate::app_runner::installed::app_runner_vm_shutdown,
            crate::app_runner::installed::app_runner_vm_ssh_link,
            crate::app_runner::installed::app_runner_vm_ssh_setup,
            crate::app_runner::app_runner_state,
            crate::app_runner::app_runner_frame,
            crate::app_runner::app_runner_live_frame,
            crate::app_runner::app_runner_live_click,
            crate::app_runner::app_runner_start,
            crate::app_runner::app_runner_stop,
            crate::app_runner::app_runner_input,
            crate::app_runner::app_runner_set_agent_access,
            scheduler_status,
            scheduler_start,
            scheduler_stop,
            scheduler_service_status,
            scheduler_service_set
        ]))
        .setup(move |app| {
            let (wake_tx, wake_rx) = mpsc::channel();
            app.manage(Notifications::default());
            app.manage(type_generation::Generation::default());
            // `DIAL_TYPES_DIR` keeps a separate set of types (design previews, tests).
            app.manage(match std::env::var_os("DIAL_TYPES_DIR") {
                Some(dir) => crate::types::Store::new(Some(PathBuf::from(dir))),
                None => crate::types::Store::for_home(home.as_deref().map(Path::new)),
            });
            app.manage(match std::env::var_os("DIAL_IDENTITIES_DIR") {
                Some(dir) => crate::identities::Store::new(Some(PathBuf::from(dir))),
                None => crate::identities::Store::for_home(home.as_deref().map(Path::new)),
            });
            app.manage(crate::model_library::Downloads::default());
            let answer_style = crate::answer_style::load(
                crate::answer_style::file(home.as_deref().map(Path::new)).as_deref(),
            );
            let scheduler_prefs = launcher::app_dir(home.as_deref().map(Path::new))
                .map(|dir| dir.join("background-schedules.json"));
            let selected = registration
                .map(|job| {
                    job.join()
                        .map_err(|_| std::io::Error::other("Engine registration panicked"))
                })
                .transpose()?;
            app.manage(Shared {
                recents: Mutex::new(recents),
                inner: Mutex::new(Inner {
                    capture_paused: false,
                    island: Default::default(),
                    sessions: SessionHost::default(),
                    entry_views: EntryViews::default(),
                    companion_views: Default::default(),
                    previews: crate::session_preview::Previews::new(launcher::app_dir(
                        home.as_deref().map(Path::new),
                    )),
                    preview_views: EntryViews::default(),
                    last_ui_focus: None,
                    collab_chats: Default::default(),
                    wake_enabled: false,
                }),
                service_starts: Default::default(),
                source,
                dial_home: std::env::var_os("DIAL_HOME")
                    .filter(|home| !home.is_empty())
                    .map(PathBuf::from),
                home,
                wake: Mutex::new(wake_tx),
                terminals: Mutex::new(Terminals::default()),
                provider_setup: Default::default(),
                selected: Mutex::new(selected),
                published: Mutex::new(Published::default()),
                answer_style: Mutex::new(answer_style),
                answer_support: Default::default(),
                relay: Default::default(),
                git_syncs: Default::default(),
            });
            app.manage(Browser::default());
            collab::wake::watch_identities(app.handle());
            // Saved schedules run in the background while their project is open (`scheduler`).
            let events = app.handle().clone();
            app.manage(crate::scheduler::Scheduler::new(
                scheduler_prefs,
                move |status| {
                    let _ = events.emit("scheduler", status);
                },
            ));
            let watch_events = app.handle().clone();
            app.manage(crate::watcher::WorkspaceWatcher::new(move |root| {
                let _ = watch_events.emit("workspace-changed", root);
            }));
            // Tauri cannot name a resource folder for an unbundled build outside `target/`
            // (a custom CARGO_TARGET_DIR); the executable's folder stands in, as in development.
            let resource_dir = match app.path().resource_dir() {
                Ok(dir) => dir,
                Err(error) => std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(Path::to_path_buf))
                    .ok_or(error)?,
            };
            crate::launcher::register_media_tools(&resource_dir);
            app.manage(crate::app_runner::AppRunner::new(
                app.handle().clone(),
                resource_dir,
                app.path().app_data_dir()?,
            ));
            // The agent's tools for the Browser panel (`agent_browser`); without them the panel
            // still works for the user.
            if let Some(file) = &endpoint
                && let Err(error) = crate::agent_browser::start(app.handle(), file)
            {
                eprintln!("dial-desktop: the agent's browser tools are off: {error}");
            }
            if let Some(path) = workspace {
                let path_root = path.clone();
                app.state::<Shared>().open(&path)?;
                app.state::<crate::types::Store>()
                    .set_project(Some(&path_root));
                app.state::<crate::watcher::WorkspaceWatcher>()
                    .watch(&path_root);
                scheduler_project_opened(app.handle());
            }
            let handle = app.handle().clone();
            thread::Builder::new()
                .name("dial-ui-pump".into())
                .spawn(move || pump(&handle, &wake_rx))?;

            let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("Dial")
                .inner_size(1380.0, 880.0)
                .min_inner_size(window::MIN_WIDTH, window::MIN_HEIGHT)
                .visible(false)
                .background_color(tauri::window::Color(0x0E, 0x0E, 0x11, 0xFF));
            #[cfg(windows)]
            let builder = if app.default_window_icon().is_none() {
                builder.icon(tauri::image::Image::from_bytes(include_bytes!(
                    "../icons/128x128.png"
                ))?)?
            } else {
                builder
            };
            // A unified window: content runs under the macOS title bar, like native editors.
            #[cfg(target_os = "macos")]
            let builder = builder
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true);
            let builder = match configure {
                Some(configure) => configure(builder),
                None => builder,
            };
            let webview = builder.build()?;
            #[cfg(target_os = "macos")]
            crate::display_rate::follow_screen(&webview);
            if let Some(window) = app.get_window("main") {
                initial_placement.restore(&window);
            }
            webview.show()?;
            if let Err(error) = collab::web::install(app) {
                eprintln!("Could not initialize the Companion widget: {error}");
            }
            if let Err(error) = collab::island::install(app) {
                eprintln!("Could not initialize the voice island: {error}");
            }
            if let Err(error) = crate::overlay::install(app) {
                eprintln!("Could not initialize the desktop overlay: {error}");
            }
            #[cfg(any(target_os = "macos", windows))]
            if let Some(lock) = tray_lock
                && let Err(error) = tray::install(app.handle(), lock)
            {
                eprintln!("dial-desktop: no menu bar icon: {error}");
            }
            Ok(())
        })
        .build(context)?;
    let on_event = move |app: &AppHandle, event| {
        match &event {
            RunEvent::WindowEvent { label, event, .. } if label == "main" => {
                use tauri::WindowEvent;
                if matches!(event, WindowEvent::Destroyed) {
                    collab::stop(app);
                    collab::web::destroy(app);
                    crate::overlay::destroy(app);
                }
                if let Some(w) = app.get_window(label) {
                    match event {
                        WindowEvent::CloseRequested { api, .. } => {
                            if quit.prevent(&w, window::Request::Close) {
                                api.prevent_close();
                            } else {
                                placement.observe(&w);
                            }
                        }
                        WindowEvent::Resized(_) | WindowEvent::Moved(_) => placement.observe(&w),
                        _ => {}
                    }
                }
            }
            RunEvent::WindowEvent { label, event, .. } if label == collab::web::LABEL => {
                collab::web::window_event(app, event);
            }
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => {
                let _ = window::focus_desktop(app);
            }
            #[cfg(target_os = "macos")]
            RunEvent::Opened { urls } => {
                let links = app.state::<crate::links::Links>();
                for url in urls
                    .iter()
                    .filter(|url| crate::links::is_link(url.as_str()))
                {
                    links.push(crate::links::parse(url.as_str()));
                }
                let _ = window::focus_desktop(app);
                let _ = app.emit_to("main", crate::links::EVENT, ());
            }
            RunEvent::ExitRequested { code, api, .. } => {
                if let Some(w) = app.get_window("main") {
                    if !is_review_smoke
                        && *code != Some(tauri::RESTART_EXIT_CODE)
                        && quit.prevent(&w, window::Request::Quit)
                    {
                        api.prevent_exit();
                    } else {
                        placement.observe(&w);
                    }
                }
            }
            _ => {}
        }
        if let RunEvent::Exit = event
            && let Some(shared) = app.try_state::<Shared>()
        {
            placement.save(placement_file.as_deref());
            collab::stop(app);
            app.state::<crate::app_runner::AppRunner>().stop_all();
            app.state::<crate::scheduler::Scheduler>().stop_all(true);
            shared.terminals().close_all();
            app.state::<crate::model_library::Downloads>().stop();
            app.state::<crate::watcher::WorkspaceWatcher>().stop();
            shared.relay.stop();
            if let Some(file) = &endpoint_on_exit {
                crate::agent_browser::remove_endpoint(file);
            }
            // Shut every engine down gracefully (bounded, in parallel) before the process ends.
            let (tabs, previews) = {
                let mut inner = shared.lock();
                quit.detach_if_confirmed(&inner.sessions);
                (
                    inner.sessions.take_workers(),
                    std::mem::take(&mut inner.previews),
                )
            };
            let closing: Vec<_> = tabs
                .into_iter()
                .map(|tab| thread::spawn(move || drop(tab)))
                .collect();
            previews.finish();
            for handle in closing {
                let _ = handle.join();
            }
        }
    };
    if is_review_smoke {
        Ok(app.run_return(on_event))
    } else {
        app.run(on_event);
        Ok(0)
    }
}

/// Shared Tauri application context so library and integration tests embed Info.plist only once.
pub fn context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}
