//! Session listing, export, rename, portable pack/unpack and encrypted sharing.
use crate::args::{Cli, SessionCommand};
use crate::overlay::overlay;
use anyhow::{Result, bail};
use dial::cli::out::{self, Column, Fit, Role, Style};
use dial::cli::session_ref;
use dial::config::{paths::Layout, types::Config};
use dial::storage::session::{Session, SessionInfo, pack};
use dial::ui::session_picker::age;
use dial::ui::text::{counted, one_line, sanitize, wrap_words};
use std::path::{Path, PathBuf};

/// `cwd` is the directory Dial works in (`-C`, else the current one): relative paths and default
/// file names for `export`, `pack` and `unpack` are resolved there, like other command-line tools,
/// rather than at the project root.
pub(crate) fn run(
    layout: &Layout,
    cwd: &Path,
    all: bool,
    json: bool,
    yes: bool,
    action: &Option<SessionCommand>,
) -> Result<()> {
    if let Some(action) = action
        .as_ref()
        .filter(|a| !matches!(a, SessionCommand::List))
    {
        if json
            && !matches!(
                action,
                SessionCommand::Show { .. } | SessionCommand::Search { .. }
            )
        {
            bail!("--json works with `list`, `show` and `search`");
        }
        match action {
            SessionCommand::List => unreachable!("listing is handled below"),
            SessionCommand::Show { id } => {
                let info = session_ref::resolve_or_pick(layout, all, id.as_deref())?;
                if json {
                    return out::json(&info);
                }
                out::page(&details(&Style::stdout(), &info));
            }
            SessionCommand::Search { query, limit } => {
                search(layout, &query.join(" "), usize::from(*limit), json)?;
            }
            SessionCommand::Resume { .. } => unreachable!("dispatch opens the chat"),
            SessionCommand::Delete { id, dry_run } => {
                let info = session_ref::resolve_or_pick(layout, all, id.as_deref())?;
                let named = format!("{} ({})", info.id, title_of(&info));
                if *dry_run {
                    println!(
                        "Would delete {named}, {}.",
                        counted(info.messages, "message")
                    );
                    return Ok(());
                }
                if !out::confirm(
                    &format!("Delete session {named}? This cannot be undone."),
                    yes,
                )? {
                    println!("Kept {named}.");
                    return Ok(());
                }
                if all {
                    // Saved input and companions live with the project that owns the session.
                    let owner =
                        Layout::with_user_dir(Path::new(&info.project), layout.user_dir.clone())?;
                    dial::rpc::delete_saved_session(&owner, &info)?;
                } else {
                    dial::rpc::delete_saved_session(layout, &info)?;
                }
                println!("Deleted {named}.");
            }
            SessionCommand::Unpack { file } => unpack(layout, &resolve_in(cwd, file))?,
            SessionCommand::Pack { id, output } => {
                let info = session_ref::resolve_or_pick(layout, all, id.as_deref())?;
                pack(layout, cwd, &info, output.as_deref())?;
            }
            SessionCommand::Rename { id, title } => {
                let info = session_ref::resolve(layout, all, id)?;
                let mut session = Session::open(&info.path)?;
                session.rename(title)?;
                println!("Renamed {} to {}", info.id, session.title());
            }
            SessionCommand::Export { id, path, html } => {
                let info = session_ref::resolve(layout, all, id)?;
                let session = Session::read(&info.path)?;
                let path = path.clone().unwrap_or_else(|| {
                    PathBuf::from(format!(
                        "session-{}.{}",
                        info.id,
                        if *html { "html" } else { "md" }
                    ))
                });
                let path = resolve_in(cwd, &path);
                session.export(layout, &path, *html)?;
                println!("{}", path.display());
            }
        }
    } else {
        let mut sessions = if all {
            Session::list_all(layout, usize::MAX)?
        } else {
            Session::list_by_activity(layout, usize::MAX)?
        };
        // Activity order in both views: the most recently written session first.
        sessions.sort_by(|a, b| b.updated.cmp(&a.updated));
        // Launches that never sent a message leave empty sessions; like the session picker,
        // the listing leaves them out and says how many it hid. Ids still resolve.
        let listed = sessions.len();
        sessions.retain(|s| s.messages > 0);
        let empty = listed - sessions.len();
        let shown = if all {
            sessions.len()
        } else {
            sessions.len().min(30)
        };
        if json {
            return out::json(&serde_json::json!({
                "sessions": &sessions[..shown],
                "total": sessions.len(),
            }));
        }
        if sessions.is_empty() {
            out::hint(if all {
                "No saved sessions yet. Run `dial` to start one."
            } else {
                "No saved sessions in this project yet. Run `dial` to start one, or `dial sessions --all` for every project."
            });
            return Ok(());
        }
        let style = Style::stdout();
        if style.width.is_some() {
            let home = std::env::var("HOME").ok();
            out::page(&table(&style, &sessions[..shown], all, home.as_deref()));
            out::hint("\nResume: `dial -r <id>` · latest: `dial -c`");
        } else {
            // Piped output keeps its stable, script-friendly shape.
            for s in &sessions[..shown] {
                println!(
                    "{}  {}  {:>4} msgs  {}{}",
                    &s.id[..s.id.len().min(8)],
                    s.updated,
                    s.messages,
                    s.title,
                    if all {
                        format!("  {}", s.project)
                    } else {
                        String::new()
                    }
                );
            }
        }
        if let Some(notice) = Session::listing_notice(shown, sessions.len()) {
            out::hint(&notice);
        }
        if empty > 0 {
            out::hint(&format!(
                "{} (no messages) not shown.",
                counted(empty, "empty session")
            ));
        }
    }
    Ok(())
}

/// Packs one session into a portable archive; a relative output lands in the project root.
fn pack(layout: &Layout, cwd: &Path, info: &SessionInfo, output: Option<&Path>) -> Result<()> {
    let default = PathBuf::from(format!("session-{}.dialpack", info.id));
    let path = resolve_in(cwd, output.unwrap_or(&default));
    let report = pack::pack_session(layout, &info.path, &path)?;
    println!(
        "Packed session ({} member(s), {} artifact(s), {} subagent transcript(s), {} bytes) to {}",
        report.members,
        report.artifacts,
        report.subagents,
        report.bytes,
        path.display()
    );
    Ok(())
}

/// Installs an archive as a session of this project. Nothing existing is overwritten.
fn unpack(layout: &Layout, file: &Path) -> Result<()> {
    let report = pack::unpack_session(layout, file)?;
    println!(
        "Unpacked session into this project ({} artifact(s), {} subagent transcript(s))",
        report.artifacts, report.subagents
    );
    Ok(())
}

fn resolve_in(cwd: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn title_of(info: &SessionInfo) -> String {
    let title = one_line(info.title.trim());
    if title.is_empty() {
        "(untitled)".to_owned()
    } else {
        title
    }
}

fn details(style: &Style, info: &SessionInfo) -> String {
    let mut out = String::new();
    // Painted line by line, so a wrapped title never carries colour across a line break.
    for line in out::wrap(&title_of(info), style.width).lines() {
        out.push_str(&style.paint(Role::Heading, line));
        out.push('\n');
    }
    for (name, value) in [
        ("id", info.id.clone()),
        ("project", info.project.clone()),
        ("model", info.model.clone()),
        ("started", age(&info.started)),
        ("updated", age(&info.updated)),
        ("messages", info.messages.to_string()),
    ] {
        out.push_str(&format!(
            "{}  {}\n",
            style.paint(Role::Muted, &format!("{name:<8}")),
            one_line(&value)
        ));
    }
    for (name, text) in [
        ("First request", &info.first_message),
        ("Latest answer", &info.last_answer),
    ] {
        if !text.trim().is_empty() {
            out.push_str(&format!("\n{}\n", style.paint(Role::Heading, name)));
            let width = style
                .width
                .map_or(usize::MAX, |width| width.saturating_sub(1));
            for line in wrap_words(&sanitize(text.trim()), width) {
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    out
}

fn search(layout: &Layout, query: &str, limit: usize, json: bool) -> Result<()> {
    let hits = Session::search(layout, query, limit)?;
    let titles = Session::search_titles(layout, &hits);
    let title = |id: &str| titles.get(id).map_or("", String::as_str);
    if json {
        let hits: Vec<_> = hits
            .iter()
            .map(|hit| {
                serde_json::json!({
                    "session_id": hit.session_id, "entry_id": hit.entry_id, "role": hit.role,
                    "when": hit.when, "title": title(&hit.session_id), "preview": hit.preview,
                })
            })
            .collect();
        return out::json(&serde_json::json!({"query": query, "hits": hits}));
    }
    if hits.is_empty() {
        out::hint(&format!("No messages match {query:?} in this project."));
        return Ok(());
    }
    const COLUMNS: [Column; 4] = [
        Column::new("ID").role(Role::Accent),
        Column::new("WHEN").drop_at(1),
        Column::new("TITLE")
            .role(Role::Muted)
            .fit(Fit::Start(12))
            .drop_at(2),
        Column::new("MATCH").fit(Fit::Start(20)),
    ];
    let rows: Vec<[String; 4]> = hits
        .iter()
        .map(|hit| {
            [
                hit.session_id.chars().take(8).collect(),
                age(&hit.when),
                one_line(title(&hit.session_id)),
                one_line(&hit.preview),
            ]
        })
        .collect();
    out::page(&out::table(&Style::stdout(), &COLUMNS, &rows));
    Ok(())
}

/// The terminal view of `dial sessions`: relative activity and readable titles, newest first.
fn table(style: &Style, sessions: &[SessionInfo], all: bool, home: Option<&str>) -> String {
    use dial::ui::statusline::tilde;
    const LEAD: [Column; 4] = [
        Column::new("ID").role(Role::Accent),
        Column::new("UPDATED"),
        Column::new("MSGS").right().drop_at(1),
        Column::new("TITLE").fit(Fit::Start(16)),
    ];
    let lead = |s: &SessionInfo| {
        [
            s.id.chars().take(8).collect(),
            age(&s.updated),
            s.messages.to_string(),
            title_of(s),
        ]
    };
    let [id, updated, messages, title] = LEAD;
    if !all {
        let model = Column::new("MODEL")
            .role(Role::Muted)
            .fit(Fit::End(16))
            .drop_at(2);
        let rows: Vec<[String; 5]> = sessions
            .iter()
            .map(|s| {
                let [id, updated, messages, title] = lead(s);
                [id, updated, messages, title, one_line(&s.model)]
            })
            .collect();
        return out::table(style, &[id, updated, messages, title, model], &rows);
    }
    let project = Column::new("PROJECT")
        .role(Role::Muted)
        .fit(Fit::End(16))
        .drop_at(2);
    let rows: Vec<[String; 5]> = sessions
        .iter()
        .map(|s| {
            let [id, updated, messages, title] = lead(s);
            [id, updated, messages, title, tilde(&s.project, home)]
        })
        .collect();
    out::table(style, &[id, updated, messages, title, project], &rows)
}

pub(crate) fn share(
    cli: &Cli,
    layout: &Layout,
    id: &Option<String>,
    endpoint: &Option<String>,
    gist: bool,
    whole_journal: bool,
    json: bool,
) -> Result<()> {
    use dial::storage::share::{self, Destination};
    let config = Config::load(layout, Some(overlay(cli)?))?;
    let selected = if let Some(id) = id {
        session_ref::resolve(layout, false, id)?
    } else {
        Session::list_newest(layout, 1)?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("there are no sessions to share"))?
    };
    // Default: the active branch. Abandoned branches and internal records stay local.
    let scope = if whole_journal {
        dial::storage::share::Scope::WholeJournal
    } else {
        dial::storage::share::Scope::ActiveBranch
    };
    let fitted = share::prepare(&selected.path, scope)?;
    if !json {
        for trim in &fitted.trims {
            eprintln!("share trimmed to fit the size cap: {trim}");
        }
    }
    let server = share::server_url(endpoint.as_deref(), &config.share.server_url);
    let link = Destination::selected(gist, server.as_deref())
        .unwrap_or(Destination::Gist)
        .upload(&fitted.share)?;
    if json {
        println!(
            "{}",
            serde_json::json!({
                "url": link,
                "notes": fitted.link_notes(),
            })
        );
    } else {
        println!("{link}");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
