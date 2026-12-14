//! Identities are Desktop-owned RPC host tools. The engine's ordinary tool approval runs
//! before forwarding a call here; approval never overrides the persisted Desktop lock.

use super::selection::{self, Selection};
use super::{DocPatch, LinkPatch, MetaPatch, Store, changed};
use crate::engine::{Engine, Update};
use dial_client::Message;
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Listener, Manager};

const TOOL: &str = "identity_manage";
const DELETE_TOOL: &str = "identity_delete";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List,
    Get {
        id: String,
    },
    Create {
        name: String,
        description: Option<String>,
        icon: Option<String>,
        accent: Option<String>,
    },
    Update {
        id: String,
        patch: MetaPatch,
    },
    Duplicate {
        id: String,
    },
    Delete {
        id: String,
    },
    AddFile {
        id: String,
        name: String,
        content: String,
        note: Option<String>,
        base64: Option<bool>,
    },
    UpdateFile {
        id: String,
        file_id: String,
        note: String,
    },
    RemoveFile {
        id: String,
        file_id: String,
    },
    AddLink {
        id: String,
        url: String,
        title: Option<String>,
        usage: Option<String>,
    },
    UpdateLink {
        id: String,
        link_id: String,
        patch: LinkPatch,
    },
    RemoveLink {
        id: String,
        link_id: String,
    },
    AddDoc {
        id: String,
        title: String,
        content: String,
        topic: Option<String>,
    },
    UpdateDoc {
        id: String,
        doc_id: String,
        patch: DocPatch,
    },
    RemoveDoc {
        id: String,
        doc_id: String,
    },
    #[serde(rename = "save_action")]
    SaveShortcut {
        id: String,
        action_id: Option<String>,
        name: String,
        prompt: String,
    },
    #[serde(rename = "remove_action")]
    RemoveShortcut {
        id: String,
        action_id: String,
    },
    Switch {
        id: String,
    },
    UseDefault,
}

fn registration() -> Value {
    let string = json!({"type":"string"});
    let patch = json!({"type":"object","additionalProperties":false,"properties":{
        "name":string, "description":string, "accent":string, "icon":string, "agentsMd":string,
        "addressName":{"type":"string","description":"Name used in chat and voice; empty uses the display title (name)."},
        "url":string, "title":string, "usage":string, "topic":string, "content":string, "enabled":{"type":"boolean"}
    }});
    let parameters = json!({
            "type":"object", "required":["action"], "additionalProperties":false,
            "properties": {
                "action":{"enum":["list","get","create","update","duplicate","add_file","update_file","remove_file","add_link","update_link","remove_link","add_doc","update_doc","remove_doc","save_action","remove_action","switch","use_default"]},
                "id":string, "name":string, "description":string, "accent":string, "icon":string,
                "file_id":string, "link_id":string, "doc_id":string,
                "action_id":string, "prompt":string,
                "content":{"type":"string","description":"Inline file bytes as UTF-8 (or base64 if set), or documentation text. No local paths."},
                "base64":{"type":"boolean"}, "note":string, "url":string, "title":string, "usage":string, "topic":string,
                "patch":patch
            }
    });
    json!({"tools":[{
        "name": TOOL,
        "description": "Manage reusable Dial Desktop Identities after approval. Mutations and chat switching also require unlocked agent access. Use list/get for metadata and action IDs. save_action takes id, name, prompt and optional action_id to edit a manual action. Only users can configure automatic actions. Edits to identities selected in other chats are refused. Switch/use_default applies to this chat, starting with its next request.",
        "parameters": parameters
    }, {
        "name": DELETE_TOOL,
        "description": "Permanently delete one Dial Desktop Identity and all its resources. Use ONLY when the user explicitly asks to delete this exact Identity. Requires approval and unlocked agent access. Identities selected in other chats cannot be deleted by agents.",
        "parameters":{"type":"object","required":["id"],"additionalProperties":false,"properties":{"id":string}}
    }]})
}

/// Returns the registration reply so prompts can wait until the engine has applied it.
pub(crate) fn register(engine: &Engine) -> Option<crate::engine::RpcReply> {
    // An older engine will report Unsupported through the normal RPC request path.
    engine.rpc("set_host_tools", registration()).ok()
}

#[derive(Debug)]
struct Effect {
    output: Value,
    identity: Option<String>,
    deleted: bool,
    selected: bool,
}

impl Effect {
    fn read(output: Value) -> Self {
        Self {
            output,
            identity: None,
            deleted: false,
            selected: false,
        }
    }
    fn change(id: String, output: Value) -> Self {
        Self {
            identity: Some(id),
            ..Self::read(output)
        }
    }
}

impl Action {
    fn edit_target(&self) -> Option<&str> {
        match self {
            Self::Update { id, .. }
            | Self::Delete { id }
            | Self::AddFile { id, .. }
            | Self::UpdateFile { id, .. }
            | Self::RemoveFile { id, .. }
            | Self::AddLink { id, .. }
            | Self::UpdateLink { id, .. }
            | Self::RemoveLink { id, .. }
            | Self::AddDoc { id, .. }
            | Self::UpdateDoc { id, .. }
            | Self::RemoveDoc { id, .. }
            | Self::SaveShortcut { id, .. }
            | Self::RemoveShortcut { id, .. } => Some(id),
            _ => None,
        }
    }
}

fn check_edit_target(prefs: &selection::Preferences, scope: &str, id: &str) -> Result<(), String> {
    if prefs
        .selections
        .iter()
        .any(|(key, selected)| key != scope && selected.id.as_deref() == Some(id))
    {
        return Err("This Identity is selected in another chat. Duplicate it or ask the user to make the change in Desktop.".into());
    }
    Ok(())
}

fn call(
    store: &Store,
    root: &str,
    session: &str,
    tool: &str,
    mut arguments: Value,
) -> Result<Effect, String> {
    // Delete has its own approving tool name; it cannot be smuggled through the manage tool.
    if tool == DELETE_TOOL {
        let fields = arguments
            .as_object_mut()
            .ok_or("Expected Identity delete arguments")?;
        if fields.len() != 1 || !fields.contains_key("id") {
            return Err("Expected only the Identity id to delete".into());
        }
        fields.insert("action".into(), json!("delete"));
    } else if tool != TOOL || arguments["action"] == "delete" {
        return Err(
            "Use the specifically approved identity_delete tool to delete an Identity".into(),
        );
    }
    let action: Action = serde_json::from_value(arguments)
        .map_err(|e| format!("Invalid Identity arguments: {e}"))?;
    if matches!(action, Action::List) {
        return Ok(Effect::read(json!(store.list()?)));
    }
    if let Action::Get { id } = action {
        let full = store.get(&id)?;
        return Ok(Effect::read(
            json!({"identity": full.def, "agentsMd": full.agents_md}),
        ));
    }
    let scope = selection::key(root, session)?;
    store.edit_preferences(|prefs| {
        if prefs.agent_locked {
            return Err(selection::LOCKED.into());
        }
        if let Some(id) = action.edit_target() {
            check_edit_target(prefs, &scope, id)?;
        }
        // The same store methods enforce user-facing validation and publish attribution with each
        // Identity's own metadata. This actor is private to the locked transaction.
        let actor = Store {
            root: store.root.clone(),
            lock: store.lock.clone(),
            agent: true,
        };
        match action {
            Action::List | Action::Get { .. } => unreachable!("handled above"),
            Action::Create {
                name,
                description,
                icon,
                accent,
            } => {
                let full = actor.create(
                    &name,
                    description.as_deref(),
                    icon.as_deref(),
                    accent.as_deref(),
                )?;
                Ok(Effect::change(
                    full.def.id.clone(),
                    json!({"created": full.def.id}),
                ))
            }
            Action::Update { id, patch } => {
                actor.update_meta(&id, patch)?;
                Ok(Effect::change(id.clone(), json!({"updated": id})))
            }
            Action::Duplicate { id } => {
                let copy = actor.duplicate(&id)?;
                Ok(Effect::change(
                    copy.def.id.clone(),
                    json!({"created": copy.def.id}),
                ))
            }
            Action::Delete { id } => {
                actor.validate_selection(Some(&id))?;
                actor.delete(&id)?;
                prefs.clear_identity(&id, true);
                Ok(Effect {
                    deleted: true,
                    selected: true,
                    ..Effect::change(id.clone(), json!({"deleted": id}))
                })
            }
            Action::AddFile {
                id,
                name,
                content,
                note,
                base64,
            } => {
                // Do not grant an unsandboxed Desktop file read to a model-provided path.
                let data = if base64.unwrap_or(false) {
                    use base64::Engine as _;
                    base64::engine::general_purpose::STANDARD
                        .decode(&content)
                        .map_err(|_| "Invalid base64 Identity file")?
                } else {
                    content.into_bytes()
                };
                let file = actor.import_file_bytes(&id, &name, &data, note.as_deref())?;
                Ok(Effect::change(id, json!({"addedFile":file.id})))
            }
            Action::UpdateFile { id, file_id, note } => {
                actor.update_file_note(&id, &file_id, &note)?;
                Ok(Effect::change(id, json!({"updatedFile": file_id})))
            }
            Action::RemoveFile { id, file_id } => {
                actor.remove_file(&id, &file_id)?;
                Ok(Effect::change(id, json!({"removedFile": file_id})))
            }
            Action::AddLink {
                id,
                url,
                title,
                usage,
            } => {
                let link = actor.add_link(&id, &url, title.as_deref(), usage.as_deref())?;
                Ok(Effect::change(id, json!({"addedLink": link.meta.id})))
            }
            Action::UpdateLink { id, link_id, patch } => {
                actor.update_link(&id, &link_id, patch)?;
                Ok(Effect::change(id, json!({"updatedLink": link_id})))
            }
            Action::RemoveLink { id, link_id } => {
                actor.remove_link(&id, &link_id)?;
                Ok(Effect::change(id, json!({"removedLink": link_id})))
            }
            Action::AddDoc {
                id,
                title,
                content,
                topic,
            } => {
                let doc = actor.add_doc(&id, &title, topic.as_deref(), &content)?;
                Ok(Effect::change(id, json!({"addedDoc": doc.meta.id})))
            }
            Action::UpdateDoc { id, doc_id, patch } => {
                actor.update_doc(&id, &doc_id, patch)?;
                Ok(Effect::change(id, json!({"updatedDoc": doc_id})))
            }
            Action::RemoveDoc { id, doc_id } => {
                actor.remove_doc(&id, &doc_id)?;
                Ok(Effect::change(id, json!({"removedDoc": doc_id})))
            }
            Action::SaveShortcut {
                id,
                action_id,
                name,
                prompt,
            } => {
                let action = actor.save_action(
                    &id,
                    action_id.as_deref(),
                    super::ActionDraft {
                        name,
                        prompt,
                        on_load: false,
                        every_minutes: None,
                        scheduled_at: None,
                    },
                )?;
                Ok(Effect::change(id, json!({"savedAction": action.id})))
            }
            Action::RemoveShortcut { id, action_id } => {
                actor.remove_action(&id, &action_id)?;
                Ok(Effect::change(id, json!({"removedAction": action_id})))
            }
            Action::Switch { .. } | Action::UseDefault => {
                let id = if let Action::Switch { id } = action {
                    Some(id)
                } else {
                    None
                };
                store.validate_selection(id.as_deref())?;
                let effect = Effect {
                    selected: true,
                    ..Effect::read(json!({"selected": id, "applies": "next request"}))
                };
                prefs.selections.insert(
                    scope,
                    Selection {
                        id,
                        changed_by_agent: true,
                    },
                );
                Ok(effect)
            }
        }
    })
}

/// Only the event from the calling tab may switch its Identity. The tool takes no destination.
pub(crate) fn handle(app: &AppHandle, tab: &crate::tabs::Tab, root: &str, update: &Update) {
    let Some(engine) = tab.engine.as_ref() else {
        return;
    };
    let Update::Message(Message::Event(event)) = update else {
        return;
    };
    if event.kind != "host_tool_call" {
        return;
    }
    let Some(tool @ (TOOL | DELETE_TOOL)) = event.body["tool"].as_str() else {
        return;
    };
    let Some(call_id) = event.body["call_id"].as_str() else {
        return;
    };
    let Some(session) = tab
        .session()
        .filter(|session| event.session_id() == Some(*session))
    else {
        reply(
            app,
            engine,
            call_id,
            Err("The calling chat is no longer available".into()),
        );
        return;
    };
    let args = event.body["arguments"].clone();
    let store = app.state::<Store>();
    if tool != DELETE_TOOL {
        reply(
            app,
            engine,
            call_id,
            call(&store, root, session, tool, args),
        );
        return;
    }

    // Broad engine permissions can allow forwarding without an interactive approval.
    // Destruction always needs an explicit user decision for this Identity.
    let preflight = (|| {
        let prefs = store.preferences(None)?;
        if prefs.agent_locked {
            return Err(selection::LOCKED.into());
        }
        let id = args["id"]
            .as_str()
            .ok_or("Expected the Identity id to delete")?;
        let scope = selection::key(root, session)?;
        check_edit_target(&prefs, &scope, id)?;
        Ok(store.get(id)?.def)
    })();
    let def = match preflight {
        Ok(def) => def,
        Err(error) => {
            reply(app, engine, call_id, Err(error));
            return;
        }
    };
    let (root, session, call_id, tab_id) = (
        root.to_owned(),
        session.to_owned(),
        call_id.to_owned(),
        tab.id,
    );
    let started = std::time::Instant::now();
    let callback_app = app.clone();
    // Only the main webview gets this single-use reply address. The engine cannot
    // supply an answer through the tool arguments or reuse a previous approval.
    let response = format!("identity-delete-reply-{:032x}", rand::random::<u128>());
    let (tx, rx) = std::sync::mpsc::channel();
    let listener = app.once(response.clone(), move |event| {
        let _ = tx.send(event.payload() == "true");
    });
    if app
        .emit_to(
            tauri::EventTarget::webview("main"),
            "identity-delete-request",
            json!({ "name": def.name, "id": def.id, "reply": response }),
        )
        .is_err()
    {
        app.unlisten(listener);
        reply(
            app,
            engine,
            &call_id,
            Err("Could not show Identity deletion confirmation".into()),
        );
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let ok = rx
            .recv_timeout(std::time::Duration::from_secs(55))
            .unwrap_or(false);
        callback_app.unlisten(listener);
        // The protocol's default host-tool timeout is 60 seconds. Do not act on a late click.
        if started.elapsed() >= std::time::Duration::from_secs(55) {
            return;
        }
        crate::app::with_running_identity_chat(&callback_app, &root, tab_id, &session, |engine| {
            let store = callback_app.state::<Store>();
            let result = if !ok {
                Err("The user did not confirm Identity deletion".into())
            } else if !store.get(&def.id).is_ok_and(|current| current.def == def) {
                Err("The Identity changed during confirmation; it was not deleted".into())
            } else {
                call(&store, &root, &session, DELETE_TOOL, args)
            };
            reply(&callback_app, engine, &call_id, result);
        });
    });
}

fn reply(app: &AppHandle, engine: &Engine, call_id: &str, result: Result<Effect, String>) {
    let (output, is_error) = match result {
        Ok(effect) => {
            if effect.deleted {
                changed(app, None);
            } else if let Some(id) = effect.identity {
                changed(app, Some(&id));
            }
            if effect.selected {
                let _ = app.emit(selection::CHANGED, ());
            }
            (effect.output.to_string(), false)
        }
        Err(message) => (message, true),
    };
    let _ = engine.rpc(
        "host_tool_result",
        json!({"call_id":call_id,"output":output,"is_error":is_error}),
    );
}

#[cfg(test)]
mod tests;
