//! Session lifecycle transitions owned by the RPC actor: parking, switching, creating,
//! moving, resuming, forking, closing, and listing sessions.
use super::*;

/// Keep each parked session's execution surface and mode together. Removing a session
/// cannot leave independently keyed tools or mode state behind.
pub(super) struct ParkedSession {
    pub(super) session: Session,
    pub(super) tools: crate::tools::integrations::ext::Registry,
    pub(super) plan: bool,
}

/// `new_session` params: what the new session keeps from the one it is started from. The source may
/// be open in another worker of this project, so live-only state (approval, plan mode) is explicit.
#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct NewSessionParams {
    /// Session whose model and reasoning choice the new one keeps.
    keep_from: Option<String>,
    /// Also keep that session's added folders.
    keep_folders: bool,
    plan_mode: bool,
    approval: Option<crate::config::types::Approval>,
}

impl ParkedSession {
    pub(super) fn fresh(agent: &Agent<'_>, session: Session) -> Self {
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

impl ActorRuntime<'_> {
    /// Validate a project move before the relocation owner can publish the destination journal.
    pub(super) fn move_session(&mut self, params: &Value) -> Result<Config> {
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

    /// Implicit ACP selection is a real session switch, including for query requests.
    pub(super) fn activate_parked(&mut self, wanted: &str) -> Result<()> {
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

    pub(super) fn publish_activation(&mut self) {
        if !self.acp {
            voice_stream::end_session_audio(&self.worker_live, self.worker_out);
        }
        self.worker_out.emit(json!({
            "event": "active_session",
            "session_id": self.agent.session().id(),
            "model": self.agent.effective_config().model,
            "image_input": self.agent.accepts_image_input(),
            "media_input": media_input_json(self.agent.accepts_media_input()),
            "session_review": self.agent.session_review_report(),
        }));
        self.ui.todo(self.agent.todo());
    }

    fn session_setup(
        &self,
        params: &NewSessionParams,
    ) -> Result<crate::agent::base::session_setup::SessionSetup> {
        let Some(id) = params.keep_from.as_deref() else {
            if params.keep_folders {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "keep_folders requires keep_from",
                ));
            }
            return Ok(Default::default());
        };
        if self.agent.session().id() == id {
            return Ok(self.agent.setup_for_new_session(params.keep_folders));
        }
        let source = Session::read_exact(self.layout, id)?.ok_or_else(|| {
            coded(
                ErrorCode::NotFound,
                "the session to keep settings from was not found",
            )
        })?;
        Ok(crate::agent::base::session_setup::SessionSetup::of(
            &source,
            params.keep_folders,
        ))
    }

    pub(super) fn new_session(&mut self, params: &Value) -> Result<Value> {
        // ACP hosts choose each session's model themselves and send their own params.
        let params: NewSessionParams = if self.acp {
            Default::default()
        } else {
            super::super::decode_params_or_empty(params)?
        };
        let setup = self.session_setup(&params)?;
        self.agent
            .gate_session_change("session_before_switch", json!({"reason":"new"}))
            .map_err(anyhow::Error::msg)?;
        let mut session = Session::create(
            self.layout,
            SessionMeta {
                model: setup.model_name().unwrap_or(&self.config.model).to_owned(),
            },
        )?;
        setup.install(&mut session)?;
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
            self.agent.set_plan_mode(params.plan_mode);
            if let Some(approval) = params.approval {
                self.agent.set_approval(approval);
            }
        }
        self.publish_activation();
        Ok(json!({"session_id":self.agent.session().id(),"plan_mode":self.agent.plan_mode()}))
    }

    pub(super) fn resume(&mut self, params: &Value) -> Result<Value> {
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
            let target = super::super::sessions::unique_prefix(self.layout, wanted)?;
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

    pub(super) fn fork_before(&self, params: &Value) -> Result<Value> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            workspace_root: String,
            session_id: String,
            prompt: String,
            occurrence: usize,
            matches: usize,
        }
        let args: Request = crate::rpc::decode_params(params)?;
        let session = self.agent.session();
        if args.workspace_root.is_empty()
            || args.session_id.is_empty()
            || args.occurrence == 0
            || args.occurrence > args.matches
        {
            return Err(coded(
                ErrorCode::InvalidParams,
                "invalid workspace, session or prompt occurrence",
            ));
        }
        self.require_fork_source(&args.workspace_root, &args.session_id, "fork_before")?;
        let copy = session
            .fork_before_prompt(self.layout, args.occurrence, args.matches, |message| {
                let content = &message["content"];
                match content {
                    Value::String(text) => text == &args.prompt,
                    Value::Array(parts) => parts
                        .iter()
                        .filter(|part| part["type"] == "text")
                        .filter_map(|part| part["text"].as_str())
                        .flat_map(str::bytes)
                        .eq(args.prompt.bytes()),
                    _ => args.prompt.is_empty(),
                }
            })?
            .ok_or_else(|| {
                coded(
                    ErrorCode::Conflict,
                    "the saved conversation does not match the displayed prompts",
                )
            })?;
        Ok(json!({"session_id":copy.id(),"forked_from":session.id()}))
    }

    fn require_fork_source(&self, root: &str, id: &str, reason: &str) -> Result<()> {
        let session = self.agent.session();
        if self.layout.project_root.to_str() != Some(root) || session.id() != id {
            return Err(coded(
                ErrorCode::Conflict,
                "workspace or session is not active",
            ));
        }
        if !session.owns_journal() || crate::collab::room::is_guest() {
            return Err(coded(
                ErrorCode::Refused,
                "forking requires a locally owned journal",
            ));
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
                "wait for local child workers before forking",
            ));
        }
        self.agent
            .gate_session_change(
                "session_before_branch",
                json!({"reason":reason,"source_session_id":session.id()}),
            )
            .map_err(|error| coded(ErrorCode::Refused, error))?;
        Ok(())
    }

    /// Unlike `/wt create`, this never relocates the source or cleans either checkout.
    pub(super) fn fork_worktree(&self, params: &Value) -> Result<Value> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            workspace_root: String,
            session_id: String,
            confirm: bool,
        }
        let args: Request = crate::rpc::decode_params(params)?;
        if !args.confirm {
            return Err(coded(
                ErrorCode::Refused,
                "confirm creation of a sibling Git worktree",
            ));
        }
        if !self.agent.session().additional_dirs().is_empty() {
            return Err(coded(
                ErrorCode::Refused,
                "remove additional workspace roots before creating an isolated fork",
            ));
        }
        self.require_fork_source(&args.workspace_root, &args.session_id, "fork_worktree")?;
        self.create_worktree_copy()
            .map_err(|error| coded(ErrorCode::Refused, format!("{error:#}")))
    }

    fn create_worktree_copy(&self) -> Result<Value> {
        use crate::tools::vcs::git;
        let root = &self.layout.project_root;
        let top = git::repo_toplevel(root).map_err(anyhow::Error::msg)?;
        anyhow::ensure!(
            top.canonicalize()? == *root,
            "open the Git repository root first"
        );
        git::check_worktree_source(root).map_err(anyhow::Error::msg)?;
        // A project inside Dial's private storage cannot be opened. Allocate a sibling
        // exclusively and relinquish automatic cleanup before Git can register it.
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let dir = builder
            .prefix("dial-fork-")
            .tempdir_in(root.parent().context("no parent directory")?)?;
        let layout = Layout::with_user_dir(dir.path(), self.layout.user_dir.clone())?;
        layout.ensure_project_outside_storage()?;
        let branch = dir
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid checkout name")?
            .to_owned();
        let path = dir.keep();
        let copy = (|| -> Result<Session> {
            git::worktree_add_clean(root, &path, &branch).map_err(anyhow::Error::msg)?;
            self.agent.session().fork(&layout)
        })()
        .with_context(|| {
            format!(
                "worktree fork incomplete; inspect {} and branch {branch}",
                path.display()
            )
        })?;
        Ok(json!({
            "session_id": copy.id(),
            "forked_from": self.agent.session().id(),
            "workspace_root": path,
            "branch": branch,
        }))
    }

    pub(super) fn fork_session(&mut self, params: &Value) -> Result<Value> {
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
    pub(super) fn fork_native(&mut self, params: &Value) -> Result<Value> {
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
        let session = if let Some(journal) = params.get("source_journal") {
            let journal: crate::storage::session::ForkJournal =
                serde_json::from_value(journal.clone())
                    .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
            journal
                .fork(self.layout, &wanted, self.agent.session())
                .map_err(|error| coded(ErrorCode::Refused, error))?
        } else if wanted == current {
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

    pub(super) fn close_session(&mut self, params: &Value) -> Result<Value> {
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

    pub(super) fn list_sessions(&self, params: &Value) -> Result<Value> {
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
