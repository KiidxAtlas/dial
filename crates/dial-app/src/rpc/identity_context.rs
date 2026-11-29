//! Active Identity persona attached by a client (such as Dial Desktop) to a turn request.
//!
//! Carries the user-selected Identity's metadata, `AGENTS.md` alignment instructions, attached
//! resource file references, internalized site links, and stack/project documentation.

use dial_agent::agent::{IdentityContext, IdentityDocRef, IdentityFileRef, IdentityLinkRef};
use serde_json::Value;
use std::path::PathBuf;

const MAX_ID_BYTES: usize = 64;
const MAX_NAME_BYTES: usize = 120;
const MAX_DESCRIPTION_BYTES: usize = 1024;
const MAX_AGENTS_MD_BYTES: usize = 64 * 1024;
const MAX_PATH_BYTES: usize = 1024;
const MAX_KIND_BYTES: usize = 32;
const MAX_NOTE_BYTES: usize = 1024;
const MAX_EXCERPT_BYTES: usize = 16 * 1024;
const MAX_URL_BYTES: usize = 2048;
const MAX_TITLE_BYTES: usize = 256;
const MAX_TOPIC_BYTES: usize = 128;
const MAX_ITEM_CONTENT_BYTES: usize = 32 * 1024;
const MAX_ITEMS_PER_GROUP: usize = 32;
const MAX_TOTAL_TEXT_BYTES: usize = 256 * 1024;

/// Parse and bound optional `params.identity_context`. Absent or `null` returns `Ok(None)`.
pub(crate) fn parse(params: &Value) -> Result<Option<IdentityContext>, String> {
    let Some(raw) = params.get("identity_context") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(obj) = raw.as_object() else {
        return Err("identity_context must be an object or null".to_owned());
    };
    let id = parse_required_string(obj.get("id"), "id", MAX_ID_BYTES)?;
    if !valid_id(&id) {
        return Err("identity_context.id must contain only [a-z0-9-]".to_owned());
    }
    let name = parse_required_string(obj.get("name"), "name", MAX_NAME_BYTES)?;
    let description =
        parse_opt_string(obj.get("description"), "description", MAX_DESCRIPTION_BYTES)?;
    let agents_md = parse_opt_string(obj.get("agents_md"), "agents_md", MAX_AGENTS_MD_BYTES)?;
    let resources_dir =
        parse_opt_string(obj.get("resources_dir"), "resources_dir", MAX_PATH_BYTES)?
            .map(PathBuf::from);
    if let Some(dir) = resources_dir.as_ref()
        && !dir.is_absolute()
    {
        return Err("identity_context.resources_dir must be an absolute path".to_owned());
    }

    let mut total_bytes =
        agents_md.as_ref().map_or(0, String::len) + description.as_ref().map_or(0, String::len);
    let files = parse_files(obj.get("files"), &mut total_bytes)?;
    let links = parse_links(obj.get("links"), &mut total_bytes)?;
    let docs = parse_docs(obj.get("docs"), &mut total_bytes)?;
    if total_bytes > MAX_TOTAL_TEXT_BYTES {
        return Err(format!(
            "identity_context exceeds combined {MAX_TOTAL_TEXT_BYTES} byte limit"
        ));
    }

    Ok(Some(IdentityContext {
        id,
        name,
        description,
        agents_md,
        resources_dir,
        files,
        links,
        docs,
    }))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn parse_required_string(
    value: Option<&Value>,
    field: &str,
    max_bytes: usize,
) -> Result<String, String> {
    parse_opt_string(value, field, max_bytes)?
        .ok_or_else(|| format!("identity_context.{field} must be a non-empty string"))
}

fn parse_opt_string(
    value: Option<&Value>,
    field: &str,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.len() > max_bytes {
                return Err(format!(
                    "identity_context.{field} exceeds {max_bytes} bytes"
                ));
            }
            Ok(Some(trimmed.to_owned()))
        }
        Some(_) => Err(format!("identity_context.{field} must be a string")),
    }
}

fn parse_files(
    value: Option<&Value>,
    total_bytes: &mut usize,
) -> Result<Vec<IdentityFileRef>, String> {
    let Some(raw) = value else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = raw.as_array() else {
        return Err("identity_context.files must be an array".to_owned());
    };
    if items.len() > MAX_ITEMS_PER_GROUP {
        return Err(format!(
            "identity_context.files may contain at most {MAX_ITEMS_PER_GROUP} entries"
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(format!("identity_context.files[{idx}] must be an object"));
        };
        let name = parse_required_string(obj.get("name"), "files[].name", MAX_TITLE_BYTES)?;
        let path = parse_required_string(obj.get("path"), "files[].path", MAX_PATH_BYTES)?;
        let kind = parse_opt_string(obj.get("kind"), "files[].kind", MAX_KIND_BYTES)?;
        let note = parse_opt_string(obj.get("note"), "files[].note", MAX_NOTE_BYTES)?;
        let excerpt = parse_opt_string(obj.get("excerpt"), "files[].excerpt", MAX_EXCERPT_BYTES)?;
        *total_bytes +=
            note.as_ref().map_or(0, String::len) + excerpt.as_ref().map_or(0, String::len);
        out.push(IdentityFileRef {
            name,
            path,
            kind,
            note,
            excerpt,
        });
    }
    Ok(out)
}

fn parse_links(
    value: Option<&Value>,
    total_bytes: &mut usize,
) -> Result<Vec<IdentityLinkRef>, String> {
    let Some(raw) = value else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = raw.as_array() else {
        return Err("identity_context.links must be an array".to_owned());
    };
    if items.len() > MAX_ITEMS_PER_GROUP {
        return Err(format!(
            "identity_context.links may contain at most {MAX_ITEMS_PER_GROUP} entries"
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(format!("identity_context.links[{idx}] must be an object"));
        };
        let url = parse_required_string(obj.get("url"), "links[].url", MAX_URL_BYTES)?;
        let title = parse_opt_string(obj.get("title"), "links[].title", MAX_TITLE_BYTES)?;
        let usage = parse_opt_string(obj.get("usage"), "links[].usage", MAX_NOTE_BYTES)?;
        let content = parse_opt_string(
            obj.get("content"),
            "links[].content",
            MAX_ITEM_CONTENT_BYTES,
        )?;
        let cache_path =
            parse_opt_string(obj.get("cache_path"), "links[].cache_path", MAX_PATH_BYTES)?;
        *total_bytes +=
            usage.as_ref().map_or(0, String::len) + content.as_ref().map_or(0, String::len);
        out.push(IdentityLinkRef {
            url,
            title,
            usage,
            content,
            cache_path,
        });
    }
    Ok(out)
}

fn parse_docs(
    value: Option<&Value>,
    total_bytes: &mut usize,
) -> Result<Vec<IdentityDocRef>, String> {
    let Some(raw) = value else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = raw.as_array() else {
        return Err("identity_context.docs must be an array".to_owned());
    };
    if items.len() > MAX_ITEMS_PER_GROUP {
        return Err(format!(
            "identity_context.docs may contain at most {MAX_ITEMS_PER_GROUP} entries"
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(format!("identity_context.docs[{idx}] must be an object"));
        };
        let title = parse_required_string(obj.get("title"), "docs[].title", MAX_TITLE_BYTES)?;
        let topic = parse_opt_string(obj.get("topic"), "docs[].topic", MAX_TOPIC_BYTES)?;
        let content =
            parse_opt_string(obj.get("content"), "docs[].content", MAX_ITEM_CONTENT_BYTES)?
                .unwrap_or_default();
        let cache_path =
            parse_opt_string(obj.get("cache_path"), "docs[].cache_path", MAX_PATH_BYTES)?;
        *total_bytes += content.len();
        out.push(IdentityDocRef {
            title,
            topic,
            content,
            cache_path,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn absent_or_null_returns_none() {
        assert_eq!(parse(&json!({})).unwrap(), None);
        assert_eq!(parse(&json!({"identity_context": null})).unwrap(), None);
    }

    #[test]
    fn parses_full_identity_payload() {
        let params = json!({
            "identity_context": {
                "id": "vue-lead",
                "name": "Vue Lead",
                "description": "Owns UI craft",
                "agents_md": "Keep components small.",
                "resources_dir": "/tmp/identities/vue-lead",
                "files": [{
                    "name": "handbook.pdf",
                    "path": "/tmp/identities/vue-lead/files/handbook.pdf",
                    "kind": "pdf",
                    "note": "Design tokens"
                }],
                "links": [{
                    "url": "https://vuejs.org",
                    "title": "Vue Docs",
                    "usage": "Use script setup",
                    "content": "Composition API overview"
                }],
                "docs": [{
                    "title": "State Guide",
                    "topic": "Frontend",
                    "content": "Prefer reactive stores."
                }]
            }
        });
        let parsed = parse(&params).unwrap().unwrap();
        assert_eq!(parsed.id, "vue-lead");
        assert_eq!(parsed.name, "Vue Lead");
        assert_eq!(parsed.files.len(), 1);
        assert_eq!(parsed.links.len(), 1);
        assert_eq!(parsed.docs.len(), 1);
    }

    #[test]
    fn rejects_invalid_id_and_relative_resources_dir() {
        assert!(parse(&json!({"identity_context": {"id": "../bad", "name": "Bad"}})).is_err());
        assert!(
            parse(&json!({
                "identity_context": {
                    "id": "ok-id",
                    "name": "Ok",
                    "resources_dir": "relative/path"
                }
            }))
            .is_err()
        );
    }
}
