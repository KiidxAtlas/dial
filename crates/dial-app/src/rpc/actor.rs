//! Agent-owning side of the control protocol. Only this thread mutates sessions or runs
//! model/tool work; the controller remains responsive to queries, approvals and cancellation.
use super::*;

mod print;
mod session;
pub(super) mod voice_stream;

use session::ParkedSession;

fn parse_reasoning_level(level: &str) -> Result<crate::llm::profiles::ReasoningEffort> {
    crate::agent::modes::switch::parse_effort(level).ok_or_else(|| {
        coded(
            ErrorCode::InvalidParams,
            format!("unknown reasoning level: {level}; use default to restore the model default"),
        )
    })
}

/// Controls the controller uses while the actor is busy: worker tasks, background compaction and
/// the session's `bg` jobs. Published again after every `apply_settings` rebuild.
type Controls = (
    crate::agent::LiveTaskControl,
    crate::agent::compact::compaction_runtime::CompactionControl,
    Option<Arc<dyn crate::tools::integrations::ext::Tool>>,
);

/// Internal request for a turn that continues the task with settled background work.
const WORK_WAKE: &str = "_work_wake";
/// Internal request for a turn that answers project-peer news (`coordination.auto_wake`).
const PEER_WAKE: &str = "_peer_wake";
/// Internal request for a turn that continues the task after one of its application watches fired.
const MONITOR_WAKE: &str = "_monitor_wake";

/// Why the actor is starting a turn that no prompt asked for.
#[derive(Clone, Copy)]
enum Resume {
    Work,
    Monitor,
    Peer,
}

/// The per-prompt contexts of the latest prompt, kept so that a background continuation of the
/// same task answers as the same Identity. Another session's prompt never supplies them.
#[derive(Clone, Default)]
struct TaskContext {
    session: String,
    type_context: Option<dial_agent::agent::TypeContext>,
    client: Option<dial_agent::agent::ClientContext>,
    identity: Option<dial_agent::agent::IdentityContext>,
}

/// How the request loop ended: the connection closed, or `apply_settings` asked for a rebuild.
enum Exit {
    Closed,
    /// `reconnect`: drop live MCP connections instead of handing them to the new agent.
    Rebuild {
        id: Value,
        next: Box<Config>,
        reconnect: bool,
    },
    /// The journal and live workspace moved; rebuild against the destination project settings.
    Moved {
        id: Value,
        next: Box<Config>,
    },
}

/// What `apply_settings` decided: apply in place, or rebuild the agent with `next`.
enum SettingsChange {
    Live(Value),
    Rebuild(Box<Config>, bool),
}

/// Owned endpoints transferred once from the controller to its actor thread.
/// The shared flags/projections are the existing control boundary, not a second agent owner.
pub(super) struct Actor {
    pub initial_session: Option<Session>,
    pub(super) print: Option<PrintEngine>,
    pub max_request: usize,
    pub layout: Layout,
    pub config: Config,
    /// Command-line overrides, re-applied when `apply_settings` reloads the saved settings.
    pub overlay: toml::Table,
    pub acp: bool,
    pub launch: crate::agent::modes::Launch,
    pub rx: mpsc::Receiver<Value>,
    pub approval_rx: mpsc::Receiver<(String, Decision)>,
    pub question_rx: mpsc::Receiver<(String, crate::agent::workflow::questions::QuestionOutcome)>,
    pub control_tx: mpsc::SyncSender<Controls>,
    pub worker_out: Sender,
    pub flag: Arc<AtomicBool>,
    pub wrap_up: Arc<AtomicBool>,
    pub active: Arc<AtomicBool>,
    pub worker_closing: Arc<AtomicBool>,
    pub worker_prompt_queued: Arc<AtomicBool>,
    pub worker_pending: Arc<Mutex<Option<String>>>,
    pub worker_host: Arc<host_tools::HostBridge>,
    pub worker_uris: Arc<host_uris::HostUris>,
    pub worker_questions: Arc<Mutex<Option<PendingQuestion>>>,
    pub worker_disconnected: Arc<AtomicBool>,
    pub worker_query_cache: Arc<Mutex<QueryProjection>>,
    pub worker_live: Arc<Mutex<LiveState>>,
    pub queue: Arc<Mutex<Steering>>,
    pub worker_fs: Arc<client_fs::ClientFsCalls>,
    /// The controller's copy of the configuration, replaced after a rebuild.
    pub admin_config: Arc<std::sync::RwLock<Config>>,
    pub scan: Arc<models::ModelScan>,
    /// Published with the rebuilt configuration when the active project changes.
    pub admin_layout: Arc<std::sync::RwLock<Layout>>,
    pub peers: Arc<peers::PeerControl>,
    pub sides: Arc<side_control::SideControl>,
}

/// A panic invalidates the actor's mutable state: reply once, emit fatal, then stop.
fn run_boundary(
    work: impl FnOnce(&mut Option<Value>) -> Result<()>,
    mut reply: impl FnMut(&Value, Result<Value>),
    mut fatal: impl FnMut(&str),
) -> Result<()> {
    let mut in_flight = None;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&mut in_flight)))
        .unwrap_or_else(|_| {
            if let Some(id) = in_flight.take() {
                reply(
                    &id,
                    Err(anyhow::Error::new(RequestError {
                        code: ErrorCode::InternalError,
                        message: "RPC actor panicked; session terminated".into(),
                    })),
                );
            }
            Err(anyhow::anyhow!("RPC actor panicked; session terminated"))
        });
    if let Err(error) = &outcome {
        fatal(&format!("{error:#}"));
    }
    outcome
}

/// Keep the serving checkpoint and live version reader on the same learning store. Disabled
/// improvement must not create a store (or consult a previously pinned checkpoint).
fn serving_setup(config: &Config) -> Result<(Option<crate::storage::store::Store>, Config)> {
    let store = config
        .improve
        .enabled
        .then(|| {
            crate::storage::store::Store::open(
                &config.state_dir,
                &config.model,
                &config.use_case,
                &config.harness,
            )
        })
        .transpose()?;
    let mut serving = config.clone();
    if let Some(store) = &store {
        crate::learn::improve::apply_pinned_model(&mut serving, store)?;
    }
    Ok((store, serving))
}

impl Actor {
    pub(super) fn spawn(self) -> std::io::Result<std::thread::JoinHandle<Result<()>>> {
        // The move/rebuild path can exceed the default stack in debug builds.
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(move || self.run())
    }

    pub(super) fn run(self) -> Result<()> {
        let Self {
            mut initial_session,
            print,
            max_request,
            layout,
            config,
            overlay,
            acp,
            mut launch,
            rx,
            approval_rx,
            question_rx,
            control_tx,
            worker_out,
            flag,
            active,
            worker_closing,
            worker_prompt_queued,
            worker_pending,
            worker_host,
            worker_uris,
            worker_questions,
            worker_disconnected,
            worker_query_cache,
            worker_live,
            queue,
            worker_fs,
            admin_config,
            scan,
            admin_layout,
            sides,
            peers,
            wrap_up,
        } = self;
        run_boundary(
            |in_flight| -> Result<()> {
                let mut config = config;
                let mut layout = layout;
                let mut rx = Some(rx);
                let mut ui = Some(RpcUi {
                    unattended: false,
                    voice_stream: None,
                    live_feed: None,
                    policy_history: None,
                    out: worker_out.clone(),
                    approvals: approval_rx,
                    pending_approval: worker_pending,
                    question_answers: question_rx,
                    pending_question: worker_questions,
                    interrupt: flag.clone(),
                    input_disconnected: worker_disconnected,
                    steering: queue,
                    query_cache: worker_query_cache.clone(),
                    active: active.clone(),
                    prompt_queued: worker_prompt_queued.clone(),
                    next: 0,
                    node_cursors: Default::default(),
                    node_revisions: Default::default(),
                    node_meta: Default::default(),
                    requests_done: Default::default(),
                    projection_dirty: false,
                    tree: None,
                });
                let mut compute = None;
                let mut task_context = TaskContext::default();
                // Agent state handed from the agent being replaced to its rebuilt successor, the
                // same hand-off the terminal's drive loop performs after a settings change.
                let mut handoff = None;
                let mut reply: Option<(Value, Value)> = None;
                loop {
                    let (store, serving) = serving_setup(&config)?;
                    let backend = match (print.as_ref(), initial_session.as_ref()) {
                        (Some(_), Some(session)) => {
                            crate::agent::make_session_backend(&serving, session)
                        }
                        _ => make_backend(&serving),
                    };
                    let (backend, unavailable) = match backend {
                        Ok(backend) => (backend, None),
                        Err(_) if !acp && serving.model.trim().is_empty() => {
                            (crate::agent::unconfigured_backend(&serving, ""), None)
                        }
                        Err(error)
                            if !acp
                                && print.is_none()
                                && handoff.is_none()
                                && (error.is::<crate::agent::LocalWeightsUnavailable>()
                                    || error.is::<crate::llm::catalog::MissingCredential>()) =>
                        {
                            let reason = format!("{error:#}");
                            (
                                crate::agent::unconfigured_backend(&serving, &reason),
                                Some(reason),
                            )
                        }
                        Err(error) => return Err(error),
                    };
                    let image_input = backend.accepts_image_input();
                    if print
                        .as_ref()
                        .is_some_and(|print| print.requires_image_input)
                        && !image_input
                    {
                        anyhow::bail!(
                            "--image needs a vision-capable model; the configured model does not accept image input"
                        );
                    }
                    let session = if acp || handoff.is_some() {
                        Session::ephemeral()
                    } else if let Some(session) = initial_session.take() {
                        session
                    } else if print.is_none()
                        && std::env::var("DIAL_DEFER_SESSION").as_deref() == Ok("1")
                    {
                        Session::deferred(config.model.clone())
                    } else {
                        Session::create(
                            &layout,
                            SessionMeta {
                                model: config.model.clone(),
                            },
                        )?
                    };
                    let mut agent = Agent::interactive(
                        &config,
                        backend,
                        layout.clone(),
                        session,
                        None,
                        store.as_ref(),
                        flag.clone(),
                    )?;
                    if let Some(endpoint) = &config.endpoint {
                        crate::llm::prewarm_origin(&endpoint.base_url);
                    }
                    agent.set_launch(launch.clone())?;
                    if let Some(print) = &print {
                        print::apply_launch(&mut agent, print)?;
                    }
                    agent.set_wrap_up_flag(wrap_up.clone());
                    if acp {
                        // Bridged only for what the client advertises at `initialize` (checked per call).
                        agent
                            .workspace_mut()
                            .set_client_files(Arc::new(client_fs::ClientFs::new(
                                worker_fs.clone(),
                                worker_out.clone(),
                                flag.clone(),
                            )));
                    }
                    let fresh = handoff.is_none();
                    match handoff.take() {
                        None => {
                            agent.begin_session_lifecycle();
                            if let Some(path) = std::env::var_os("DIAL_BENCHMARK_ADAPTER") {
                                agent.set_benchmark_adapter(std::path::Path::new(&path))?;
                            }
                        }
                        Some((
                            session,
                            todo,
                            approval,
                            plan_mode,
                            plan_carry,
                            rules,
                            cost,
                            accounting,
                            resident,
                            coordination,
                            processes,
                        )) => {
                            let workspace = agent.prepare_session_workspace(&session)?;
                            agent.swap_session_prepared(session, workspace);
                            if let Some(carry) = coordination {
                                agent.restore_coordination(carry);
                            }
                            if let Some(processes) = processes {
                                agent.adopt_live_processes(processes);
                            }
                            if let Some(server) = resident {
                                agent.adopt_resident_server(server);
                            }
                            agent.continue_session_lifecycle();
                            agent.restore_todo(&todo)?;
                            agent.set_approval(approval);
                            agent.set_session_cost(cost);
                            agent.restore_runtime_accounting(accounting)?;
                            agent.set_plan_mode(plan_mode);
                            agent.restore_plan_carry(plan_carry);
                            agent.set_permission_rules(rules);
                            // `swap_session_prepared` already reinstalls the journaled model and
                            // level. Setting the model again here would erase its saved level.
                        }
                    }
                    // Rebuilds can retain a foreground lease across a project/model change.
                    // Publish its new attribution before exposing the rebuilt session.
                    if compute.is_some() {
                        let effective = agent.effective_config();
                        crate::learn::compute::register(
                            &layout.user_dir,
                            "session",
                            &layout.project_root,
                            &effective.state_dir,
                            &effective.model,
                        )?;
                    }
                    query_snapshot(
                        &agent,
                        &mut worker_query_cache.lock().unwrap_or_else(|p| p.into_inner()),
                    );
                    if !acp {
                        peers.bind(&mut agent);
                        collaboration::hosting::sync(agent.session());
                        sides.bind(&agent, None)?;
                    }
                    if fresh {
                        let mut ready = ready_frame(
                            agent.session().id(),
                            &agent.effective_config().model,
                            json!(agent.tool_names()),
                            agent.accepts_image_input(),
                            acp,
                        );
                        ready["media_input"] = media_input_json(agent.accepts_media_input());
                        ready["approval"] = json!(agent.approval());
                        ready["limits"]["max_request_bytes"] = json!(max_request);
                        worker_out.emit(ready);
                        worker_out.attribute(agent.session().id(), Value::Null);
                        if let Some(reason) = unavailable {
                            worker_out.emit(json!({"event":"notice", "message":reason}));
                        }
                    }
                    {
                        let mut published_config =
                            admin_config.write().unwrap_or_else(|p| p.into_inner());
                        let mut published_layout =
                            admin_layout.write().unwrap_or_else(|p| p.into_inner());
                        *published_config = config.clone();
                        scan.reset();
                        *published_layout = layout.clone();
                    }
                    let _ = control_tx.send((
                        agent.live_task_control(),
                        agent.background_compaction_control(),
                        agent.background_control(),
                    ));
                    if let Some((id, mut result)) = reply.take() {
                        result["tools"] = json!(agent.tool_names());
                        result["model"] = json!(agent.effective_config().model);
                        result["image_input"] = json!(agent.accepts_image_input());
                        result["media_input"] = media_input_json(agent.accepts_media_input());
                        result["state"] = workflows::modes(&agent);
                        *in_flight = None;
                        active.store(false, Ordering::SeqCst);
                        worker_out.result(&id, Ok(result));
                        worker_out.attribute(agent.session().id(), Value::Null);
                    }
                    // Tracks the message count the published projection was built from.
                    let projected_messages = agent.session().message_count();
                    let steering_cleanup =
                        SteeringCleanup::new(ui.as_ref().context("RPC UI already taken")?);
                    let mut runtime = ActorRuntime {
                        print: print.as_ref(),
                        layout: &layout,
                        config: &config,
                        overlay: &overlay,
                        scan: scan.clone(),
                        acp,
                        rx: rx.take().context("RPC request channel already taken")?,
                        worker_out: &worker_out,
                        flag: flag.clone(),
                        active: active.clone(),
                        worker_closing: worker_closing.clone(),
                        worker_prompt_queued: worker_prompt_queued.clone(),
                        worker_host: worker_host.clone(),
                        worker_uris: worker_uris.clone(),
                        worker_query_cache: worker_query_cache.clone(),
                        worker_live: worker_live.clone(),
                        agent,
                        ui: ui.take().context("RPC UI already taken")?,
                        compute: compute.take(),
                        task_context: std::mem::take(&mut task_context),
                        resuming: None,
                        projected_messages,
                        projected_at: std::time::Instant::now(),
                        recovery_reply: None,
                        rule_review: Default::default(),
                        steering_cleanup,
                        parked: std::collections::HashMap::new(),
                        current: !acp,
                        peers: peers.clone(),
                        sides: sides.clone(),
                    };
                    let exit = runtime.run(in_flight);
                    if print.is_some() && matches!(&exit, Ok(Exit::Closed) | Err(_)) {
                        // The one-shot worker has no idle cycle to flush local evidence or
                        // release a local server model whose keep-alive it extended.
                        runtime.agent.end_local_session();
                    }
                    let (id, next, reconnect, moved) = match exit? {
                        Exit::Closed => return Ok(()),
                        Exit::Rebuild {
                            id,
                            next,
                            reconnect,
                        } => (id, next, reconnect, false),
                        Exit::Moved { id, next } => (id, next, true, true),
                    };
                    // Parked sessions are saved on disk; `resume` reopens them under the rebuilt agent.
                    task_context = std::mem::take(&mut runtime.task_context);
                    let (mut agent, kept_ui, kept_rx, kept_compute) = runtime.into_parts();
                    let destination = moved.then(|| agent.layout().cloned()).flatten();
                    let host_tools = worker_host.reset();
                    agent.unregister_host_tools(&host_tools);
                    worker_uris.reset();
                    agent.hand_off_session_lifecycle();
                    let resident = agent.take_resident_server();
                    let coordination = agent.take_coordination();
                    let mcp = agent.mcp_handoff();
                    let processes = agent.take_live_processes();
                    agent.cancel_background_compaction();
                    let accounting = agent.runtime_accounting();
                    launch = agent.modes().launch.clone();
                    let session = std::mem::replace(agent.session_mut(), Session::ephemeral());
                    handoff = Some((
                        session,
                        agent.todo().snapshot(),
                        agent.approval(),
                        agent.plan_mode(),
                        agent.plan_carry(),
                        agent.permission_rules().to_vec(),
                        agent.session_cost(),
                        accounting,
                        resident,
                        coordination,
                        processes,
                    ));
                    drop(agent);
                    if let Some(destination) = destination {
                        layout = destination;
                    }
                    // MCP servers survive when their configuration is unchanged (`prefetch`),
                    // unless the client asked to reconnect them (after an MCP sign-in).
                    if let Some(connecting) = mcp.filter(|_| !reconnect) {
                        crate::tools::integrations::mcp::retain(connecting);
                    }
                    crate::tools::integrations::mcp::prefetch(&next);
                    config = *next;
                    reply = Some((
                        id,
                        if moved {
                            json!({"session_id":handoff.as_ref().map(|state| state.0.id()),"path":layout.project_root,"moved":true,"rebuilt":true,"host_tools_reset":!host_tools.is_empty()})
                        } else {
                            json!({"applied":"rebuild","rebuilt":true,"reconnected":reconnect,"host_tools_reset":!host_tools.is_empty()})
                        },
                    ));
                    rx = Some(kept_rx);
                    ui = Some(kept_ui);
                    compute = kept_compute;
                }
            },
            |id, result| worker_out.result(id, result),
            |message| {
                worker_out.emit(json!({"event":"fatal","message":message}));
            },
        )
    }
}

/// Session and execution state owned by the actor thread. The controller still communicates only
/// through the existing channels, flags and query projection.
/// Shortest gap between projection rebuilds driven only by runtime (worker) changes.
const PROJECTION_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

/// Admission must close before task/session destructors run, including during unwinding.
/// Normal settlement uses this same owner; dropping it again is idempotent.
struct SteeringCleanup {
    steering: Arc<Mutex<Steering>>,
    out: Sender,
}

impl SteeringCleanup {
    fn new(ui: &RpcUi) -> Self {
        Self {
            steering: ui.steering.clone(),
            out: ui.out.clone(),
        }
    }

    fn settle(&self) {
        let discarded = self
            .steering
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .end();
        if discarded > 0 && !self.out.unavailable() {
            self.out.emit(json!({"event":"notice","kind":"steering_discarded","count":discarded,
                "message":format!("Turn ended before {discarded} queued steering messages were consumed; resend them for the next turn.")}));
        }
    }
}

impl Drop for SteeringCleanup {
    fn drop(&mut self) {
        self.settle();
    }
}

struct ActorRuntime<'a> {
    print: Option<&'a PrintEngine>,
    // Release an abandoned stdout fence before agent/task teardown can wait on output.
    recovery_reply: Option<ReservedReply>,
    rule_review: super::rule_author::Review,
    // This owner closes steering before any agent, task or parked-session teardown.
    steering_cleanup: SteeringCleanup,
    // Fields drop in declaration order: parked sessions and UI before the agent, then its
    // compute lease, matching the former run-local cleanup order on errors and panics.
    parked: std::collections::HashMap<String, ParkedSession>,
    ui: RpcUi,
    agent: Agent<'a>,
    compute: Option<std::fs::File>,
    task_context: TaskContext,
    /// The turn being started continues the task instead of answering a prompt.
    resuming: Option<Resume>,
    layout: &'a Layout,
    config: &'a Config,
    overlay: &'a toml::Table,
    scan: Arc<models::ModelScan>,
    acp: bool,
    rx: mpsc::Receiver<Value>,
    worker_out: &'a Sender,
    flag: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    worker_closing: Arc<AtomicBool>,
    worker_prompt_queued: Arc<AtomicBool>,
    worker_host: Arc<host_tools::HostBridge>,
    worker_uris: Arc<host_uris::HostUris>,
    worker_query_cache: Arc<Mutex<QueryProjection>>,
    worker_live: Arc<Mutex<LiveState>>,
    projected_messages: usize,
    /// When the query projection was last rebuilt.
    projected_at: std::time::Instant,
    current: bool,
    peers: Arc<peers::PeerControl>,
    sides: Arc<side_control::SideControl>,
}

impl<'a> ActorRuntime<'a> {
    /// Consume the runtime for a rebuild, keeping the agent, UI, request channel and compute lease.
    fn into_parts(
        self,
    ) -> (
        Agent<'a>,
        RpcUi,
        mpsc::Receiver<Value>,
        Option<std::fs::File>,
    ) {
        let Self {
            parked,
            steering_cleanup,
            ui,
            agent,
            compute,
            rx,
            ..
        } = self;
        drop(steering_cleanup);
        drop(parked);
        (agent, ui, rx, compute)
    }
}

impl ActorRuntime<'_> {
    fn run(&mut self, in_flight: &mut Option<Value>) -> Result<Exit> {
        let mut attachment = None;
        let mut attachment_session = String::new();
        loop {
            if self.worker_out.unavailable() {
                break;
            }
            let session_id = self.agent.session().id();
            if !self.acp && self.print.is_none() && attachment_session != session_id {
                attachment = if self.agent.session().path().is_none() {
                    None
                } else {
                    match crate::cli::watch::attachment::Owner::open(self.layout, session_id) {
                        Ok(owner) => Some(owner),
                        Err(error) => {
                            self.ui
                                .notice(&format!("Session attachment unavailable: {error:#}"));
                            None
                        }
                    }
                };
                attachment_session = self
                    .agent
                    .session()
                    .path()
                    .map_or_else(String::new, |_| session_id.to_owned());
            }
            let request = match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(request) => request,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.print.is_none() {
                        self.idle_tick()?;
                    }
                    match self.idle_request(attachment.as_ref())? {
                        Some(request) => request,
                        None => continue,
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if self.worker_out.unavailable() {
                break;
            }
            if matches!(
                request["method"].as_str(),
                Some(
                    "send"
                        | "send_once"
                        | "live_listen"
                        | "retry"
                        | WORK_WAKE
                        | MONITOR_WAKE
                        | PEER_WAKE
                )
            ) {
                if !self.acp {
                    self.worker_query_cache
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .turn_running = true;
                }
                self.worker_prompt_queued.store(false, Ordering::SeqCst);
                self.agent.note_compaction_input();
            }
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            *in_flight = Some(id.clone());
            self.worker_out
                .attribute(self.agent.session().id(), id.clone());
            if !self.acp {
                self.sides.suspend()?;
            }
            // A rebuild replies once the new agent exists (`Actor::run`), not here.
            let result = match request["method"].as_str().unwrap_or_default() {
                method if self.print.is_some() && method != "send" => Err(coded(
                    ErrorCode::Refused,
                    "a private print worker only accepts send",
                )),
                "apply_settings" => match self.settings_change(&request["params"]) {
                    Ok(SettingsChange::Rebuild(next, reconnect)) => {
                        return Ok(Exit::Rebuild {
                            id,
                            next,
                            reconnect,
                        });
                    }
                    Ok(SettingsChange::Live(result)) => Ok(result),
                    Err(error) => Err(error),
                },
                "set_mode" => match self.mode_change(&request["params"]) {
                    Ok(SettingsChange::Rebuild(next, reconnect)) => {
                        return Ok(Exit::Rebuild {
                            id,
                            next,
                            reconnect,
                        });
                    }
                    Ok(SettingsChange::Live(result)) => Ok(result),
                    Err(error) => Err(error),
                },
                "move_session" => match self.move_session(&request["params"]) {
                    Ok(next) => {
                        return Ok(Exit::Moved {
                            id,
                            next: Box::new(next),
                        });
                    }
                    Err(error) => Err(error),
                },
                _ => self.handle_request(&request),
            };
            self.settle_request(&request, &id, result);
            *in_flight = None;
            self.worker_out
                .attribute(self.agent.session().id(), Value::Null);
            if self.worker_out.failed.load(Ordering::SeqCst) {
                break;
            }
        }
        Ok(Exit::Closed)
    }

    /// A turn the idle actor starts itself: a prompt attached from another terminal first, then
    /// settled background work. Claims the busy slot for the request it returns.
    fn idle_request(
        &mut self,
        attachment: Option<&crate::cli::watch::attachment::Owner>,
    ) -> Result<Option<Value>> {
        if let Some(owner) = attachment
            && owner.pending()
            && !crate::collab::room::is_guest()
        {
            if !self.claim_idle() {
                return Ok(None);
            }
            match owner.take() {
                Ok(Some(text)) => {
                    self.flag.store(false, Ordering::SeqCst);
                    return Ok(Some(
                        json!({"method":"send","params":{"text":text},"_collaboration":true}),
                    ));
                }
                other => {
                    self.active.store(false, Ordering::SeqCst);
                    if let Err(error) = other {
                        self.ui
                            .notice(&format!("Attached prompt refused: {error:#}"));
                    }
                }
            }
        }
        let Some(method) = self.wake_due()? else {
            return Ok(None);
        };
        if !self.claim_idle() {
            return Ok(None);
        }
        // An abort that landed before the claim must not be followed by a new turn.
        if self.flag.load(Ordering::SeqCst) {
            self.active.store(false, Ordering::SeqCst);
            return Ok(None);
        }
        Ok(Some(json!({"method":method,"_collaboration":true})))
    }

    fn claim_idle(&self) -> bool {
        self.active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Which unrequested turn may start now, from settled background work, a fired application watch
    /// or peer news. Only a client that declared
    /// itself interactive gets unrequested turns; for others the results wait for the next prompt.
    fn wake_due(&mut self) -> Result<Option<&'static str>> {
        if self.acp
            || self.print.is_some()
            || !self.current
            || !self.ui.interactive_input()
            || crate::collab::room::is_guest()
        {
            return Ok(None);
        }
        if self.flag.load(Ordering::SeqCst) {
            // An unrelated later request clears the flag; the user's stop has to outlast it.
            self.cancel_wakes();
            return Ok(None);
        }
        if self.active.load(Ordering::SeqCst) || self.worker_prompt_queued.load(Ordering::SeqCst) {
            return Ok(None);
        }
        {
            // Starting a turn stops playback, so let the previous answer finish first.
            let live = live_state(&self.worker_live);
            if live.speech.is_some() || live.capture.is_some() {
                return Ok(None);
            }
        }
        let method = if self.agent.work_wake_pending(&mut self.ui) {
            WORK_WAKE
        } else if self.agent.monitor_wake_pending() {
            MONITOR_WAKE
        } else {
            match self.agent.peer_wake_pending() {
                Ok(true) => PEER_WAKE,
                Ok(false) => return Ok(None),
                Err(error) => {
                    self.agent.cancel_peer_wake();
                    self.ui
                        .notice(&format!("Automatic peer wake-up suspended: {error:#}"));
                    return Ok(None);
                }
            }
        };
        if let Err(error) = self.agent.session().check_run_admission() {
            self.cancel_wakes();
            self.ui
                .notice(&format!("The task cannot continue by itself: {error:#}"));
            return Ok(None);
        }
        // Never hold the busy slot while waiting for another session's local model.
        let admitted =
            !self.agent.effective_config().requires_compute_lock() || self.try_idle_compute()?;
        Ok(admitted.then_some(method))
    }

    fn cancel_wakes(&mut self) {
        self.agent.cancel_work_wake();
        self.agent.cancel_monitor_wake();
        self.agent.cancel_peer_wake();
    }

    /// Continue the task with its settled background results or peer news, under the contexts of
    /// the prompt that started it.
    fn resume_unprompted(&mut self, why: Resume) -> Result<Value> {
        let context = if self.task_context.session == self.agent.session().id() {
            self.task_context.clone()
        } else {
            TaskContext::default()
        };
        let goal = self.agent.session().control_state()["current_instruction"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        self.agent.set_type_context(context.type_context);
        self.agent.set_client_context(context.client);
        self.agent.set_identity_context(context.identity);
        self.resuming = Some(why);
        let result = self.turn_prompt(&Value::Null, goal, None, None, None, None);
        self.resuming = None;
        self.agent.set_identity_context(None);
        self.agent.set_type_context(None);
        self.agent.set_client_context(None);
        if result.is_err() {
            self.cancel_wakes();
        }
        result
    }

    /// `apply_settings`: reload the saved settings with this launch's command-line overrides.
    /// Approval applies in place; any other effective change rebuilds the agent around the same
    /// session, as the terminal does after `/settings` or `/reload`. `reconnect: true` rebuilds
    /// even when nothing changed and reconnects MCP servers, as `/mcp reconnect` does.
    fn settings_change(&mut self, params: &Value) -> Result<SettingsChange> {
        if self.acp {
            return Err(super::unknown_method());
        }
        if self
            .agent
            .live_task_control()
            .list()
            .iter()
            .any(|(_, running)| *running)
        {
            return Err(coded(
                ErrorCode::Busy,
                "workers are running; apply settings after they finish or cancel them",
            ));
        }
        let next = crate::config::settings_store::load_config(self.layout, self.overlay)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?
            .for_coding();
        let next = models::desktop_default(self.layout, next, self.overlay, Some(&self.scan));
        next.require_model().map_err(|_| {
            coded(
                ErrorCode::InvalidParams,
                "No chat model selected. Refresh the model picker and choose a model before applying settings. If none are listed, connect a provider or download a local model.",
            )
        })?;
        if next.approval != self.config.approval {
            self.agent.set_approval(next.approval);
        }
        let reconnect = params["reconnect"].as_bool().unwrap_or(false);
        if !reconnect && crate::app::config_key(&next) == crate::app::config_key(self.config) {
            return Ok(SettingsChange::Live(
                json!({"applied":"live","rebuilt":false,"approval":self.agent.approval()}),
            ));
        }
        // Refuse a configuration whose model cannot be reached before the agent is replaced.
        make_backend(&next).map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        Ok(SettingsChange::Rebuild(Box::new(next), reconnect))
    }

    /// Publish persistent mode preferences only after admission and validation, then use the
    /// ordinary settings rebuild so projections, side snapshots and controls advance together.
    fn mode_change(&mut self, params: &Value) -> Result<SettingsChange> {
        if self.acp {
            return Err(super::unknown_method());
        }
        let change = super::decode_params(params)?;
        if workflows::mode_settings(self.agent.effective_config(), &change)?.is_none() {
            let result = workflows::set_mode(&mut self.agent, change)?;
            return Ok(SettingsChange::Live(result));
        }
        if self
            .agent
            .live_task_control()
            .list()
            .iter()
            .any(|(_, running)| *running)
        {
            return Err(coded(
                ErrorCode::Busy,
                "workers are running; change settings after they finish or cancel them",
            ));
        }
        let mut saved = crate::config::settings_store::load_config(self.layout, self.overlay)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        // Session model switches do not change saved preferences, but tier eligibility follows
        // the model actually receiving requests, just as in the terminal.
        saved.provider = Some(self.agent.effective_config().selection().provider);
        let (scope, changes) = workflows::mode_settings(&saved, &change)?
            .context("persistent mode plan disappeared")?;
        let preview = crate::config::settings_store::preview_config(
            self.layout,
            scope,
            &changes,
            self.overlay,
        )
        .map_err(|error| coded(ErrorCode::InvalidParams, error))?
        .for_coding();
        preview
            .require_model()
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        crate::config::settings_store::save_config_checked(
            self.layout,
            scope,
            &changes,
            self.overlay,
            |config| {
                let config = config.clone().for_coding();
                // A global layer may intentionally leave model selection to the project or CLI.
                if config.model.trim().is_empty() {
                    return Ok(());
                }
                make_backend(&config).map(|_| ())
            },
        )
        .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        match self.settings_change(&json!({}))? {
            SettingsChange::Live(mut result) => {
                result["state"] = workflows::modes(&self.agent);
                Ok(SettingsChange::Live(result))
            }
            rebuild => Ok(rebuild),
        }
    }

    /// Publish the post-request state and reply only after cancellation and close cleanup.
    fn settle_request(&mut self, request: &Value, id: &Value, result: Result<Value>) {
        self.steering_cleanup.settle();
        let recovery_reply = self.recovery_reply.take();
        if !self.acp {
            self.peers.bind(&mut self.agent);
            collaboration::hosting::sync(self.agent.session());
        }
        if self.acp && self.current && self.flag.load(Ordering::SeqCst) {
            stop_owned_tasks(&mut self.agent, &mut self.ui);
            let tools = self.agent.fresh_session_tools();
            self.agent.replace_session_tools(tools);
        }
        if request["method"] == "close_session" {
            self.worker_closing.store(false, Ordering::SeqCst);
        }
        self.refresh_sides();
        let utterance_id = request["_utterance"].as_u64();
        {
            let mut projection = self
                .worker_query_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            // Under this lock no further goal edit can be queued behind the turn that just ended.
            if let Err(error) = self.agent.apply_queued_goal_edits() {
                self.ui
                    .diagnostic(&format!("The goal change was not saved: {error}"));
            }
            query_snapshot(&self.agent, &mut projection);
            projection.turn_running = false;
            if !self.worker_closing.load(Ordering::SeqCst) {
                self.active.store(false, Ordering::SeqCst);
            }
        }
        if let Some(utterance_id) = utterance_id {
            if !result
                .as_ref()
                .is_err_and(|error| error.is::<voice_stream::Deferred>())
            {
                voice_stream::emit_turn_done(self.worker_out, utterance_id, result);
            }
        } else if request["_collaboration"] == true {
            match result {
                Ok(result) => {
                    self.worker_out.emit(
                        json!({"event":"collaboration_turn","outcome":"completed","result":result}),
                    );
                }
                Err(error) => {
                    let code = error
                        .downcast_ref::<RequestError>()
                        .map_or(ErrorCode::Failed, |error| error.code)
                        .as_str();
                    self.worker_out.emit(json!({"event":"collaboration_turn","outcome":"failed","error":{"code":code,"message":format!("{error:#}")}}));
                }
            }
        } else if let Some(reply) = recovery_reply {
            reply.complete(id, result);
        } else {
            self.worker_out.result(id, result);
        }
    }

    /// Refresh after every request, including failed/partially applied mutations. This covers
    /// session activation, rewind and compaction without maintaining a parallel method allowlist.
    fn refresh_sides(&mut self) {
        if !self.acp
            && let Err(error) = self.sides.bind(&self.agent, None)
        {
            self.ui
                .notice(&format!("Side context unavailable: {error:#}"));
        }
    }

    /// Speculative loads must not queue behind another compute owner or stall input.
    fn try_idle_compute(&mut self) -> Result<bool> {
        if self.compute.is_some() || !self.config.compute_locks {
            return Ok(true);
        }
        let lock = crate::learn::auto::lock_file(&crate::config::paths::compute_lock_file(
            &self.layout.user_dir,
        ))?;
        match std::fs::File::try_lock_shared(&lock).map_err(std::io::Error::from) {
            Ok(()) => {
                crate::learn::compute::register(
                    &self.layout.user_dir,
                    "session",
                    &self.layout.project_root,
                    &self.config.state_dir,
                    &self.config.model,
                )?;
                self.compute = Some(lock);
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn idle_tick(&mut self) -> Result<()> {
        self.agent.pump_subagents(&mut self.ui);
        if self.current && !crate::collab::room::is_guest() {
            let queued = self.worker_prompt_queued.load(Ordering::SeqCst)
                || self.active.load(Ordering::SeqCst);
            // Never attach general project maintenance to an unused startup chat.
            let startup = self.agent.session().message_count() == 0;
            let had_compute = self.compute.is_some();
            let result = if startup {
                if self.agent.preparation_local_pending(queued) && self.try_idle_compute()? {
                    let result = self.agent.prepare_local_idle(&mut self.ui);
                    self.ui.projection_dirty = true;
                    if !had_compute && !self.agent.any_local_model_resident() {
                        self.release_foreground_compute()?;
                    }
                    result
                } else {
                    Ok(())
                }
            } else if !self.config.compute_locks
                || !self.agent.foreground_idle_pending(queued)?
                || self.try_idle_compute()?
            {
                self.agent
                    .maintenance_tick(&mut self.ui, queued)
                    .map(|_| ())
            } else {
                Ok(())
            };
            if let Err(error) = result {
                self.ui
                    .notice(&format!("Idle maintenance did not commit: {error:#}"));
            }
        }
        if self.compute.is_some()
            && (crate::learn::compute::background_pending(&self.layout.user_dir)?
                || crate::learn::compute::foreground_pending(&self.layout.user_dir)?)
            && self.agent.release_idle_models()
            && let Some(lock) = self.compute.take()
        {
            crate::learn::compute::clear_owner(&self.layout.user_dir);
            std::fs::File::unlock(&lock)?;
        }
        if !self.active.load(Ordering::SeqCst)
            && !self.worker_prompt_queued.load(Ordering::SeqCst)
            && self.agent.expire_idle_local_models()
        {
            if !self.agent.any_local_model_resident() {
                self.release_foreground_compute()?;
            }
            self.ui.notice(
                "Unloaded idle local model to free memory; it will reload on your next message.",
            );
            self.ui.projection_dirty = true;
        }
        // Idle work (background workers, compaction) can change state without any actor
        // command. Republish the projection only when runtime or history changed.
        let messages = self.agent.session().message_count();
        // Streaming workers mark the projection dirty on almost every idle tick, and a rebuild
        // copies the whole execution tree under the cache lock. Runtime-only changes republish at
        // most every PROJECTION_INTERVAL; a history change still republishes at once.
        let runtime_due =
            self.ui.projection_dirty && self.projected_at.elapsed() >= PROJECTION_INTERVAL;
        if runtime_due || messages != self.projected_messages {
            self.ui.projection_dirty = false;
            self.projected_at = std::time::Instant::now();
            self.projected_messages = messages;
            self.refresh_sides();
            query_snapshot(
                &self.agent,
                &mut self
                    .worker_query_cache
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()),
            );
        }
        Ok(())
    }

    fn handle_request(&mut self, request: &Value) -> Result<Value> {
        let params = &request["params"];
        let method = request["method"].as_str().unwrap_or("");
        let print = print::Request::parse(&request["method"], params, self.acp, self.print)?;
        let require_slash_command = match params.get("require_slash_command") {
            None => false,
            Some(Value::Bool(required)) if matches!(method, "send" | "send_once") && !self.acp => {
                *required
            }
            Some(_) => {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "require_slash_command must be a boolean on send or send_once",
                ));
            }
        };
        if require_slash_command && (print.is_some() || params["literal"] == true) {
            return Err(coded(
                ErrorCode::InvalidParams,
                "command admission cannot be combined with a literal or unattended send",
            ));
        }
        if let Some(no_tools) = params.get("no_tools") {
            if !no_tools.is_boolean()
                || method != "send"
                || self.acp
                || print.is_some()
                || params.get("companion_notice").is_some()
            {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "no_tools must be a boolean on an interactive native send",
                ));
            }
            if no_tools == true && crate::collab::room::is_guest() {
                return Err(coded(
                    ErrorCode::Refused,
                    "no_tools requires the local session owner",
                ));
            }
        }
        let submission = if method == "send_once" {
            if self.acp {
                return Err(super::unknown_method());
            }
            if crate::collab::room::is_guest() {
                return Err(coded(
                    ErrorCode::Refused,
                    "send_once requires the local session owner",
                ));
            }
            let session = self.agent.session();
            let owner = params["session_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| coded(ErrorCode::InvalidParams, "send_once requires session_id"))?;
            if owner != session.id() {
                return Err(coded(
                    ErrorCode::Conflict,
                    "send_once session_id is not the active session",
                ));
            }
            session
                .check_run_history()
                .map_err(|error| coded(ErrorCode::Refused, error))?;
            let id = params["submission_id"].as_str().ok_or_else(|| {
                coded(ErrorCode::InvalidParams, "send_once requires submission_id")
            })?;
            let submission = crate::storage::session::RunSubmission::new(id, params)
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
            if let Some(run) = session
                .lookup_submission(&submission)
                .map_err(|error| coded(ErrorCode::Conflict, error))?
            {
                let events = session.run_outbox(&run.run_id, 0)?;
                return Ok(json!({"session_id":owner,"run_id":run.run_id,
                    "duplicate":true,"terminal":run.terminal,"events":events}));
            }
            self.agent.session_mut().persist_deferred(self.layout)?;
            if !self.agent.session().owns_journal() {
                return Err(coded(
                    ErrorCode::Refused,
                    "send_once requires a persisted session",
                ));
            }
            Some(submission)
        } else {
            if method == "send" && params.get("submission_id").is_some() {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "use send_once with submission_id",
                ));
            }
            None
        };
        if !self.acp
            && method == "goal"
            && crate::collab::room::is_guest()
            && matches!(params["action"].as_str(), Some("set" | "guided" | "resume"))
        {
            return Err(coded(
                ErrorCode::Refused,
                "leave the collaboration guest session before starting a local goal",
            ));
        }
        let combined_selection = method == "set_model_selection";
        if !self.acp && matches!(method, "set_model" | "set_thinking" | "set_model_selection") {
            let expected = params.get("session_id");
            if (combined_selection || expected.is_some())
                && expected.and_then(Value::as_str) != Some(self.agent.session().id())
            {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "The active session changed; reopen its model picker",
                ));
            }
        }
        if self.acp
            && !matches!(
                method,
                "new_session"
                    | "resume"
                    | "fork_session"
                    | "list_sessions"
                    | "close_session"
                    | "_cancel"
            )
        {
            let wanted = params["session_id"]
                .as_str()
                .ok_or_else(|| coded(ErrorCode::InvalidParams, "session_id required"))?;
            if !(self.current || self.parked.contains_key(wanted)) {
                return Err(coded(ErrorCode::NotFound, "session is not open"));
            }
            if !self.current || self.agent.session().id() != wanted {
                self.activate_parked(wanted)?;
            }
            self.publish_activation();
        }
        if !self.acp && matches!(method, "send" | "retry" | "live_listen") {
            if params["companion_notice"] == true && crate::collab::room::is_guest() {
                return Err(coded(
                    ErrorCode::Refused,
                    "Companion notices require the local session owner",
                ));
            }
            if print.is_some() && crate::collab::room::is_guest() {
                return Err(coded(
                    ErrorCode::Refused,
                    "leave the collaboration guest session before sending an unattended turn",
                ));
            }
            if require_slash_command && crate::collab::room::is_guest() {
                return Err(coded(
                    ErrorCode::Refused,
                    "slash command admission requires the local session owner",
                ));
            }
            if !require_slash_command
                && params["no_tools"] != true
                && let Some(result) = collaboration::prompt(method, params)
            {
                return result;
            }
        }
        if matches!(method, "send" | "send_once" | "retry" | "live_listen") {
            self.agent
                .session()
                .check_run_admission()
                .map_err(|error| coded(ErrorCode::Refused, error))?;
        }
        let memory_compute = request["method"] == "memory"
            && self.config.memory_uses_local_compute()
            && !matches!(
                params["command"]
                    .as_str()
                    .unwrap_or("status")
                    .split_whitespace()
                    .next(),
                None | Some("status" | "queue")
            );
        // The actor retains exclusive ownership of the session across the cancellable lease
        // wait. No other request can change the state between preparation and commit.
        let goal_edit = if method == "goal" {
            workflows::prepare_goal(&self.agent, params)?
        } else {
            None
        };
        let goal_compute = goal_edit.as_ref().is_some_and(|edit| edit.requires_turn());
        let contract = if method == "contract" && !self.acp {
            check_keys(params, &["task"], "contract")?;
            Some(workflows::nonempty_param(params, "task")?)
        } else {
            None
        };
        if goal_compute || contract.is_some() {
            if crate::collab::room::is_guest() {
                return Err(coded(
                    ErrorCode::Refused,
                    "workflow requires a local interactive controller",
                ));
            }
            self.agent
                .session()
                .check_run_admission()
                .map_err(|error| coded(ErrorCode::Refused, error))?;
        }
        let prepare_local_model = matches!(method, "set_model" | "set_model_selection")
            && match params.get("prepare_local_model") {
                None => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => {
                    return Err(coded(
                        ErrorCode::InvalidParams,
                        "prepare_local_model must be a boolean",
                    ));
                }
            };
        if prepare_local_model && params["provider"] != "mlx" {
            return Err(coded(
                ErrorCode::InvalidParams,
                "prepare_local_model requires a managed local model",
            ));
        }
        if self.compute.is_none()
            && self.config.compute_locks
            && (memory_compute
                || (self.agent.effective_config().requires_compute_lock()
                    && (goal_compute
                        || contract.is_some()
                        || method == "compact"
                        || matches!(
                            request["method"].as_str(),
                            Some(
                                "send"
                                    | "send_once"
                                    | "private_ask"
                                    | "retry"
                                    | "live_listen"
                                    | "task_start"
                                    | "branch_session"
                            )
                        ))))
        {
            self.acquire_foreground_compute(&self.agent.effective_config().model.clone())?;
        }
        if matches!(
            method,
            "send" | "send_once" | "retry" | "live_listen" | WORK_WAKE | MONITOR_WAKE | PEER_WAKE
        ) || goal_compute
            || contract.is_some()
        {
            self.ui
                .steering
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .begin(
                    self.agent.session().id(),
                    request.get("id").cloned().unwrap_or(Value::Null),
                );
        }
        let mut result = match method {
            "get_modes" => Ok(workflows::modes(&self.agent)),
            "lsp" => (|| {
                crate::cli::lsp::validate(params)
                    .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                let tool = self
                    .agent
                    .lsp_control()
                    .context("LSP is not enabled for this session")?;
                let text =
                    crate::cli::lsp::query_with(tool, self.agent.workspace(), self.config, params)?;
                Ok(json!({"text": text}))
            })(),
            "recovery_snapshot" => {
                if self
                    .agent
                    .live_task_control()
                    .list()
                    .iter()
                    .any(|(_, running)| *running)
                {
                    return Err(coded(
                        ErrorCode::Busy,
                        "wait for workers before recovering a consistent conversation",
                    ));
                }
                let output = self.worker_out.mapping()?;
                let mut snapshot = output
                    .envelope
                    .live
                    .snapshot(Some(self.agent.session().id()), output.envelope.seq);
                snapshot["messages"] = Value::Array(self.agent.session().client_messages());
                snapshot["busy"] = json!(false);
                snapshot["todo"] = json!(self.agent.todo().snapshot());
                if let Some(run) = self.agent.session().latest_run() {
                    snapshot["latest_run"] = json!(run);
                }
                self.recovery_reply = Some(self.worker_out.reserve_reply(&output)?);
                drop(output);
                live_snapshot::bounded(snapshot, live_snapshot::MAX_RECOVERY_SNAPSHOT_BYTES)
            }
            "run_status" | "submission_status" if !self.acp => {
                let owner = params["session_id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| {
                        coded(ErrorCode::InvalidParams, "run lookup requires session_id")
                    })?;
                let session = self.agent.session();
                if session.id() != owner {
                    return Err(coded(
                        ErrorCode::NotFound,
                        "run is not in the active session",
                    ));
                }
                session
                    .check_run_history()
                    .map_err(|error| coded(ErrorCode::Refused, error))?;
                let by_submission = method == "submission_status";
                let field = if by_submission {
                    "submission_id"
                } else {
                    "run_id"
                };
                let id = params[field].as_str().ok_or_else(|| {
                    coded(
                        ErrorCode::InvalidParams,
                        format!("run lookup requires {field}"),
                    )
                })?;
                let run = if by_submission {
                    session.submission_status(id)
                } else {
                    session.lookup_run(id)
                }
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?
                .ok_or_else(|| coded(ErrorCode::NotFound, "run is not in the active session"))?;
                let mut result =
                    json!({"session_id":owner,"run_id":run.run_id,"terminal":run.terminal});
                if let Some(after) = params.get("after_event") {
                    let after = after.as_u64().filter(|after| *after <= 2).ok_or_else(|| {
                        coded(
                            ErrorCode::InvalidParams,
                            "after_event must be an integer in 0..=2",
                        )
                    })?;
                    result["events"] = json!(session.run_outbox(&run.run_id, after)?);
                }
                Ok(result)
            }
            "set_mode" => workflows::set_mode(&mut self.agent, super::decode_params(params)?),
            "goal" => {
                let prompt = match goal_edit {
                    Some(edit) => self.agent.commit_goal_edit(edit)?,
                    None => None,
                };
                if let Some(text) = prompt {
                    let mut turn = self.turn_prompt(&Value::Null, text, None, None, None, None)?;
                    turn["goal"] = json!(self.agent.modes().goal);
                    Ok(turn)
                } else {
                    Ok(json!({"goal":self.agent.modes().goal}))
                }
            }
            "contract" if !self.acp => {
                let task = contract.expect("validated contract task");
                self.turn_prompt(
                    &Value::Null,
                    crate::app::contract_kickoff(task),
                    None,
                    None,
                    None,
                    None,
                )
            }
            "seance" if !self.acp => {
                check_keys(params, &["source", "question"], "seance")?;
                let source = workflows::nonempty_param(params, "source")?;
                let question = workflows::nonempty_param(params, "question")?;
                if !self.ui.interactive_input() || crate::collab::room::is_guest() {
                    return Err(coded(
                        ErrorCode::Refused,
                        "seance requires an interactive session controller",
                    ));
                }
                // The consultant may select the recorded session's model, not the main model.
                if self.compute.is_none() && self.config.compute_locks {
                    self.acquire_foreground_compute(&self.agent.effective_config().model.clone())?;
                }
                let report = self.agent.run_seance(source, question, &mut self.ui);
                if self.flag.load(Ordering::SeqCst) {
                    return Err(coded(ErrorCode::Refused, "Seance cancelled"));
                }
                Ok(json!({"answer":report.map_err(|error| coded(ErrorCode::Refused, error))?}))
            }
            "private_ask" => {
                if params["confirm"] != true {
                    return Err(coded(
                        ErrorCode::Refused,
                        "confirm sending this text to the selected provider; it may retain the request",
                    ));
                }
                let text = params["text"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        coded(ErrorCode::InvalidParams, "private_ask needs nonblank text")
                    })?;
                let request = crate::agent::modes::btw::SideRequest::private(
                    self.agent.effective_config(),
                    &[],
                    text,
                )?;
                Ok(json!({"answer":request.run(self.flag.clone(), &mut |_| {})?}))
            }
            "side_promote" => self.sides.promote(&self.agent, self.layout, params),
            "archive" => maintenance::archive(self.layout, params),
            "pack_session" => maintenance::pack(&self.agent, params),
            "repack_session" => maintenance::repack(&mut self.agent, params),
            "branch_session" => {
                maintenance::branch(self.config, &self.flag, &mut self.agent, params)
            }
            "label_session" => maintenance::label(&mut self.agent, params),
            "set_session_review_threshold" if !self.acp => {
                if crate::collab::room::is_guest() {
                    return Err(coded(
                        ErrorCode::Refused,
                        "Only the session owner can change nudges",
                    ));
                }
                if params["session_id"].as_str() != Some(self.agent.session().id()) {
                    return Err(coded(
                        ErrorCode::InvalidParams,
                        "Name the active session to change its nudges",
                    ));
                }
                let signal = params["signal"].as_str();
                let value = params["value"].as_u64();
                let (Some(signal), Some(value)) = (signal, value) else {
                    return Err(coded(
                        ErrorCode::InvalidParams,
                        "Expected a signal and an integer threshold",
                    ));
                };
                self.agent
                    .set_session_review_threshold(signal, value, &mut self.ui)
            }
            "session_tree" => super::tree::tree(&self.agent, params),
            "tree_navigate" => super::tree::navigate(&mut self.agent, params),
            "list_schedules" => maintenance::schedule_list(self.layout, params),
            "add_schedule" => maintenance::schedule_add(self.layout, params),
            "remove_schedule" => maintenance::schedule_remove(self.layout, params),
            "schedule_status" => maintenance::schedule_status(self.layout, params),
            "research_status" => research::inspect(&self.agent),
            "learning_status" if params["view"] == "panel" => Err(coded(
                ErrorCode::Refused,
                "the learning dashboard is an attached controller view",
            )),
            "learning_status" if !self.acp => {
                research::learning_status(self.layout, &self.agent, params)
            }
            "learning_stop" if !self.acp => research::learning_stop(self.layout, params),
            "research_action" => self.research_action(params),
            "runtime_update" => integrations::runtime_update(
                self.layout,
                self.agent.effective_config(),
                params,
                &self.flag,
                &mut |event| {
                    self.worker_out.emit(event);
                },
            ),
            "training_status" => training::status(self.layout, self.config, params),
            "training_action" => {
                training::action(self.layout, self.config, self.agent.session(), params)
            }
            "collaboration_join" => self.collaboration_join(params),
            "collaboration_start" => {
                if self
                    .agent
                    .live_task_control()
                    .list()
                    .iter()
                    .any(|(_, running)| *running)
                {
                    return Err(coded(
                        ErrorCode::Busy,
                        "wait for local child workers before sharing this session",
                    ));
                }
                collaboration::hosting::start(
                    self.agent.effective_config(),
                    self.layout,
                    self.agent.session(),
                    params,
                    &self.flag,
                )
            }
            "send" | "send_once" | "live_listen" => self.send(
                request,
                params,
                submission.as_ref(),
                print,
                require_slash_command,
            ),
            "retry" => self.retry(params),
            // Wire requests cannot carry the marker, so only `idle_request` reaches this.
            WORK_WAKE if request["_collaboration"] == true => self.resume_unprompted(Resume::Work),
            MONITOR_WAKE if request["_collaboration"] == true => {
                self.resume_unprompted(Resume::Monitor)
            }
            PEER_WAKE if request["_collaboration"] == true => self.resume_unprompted(Resume::Peer),
            "state" => Ok(state_projection(&self.agent)),
            "plan" => {
                self.agent.set_plan_mode(
                    params["enabled"]
                        .as_bool()
                        .context("plan requires params.enabled")?,
                );
                Ok(json!({"enabled":self.agent.plan_mode()}))
            }
            "review_plan" => {
                if !params.is_null() {
                    check_keys(params, &[], "review_plan")?;
                }
                if !self.ui.interactive_input() || crate::collab::room::is_guest() {
                    return Err(coded(
                        ErrorCode::Refused,
                        "review_plan requires an interactive session controller",
                    ));
                }
                if self.compute.is_none()
                    && self.config.compute_locks
                    && self.agent.effective_config().requires_compute_lock()
                {
                    self.acquire_foreground_compute(&self.agent.effective_config().model.clone())?;
                }
                self.agent
                    .review_plan(&mut self.ui)
                    .map_err(|err| coded(ErrorCode::Refused, err))?;
                Ok(json!({"approved":!self.agent.plan_mode(),"plan_mode":self.agent.plan_mode()}))
            }
            "review" => {
                if self.acp {
                    return Err(super::unknown_method());
                }
                check_keys(params, &["target"], "review")?;
                let target = match params.get("target") {
                    None => "",
                    Some(Value::String(target)) => target.trim(),
                    Some(_) => {
                        return Err(coded(
                            ErrorCode::InvalidParams,
                            "review target must be a string",
                        ));
                    }
                };
                if !self.ui.interactive_input() || crate::collab::room::is_guest() {
                    return Err(coded(
                        ErrorCode::Refused,
                        "review requires an interactive session controller",
                    ));
                }
                if self.compute.is_none()
                    && self.config.compute_locks
                    && self.agent.effective_config().requires_compute_lock()
                {
                    self.acquire_foreground_compute(&self.agent.effective_config().model.clone())?;
                }
                let layout = self.agent.layout().context("agent has no project layout")?;
                layout.ensure_project_outside_storage()?;
                let guidance = crate::cli::review::guidance(
                    layout,
                    &crate::cli::review::Request {
                        target: target.to_owned(),
                        instructions: String::new(),
                    },
                );
                let text = self
                    .agent
                    .review_project(target, &guidance, false, &mut self.ui);
                if self.flag.load(Ordering::SeqCst) {
                    return Err(coded(ErrorCode::Refused, "Review cancelled"));
                }
                self.ui.publish_live_feed(|layout, session| {
                    let body = match &text {
                        Ok(report) => report.clone(),
                        Err(error) => format!("{error:#}"),
                    };
                    crate::cli::watch::text_event(layout, session, "AI review", body)
                });
                Ok(json!({"text":text.map_err(|error| coded(ErrorCode::Refused, error))?}))
            }
            "security_scan" if !self.acp => {
                let args = super::features::security::scan_args(params)?;
                if !self.ui.interactive_input() || crate::collab::room::is_guest() {
                    return Err(coded(
                        ErrorCode::Refused,
                        "security_scan requires an interactive session controller",
                    ));
                }
                let config = self.agent.effective_config().clone();
                if self.compute.is_none()
                    && self.config.compute_locks
                    && config.requires_compute_lock()
                {
                    self.acquire_foreground_compute(&config.model)?;
                }
                super::features::security::scan(&config, &mut self.agent, &args)
            }
            "cleanse" if !self.acp => {
                check_keys(
                    params,
                    &[
                        "session_id",
                        "request",
                        "all",
                        "include_tests",
                        "max_agents",
                    ],
                    "cleanse",
                )?;
                if !self.ui.interactive_input() || crate::collab::room::is_guest() {
                    return Err(coded(
                        ErrorCode::Refused,
                        "cleanse requires an interactive session controller",
                    ));
                }
                let mut args = crate::app::cleanse_args("").expect("default cleanse arguments");
                args.request = match params.get("request") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(text)) if !text.trim().is_empty() && text.len() <= 4096 => {
                        Some(text.trim().to_owned())
                    }
                    Some(_) => {
                        return Err(coded(
                            ErrorCode::InvalidParams,
                            "request must contain 1..=4096 bytes",
                        ));
                    }
                };
                for (key, slot) in [
                    ("all", &mut args.all),
                    ("include_tests", &mut args.include_tests),
                ] {
                    match params.get(key) {
                        None => {}
                        Some(Value::Bool(value)) => *slot = *value,
                        Some(_) => {
                            return Err(coded(
                                ErrorCode::InvalidParams,
                                format!("{key} must be a boolean"),
                            ));
                        }
                    }
                }
                if let Some(value) = params.get("max_agents") {
                    args.max_agents = value
                        .as_u64()
                        .filter(|count| (1..=256).contains(count))
                        .ok_or_else(|| {
                            coded(ErrorCode::InvalidParams, "max_agents must be 1..=256")
                        })? as usize;
                }
                if self.compute.is_none()
                    && self.config.compute_locks
                    && self.agent.effective_config().requires_compute_lock()
                {
                    self.acquire_foreground_compute(&self.agent.effective_config().model.clone())?;
                }
                let interrupt = self.flag.clone();
                let text =
                    crate::app::cleanse_run(&mut self.agent, &mut self.ui, &interrupt, &args);
                if self.flag.load(Ordering::SeqCst) {
                    return Err(coded(ErrorCode::Refused, "Cleanse cancelled"));
                }
                Ok(
                    json!({"text":text.map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?}),
                )
            }
            "set_model" | "set_model_selection" => {
                if combined_selection && self.acp {
                    return Err(super::unknown_method());
                }
                let (effort, reset) = if combined_selection {
                    match params["level"].as_str() {
                        Some("default") => (None, true),
                        Some(level) => (Some(parse_reasoning_level(level)?), false),
                        None => {
                            return Err(coded(
                                ErrorCode::InvalidParams,
                                "set_model_selection requires params.level",
                            ));
                        }
                    }
                } else {
                    (None, false)
                };
                let provider = params["provider"].as_str().ok_or_else(|| {
                    coded(
                        ErrorCode::InvalidParams,
                        "set_model requires params.provider",
                    )
                })?;
                let model_id = params["model_id"].as_str().ok_or_else(|| {
                    coded(
                        ErrorCode::InvalidParams,
                        "set_model requires params.model_id",
                    )
                })?;
                let current = self.agent.effective_config().selection();
                let inventory = models::inventory_opt_in(params)?;
                let saved = if inventory {
                    Some(crate::config::settings_store::load_config(
                        self.layout,
                        self.overlay,
                    )?)
                } else {
                    None
                };
                let selection = if inventory {
                    models::require_ready(
                        self.layout,
                        saved.as_ref().unwrap_or(self.config),
                        &current,
                        self.scan.as_ref(),
                        crate::llm::catalog::readiness::Role::Chat,
                        provider,
                        model_id,
                    )?
                } else {
                    models::select_chat(
                        self.config,
                        &current,
                        &self.layout.user_dir,
                        provider,
                        model_id,
                        self.scan.snapshot().as_deref(),
                    )?
                };
                // Engine pins are load-time preferences, including in already-open sessions.
                let pins = if provider == "mlx" && selection.base_url.is_none() {
                    Some(match saved {
                        Some(config) => config.local_model_engines,
                        None => {
                            crate::config::settings_store::load_config(self.layout, self.overlay)?
                                .local_model_engines
                        }
                    })
                } else {
                    None
                };
                let acquire =
                    prepare_local_model && self.compute.is_none() && self.config.compute_locks;
                if acquire {
                    self.acquire_foreground_compute(model_id)?;
                }
                if let Err(error) = self.agent.switch_model_with_preparation(
                    &selection,
                    effort,
                    reset,
                    prepare_local_model,
                    pins,
                ) {
                    if acquire {
                        self.release_foreground_compute()?;
                    }
                    return Err(error);
                }
                let mut result = if combined_selection {
                    models::current(self.agent.effective_config())
                } else {
                    json!({"model":self.agent.effective_config().model})
                };
                if prepare_local_model {
                    result["local_ready"] = json!(true);
                }
                Ok(result)
            }
            "set_thinking" => {
                let level = params["level"]
                    .as_str()
                    .context("set_thinking requires params.level")?;
                if level == "default" {
                    // Drop the session's level: the model runs at its configured or catalog default.
                    self.agent.reset_thinking()?;
                    Ok(json!({"level":Value::Null}))
                } else {
                    let effort = parse_reasoning_level(level)?;
                    let selection = self.agent.effective_config().selection();
                    self.agent.switch_model(&selection, Some(effort))?;
                    Ok(json!({"level":effort.as_str()}))
                }
            }
            "get_session_stats" => {
                let state = state_projection(&self.agent);
                Ok(json!({
                    "session_id":state["session_id"],
                    "messages":self.agent.session().messages().len(),
                    "cost":state["cost"],
                    "observed_cost":state["observed_cost"],
                    "usage":state["usage"],
                    "metrics":state["metrics"]
                }))
            }
            "get_available_commands" => Ok(super::available_commands(self.layout)),
            "platform_capabilities" => {
                serde_json::to_value(dial_core::platform::capabilities::probe()).map_err(Into::into)
            }
            "session_panel" if !self.acp => {
                check_keys(
                    params,
                    &["session_id", "view", "pending", "tool"],
                    "session_panel",
                )?;
                let session = params["session_id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| {
                        coded(
                            ErrorCode::InvalidParams,
                            "expected an exact active session_id",
                        )
                    })?;
                if session != self.agent.session().id() {
                    return Err(coded(
                        ErrorCode::Conflict,
                        "session_id is not the active session",
                    ));
                }
                let pending = super::session_panel::pending(params)?;
                let tool = super::session_panel::tool(params)?;
                let view = params["view"].as_str().unwrap_or_default();
                let (text, state) =
                    super::session_panel::render(&self.agent, view, &pending, tool, || {
                        state_projection(&self.agent)
                    })?;
                let mut result = json!({"session_id": session, "view": view, "text": text});
                // `/status` also refreshes the client's status line from the same projection.
                if let Some(state) = state {
                    result["state"] = state;
                }
                Ok(result)
            }
            "list_permission_rules" => permissions::list(&self.agent, params),
            "add_permission_rule" => permissions::add(&mut self.agent, params),
            "remove_permission_rule" => permissions::remove(&mut self.agent, params),
            "set_approval" => super::change_approval(&self.agent.live_approval(), params),
            "rule_author" if !self.acp => {
                // Private stdio has one client for the process lifetime; bind drafts to it.
                let mut request = request.clone();
                request["_rule_epoch"] = json!("stdio");
                request["_rule_generation"] = json!(0);
                self.rule_review.run(&mut self.agent, &request)
            }
            "add_dir" | "remove_dir" => {
                let path = params["path"]
                    .as_str()
                    .filter(|p| !p.trim().is_empty())
                    .ok_or_else(|| {
                        coded(
                            ErrorCode::InvalidParams,
                            format!("{method} requires params.path"),
                        )
                    })?;
                let (changed, dir) = if method == "add_dir" {
                    crate::app::add_workspace_dir(&mut self.agent, path.trim())
                } else {
                    crate::app::remove_workspace_dir(&mut self.agent, path.trim())
                }
                .map_err(|error| coded(ErrorCode::InvalidParams, format!("{error:#}")))?;
                Ok(
                    json!({"changed":changed,"path":dir,"dirs":self.agent.workspace().additional_roots()}),
                )
            }
            "restart_model" => {
                self.agent
                    .restart_managed_model()
                    .map_err(|error| coded(ErrorCode::InvalidParams, format!("{error:#}")))?;
                self.release_foreground_compute()?;
                Ok(json!({"restarted":true}))
            }
            "reset_provider_stream" => {
                if !params.is_null() && !params.as_object().is_some_and(|p| p.is_empty()) {
                    return Err(coded(
                        ErrorCode::InvalidParams,
                        "reset_provider_stream takes no parameters",
                    ));
                }
                Ok(json!({"reset":self.agent.reset_provider_stream()}))
            }
            "run_shell" | "loop_condition" => self.run_shell(params, method == "loop_condition"),
            "generate_image" => self.generate_image(params),
            "warm_local_model" => {
                let had_compute = self.compute.is_some();
                let result = if !self.agent.local_preload_available() {
                    self.agent.warm_connection();
                    Ok(false)
                } else if self.try_idle_compute()? {
                    self.agent.warm_local_model()
                } else {
                    return Err(coded(ErrorCode::Busy, "local compute is busy"));
                };
                if !had_compute && !self.agent.any_local_model_resident() {
                    self.release_foreground_compute()?;
                }
                let warmed = result
                    .map_err(|error| coded(ErrorCode::InvalidParams, format!("{error:#}")))?;
                self.ui.projection_dirty = true;
                Ok(json!({"warmed": warmed, "resident": self.agent.local_model_resident()}))
            }
            "export" => self.export(params),
            "session_diagnostic" if !self.acp => super::sessions::diagnostic(self.layout, params),
            "claim_peer_paths" | "clear_peer_claims" if !self.acp => {
                if !self.current {
                    return Err(coded(
                        ErrorCode::Conflict,
                        "no active session owns peer claims",
                    ));
                }
                super::peers::update_claims(&mut self.agent, method, params)
            }
            "set_host_tools" => self.set_host_tools(params),
            "set_host_uri_schemes" => self.set_host_uri_schemes(params),
            "new_session" => self.new_session(params),
            "save_session" if !self.acp => {
                if crate::collab::room::is_guest() {
                    return Err(coded(ErrorCode::Refused, "Guests cannot save sessions"));
                }
                if params["session_id"].as_str() != Some(self.agent.session().id()) {
                    return Err(coded(ErrorCode::Conflict, "The active session changed"));
                }
                self.agent.session_mut().persist_deferred(self.layout)?;
                Ok(json!({"session_id":self.agent.session().id()}))
            }
            "checkpoint_diff" | "restore_checkpoint_files"
                if params.get("session_id").is_some()
                    && (params["session_id"].as_str() != Some(self.agent.session().id())
                        || !self.agent.session().recorded_turns(50).iter().any(
                            |(_, _, summary)| {
                                params["turn"].is_u64()
                                    && summary["checkpoint_turn"] == params["turn"]
                            },
                        )) =>
            {
                Err(coded(
                    ErrorCode::Conflict,
                    "Turn is no longer in this session’s review; reopen turn results",
                ))
            }
            "git_panel" if !self.acp => {
                super::git_panel::handle(&self.agent, &mut self.ui, &self.flag, params)
            }
            "list_checkpoints" => Ok(checkpoints::list(self.agent.checkpoints())),
            "checkpoint_files" => checkpoints::files(self.agent.checkpoints(), params),
            "checkpoint_diff" => checkpoints::diff(self.agent.checkpoints(), params),
            "session_knowledge" if !self.acp => super::knowledge::session(&self.agent, params),
            "evidence" => diagnostics::evidence(&self.agent, params),
            "evidence_correct" => diagnostics::evidence_correct(&mut self.agent, params),
            "evidence_compare" => diagnostics::evidence_compare(&self.agent, params),
            "policy" => Ok(diagnostics::policy(&self.agent)),
            "reliability" => Ok(diagnostics::reliability(&self.agent)),
            "work_plan" => {
                let tasks = json!(self.agent.todo().snapshot());
                Ok(json!({"tasks": tasks, "progress": self.agent.progress_view()}))
            }
            "restore_checkpoint_files" => checkpoints::restore(self.agent.checkpoints(), params),
            "restore_checkpoint_hunk" => {
                checkpoints::restore_hunk(self.agent.checkpoints(), params)
            }
            "undo_preview" => {
                let turns = checkpoints::undo_turns(params)?;
                let preview = crate::rewind::preview_undo(&self.agent, turns);
                Ok(checkpoints::undo_preview(turns, preview))
            }
            "undo" => {
                let turns = checkpoints::undo_turns(params)?;
                let result =
                    crate::rewind::undo(self.config, &self.flag, &mut self.agent, turns, || {});
                checkpoints::undo_result(turns, result)
            }
            "compact" | "compact_reviewed" => self.compact(params, method == "compact_reviewed"),
            "memory" => {
                let command = params["command"].as_str().ok_or_else(|| {
                    coded(ErrorCode::InvalidParams, "memory requires params.command")
                })?;
                if command.len() > MAX_MEMORY_COMMAND_BYTES {
                    return Err(coded(
                        ErrorCode::InvalidParams,
                        format!("memory command exceeds {MAX_MEMORY_COMMAND_BYTES} bytes"),
                    ));
                }
                self.agent.selected_memory_command(command, &mut self.ui)
            }
            "seed_context" => self.seed_context(params),
            "resume" => self.resume(params),
            "fork_session" => self.fork_session(params),
            "fork_before" if !self.acp => self.fork_before(params),
            "fork_worktree" if !self.acp => self.fork_worktree(params),
            "remove_worktree" if !self.acp => {
                let attached: Vec<_> = self
                    .agent
                    .workspace()
                    .roots()
                    .map(std::path::Path::to_path_buf)
                    .collect();
                super::integrations::remove_worktree(self.layout, &attached, params)
            }
            "close_session" if self.acp => self.close_session(params),
            "list_sessions" if self.acp => self.list_sessions(params),
            "messages" => Ok(json!({"messages":self.agent.session().client_messages()})),
            "rename" => {
                self.agent.session_mut().persist_deferred(self.layout)?;
                self.agent.session_mut().rename(
                    params["title"]
                        .as_str()
                        .context("rename requires params.title")?,
                )?;
                Ok(json!({"title":self.agent.session().title()}))
            }
            "task_start" => self.agent.start_subagents(params, &mut self.ui),
            "_cancel" if self.acp => Ok(json!({})),
            "task_status" => self.task_status(super::task_status_id(params)?),
            "task_activity" if !self.acp => {
                super::task_activity_params(params)?;
                let workers = self.task_status(None)?;
                Ok(super::task_activity_reply(
                    workers,
                    &self.agent.live_task_control(),
                ))
            }
            "task_board" if !self.acp => {
                super::task_board_params(params)?;
                Ok(self.agent.live_task_control().board())
            }
            "task_transcript" => {
                let page = super::transcript_page_params(params)?;
                self.agent.subagent_transcript_page(
                    &page.id,
                    page.node.as_deref(),
                    page.offset,
                    &mut self.ui,
                )
            }
            _ => Err(super::unknown_method()),
        }?;
        // ACP renders model and thought-level config options from these results without querying
        // the actor. Prompts only refresh the current choice; the model list is kept from earlier.
        if self.acp
            && result.is_object()
            && matches!(
                method,
                "new_session"
                    | "resume"
                    | "fork_session"
                    | "plan"
                    | "set_model"
                    | "set_thinking"
                    | "send"
            )
        {
            result["_acp_models"] = models::acp_options(
                self.agent.effective_config(),
                &self.layout.user_dir,
                method != "send",
            );
        }
        Ok(result)
    }

    fn task_status(&mut self, id: Option<&str>) -> Result<Value> {
        self.agent.subagent_status(id, &mut self.ui)
    }

    /// Maintenance temporarily owns exclusive compute; no foreground lease may survive into it.
    fn research_action(&mut self, params: &Value) -> Result<Value> {
        let config = self.agent.effective_config().clone();
        let change = research::request(&config, params)?;
        if self
            .agent
            .live_task_control()
            .list()
            .iter()
            .any(|(_, running)| *running)
        {
            return Err(coded(
                ErrorCode::Busy,
                "wait for child workers before running research admission",
            ));
        }
        self.agent.cancel_background_compaction();
        self.agent.release_idle_models();
        let had_compute = self.release_foreground_compute()?;
        let mut result = research::action(&config, change, self.flag.clone(), &mut |text| {
            self.worker_out
                .emit(json!({"event":"research_progress","phase":"evaluation","text":text}));
        });
        // Cancelled/disconnected requests leave the foreground lease absent. The normal next
        // turn reacquires it; reacquiring with a cancelled flag here could trap transport cleanup.
        if had_compute && !self.flag.load(Ordering::SeqCst) && !self.worker_out.unavailable() {
            let restored = crate::learn::auto::compute_lock_cancellable(self.layout, || {
                self.flag.load(Ordering::SeqCst) || self.worker_out.unavailable()
            })
            .and_then(|lock| {
                if lock.is_some() {
                    crate::learn::compute::register(
                        &self.layout.user_dir,
                        "session",
                        &self.layout.project_root,
                        &config.state_dir,
                        &config.model,
                    )?;
                }
                Ok(lock)
            });
            match restored {
                Ok(lock) => self.compute = lock,
                Err(error) => match &mut result {
                    Ok(value) => value["foreground_compute_error"] = json!(format!("{error:#}")),
                    Err(work) => {
                        return Err(anyhow::anyhow!(
                            "{work:#}; foreground compute restore also failed: {error:#}"
                        ));
                    }
                },
            }
        }
        if let Ok(value) = &mut result {
            value["foreground_compute_restored"] = json!(self.compute.is_some());
            value["activation"] = json!(match params["action"].as_str() {
                Some("evaluate") if value["admission"]["passed"] != true => "unchanged",
                Some("evaluate") if config.improve.enabled => "next_turn",
                Some("evaluate") => "stored_only",
                _ => "next_model_load_if_enabled",
            });
        }
        result
    }

    fn acquire_foreground_compute(&mut self, model: &str) -> Result<()> {
        let lock = crate::learn::auto::compute_lock_cancellable(self.layout, || {
            self.flag.load(Ordering::SeqCst) || self.worker_out.unavailable()
        })?
        .context("compute wait cancelled")?;
        crate::learn::compute::register(
            &self.layout.user_dir,
            "session",
            &self.layout.project_root,
            &self.config.state_dir,
            model,
        )?;
        self.compute = Some(lock);
        Ok(())
    }

    fn release_foreground_compute(&mut self) -> Result<bool> {
        let Some(lock) = self.compute.take() else {
            return Ok(false);
        };
        crate::learn::compute::clear_owner(&self.layout.user_dir);
        std::fs::File::unlock(&lock)?;
        Ok(true)
    }

    fn collaboration_join(&mut self, params: &Value) -> Result<Value> {
        if self
            .agent
            .live_task_control()
            .list()
            .iter()
            .any(|(_, running)| *running)
        {
            return Err(coded(
                ErrorCode::Busy,
                "wait for local child workers before joining a remote host",
            ));
        }
        let result = collaboration::join(self.agent.effective_config(), params, &self.flag)?;
        self.agent.cancel_background_compaction();
        self.agent.release_idle_models();
        if let Err(error) = self.release_foreground_compute() {
            let _ = collaboration::leave();
            return Err(error);
        }
        Ok(result)
    }

    /// Guest admission runs before retry. Preserve partial work, or replay the originally
    /// expanded text when the failed turn only recorded its prompt.
    fn retry(&mut self, params: &Value) -> Result<Value> {
        let client_context = super::client_context::parse(params)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        let identity_context = super::identity_context::parse(params)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        let prompt = crate::app::failed_prompt(self.agent.session())
            .map_err(|reason| coded(ErrorCode::InvalidParams, reason))?;
        if matches!(prompt, crate::app::RetryPrompt::Replay(_)) {
            crate::rewind::rewind_for_retry(&mut self.agent)
                .map_err(|error| coded(ErrorCode::InvalidParams, format!("rewind: {error:#}")))?;
        }
        let text = prompt.into_text();
        self.task_context = TaskContext {
            session: self.agent.session().id().to_owned(),
            type_context: None,
            client: client_context.clone(),
            identity: identity_context.clone(),
        };
        // As before, retry is text-only: request-supplied images are not newly attached.
        self.agent.set_client_context(client_context);
        self.agent.set_identity_context(identity_context);
        let result = self.turn_prompt(&Value::Null, text, None, None, None, None);
        self.agent.set_identity_context(None);
        self.agent.set_client_context(None);
        result
    }

    fn send(
        &mut self,
        request: &Value,
        params: &Value,
        submission: Option<&crate::storage::session::RunSubmission>,
        print: Option<print::Request<'_>>,
        require_slash_command: bool,
    ) -> Result<Value> {
        if let Some(notice) = params.get("companion_notice") {
            if notice.as_bool() != Some(true)
                || request["method"] != "send"
                || self.acp
                || print.is_some()
                || submission.is_some()
                || require_slash_command
            {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "companion_notice requires a native text send",
                ));
            }
            let text = params["text"].as_str().ok_or_else(|| {
                coded(
                    ErrorCode::InvalidParams,
                    "companion_notice requires params.text",
                )
            })?;
            return self.turn_prompt(params, text.to_owned(), None, None, None, None);
        }
        let mut attached = None;
        let mut type_context = None;
        let mut client_context = super::client_context::parse(params)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        let mut identity_context = super::identity_context::parse(params)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        let (spoken, transcript) = if request["method"] == "live_listen" {
            let utterance_id = request["_utterance"].as_u64();
            let heard = if utterance_id.is_some() {
                // Heard by the session microphone; the controller queued it in order.
                request["_heard"].as_str().unwrap_or_default().to_owned()
            } else {
                self.record_live(params)?
            };
            client_context
                .get_or_insert_with(dial_agent::agent::ClientContext::default)
                .voice_mode = true;
            anyhow::ensure!(
                !heard.trim().is_empty(),
                "transcription backend returned no text"
            );
            let (staged, generation) = {
                let mut state = live_state(&self.worker_live);
                anyhow::ensure!(!self.flag.load(Ordering::SeqCst), "voice capture cancelled");
                voice_stream::admit_dispatch(&mut state, self.worker_out, request)?;
                state.session.as_ref().context("voice capture cancelled")?;
                let staged = if params.get("images").is_none() {
                    state.images_for_utterance(utterance_id)
                } else {
                    Vec::new()
                };
                (staged, state.session_seq)
            };
            if utterance_id.is_some()
                && params["resolve_voice_identity"] == true
                && let Some(addressed) = super::identity_context::resolve_voice(
                    &heard,
                    &self.worker_host,
                    &self.flag,
                    self.worker_out,
                )
            {
                identity_context = Some(addressed);
            }
            let mut attachment_params = params.clone();
            if !staged.is_empty() {
                attachment_params["images"] =
                    json!(staged.iter().map(|image| &image.path).collect::<Vec<_>>());
            }
            attached = self.attachments(&heard, &attachment_params)?;
            let image_ids: Vec<_> = staged.into_iter().map(|image| image.id).collect();
            {
                let mut state = live_state(&self.worker_live);
                anyhow::ensure!(
                    state.session.is_some()
                        && state.session_seq == generation
                        && !self.flag.load(Ordering::SeqCst),
                    "voice capture cancelled"
                );
                voice_stream::admit_dispatch(&mut state, self.worker_out, request)?;
                state
                    .pending_images
                    .retain(|image| !image_ids.contains(&image.id));
                state.accepted_image_ids.extend(image_ids.iter().cloned());
            }
            let identity_name = identity_context
                .as_ref()
                .map_or("Dial", |identity| identity.name.as_str());
            let mut event =
                json!({"event":"live_transcript","text":heard,"identity_name":identity_name});
            if let Some(id) = utterance_id {
                event["utterance_id"] = json!(id);
            }
            if !image_ids.is_empty() {
                event["image_ids"] = json!(image_ids);
            }
            self.worker_out.emit(event);
            (heard.clone(), Some(heard))
        } else {
            let text = params["text"]
                .as_str()
                .ok_or_else(|| coded(ErrorCode::InvalidParams, "send requires params.text"))?;
            let (text, context) = super::type_context::split(params, text)
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
            type_context = context;
            // A loop's inline prompt is literal; the caller explicitly bypasses slash expansion.
            let literal = match params.get("literal") {
                None => false,
                Some(Value::Bool(literal))
                    if matches!(request["method"].as_str(), Some("send" | "send_once")) =>
                {
                    *literal
                }
                Some(_) => {
                    return Err(coded(
                        ErrorCode::InvalidParams,
                        "literal must be a boolean on send or send_once",
                    ));
                }
            };
            let text = if literal {
                text
            } else if print.is_none() {
                match crate::app::expand_prompt_command(self.layout, &text)
                    .map_err(|error| coded(ErrorCode::InvalidParams, error))?
                {
                    Some(expanded) => expanded,
                    // The composer requested a command, not permission to send the raw line.
                    None if require_slash_command => {
                        return Err(coded(
                            ErrorCode::InvalidParams,
                            "Unknown slash command. Use /help for commands or reword the prompt to start with ordinary text.",
                        ));
                    }
                    None => text,
                }
            } else {
                text.trim().to_owned()
            };
            if print
                .as_ref()
                .is_some_and(|profile| profile.review.is_none())
                && text.is_empty()
            {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "an unattended send needs a prompt",
                ));
            }
            if !self.acp {
                attached = self.attachments(&text, params)?;
            }
            (text, None)
        };
        self.agent.session_mut().persist_deferred(self.layout)?;
        // Contexts apply to this turn and to its own background continuations, nothing else.
        self.task_context = TaskContext {
            session: self.agent.session().id().to_owned(),
            type_context: type_context.clone(),
            client: client_context.clone(),
            identity: identity_context.clone(),
        };
        self.agent.set_type_context(type_context);
        self.agent.set_client_context(client_context);
        self.agent.set_identity_context(identity_context);
        let unattended = print.is_some();
        let shared_unattended = print.as_ref().is_some_and(|profile| !profile.private);
        self.ui.unattended = unattended;
        if shared_unattended {
            self.agent.set_shared_unattended(true);
        }
        let result = self.turn_prompt(params, spoken, transcript, attached, submission, print);
        if shared_unattended {
            self.agent.set_shared_unattended(false);
        }
        self.ui.unattended = false;
        if unattended {
            // Nobody is following this prompt; its late results wait for the next one.
            self.cancel_wakes();
        }
        self.agent.set_identity_context(None);
        self.agent.set_type_context(None);
        self.agent.set_client_context(None);
        result
    }

    fn record_live(&self, params: &Value) -> Result<String> {
        let capture = Arc::new(AtomicBool::new(false));
        let (session, audio) = {
            let mut state = live_state(&self.worker_live);
            anyhow::ensure!(
                !self.flag.load(Ordering::SeqCst) && !crate::computer::replay::capture_paused(),
                "voice capture cancelled"
            );
            if state.mic.is_some() {
                return Err(coded(
                    ErrorCode::Refused,
                    "the session microphone is already listening; speech arrives as live_utterance",
                ));
            }
            let session = state
                .session
                .clone()
                .context("no live voice session is active")?;
            stop_speech(&mut state);
            state.mic_test = None;
            if state.wake_word.is_none() {
                state.listen_params = voice_stream::listen_params(params);
            }
            state.capture = Some(capture.clone());
            (session, state.audio.clone())
        };
        let heard = {
            let _audio = live_state(&audio);
            if capture.load(Ordering::SeqCst) {
                Err(anyhow::anyhow!("voice capture cancelled"))
            } else {
                session.transcribe(&capture, &mut |level| {
                    let rms = (f64::from(level.rms) * 1000.0).round() / 1000.0;
                    self.worker_out
                        .emit(json!({"event":"live_level","level":rms,"speech":level.speech}));
                })
            }
        };
        let mut state = live_state(&self.worker_live);
        state.capture = None;
        anyhow::ensure!(!capture.load(Ordering::SeqCst), "voice capture cancelled");
        heard
    }

    /// Shared turn lifecycle after client-only slash expansion and attachments are resolved.
    /// Engine-generated goal continuations enter here literally, never as frontend commands.
    fn turn_prompt(
        &mut self,
        params: &Value,
        spoken: String,
        transcript: Option<String>,
        attached: Option<crate::app::PreparedTurn>,
        submission: Option<&crate::storage::session::RunSubmission>,
        print: Option<print::Request<'_>>,
    ) -> Result<Value> {
        if self.agent.effective_config().model.trim().is_empty() && print.is_none() {
            return Err(coded(
                ErrorCode::Refused,
                "Choose a chat model before sending. If none are listed, connect a provider or download a local model.",
            ));
        }
        if print.is_none() {
            self.agent
                .retry_unconfigured_model()
                .map_err(|error| coded(ErrorCode::Refused, error))?;
        }
        let started = Instant::now();
        let goal = spoken.clone();
        let companion_notice = params["companion_notice"] == true;
        if !companion_notice {
            let mut state = live_state(&self.worker_live);
            stop_speech(&mut state);
            if print.is_none()
                && let Some(session) = &state.session
            {
                self.agent.set_voice_instructions(session.instructions());
            }
        }
        let text = spoken;
        if !self.acp {
            self.sides.bind(&self.agent, Some(&text))?;
            let mut projection = self
                .worker_query_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            // This request may have just set the goal; edits made during its turn need to see it.
            projection.goal = self.agent.modes().goal.clone();
            projection.turn_running = true;
        }
        let previous_run = self.agent.session().latest_run().map(|run| run.run_id);
        let completed_before = self.agent.metrics().turns_completed;
        if let Some(attached) = &attached {
            for warning in &attached.warnings {
                self.ui.notice(warning);
            }
        }
        if !companion_notice && print.is_none() && !self.acp {
            let (surface, live_mic) = {
                let state = live_state(&self.worker_live);
                (state.reply_surface, state.session.is_some())
            };
            // A background worker never gets model speech, even if live_start was requested.
            if surface != ReplySurface::Worker {
                // Like live_start, use current saved voice settings without a session restart.
                self.ui.voice_stream = if surface.speaker_toggle() {
                    // A settings read failure must not play through an old backend.
                    crate::config::settings_store::load_config(self.layout, self.overlay)
                        .ok()
                        .and_then(|saved| {
                            voice_stream::Stream::start(
                                &self.worker_live,
                                self.worker_out,
                                Some((surface == ReplySurface::Companion, &saved)),
                            )
                        })
                } else {
                    voice_stream::Stream::start(&self.worker_live, self.worker_out, None)
                };
            }
            self.agent.set_spoken_replies(
                self.ui
                    .voice_stream
                    .as_ref()
                    .and_then(voice_stream::Stream::speaker_flag),
            );
            if live_mic && surface != ReplySurface::Worker {
                voice_stream::begin_turn(
                    &self.worker_live,
                    self.ui.voice_stream.as_ref(),
                    &goal,
                    self.agent.effective_config(),
                    &self.ui.steering,
                );
            }
        }
        let turn = if let Some(why) = self.resuming {
            match why {
                Resume::Work => self.agent.resume_from_work(&mut self.ui),
                Resume::Monitor => self.agent.resume_from_monitor(&mut self.ui),
                Resume::Peer => self.agent.resume_from_peer(&mut self.ui),
            }
        } else if companion_notice {
            self.agent.turn_companion_notice(&text, &mut self.ui)
        } else if let Some(review) = print.as_ref().and_then(|profile| profile.review) {
            print::review(&mut self.agent, review, &mut self.ui)
        } else if submission.is_some() || params["no_tools"] == true {
            let (text, message) = match attached {
                Some(prepared) => (prepared.text, Some(prepared.message)),
                None => (text, None),
            };
            match submission {
                Some(submission) => self.agent.turn_submitted_preserving_interrupt(
                    &text,
                    message,
                    submission,
                    &mut self.ui,
                ),
                None => {
                    self.agent
                        .turn_without_tools_preserving_interrupt(&text, message, &mut self.ui)
                }
            }
        } else if self.acp {
            self.agent.turn_prepared_preserving_interrupt(
                &text,
                params["_message"].clone(),
                &mut self.ui,
            )
        } else if let Some(prepared) = attached {
            self.agent.turn_prepared_preserving_interrupt(
                &prepared.text,
                prepared.message,
                &mut self.ui,
            )
        } else if print.as_ref().is_some_and(|profile| profile.private) {
            self.agent
                .turn_with_goal_preserving_interrupt(&text, &mut self.ui)
        } else {
            self.agent.turn_preserving_interrupt(&text, &mut self.ui)
        };
        let voice_stream = self.ui.voice_stream.take();
        // Before the reply is handed to playback: a side reply must not follow the answer.
        voice_stream::end_turn(&self.worker_live, self.worker_out);
        self.agent.set_spoken_replies(None);
        self.ui.publish_live_feed(|layout, session| {
            let outcome = match &turn {
                Ok(report) if report.interrupted => crate::agent::TurnOutcome::Interrupted,
                Ok(report) => report.outcome,
                Err(_) => crate::agent::TurnOutcome::Failed,
            };
            crate::cli::watch::turn_outcome(layout, session, outcome)
        });
        let (report, print_fields) = if let Some(profile) = &print {
            let (report, fields) =
                profile.settle(&mut self.agent, &mut self.ui, turn, completed_before)?;
            (report, Some(fields))
        } else {
            match turn {
                Ok(report) => (report, None),
                Err(_) if self.acp && self.flag.load(Ordering::SeqCst) => {
                    return Ok(json!({"interrupted":true,"plan_mode":self.agent.plan_mode()}));
                }
                Err(error) => return Err(error),
            }
        };
        let playback_started = !report.interrupted
            && !self.flag.load(Ordering::SeqCst)
            && voice_stream.is_some_and(|stream| stream.finish(&report.text, &self.flag));
        // The turn spent its whole step budget; clients need that distinct from other incomplete turns.
        let step_limit = report.reached_step_limit(self.config.harness.max_steps);
        let mut result = json!({"text":report.text,"outcome":report.outcome,"steps":report.steps,"interrupted":report.interrupted,"duration_ms":started.elapsed().as_millis(),"session_id":self.agent.session().id(),"plan_mode":self.agent.plan_mode(),"metrics":self.agent.metrics(),"efficiency":self.agent.efficiency_report(),"speculation":self.agent.speculation_stats()});
        result["step_limit"] = json!(step_limit);
        if let Some(Value::Object(fields)) = print_fields {
            result
                .as_object_mut()
                .expect("send result is an object")
                .extend(fields);
        }
        if let Some(run) = self.agent.session().latest_run()
            && Some(run.run_id.as_str()) != previous_run.as_deref()
            && run.terminal.is_some()
        {
            result["run_id"] = json!(run.run_id);
        }
        result["playback_started"] = json!(playback_started);
        if self.agent.monitor_wakeup_interval().is_some() {
            result["watching"] = json!(true);
        }
        if let Some(transcript) = transcript {
            result["transcript"] = json!(transcript);
        }
        Ok(result)
    }

    /// `send` attachments: `images` (paths, resolved like `@file`) and `inline_images` (base64
    /// bytes). `None` when there are none, so a plain prompt keeps the ordinary turn path.
    fn attachments(&self, text: &str, params: &Value) -> Result<Option<crate::app::PreparedTurn>> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let strings = |key: &str| -> Result<Vec<String>> {
            match &params[key] {
                Value::Null => Ok(Vec::new()),
                Value::Array(items) => items
                    .iter()
                    .map(|item| {
                        item.as_str().map(str::to_owned).ok_or_else(|| {
                            coded(
                                ErrorCode::InvalidParams,
                                format!("params.{key} must hold strings"),
                            )
                        })
                    })
                    .collect(),
                _ => Err(coded(
                    ErrorCode::InvalidParams,
                    format!("params.{key} must be an array"),
                )),
            }
        };
        let mut images: Vec<std::path::PathBuf> =
            strings("images")?.into_iter().map(Into::into).collect();
        if let Some(print) = self.print {
            images.extend_from_slice(&print.images);
        }
        // Project-relative audio/video for native input; refused for a route that cannot take it.
        let media: Vec<std::path::PathBuf> =
            strings("media")?.into_iter().map(Into::into).collect();
        let accepts = self.agent.accepts_media_input();
        for path in &media {
            let kind = crate::llm::media::media_type(path).map(|(kind, _)| kind);
            if !kind.is_some_and(|kind| accepts.accepts(kind)) {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    format!(
                        "the active model does not accept {} input",
                        kind.map_or("this media", |kind| kind.as_str())
                    ),
                ));
            }
        }
        let inline = strings("inline_images")?
            .iter()
            .map(|data| {
                STANDARD.decode(data.trim()).map_err(|error| {
                    coded(
                        ErrorCode::InvalidParams,
                        format!("inline image is not base64: {error}"),
                    )
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if images.is_empty() && inline.is_empty() && media.is_empty() {
            return Ok(None);
        }
        if (!images.is_empty() || !inline.is_empty()) && !self.agent.accepts_image_input() {
            return Err(coded(
                ErrorCode::InvalidParams,
                "the active model does not accept image input",
            ));
        }
        let inline: Vec<&[u8]> = inline.iter().map(Vec::as_slice).collect();
        crate::app::prepare_attached_turn(
            self.agent.workspace().root(),
            text,
            &images,
            &inline,
            &media,
            &self.flag,
        )
        .map(Some)
        .map_err(|error| coded(ErrorCode::InvalidParams, format!("{error:#}")))
    }

    fn export(&self, params: &Value) -> Result<Value> {
        super::transcript_export::Request::parse(self.agent.session().id(), params)?
            .write(self.layout, self.agent.session())
    }

    fn set_host_tools(&mut self, params: &Value) -> Result<Value> {
        let specs = host_tools::parse_specs(&params["tools"])?;
        self.worker_host.ensure_unregistered()?;
        let names: Vec<String> = specs.iter().map(|spec| spec.name.clone()).collect();
        let tools: Vec<Arc<dyn crate::tools::integrations::ext::Tool>> = specs
            .into_iter()
            .map(|spec| {
                Arc::new(host_tools::HostTool::new(
                    spec,
                    self.worker_host.clone(),
                    self.worker_out.clone(),
                    self.flag.clone(),
                )) as Arc<dyn crate::tools::integrations::ext::Tool>
            })
            .collect();
        self.agent.register_host_tools(tools)?;
        self.worker_host.mark_registered(names.clone());
        // `result_content`: `host_tool_result` takes MCP content blocks (images) as well as text.
        Ok(json!({"tools": names, "result_content": true}))
    }

    fn set_host_uri_schemes(&mut self, params: &Value) -> Result<Value> {
        let schemes = host_uris::parse_schemes(&params["schemes"])?;
        self.worker_uris.declare(schemes.clone());
        self.agent
            .workspace_mut()
            .set_host_uris(Some(Arc::new(host_uris::Resolver::new(
                self.worker_uris.clone(),
                self.worker_out.clone(),
            ))));
        Ok(json!({"schemes": schemes}))
    }

    fn run_shell(&mut self, params: &Value, condition: bool) -> Result<Value> {
        use crate::tools::{self, Workspace};
        if self.acp {
            return Err(super::unknown_method());
        }
        if condition {
            check_keys(params, &["command"], "loop_condition")?;
            if !self.ui.interactive_input() || crate::collab::room::is_guest() {
                return Err(coded(
                    ErrorCode::Refused,
                    "loop conditions require an interactive controller",
                ));
            }
        } else {
            check_keys(
                params,
                &["command", "include_in_context", "timeout_secs"],
                "run_shell",
            )?;
        }
        let timeout_secs = match params.get("timeout_secs") {
            None | Some(Value::Null) => crate::app::USER_SHELL_TIMEOUT_SECS,
            Some(value) => value
                .as_u64()
                .filter(|secs| (1..=crate::app::USER_SHELL_MAX_TIMEOUT_SECS).contains(secs))
                .ok_or_else(|| {
                    coded(
                        ErrorCode::InvalidParams,
                        format!(
                            "run_shell timeout_secs must be 1 to {}",
                            crate::app::USER_SHELL_MAX_TIMEOUT_SECS
                        ),
                    )
                })?,
        };
        let command = params["command"]
            .as_str()
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
            .ok_or_else(|| {
                coded(
                    ErrorCode::InvalidParams,
                    "run_shell requires a non-empty params.command",
                )
            })?;
        let include = !condition
            && match params.get("include_in_context") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => {
                    return Err(coded(
                        ErrorCode::InvalidParams,
                        "run_shell include_in_context must be a boolean",
                    ));
                }
            };
        // Respect ordinary tool policy, then request fresh consent even if a shell grant applies.
        if !self.agent.approve_user_shell(command, &mut self.ui)
            || (condition
                && !matches!(
                    self.ui
                        .approve_with_cancel("loop condition", command, &self.flag),
                    Decision::Allow | Decision::AllowAlways | Decision::AllowProject
                ))
        {
            return Ok(json!({
                "approved": false,
                "included": false,
                "text": "",
                "is_error": false,
                "interrupted": false,
            }));
        }
        let layout = self
            .agent
            .layout()
            .context("agent has no project layout")?
            .clone();
        layout.ensure_project_outside_storage()?;
        let ws = Workspace::new(&layout.project_root)
            .and_then(|ws| {
                tools::apply_sandbox_config(
                    ws,
                    &self.config.sandbox,
                    Some((layout.state_dir.as_path(), layout.user_dir.as_path())),
                )
                .map(|ws| ws.with_shell_config(&self.config.shell))
            })
            .and_then(|ws| {
                Ok(
                    ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(
                        &layout.state_dir.join("artifacts"),
                    )?),
                )
            })?;
        if condition && self.flag.load(Ordering::SeqCst) {
            return Err(coded(ErrorCode::Refused, "Loop condition cancelled"));
        }
        if !condition {
            self.flag.store(false, Ordering::SeqCst);
        }
        let intent = self
            .agent
            .begin_user_shell_intent(condition)
            .context("Shell command not started: recording durable intent")?;
        let call_id = "user-shell";
        self.ui.tool_call_with_id(call_id, "bash", command);
        let out = self.worker_out.clone();
        let on_output = |chunk: &[u8]| {
            let text = String::from_utf8_lossy(chunk);
            out.emit(super::tool_output_event(call_id, "bash", &text));
        };
        let output = if condition {
            crate::tools::exec::shell::run_loop_predicate(
                &ws,
                command,
                crate::agent::modes::loop_runner::CONDITION_TIMEOUT.as_secs(),
                &on_output,
                &self.flag,
            )
        } else {
            crate::tools::exec::shell::bash_tool_streaming(
                &ws,
                &json!({"command":command,"timeout":timeout_secs}),
                timeout_secs,
                &on_output,
                &self.flag,
            )
        };
        let mut output = match output {
            Ok(output) => output,
            Err(text) => ToolOutput {
                execution: Default::default(),
                data: None,
                text,
                is_error: true,
            },
        };
        // Include only `!`, never `!!` or a predicate. Flush that transcript append with
        // the independent settlement before replying or publishing the final tool result.
        let settlement = (|| -> Result<()> {
            if include {
                self.agent.session_mut().append(json!({
                    "role": "user",
                    "content": format!(
                        "I ran `{command}` myself:\n{}",
                        crate::agent::safety::guard::clip_middle(&output.text, 8000)
                    )
                }))?;
            }
            self.agent.settle_user_shell_intent(intent, &output)
        })()
        .context("Shell result not durably recorded; inspect state before retrying");
        if let Err(error) = &settlement {
            output.is_error = true;
            output.execution.effects = crate::runtime::execution::Effects::Unknown;
            output.text.push_str(&format!("\n[{error:#}]"));
        }
        self.ui.tool_result_with_id(call_id, "bash", &output);
        settlement?;
        let interrupted = self.flag.load(Ordering::SeqCst);
        if condition {
            let exit_code = output
                .execution
                .process
                .as_ref()
                .filter(|process| {
                    !interrupted
                        && !output.is_error
                        && process.started
                        && !process.cancelled
                        && !process.timed_out
                        && process.signal.is_none()
                        && process.output_complete
                })
                .and_then(|process| process.exit_code);
            return Ok(json!({"approved":true,"exit_code":exit_code,"interrupted":interrupted}));
        }
        Ok(json!({
            "approved": true,
            "included": include,
            "text": crate::agent::safety::guard::clip_middle(&output.text, super::TOOL_RESULT_EVENT_BYTES),
            "is_error": output.is_error,
            "interrupted": interrupted,
        }))
    }

    /// `/image generate|gif|edit`: the agent owns approval, plan mode, events and the journal.
    fn generate_image(&mut self, params: &Value) -> Result<Value> {
        use crate::app::direct_image;
        if self.acp {
            return Err(super::unknown_method());
        }
        check_keys(params, &["action", "prompt", "source"], "generate_image")?;
        if !self.ui.interactive_input() || crate::collab::room::is_guest() {
            return Err(coded(
                ErrorCode::Refused,
                "image generation requires a local interactive controller",
            ));
        }
        let text = |key: &str| match params.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.as_str())),
            Some(_) => Err(coded(
                ErrorCode::InvalidParams,
                format!("generate_image {key} must be a string"),
            )),
        };
        let request = direct_image::request(
            text("action")?.unwrap_or_default(),
            text("prompt")?.unwrap_or_default(),
            text("source")?,
        )
        .ok_or_else(|| {
            coded(
                ErrorCode::InvalidParams,
                "generate_image requires action generate or gif with a prompt, or edit with a source and a prompt",
            )
        })?;
        self.agent
            .session()
            .check_run_admission()
            .map_err(|error| coded(ErrorCode::Refused, error))?;
        let output = direct_image::destination(&self.agent, &request)
            .map_err(|error| coded(ErrorCode::Refused, format!("{error:#}")))?;
        let (_, result) = self
            .agent
            .generate_image(request.prompt, &output, request.source, &mut self.ui)
            .map_err(|error| {
                if error.is::<crate::agent::safety::approval::Denial>() {
                    coded(ErrorCode::Refused, error)
                } else {
                    error
                }
            })?;
        Ok(json!({
            "action": request.action(),
            "output": output,
            "text": crate::agent::safety::guard::clip_middle(&result.text, super::TOOL_RESULT_EVENT_BYTES),
            "is_error": result.is_error,
            "interrupted": self.flag.load(Ordering::SeqCst),
        }))
    }

    fn compact(&mut self, params: &Value, reviewed: bool) -> Result<Value> {
        if reviewed && self.acp {
            return Err(super::unknown_method());
        }
        let mut options: crate::config::compaction::CompactionOptions = if params.is_null() {
            Default::default()
        } else {
            serde_json::from_value(params.clone()).map_err(|error| {
                coded(
                    ErrorCode::InvalidParams,
                    format!("invalid compact options: {error}"),
                )
            })?
        };
        if options.reason != crate::config::compaction::CompactionReason::Manual {
            return Err(coded(
                ErrorCode::InvalidParams,
                "RPC compact accepts only manual maintenance; automatic reasons are owned by the actor",
            ));
        }
        options.suppress_continuation = true;
        if reviewed {
            if !self.ui.interactive_input() || crate::collab::room::is_guest() {
                return Err(coded(
                    ErrorCode::Refused,
                    "compaction requires an interactive controller",
                ));
            }
            options.require_method |= options.method.is_some();
            let preview = crate::app::render_compaction_preflight(&self.agent, &options)?;
            let preview = match &options.instructions {
                Some(focus) => format!("Focus: {focus}\n\n{preview}"),
                None => preview,
            };
            if !matches!(
                self.ui
                    .approve_with_cancel("compact context", &preview, &self.flag),
                Decision::Allow | Decision::AllowAlways | Decision::AllowProject
            ) || self.flag.load(Ordering::SeqCst)
            {
                return Ok(json!({"approved":false,"compacted":false,"context_reset":false}));
            }
            if self.compute.is_none()
                && self.config.compute_locks
                && self.agent.effective_config().requires_compute_lock()
            {
                self.acquire_foreground_compute(&self.agent.effective_config().model.clone())?;
            }
        }
        let outcome = self.agent.compact_with_options(&mut self.ui, options)?;
        Ok(json!({
            "compacted":outcome.kind == crate::agent::compact::compaction::CompactionOutcomeKind::Compaction,
            "context_reset":outcome.kind == crate::agent::compact::compaction::CompactionOutcomeKind::NewContext,
            "outcome":outcome
        }))
    }

    fn seed_context(&mut self, params: &Value) -> Result<Value> {
        let messages = params["messages"].as_array().ok_or_else(|| {
            coded(
                ErrorCode::InvalidParams,
                "seed_context requires params.messages",
            )
        })?;
        if messages.len() > MAX_SEED_MESSAGES {
            return Err(coded(
                ErrorCode::InvalidParams,
                format!("at most {MAX_SEED_MESSAGES} seed messages"),
            ));
        }
        for text in messages {
            let text = text.as_str().ok_or_else(|| {
                coded(ErrorCode::InvalidParams, "context entries must be strings")
            })?;
            if text.len() > MAX_SEED_ENTRY_BYTES {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "context entry exceeds 1 MiB",
                ));
            }
            self.agent
                .session_mut()
                .append(json!({"role":"user","content":text}))?;
        }
        Ok(json!({"seeded":messages.len()}))
    }
}

#[cfg(test)]
pub(super) mod tests;

#[cfg(test)]
mod research_tests;

/// `ready.media_input` / send results: native audio and video the active route accepts.
fn media_input_json(input: crate::llm::media::MediaInput) -> Value {
    json!({"audio":input.audio,"video":input.video})
}
