//! Tauri UI commands for Identities. Every command is restricted to the main desktop webview.

use super::{
    DocPatch, IdentityDocFull, IdentityFile, IdentityFull, IdentityLinkFull, IdentitySummary,
    LinkPatch, MetaPatch, Store, changed, fetch,
};
use std::collections::BTreeMap;
use std::path::Path;
use tauri::{AppHandle, Emitter, Manager, State};

#[tauri::command]
pub fn identities_save_action(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    action_id: Option<String>,
    draft: super::ActionDraft,
) -> Result<super::actions::IdentityAction, String> {
    crate::app::main_only(&webview, "save an Identity action")?;
    let action = store.save_action(&id, action_id.as_deref(), draft)?;
    changed(&app, Some(&id));
    Ok(action)
}

#[tauri::command]
pub fn identities_remove_action(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    action_id: String,
) -> Result<(), String> {
    crate::app::main_only(&webview, "remove an Identity action")?;
    store.remove_action(&id, &action_id)?;
    changed(&app, Some(&id));
    Ok(())
}

#[tauri::command]
pub fn identities_list(
    webview: tauri::Webview,
    store: State<'_, Store>,
) -> Result<Vec<IdentitySummary>, String> {
    crate::app::main_only(&webview, "list identities")?;
    store.list()
}

#[tauri::command]
pub fn identities_preferences(
    webview: tauri::Webview,
    store: State<'_, Store>,
    legacy: Option<BTreeMap<String, String>>,
) -> Result<super::Preferences, String> {
    crate::app::main_only(&webview, "read Identity preferences")?;
    store.preferences(legacy)
}

#[tauri::command]
pub fn identities_set_agent_lock(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    locked: bool,
) -> Result<(), String> {
    crate::app::main_only(&webview, "change the Identity agent lock")?;
    store.set_agent_locked(locked)?;
    let _ = app.emit(super::selection::CHANGED, ());
    Ok(())
}

pub(crate) fn selection_changed(app: &AppHandle) {
    let _ = app.emit(super::selection::CHANGED, ());
}

#[tauri::command]
pub fn identities_get(
    webview: tauri::Webview,
    store: State<'_, Store>,
    id: String,
) -> Result<IdentityFull, String> {
    crate::app::main_only(&webview, "open identity")?;
    store.get(&id)
}

/// The Identity a turn is sent with and the resources it carries, for the answer's "Drew on" row.
#[tauri::command]
pub fn identities_turn_sources(
    webview: tauri::Webview,
    store: State<'_, Store>,
    id: String,
) -> Result<Option<super::TurnSources>, String> {
    crate::app::main_only(&webview, "read identity sources")?;
    Ok(store.turn_sources(&id))
}

/// Each link's text as the next turn sends it, for the link editor.
#[tauri::command]
pub fn identities_link_excerpts(
    webview: tauri::Webview,
    store: State<'_, Store>,
    id: String,
) -> Result<Vec<super::LinkExcerpt>, String> {
    crate::app::main_only(&webview, "read identity link excerpts")?;
    store.link_excerpts(&id)
}

#[tauri::command]
pub fn identities_create(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    name: String,
    description: Option<String>,
    icon: Option<String>,
    accent: Option<String>,
) -> Result<IdentityFull, String> {
    crate::app::main_only(&webview, "create identities")?;
    let full = store.create(
        &name,
        description.as_deref(),
        icon.as_deref(),
        accent.as_deref(),
    )?;
    changed(&app, Some(&full.def.id));
    Ok(full)
}

#[tauri::command]
pub fn identities_duplicate(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
) -> Result<IdentityFull, String> {
    crate::app::main_only(&webview, "duplicate identity")?;
    let full = store.duplicate(&id)?;
    changed(&app, Some(&full.def.id));
    Ok(full)
}

#[tauri::command]
pub async fn identities_export(
    webview: tauri::Webview,
    app: AppHandle,
    id: String,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;

    crate::app::main_only(&webview, "export an Identity")?;
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<Store>();
        store.identity_dir(&id)?;
        let Some(file) = app
            .dialog()
            .file()
            .set_title("Export Identity with all saved resources")
            .set_file_name(format!("dial-identity-{id}.zip"))
            .add_filter("ZIP archive", &["zip"])
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = file.into_path().map_err(|e| e.to_string())?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            return Err("Choose a .zip file".into());
        }
        store.export_zip(&id, &path)?;
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn identities_import(
    webview: tauri::Webview,
    app: AppHandle,
) -> Result<Option<IdentityFull>, String> {
    use tauri_plugin_dialog::DialogExt;

    crate::app::main_only(&webview, "import an Identity")?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .set_title("Import Identity from ZIP archive")
            .add_filter("ZIP archive", &["zip"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = file.into_path().map_err(|e| e.to_string())?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            return Err("Choose a .zip file".into());
        }
        let store = app.state::<Store>();
        let imported = store.import_zip(&path)?;
        changed(&app, Some(&imported.def.id));
        Ok(Some(imported))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn identities_update(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    patch: MetaPatch,
) -> Result<IdentityFull, String> {
    crate::app::main_only(&webview, "update identity")?;
    let name_changed = patch.name.is_some() || patch.address_name.is_some();
    let full = store.update_meta(&id, patch)?;
    if name_changed {
        crate::app::sync_live_identity_name(&app, &store, &id);
    }
    changed(&app, Some(&id));
    Ok(full)
}

#[tauri::command]
pub fn identities_delete(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
) -> Result<(), String> {
    crate::app::main_only(&webview, "delete identity")?;
    store.delete_for_user(&id)?;
    let _ = app.emit(super::selection::CHANGED, ());
    changed(&app, None);
    Ok(())
}

// Importing may read large files and wait for the store lock. Resolve the managed
// store on the blocking worker so no borrowed State needs to outlive the command.
async fn import_resource<T: Send + 'static>(
    app: AppHandle,
    id: String,
    import: impl FnOnce(&Store, &str) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let resource = import(&app.state::<Store>(), &id)?;
        changed(&app, Some(&id));
        Ok(resource)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn identities_import_agents_md(
    webview: tauri::Webview,
    app: AppHandle,
    id: String,
    path: String,
) -> Result<IdentityFull, String> {
    crate::app::main_only(&webview, "import AGENTS.md")?;
    import_resource(app, id, move |store, id| {
        store.import_agents_md(id, Path::new(&path))
    })
    .await
}

#[tauri::command]
pub async fn identities_add_file(
    webview: tauri::Webview,
    app: AppHandle,
    id: String,
    path: String,
    note: Option<String>,
) -> Result<IdentityFile, String> {
    crate::app::main_only(&webview, "add identity file")?;
    import_resource(app, id, move |store, id| {
        store.import_file(id, Path::new(&path), note.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn identities_add_file_data(
    webview: tauri::Webview,
    app: AppHandle,
    id: String,
    name: String,
    data: String,
    note: Option<String>,
) -> Result<IdentityFile, String> {
    crate::app::main_only(&webview, "add identity file")?;
    import_resource(app, id, move |store, id| {
        use base64::Engine as _;
        let data = data.trim();
        if data.len() > (super::MAX_FILE_BYTES as usize).div_ceil(3) * 4 {
            return Err("Files are limited to 64 MiB each".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "Could not decode uploaded file data".to_owned())?;
        store.import_file_bytes(id, &name, &bytes, note.as_deref())
    })
    .await
}

#[tauri::command]
pub fn identities_update_file(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    file_id: String,
    note: String,
) -> Result<IdentityFile, String> {
    crate::app::main_only(&webview, "update identity file")?;
    let file = store.update_file_note(&id, &file_id, &note)?;
    changed(&app, Some(&id));
    Ok(file)
}

#[tauri::command]
pub fn identities_remove_file(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    file_id: String,
) -> Result<(), String> {
    crate::app::main_only(&webview, "remove identity file")?;
    store.remove_file(&id, &file_id)?;
    changed(&app, Some(&id));
    Ok(())
}

#[tauri::command]
pub async fn identities_open_file(
    webview: tauri::Webview,
    store: State<'_, Store>,
    id: String,
    file_id: String,
) -> Result<(), String> {
    crate::app::main_only(&webview, "open identity file")?;
    let path = store.file_path(&id, &file_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        tauri_plugin_opener::open_path(&path, None::<&str>)
            .map_err(|e| format!("Could not open file: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn identities_add_link(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    url: String,
    title: Option<String>,
    usage: Option<String>,
    fetch_now: Option<bool>,
) -> Result<IdentityLinkFull, String> {
    crate::app::main_only(&webview, "add identity link")?;
    let created = store.add_link(&id, &url, title.as_deref(), usage.as_deref())?;
    changed(&app, Some(&id));
    if fetch_now.unwrap_or(true) {
        let link_id = created.meta.id.clone();
        let target_url = created.meta.url.clone();
        let fetched = tauri::async_runtime::spawn_blocking(move || fetch::fetch_url(&target_url))
            .await
            .map_err(|e| e.to_string())?;
        let updated = store.save_link_fetch(&id, &link_id, fetched)?;
        changed(&app, Some(&id));
        return Ok(updated);
    }
    Ok(created)
}

#[tauri::command]
pub async fn identities_fetch_link(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    link_id: String,
) -> Result<IdentityLinkFull, String> {
    crate::app::main_only(&webview, "fetch identity link")?;
    let target_url = store.link_url(&id, &link_id)?;
    let fetched = tauri::async_runtime::spawn_blocking(move || fetch::fetch_url(&target_url))
        .await
        .map_err(|e| e.to_string())?;
    let updated = store.save_link_fetch(&id, &link_id, fetched)?;
    changed(&app, Some(&id));
    Ok(updated)
}

#[tauri::command]
pub fn identities_update_link(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    link_id: String,
    patch: LinkPatch,
) -> Result<IdentityLinkFull, String> {
    crate::app::main_only(&webview, "update identity link")?;
    let updated = store.update_link(&id, &link_id, patch)?;
    changed(&app, Some(&id));
    Ok(updated)
}

#[tauri::command]
pub fn identities_remove_link(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    link_id: String,
) -> Result<(), String> {
    crate::app::main_only(&webview, "remove identity link")?;
    store.remove_link(&id, &link_id)?;
    changed(&app, Some(&id));
    Ok(())
}

#[tauri::command]
pub fn identities_add_doc(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    title: String,
    topic: Option<String>,
    content: String,
) -> Result<IdentityDocFull, String> {
    crate::app::main_only(&webview, "add identity documentation")?;
    let doc = store.add_doc(&id, &title, topic.as_deref(), &content)?;
    changed(&app, Some(&id));
    Ok(doc)
}

#[tauri::command]
pub async fn identities_import_doc(
    webview: tauri::Webview,
    app: AppHandle,
    id: String,
    path: String,
    topic: Option<String>,
) -> Result<IdentityDocFull, String> {
    crate::app::main_only(&webview, "import identity documentation")?;
    import_resource(app, id, move |store, id| {
        store.import_doc_file(id, Path::new(&path), topic.as_deref())
    })
    .await
}

#[tauri::command]
pub fn identities_update_doc(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    doc_id: String,
    patch: DocPatch,
) -> Result<IdentityDocFull, String> {
    crate::app::main_only(&webview, "update identity documentation")?;
    let doc = store.update_doc(&id, &doc_id, patch)?;
    changed(&app, Some(&id));
    Ok(doc)
}

#[tauri::command]
pub fn identities_remove_doc(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    doc_id: String,
) -> Result<(), String> {
    crate::app::main_only(&webview, "remove identity documentation")?;
    store.remove_doc(&id, &doc_id)?;
    changed(&app, Some(&id));
    Ok(())
}
