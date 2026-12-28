//! Skill installation and management commands.
use crate::args::{Cli, SkillCommand};
use crate::overlay::overlay;
use anyhow::Result;
use dial::cli::out::{self, Column, Fit, Role, Style};
use dial::config::{paths::Layout, types::Config};

pub(crate) fn run(cli: &Cli, layout: &Layout, action: &SkillCommand) -> Result<()> {
    use dial::storage::skills::{self, Scope};
    // Package actions share the slash-command path, so the CLI and `/skills` behave identically.
    let run_package = |words: Vec<String>| -> Result<()> {
        let config = Config::load(layout, Some(overlay(cli)?))?;
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let text = skills::management::command(
            layout,
            &config.skills.registries,
            words,
            &cancel,
            &mut |line: &str| eprintln!("{line}"),
        )?;
        println!("{text}");
        Ok(())
    };
    match action {
        SkillCommand::List { json } => list(layout, *json)?,
        SkillCommand::Sources => println!("{}", skills::management::sources(layout)),
        SkillCommand::Enable { name, user } | SkillCommand::Disable { name, user } => {
            let enabled = matches!(action, SkillCommand::Enable { .. });
            skills::management::set_enabled(
                layout,
                name,
                enabled,
                if *user { Scope::User } else { Scope::Project },
            )?;
            let (done, undo) = if enabled {
                ("Enabled", "disable")
            } else {
                ("Disabled", "enable")
            };
            let (scope, flag) = if *user {
                ("every project", " --user")
            } else {
                ("this project", "")
            };
            println!("{done} {name} for {scope}.");
            dial::cli::out::hint(&format!("Undo with `dial skills {undo} {name}{flag}`"));
        }
        SkillCommand::Import {
            source,
            user,
            dry_run,
            update,
        } => {
            let source = if source.is_absolute() {
                source.clone()
            } else {
                layout.project_root.join(source)
            };
            for line in skills::import::run(
                layout,
                &source,
                if *user { Scope::User } else { Scope::Project },
                *dry_run,
                *update,
            )? {
                println!("{line}");
            }
        }
        SkillCommand::Install { spec, user } => {
            let mut words = vec!["install".to_owned(), spec.clone()];
            if *user {
                words.push("--user".to_owned());
            }
            run_package(words)?;
        }
        SkillCommand::Update { name } => {
            run_package(
                std::iter::once("update".to_owned())
                    .chain(name.clone())
                    .collect(),
            )?;
        }
        SkillCommand::Remove {
            name,
            dry_run: true,
        } => {
            // Removal takes the project's copy before the user's, the order they are listed in.
            let package = skills::packages::list_packages(layout)?
                .into_iter()
                .find(|package| package.name == *name);
            let Some(package) = package else {
                anyhow::bail!(
                    "no installed skill package named {name:?}; see `dial skills installed`"
                );
            };
            println!("Would remove {name} from {} scope.", package.scope.as_str());
        }
        SkillCommand::Remove { name, .. } => run_package(vec!["remove".to_owned(), name.clone()])?,
        SkillCommand::Installed { json } => installed(layout, *json)?,
        SkillCommand::Search { query, json } => {
            let config = Config::load(layout, Some(overlay(cli)?))?;
            search(&config, &query.join(" "), *json)?;
        }
    }
    Ok(())
}

fn installed(layout: &Layout, json: bool) -> Result<()> {
    let packages = dial::storage::skills::packages::list_packages(layout)?;
    if json {
        let rows: Vec<_> = packages
            .iter()
            .map(|package| {
                serde_json::json!({
                    "name": package.name, "scope": package.scope.as_str(),
                    "source": package.source.spec(), "commit": package.commit,
                    "integrity": package.integrity, "skills": package.skills,
                })
            })
            .collect();
        return out::json(&serde_json::json!({ "packages": rows }));
    }
    if packages.is_empty() {
        out::hint("No skill packages installed. Add one with `dial skills install <git-url>`.");
        return Ok(());
    }
    const COLUMNS: [Column; 5] = [
        Column::new("NAME").role(Role::Accent),
        Column::new("SCOPE").drop_at(1),
        Column::new("COMMIT").drop_at(2),
        Column::new("SKILLS").fit(Fit::Start(12)),
        Column::new("SOURCE").role(Role::Muted).fit(Fit::Middle(20)),
    ];
    let rows: Vec<[String; 5]> = packages
        .iter()
        .map(|package| {
            [
                package.name.clone(),
                package.scope.as_str().to_owned(),
                package.commit.chars().take(7).collect(),
                package.skills.join(", "),
                package.source.spec(),
            ]
        })
        .collect();
    out::page(&out::table(&Style::stdout(), &COLUMNS, &rows));
    Ok(())
}

fn search(config: &Config, query: &str, json: bool) -> Result<()> {
    let registries = &config.skills.registries;
    let found = dial::storage::skills::packages::search(registries, query)?;
    if json {
        return out::json(&serde_json::json!({ "registries": found }));
    }
    if registries.is_empty() {
        out::hint(
            "No skill registries are configured. Add one with \
             `dial config set skills.registries.<name> <index-url>`, or install directly with \
             `dial skills install <git-url>`.",
        );
        return Ok(());
    }
    for hits in &found {
        if let Some(error) = &hits.error {
            eprintln!(
                "warning: could not read registry {}: {error}",
                hits.registry
            );
        }
    }
    const COLUMNS: [Column; 2] = [
        Column::new("SKILL").role(Role::Accent),
        Column::new("DESCRIPTION")
            .role(Role::Muted)
            .fit(Fit::Start(20)),
    ];
    let rows: Vec<[String; 2]> = found
        .iter()
        .flat_map(|hits| {
            hits.skills.iter().map(|entry| {
                [
                    format!("{}/{}", hits.registry, entry.name),
                    dial::ui::text::one_line(&entry.description),
                ]
            })
        })
        .collect();
    if rows.is_empty() {
        out::hint("No matching skills.");
        return Ok(());
    }
    out::page(&out::table(&Style::stdout(), &COLUMNS, &rows));
    out::hint("\nInstall one: `dial skills install <registry>/<skill>`");
    Ok(())
}

fn list(layout: &Layout, json: bool) -> Result<()> {
    let skills = dial::storage::skills::management::installed(layout)?;
    if json {
        let rows: Vec<_> = skills
            .iter()
            .map(|(skill, enabled)| {
                serde_json::json!({
                    "name": skill.name, "enabled": enabled, "origin": skill.origin.to_string(),
                    "scope": skill.source.as_str(), "path": skill.path,
                    "description": skill.description,
                })
            })
            .collect();
        return out::json(&serde_json::json!({ "skills": rows }));
    }
    if skills.is_empty() {
        out::hint("No installed skills. `dial skills sources` shows skills you can import.");
        return Ok(());
    }
    // Paths are long and rarely needed, so they replace the description under --verbose.
    let (last, fit) = if out::verbose() {
        ("PATH", Fit::End(20))
    } else {
        ("DESCRIPTION", Fit::Start(20))
    };
    let columns = [
        Column::new("NAME").role(Role::Accent),
        Column::new("STATE"),
        Column::new("FROM").drop_at(1),
        Column::new(last).role(Role::Muted).fit(fit),
    ];
    let rows: Vec<[String; 4]> = skills
        .iter()
        .map(|(skill, enabled)| {
            [
                skill.name.clone(),
                if *enabled { "on" } else { "off" }.to_owned(),
                format!("{}/{}", skill.origin, skill.source.as_str()),
                if out::verbose() {
                    skill.path.display().to_string()
                } else {
                    dial::ui::text::one_line(&skill.description)
                },
            ]
        })
        .collect();
    out::page(&out::table(&Style::stdout(), &columns, &rows));
    Ok(())
}
