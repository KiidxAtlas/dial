//! Shared input and destination naming for the direct image command. The agent owns execution.
use std::path::{Path, PathBuf};

pub(crate) const USAGE: &str = "Usage: /image generate <prompt> · /image gif <prompt> · /image edit <file> <prompt> · /image settings";
const SLUG_WORDS: usize = 6;
const SLUG_CHARS: usize = 48;

#[derive(Debug, PartialEq)]
pub(crate) struct ImageRequest<'a> {
    pub prompt: &'a str,
    pub source: Option<&'a str>,
    pub gif: bool,
}

impl ImageRequest<'_> {
    pub(crate) fn action(&self) -> &'static str {
        match (self.source, self.gif) {
            (Some(_), _) => "edit",
            (None, true) => "gif",
            (None, false) => "generate",
        }
    }
}

pub(crate) fn parse(args: &str) -> Option<ImageRequest<'_>> {
    let (action, rest) = args.trim().split_once(char::is_whitespace)?;
    let rest = rest.trim();
    let (source, prompt) = if action == "edit" {
        let (source, prompt) = rest.split_once(char::is_whitespace)?;
        (Some(source), prompt)
    } else {
        (None, rest)
    };
    request(action, prompt, source)
}

pub(crate) fn request<'a>(
    action: &str,
    prompt: &'a str,
    source: Option<&'a str>,
) -> Option<ImageRequest<'a>> {
    let prompt = prompt.trim();
    let source = source.map(str::trim);
    if prompt.is_empty()
        || !match (action, source) {
            ("generate" | "gif", None) => true,
            ("edit", Some(path)) => !path.is_empty(),
            _ => false,
        }
    {
        return None;
    }
    Some(ImageRequest {
        prompt,
        source,
        gif: action == "gif",
    })
}

/// Resolve the existing route only; the execution owner applies the live policy before effects.
pub(crate) fn destination(
    agent: &crate::agent::Agent<'_>,
    request: &ImageRequest<'_>,
) -> anyhow::Result<String> {
    let extension = crate::tools::net::image_gen::output_extension(agent.effective_config())?;
    let extension = if request.gif { "gif" } else { extension };
    Ok(output_name(
        agent.workspace().root(),
        request.prompt,
        extension,
        request.source,
    ))
}

/// Generate in the workspace root; edit beside the source. Number collisions without replacing
/// anything. The image owner also publishes with no-clobber semantics after approval.
pub(crate) fn output_name(
    root: &Path,
    prompt: &str,
    extension: &str,
    source: Option<&str>,
) -> String {
    let slug = prompt
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(SLUG_WORDS)
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-");
    let slug: String = slug.chars().take(SLUG_CHARS).collect();
    let slug = slug.trim_end_matches('-');
    let (dir, base) = match source.map(Path::new) {
        Some(path) => (
            path.parent().map(Path::to_path_buf).unwrap_or_default(),
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|stem| !stem.is_empty())
                .unwrap_or("image"),
        ),
        None => (PathBuf::new(), "image"),
    };
    let stem = if slug.is_empty() {
        base.to_owned()
    } else {
        format!("{base}-{slug}")
    };
    (1usize..)
        .map(|n| {
            dir.join(match n {
                1 => format!("{stem}.{extension}"),
                n => format!("{stem}-{n}.{extension}"),
            })
        })
        .find(|name| std::fs::symlink_metadata(root.join(name)).is_err())
        .expect("an unused numbered name exists")
        .to_string_lossy()
        .into_owned()
}
