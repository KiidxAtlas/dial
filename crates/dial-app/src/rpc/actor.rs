//! Agent-owning side of the control protocol. Only this thread mutates sessions or runs
//! model/tool work; the controller remains responsive to queries, approvals and cancellation.
use super::*;

fn parse_reasoning_level(level: &str) -> Result<crate::llm::profiles::ReasoningEffort> {
    crate::agent::modes::switch::parse_effort(level).ok_or_else(|| {
        coded(ErrorCode::InvalidParams, format!("unknown reasoning level: {level}; use default to restore the model default"))
    })
}

/// Keep each parked session's execution surface and mode together. Removing a session
/// cannot leave independently keyed tools or mode state behind.
struct ParkedSession {
    session: Session,
    tools: crate::tools::integrations::ext::Registry,
    plan: bool,
}
impl ParkedSession {
    fn fresh(agent: &Agent<'_>, session: Session) -> Self {
        Self {
            session,
            tools: agent.fresh_session_tools(),
            plan: false,
        }
    }
}

fn activate_session(
    agent: &mut Agent<'_>,
    next: ParkedSession,
    workspace: crate::agent::base::SessionWorkspace,
    parked: &mut std::collections::HashMap<String, ParkedSession>,
    current: bool,
) {
    let previous_id = agent.session().id().to_owned();
    let previous = ParkedSession {
        plan: agent.plan_mode(),
        tools: agent.replace_session_tools(next.tools),
        session: agent.swap_session_prepared(next.session, workspace),
    };
    agent.set_plan_mode(next.plan);
    if current {
        parked.insert(previous_id, previous);
    }
}

/// Host tools and schemes belong to the session they were declared in. Every session switch drops
/// them from the session being left (so no parked session carries them) and resets the host
/// registration, so the host must declare again after switching back.
fn drop_host_tools(
    agent: &mut Agent<'_>,
    bridge: &host_tools::HostBridge,
    uris: &host_uris::HostUris,
) {
    let names = bridge.reset();
    agent.unregister_host_tools(&names);
    uris.reset();
}

/// Controls the controller uses while the actor is busy: worker tasks, background compaction and
/// the session's `bg` jobs. Published again after every `apply_settings` rebuild.
type Controls = (
    crate::agent::LiveTaskControl,
    crate::agent::compact::compaction_runtime::CompactionControl,
    Option<Arc<dyn crate::tools::integrations::ext::Tool>>,
);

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
                    out: worker_out.clone(),
                    approvals: approval_rx,
                    pending_approval: worker_pending,
                    question_answers: question_rx,
                    pending_question: worker_questions,
                    interrupt: flag.clone(),
                    input_disconnected: worker_disconnected,
                    steering: queue,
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
                // Agent state handed from the agent being replaced to its rebuilt successor, the
                // same hand-off the terminal's drive loop performs after a settings change.
                let mut handoff = None;
                let mut reply: Option<(Value, Value)> = None;
                loop {
                    let (store, serving) = serving_setup(&config)?;
                    let (backend, unavailable) = match make_backend(&serving) {
                        Ok(backend) => (backend, None),
                        Err(_) if !acp && serving.model.trim().is_empty() => {
                            (crate::agent::unconfigured_backend(&serving, ""), None)
                        }
                        Err(error)
                            if !acp
                                && handoff.is_none()
                                && error.is::<crate::agent::LocalWeightsUnavailable>() =>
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
                    let session = if acp || handoff.is_some() {
                        Session::ephemeral()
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
                    agent.set_launch(launch.clone())?;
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
                            &config.model,
                            json!(agent.tool_names()),
                            image_input,
                            acp,
                        );
                        ready["media_input"] = media_input_json(agent.accepts_media_input());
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
                        projected_messages,
                        projected_at: std::time::Instant::now(),
                        recovery_reply: None,
                        steering_cleanup,
                        parked: std::collections::HashMap::new(),
                        current: !acp,
                        peers: peers.clone(),
                        sides: sides.clone(),
                    };
                    let (id, next, reconnect, moved) = match runtime.run(in_flight)? {
                        Exit::Closed => return Ok(()),
                        Exit::Rebuild {
                            id,
                            next,
                            reconnect,
                        } => (id, next, reconnect, false),
                        Exit::Moved { id, next } => (id, next, true, true),
                    };
                    // Parked sessions are saved on disk; `resume` reopens them under the rebuilt agent.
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
    // Release an abandoned stdout fence before agent/task teardown can wait on output.
    recovery_reply: Option<ReservedReply>,
    // This owner closes steering before any agent, task or parked-session teardown.
    steering_cleanup: SteeringCleanup,
    // Fields drop in declaration order: parked sessions and UI before the agent, then its
    // compute lease, matching the former run-local cleanup order on errors and panics.
    parked: std::collections::HashMap<String, ParkedSession>,
    ui: RpcUi,
    agent: Agent<'a>,
    compute: Option<std::fs::File>,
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
            if !self.acp && attachment_session != session_id {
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
                attachment_session = session_id.to_owned();
            }
            let request = match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(request) => request,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.idle_tick()?;
                    let Some(owner) = &attachment else { continue };
                    if !owner.pending()
                        || crate::collab::room::is_guest()
                        || self
                            .active
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_err()
                    {
                        continue;
                    }
                    match owner.take() {
                        Ok(Some(text)) => {
                            self.flag.store(false, Ordering::SeqCst);
                            json!({"method":"send","params":{"text":text},"_collaboration":true})
                        }
                        other => {
                            self.active.store(false, Ordering::SeqCst);
                            if let Err(error) = other {
                                self.ui
                                    .notice(&format!("Attached prompt refused: {error:#}"));
                            }
                            continue;
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if self.worker_out.unavailable() {
                break;
            }
            if matches!(
                request["method"].as_str(),
                Some("send" | "live_listen" | "retry")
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
                "move_saved_session" if !self.acp => {
                    maintenance::move_saved_session(self.layout, &request["params"])
                }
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
        next.require_model()
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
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
        if workflows::mode_settings(self.agent.effective_config(), params)?.is_none() {
            return workflows::set_mode(&mut self.agent, params).map(SettingsChange::Live);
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
        let (scope, changes) = workflows::mode_settings(&saved, params)?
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

    /// Validate a project move before the relocation owner can publish the destination journal.
    fn move_session(&mut self, params: &Value) -> Result<Config> {
        if self.acp {
            return Err(unknown_method());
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
                "workers are running; move after they finish or cancel them",
            ));
        }
        self.sides.prepare_move()?;
        maintenance::move_session(&mut self.agent, self.overlay, params)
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
        {
            let mut projection = self
                .worker_query_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            query_snapshot(&self.agent, &mut projection);
            projection.turn_running = false;
            if !self.worker_closing.load(Ordering::SeqCst) {
                self.active.store(false, Ordering::SeqCst);
            }
        }
        if request["_collaboration"] == true {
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

    fn idle_tick(&mut self) -> Result<()> {
        self.agent.pump_subagents(&mut self.ui);
        if self.current && !crate::collab::room::is_guest() {
            let queued = self.worker_prompt_queued.load(Ordering::SeqCst)
                || self.active.load(Ordering::SeqCst);
            let foreground =
                self.config.compute_locks && self.agent.foreground_idle_pending(queued)?;
            let mut ready = !foreground || self.compute.is_some();
            if foreground && self.compute.is_none() {
                let lock = crate::learn::auto::lock_file(
                    &crate::config::paths::compute_lock_file(&self.layout.user_dir),
                )?;
                match std::fs::File::try_lock(&lock).map_err(std::io::Error::from) {
                    Ok(()) => {
                        crate::learn::compute::register(
                            &self.layout.user_dir,
                            "session",
                            &self.layout.project_root,
                            &self.config.state_dir,
                            &self.config.model,
                        )?;
                        self.compute = Some(lock);
                        ready = true;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error.into()),
                }
            }
            if ready && let Err(error) = self.agent.maintenance_tick(&mut self.ui, queued) {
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
            && self.agent.release_idle_local_models(Duration::from_secs(
                crate::agent::Agent::LOCAL_MODEL_IDLE_UNLOAD_SECS,
            ))
        {
            let _ = self.release_foreground_compute();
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

    /// Implicit ACP selection is a real session switch, including for query requests.
    fn activate_parked(&mut self, wanted: &str) -> Result<()> {
        let next = self
            .parked
            .get(wanted)
            .ok_or_else(|| coded(ErrorCode::NotFound, "session is not open"))?;
        self.agent
            .gate_session_change(
                "session_before_switch",
                json!({"reason":"activate","target_session_id":wanted}),
            )
            .map_err(|error| coded(ErrorCode::Refused, error))?;
        let workspace = self.agent.prepare_session_workspace(&next.session)?;
        stop_owned_tasks(&mut self.agent, &mut self.ui);
        drop_host_tools(&mut self.agent, &self.worker_host, &self.worker_uris);
        let next = self.parked.remove(wanted).context("session is not open")?;
        activate_session(
            &mut self.agent,
            next,
            workspace,
            &mut self.parked,
            self.current,
        );
        self.current = true;
        Ok(())
    }

    fn handle_request(&mut self, request: &Value) -> Result<Value> {
        let params = &request["params"];
        let method = request["method"].as_str().unwrap_or("");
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
                return Err(coded(ErrorCode::InvalidParams, "The active session changed; reopen its model picker"));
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
        if !self.acp
            && matches!(method, "send" | "retry" | "live_listen")
            && let Some(result) = collaboration::prompt(method, params)
        {
            return result;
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
        let goal_compute = method == "goal" && workflows::goal_has_prompt(&self.agent, params)?;
        let prepare_local_model = matches!(method, "set_model" | "set_model_selection")
            && params["prepare_local_model"] == true;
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
                        || matches!(
                            request["method"].as_str(),
                            Some(
                                "send"
                                    | "private_ask"
                                    | "retry"
                                    | "live_listen"
                                    | "compact"
                                    | "task_start"
                                    | "branch_session"
                            )
                        ))))
        {
            self.acquire_foreground_compute(&self.agent.effective_config().model.clone())?;
        }
        if matches!(method, "send" | "retry" | "live_listen") || goal_compute {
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
                let text = crate::cli::lsp::query_with(
                    tool,
                    self.agent.workspace(),
                    &self.config,
                    params,
                )?;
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
                self.recovery_reply = Some(self.worker_out.reserve_reply(&output)?);
                drop(output);
                live_snapshot::bounded(snapshot, live_snapshot::MAX_RECOVERY_SNAPSHOT_BYTES)
            }
            "set_mode" => workflows::set_mode(&mut self.agent, params),
            "goal" => {
                let (state, prompt) = workflows::goal(&mut self.agent, params)?;
                if let Some(text) = prompt {
                    self.turn_prompt(&Value::Null, text, None, None)
                } else {
                    Ok(state)
                }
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
            "branch_session" => {
                maintenance::branch(self.config, &self.flag, &mut self.agent, params)
            }
            "label_session" => maintenance::label(&mut self.agent, params),
            "session_tree" => Ok(super::tree::tree(&self.agent)),
            "tree_navigate" => super::tree::navigate(&mut self.agent, params),
            "list_schedules" => maintenance::schedule_list(self.layout, params),
            "add_schedule" => maintenance::schedule_add(self.layout, params),
            "remove_schedule" => maintenance::schedule_remove(self.layout, params),
            "schedule_status" => maintenance::schedule_status(self.layout, params),
            "research_status" => research::inspect(&self.agent),
            "research_action" => self.research_action(params),
            "runtime_update" => integrations::runtime_update(
                self.layout,
                self.agent.effective_config(),
                params,
                &self.flag,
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
            "send" | "live_listen" => self.send(request, params),
            "retry" => self.retry(params),
            "state" => Ok(state_projection(&self.agent)),
            "plan" => {
                self.agent.set_plan_mode(
                    params["enabled"]
                        .as_bool()
                        .context("plan requires params.enabled")?,
                );
                Ok(json!({"enabled":self.agent.plan_mode()}))
            }
            "set_model" | "set_model_selection" => {
                if combined_selection && self.acp {
                    return Err(super::unknown_method());
                }
                let (effort, reset) = if combined_selection {
                    match params["level"].as_str() {
                        Some("default") => (None, true),
                        Some(level) => (Some(parse_reasoning_level(level)?), false),
                        None => return Err(coded(ErrorCode::InvalidParams, "set_model_selection requires params.level")),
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
                        saved.as_ref().expect("inventory loaded settings"),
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
            "list_permission_rules" => permissions::list(&self.agent, params),
            "add_permission_rule" => permissions::add(&mut self.agent, params),
            "remove_permission_rule" => permissions::remove(&mut self.agent, params),
            "set_approval" => super::change_approval(&self.agent.live_approval(), params),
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
            "warm_local_model" => {
                let warmed = self
                    .agent
                    .warm_local_model()
                    .map_err(|error| coded(ErrorCode::InvalidParams, format!("{error:#}")))?;
                self.ui.projection_dirty = true;
                Ok(json!({"warmed": warmed, "resident": self.agent.local_model_resident()}))
            }
            "export" => self.export(params),
            "session_diagnostic" if !self.acp => super::sessions::diagnostic(self.layout, params),
            "set_host_tools" => self.set_host_tools(params),
            "set_host_uri_schemes" => self.set_host_uri_schemes(params),
            "new_session" => self.new_session(),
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
            "list_checkpoints" => Ok(checkpoints::list(self.agent.checkpoints())),
            "checkpoint_files" => checkpoints::files(self.agent.checkpoints(), params),
            "checkpoint_diff" => checkpoints::diff(self.agent.checkpoints(), params),
            "evidence" => diagnostics::evidence(&self.agent, params),
            "evidence_correct" => diagnostics::evidence_correct(&mut self.agent, params),
            "evidence_compare" => diagnostics::evidence_compare(&self.agent, params),
            "policy" => Ok(diagnostics::policy(&self.agent)),
            "reliability" => Ok(diagnostics::reliability(&self.agent)),
            "restore_checkpoint_files" => checkpoints::restore(self.agent.checkpoints(), params),
            "restore_checkpoint_hunk" => checkpoints::restore_hunk(self.agent.checkpoints(), params),
            "undo" => {
                let turns = checkpoints::undo_turns(params)?;
                let result =
                    crate::rewind::undo(self.config, &self.flag, &mut self.agent, turns, || {});
                checkpoints::undo_result(turns, result)
            }
            "compact" => self.compact(params),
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
            "close_session" if self.acp => self.close_session(params),
            "list_sessions" if self.acp => self.list_sessions(params),
            "messages" => Ok(json!({"messages":self.agent.session().client_messages()})),
            "rename" => {
                self.agent.session_mut().rename(
                    params["title"]
                        .as_str()
                        .context("rename requires params.title")?,
                )?;
                Ok(json!({"title":self.agent.session().title()}))
            }
            "task_start" => self.agent.start_subagents(params, &mut self.ui),
            "_cancel" if self.acp => Ok(json!({})),
            "task_status" => self
                .agent
                .subagent_status(super::task_status_id(params)?, &mut self.ui),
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

    /// Maintenance temporarily owns exclusive compute; no foreground lease may survive into it.
    fn research_action(&mut self, params: &Value) -> Result<Value> {
        let config = self.agent.effective_config().clone();
        research::validate(&config, params)?;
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
        let mut result = research::action(&config, params, self.flag.clone(), &mut |text| {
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
        self.release_foreground_compute()?;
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
        // As before, retry is text-only: request-supplied images are not newly attached.
        self.agent.set_client_context(client_context);
        self.agent.set_identity_context(identity_context);
        let result = self.turn_prompt(&Value::Null, text, None, None);
        self.agent.set_identity_context(None);
        self.agent.set_client_context(None);
        result
    }
    fn send(&mut self, request: &Value, params: &Value) -> Result<Value> {
        if !self.acp
            && let Some(result) =
                collaboration::prompt(request["method"].as_str().unwrap_or("send"), params)
        {
            return result;
        }
        let mut attached = None;
        let mut type_context = None;
        let mut client_context = super::client_context::parse(params)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        let identity_context = super::identity_context::parse(params)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        let (spoken, transcript) = if request["method"] == "live_listen" {
            let session = live_state(&self.worker_live)
                .session
                .clone()
                .context("no live voice session is active")?;
            let out = &self.worker_out;
            let heard = session.transcribe(&self.flag, &mut |level| {
                let rms = (f64::from(level.rms) * 1000.0).round() / 1000.0;
                out.emit(json!({"event":"live_level","level":rms,"speech":level.speech}));
            })?;
            // Spoken live_listen turns are always voice mode, even if a client omitted client_context.
            client_context
                .get_or_insert_with(dial_agent::agent::ClientContext::default)
                .voice_mode = true;
            // Shown before the turn runs, so the user sees what was heard while Dial works.
            self.worker_out
                .emit(json!({"event":"live_transcript","text":heard}));
            (heard.clone(), Some(heard))
        } else {
            let text = params["text"]
                .as_str()
                .ok_or_else(|| coded(ErrorCode::InvalidParams, "send requires params.text"))?;
            let (text, context) = super::type_context::split(params, text)
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
            type_context = context;
            // `/custom args` and `/skill:name task` expand as they do in the terminal.
            let text = crate::app::expand_prompt_command(self.layout, &text)
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?
                .unwrap_or(text);
            if !self.acp {
                attached = self.attachments(&text, params)?;
            }
            (text, None)
        };
        // The Type applies to this turn only; it never outlives the request.
        self.agent.set_type_context(type_context);
        self.agent.set_client_context(client_context);
        self.agent.set_identity_context(identity_context);
        let result = self.turn_prompt(params, spoken, transcript, attached);
        self.agent.set_identity_context(None);
        self.agent.set_type_context(None);
        self.agent.set_client_context(None);
        result
    }

    /// Shared turn lifecycle after client-only slash expansion and attachments are resolved.
    /// Engine-generated goal continuations enter here literally, never as frontend commands.
    fn turn_prompt(
        &mut self,
        params: &Value,
        spoken: String,
        transcript: Option<String>,
        attached: Option<crate::app::PreparedTurn>,
    ) -> Result<Value> {
        let started = Instant::now();
        let prompt = {
            let mut state = live_state(&self.worker_live);
            stop_speech(&mut state);
            state
                .session
                .as_ref()
                .map(|session| session.prompt_for(&spoken))
        };
        let text = prompt.unwrap_or(spoken);
        if !self.acp {
            self.sides.bind(&self.agent, Some(&text))?;
            self.worker_query_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .turn_running = true;
        }
        let turn = if self.acp {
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
        } else {
            self.agent.turn_preserving_interrupt(&text, &mut self.ui)
        };
        let report = match turn {
            Ok(report) => report,
            Err(_) if self.acp && self.flag.load(Ordering::SeqCst) => {
                return Ok(json!({"interrupted":true,"plan_mode":self.agent.plan_mode()}));
            }
            Err(error) => return Err(error),
        };
        if !report.interrupted {
            speak_reply(&self.worker_live, self.worker_out, &report.text);
        }
        // The turn spent its whole step budget; clients need that distinct from other incomplete turns.
        let step_limit = report.reached_step_limit(self.config.harness.max_steps);
        let mut result = json!({"text":report.text,"outcome":report.outcome,"steps":report.steps,"interrupted":report.interrupted,"duration_ms":started.elapsed().as_millis(),"session_id":self.agent.session().id(),"plan_mode":self.agent.plan_mode(),"metrics":self.agent.metrics(),"efficiency":self.agent.efficiency_report(),"speculation":self.agent.speculation_stats()});
        result["step_limit"] = json!(step_limit);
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
        let images: Vec<std::path::PathBuf> =
            strings("images")?.into_iter().map(Into::into).collect();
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
        let format = params["format"].as_str().unwrap_or("html");
        let html = if format == "html" {
            true
        } else if format == "markdown" {
            false
        } else {
            return Err(coded(
                ErrorCode::InvalidParams,
                format!("unsupported export format: {format}"),
            ));
        };
        let name = match params["path"].as_str() {
            Some(path) => path.to_owned(),
            None => format!(
                "dial-session-{}.{}",
                self.agent.session().id(),
                if html { "html" } else { "md" }
            ),
        };
        let relative = std::path::Path::new(&name);
        if !relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return Err(coded(
                ErrorCode::InvalidParams,
                "export path must be relative to the project root without '..'",
            ));
        }
        self.agent
            .session()
            .export(self.layout, &self.layout.project_root.join(relative), html)?;
        Ok(json!({"path":name,"format":format}))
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

    fn publish_activation(&mut self) {
        self.worker_out
            .emit(json!({"event":"active_session","session_id":self.agent.session().id()}));
        self.ui.todo(self.agent.todo());
    }

    fn new_session(&mut self) -> Result<Value> {
        self.agent
            .gate_session_change("session_before_switch", json!({"reason":"new"}))
            .map_err(anyhow::Error::msg)?;
        let session = Session::create(
            self.layout,
            SessionMeta {
                model: self.config.model.clone(),
            },
        )?;
        let workspace = self.agent.prepare_session_workspace(&session)?;
        stop_owned_tasks(&mut self.agent, &mut self.ui);
        drop_host_tools(&mut self.agent, &self.worker_host, &self.worker_uris);
        if self.acp {
            let next = ParkedSession::fresh(&self.agent, session);
            activate_session(
                &mut self.agent,
                next,
                workspace,
                &mut self.parked,
                self.current,
            );
            self.agent.set_plan_mode(false);
            self.current = true;
        } else {
            self.agent.swap_session_prepared(session, workspace);
            self.agent.set_plan_mode(false);
        }
        self.publish_activation();
        Ok(json!({"session_id":self.agent.session().id(),"plan_mode":self.agent.plan_mode()}))
    }

    fn compact(&mut self, params: &Value) -> Result<Value> {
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

    fn resume(&mut self, params: &Value) -> Result<Value> {
        let wanted = params["session_id"].as_str().ok_or_else(|| {
            coded(
                ErrorCode::InvalidParams,
                "resume requires params.session_id",
            )
        })?;
        if !self.current
            || (if self.acp {
                self.agent.session().id() != wanted
            } else {
                !self.agent.session().id().starts_with(wanted)
            })
        {
            self.agent
                .gate_session_change(
                    "session_before_switch",
                    json!({"reason":"resume","target_session_id":wanted}),
                )
                .map_err(|error| coded(ErrorCode::Refused, error))?;
        }
        if self.acp {
            if !self.current || self.agent.session().id() != wanted {
                let workspace = self
                    .parked
                    .get(wanted)
                    .map(|next| self.agent.prepare_session_workspace(&next.session))
                    .transpose()?;
                let (session, workspace) = if let Some(workspace) = workspace {
                    (
                        self.parked
                            .remove(wanted)
                            .ok_or_else(|| coded(ErrorCode::NotFound, "session is not open"))?,
                        workspace,
                    )
                } else {
                    let info = Session::find_prefix(self.layout, wanted)?
                        .into_iter()
                        .find(|s| s.id == wanted)
                        .ok_or_else(|| {
                            coded(
                                ErrorCode::NotFound,
                                "session id not found in launched project",
                            )
                        })?;
                    // ACP load returns the requested identity, not a replacement id. Never
                    // create a hidden sibling when another connection owns this journal.
                    let session = Session::open_exact(self.layout, &info.path)
                        .map_err(|error| coded(ErrorCode::Refused, error))?;
                    let workspace = self.agent.prepare_session_workspace(&session)?;
                    (ParkedSession::fresh(&self.agent, session), workspace)
                };
                stop_owned_tasks(&mut self.agent, &mut self.ui);
                drop_host_tools(&mut self.agent, &self.worker_host, &self.worker_uris);
                activate_session(
                    &mut self.agent,
                    session,
                    workspace,
                    &mut self.parked,
                    self.current,
                );
                self.current = true;
            }
            self.publish_activation();
            if params["_replay"] == true {
                for message in self.agent.session().client_messages() {
                    if self.flag.load(Ordering::SeqCst)
                        || self.worker_out.failed.load(Ordering::SeqCst)
                    {
                        break;
                    }
                    self.worker_out
                        .emit(json!({"event":"replay_message","message":message}));
                }
            }
            Ok(
                json!({"session_id":self.agent.session().id(),"plan_mode":self.agent.plan_mode(),"forked_from":null}),
            )
        } else {
            let target = super::sessions::unique_prefix(self.layout, wanted)?;
            if self.agent.session().id() != target.id {
                let session = Session::open_exact(self.layout, &target.path).map_err(|error| {
                    let busy = error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock);
                    coded(
                        if busy {
                            ErrorCode::Busy
                        } else {
                            ErrorCode::Refused
                        },
                        error,
                    )
                })?;
                let workspace = self.agent.prepare_session_workspace(&session)?;
                stop_owned_tasks(&mut self.agent, &mut self.ui);
                drop_host_tools(&mut self.agent, &self.worker_host, &self.worker_uris);
                self.agent.swap_session_prepared(session, workspace);
                self.agent.set_plan_mode(false);
                self.publish_activation();
            }
            Ok(json!({"session_id":self.agent.session().id(),"forked_from":null}))
        }
    }

    fn fork_session(&mut self, params: &Value) -> Result<Value> {
        if !self.acp {
            return self.fork_native(params);
        }
        let wanted = params["session_id"]
            .as_str()
            .ok_or_else(|| coded(ErrorCode::InvalidParams, "session_id required"))?;
        self.agent
            .gate_session_change(
                "session_before_branch",
                json!({"reason":"fork","source_session_id":wanted}),
            )
            .map_err(|error| coded(ErrorCode::Refused, error))?;
        self.agent
            .gate_session_change(
                "session_before_switch",
                json!({"reason":"fork","source_session_id":wanted}),
            )
            .map_err(|error| coded(ErrorCode::Refused, error))?;
        let session = if self.current && self.agent.session().id() == wanted {
            self.agent.session().fork(self.layout)?
        } else if let Some(session) = self.parked.get(wanted) {
            session.session.fork(self.layout)?
        } else {
            let info = Session::find_prefix(self.layout, wanted)?
                .into_iter()
                .find(|s| s.id == wanted)
                .ok_or_else(|| {
                    coded(
                        ErrorCode::NotFound,
                        "session id not found in launched project",
                    )
                })?;
            Session::read(&info.path)?.fork(self.layout)?
        };
        let workspace = self.agent.prepare_session_workspace(&session)?;
        stop_owned_tasks(&mut self.agent, &mut self.ui);
        drop_host_tools(&mut self.agent, &self.worker_host, &self.worker_uris);
        let next = ParkedSession::fresh(&self.agent, session);
        activate_session(
            &mut self.agent,
            next,
            workspace,
            &mut self.parked,
            self.current,
        );
        self.agent.set_plan_mode(false);
        self.current = true;
        self.publish_activation();
        Ok(json!({"session_id":self.agent.session().id(),"plan_mode":self.agent.plan_mode()}))
    }

    /// Native `fork_session`: forks the active session (or another session of this project named by
    /// `session_id`) into a new session and switches to it, as `resume` switches.
    fn fork_native(&mut self, params: &Value) -> Result<Value> {
        let current = self.agent.session().id().to_owned();
        let wanted = match params.get("session_id").filter(|value| !value.is_null()) {
            Some(value) => value
                .as_str()
                .ok_or_else(|| coded(ErrorCode::InvalidParams, "session_id must be a string"))?
                .to_owned(),
            None => current.clone(),
        };
        self.agent
            .gate_session_change(
                "session_before_branch",
                json!({"reason":"fork","source_session_id":wanted}),
            )
            .map_err(|error| coded(ErrorCode::Refused, error))?;
        self.agent
            .gate_session_change(
                "session_before_switch",
                json!({"reason":"fork","source_session_id":wanted}),
            )
            .map_err(|error| coded(ErrorCode::Refused, error))?;
        let session = if wanted == current {
            self.agent.session().fork(self.layout)?
        } else {
            let info = Session::find_prefix(self.layout, &wanted)?
                .into_iter()
                .find(|s| s.id == wanted)
                .ok_or_else(|| {
                    coded(
                        ErrorCode::NotFound,
                        "session id not found in launched project",
                    )
                })?;
            Session::read(&info.path)?.fork(self.layout)?
        };
        let workspace = self.agent.prepare_session_workspace(&session)?;
        stop_owned_tasks(&mut self.agent, &mut self.ui);
        drop_host_tools(&mut self.agent, &self.worker_host, &self.worker_uris);
        self.agent.swap_session_prepared(session, workspace);
        self.agent.set_plan_mode(false);
        self.publish_activation();
        Ok(
            json!({"session_id":self.agent.session().id(),"forked_from":wanted,"plan_mode":self.agent.plan_mode()}),
        )
    }

    fn close_session(&mut self, params: &Value) -> Result<Value> {
        let wanted = params["session_id"]
            .as_str()
            .context("session_id required")?;
        if self.current && self.agent.session().id() == wanted {
            self.agent
                .gate_session_change("session_before_switch", json!({"reason":"close"}))
                .map_err(anyhow::Error::msg)?;
            let session = Session::ephemeral();
            let workspace = self.agent.prepare_session_workspace(&session)?;
            stop_owned_tasks(&mut self.agent, &mut self.ui);
            drop_host_tools(&mut self.agent, &self.worker_host, &self.worker_uris);
            let tools = self.agent.fresh_session_tools();
            self.agent.replace_session_tools(tools);
            self.agent.swap_session_prepared(session, workspace);
            self.agent.set_plan_mode(false);
            self.current = false;
        } else {
            self.parked.remove(wanted).context("session is not open")?;
        }
        Ok(json!({}))
    }

    fn list_sessions(&self, params: &Value) -> Result<Value> {
        let offset = match params["cursor"].as_str() {
            Some(cursor) => cursor.parse::<usize>().context("invalid session cursor")?,
            None => 0,
        };
        // One lookahead row tells whether a next page exists without loading the whole history.
        let sessions = Session::list(self.layout, offset.saturating_add(101))?;
        anyhow::ensure!(offset <= sessions.len(), "session cursor is past the end");
        let page: Vec<_> = sessions
            .iter()
            .skip(offset)
            .take(100)
            .map(|s| json!({"sessionId":s.id,"cwd":self.layout.project_root,"title":s.title}))
            .collect();
        let next = offset + page.len();
        let mut result = json!({"sessions":page});
        if next < sessions.len() {
            result["nextCursor"] = json!(next.to_string());
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod research_tests;

/// `ready.media_input` / send results: native audio and video the active route accepts.
fn media_input_json(input: crate::llm::media::MediaInput) -> Value {
    json!({"audio":input.audio,"video":input.video})
}
