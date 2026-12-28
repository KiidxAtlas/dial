//! `dial stats`: a one-screen usage summary, one full breakdown, JSON, or the dashboard.

use crate::cli::out::{self, Column, Fit, Role, Style};
use crate::config::stats::StatsConfig;
use crate::stats::{Group, Report, ReportRange, cost_text, duration_text, percent, server, tokens};
use anyhow::Result;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum By {
    Model,
    Project,
    Tool,
    Day,
}

pub struct Request<'a> {
    pub json: bool,
    pub serve: bool,
    pub port: Option<u16>,
    pub range: &'a str,
    pub by: Option<By>,
}

/// Models listed in the summary.
const TOP: usize = 5;

pub fn run(user_dir: &Path, config: &StatsConfig, request: &Request<'_>) -> Result<()> {
    if request.serve {
        return server::serve(user_dir.to_path_buf(), request.port.unwrap_or(config.port));
    }
    let report = ReportRange::parse(request.range)?.report(user_dir)?;
    if request.json {
        return out::json(&report);
    }
    let style = Style::stdout();
    if let Some(by) = request.by {
        out::page(&breakdown(&style, &report, by));
        return Ok(());
    }
    print!("{}", summary(&style, &report));
    if report.overall.requests == 0 {
        out::hint("No model requests recorded yet; usage is recorded while `stats.enabled` is on.");
    } else {
        out::hint("\nMore: `--by model|project|tool|day` · `--since 7d`");
    }
    Ok(())
}

fn summary(style: &Style, report: &Report) -> String {
    let o = &report.overall;
    let s = &report.sessions;
    let t = &report.turns;
    let range = report.since_ms.map_or_else(
        || "all time".to_owned(),
        |_| {
            format!(
                "last {}",
                duration_text((report.generated_ms - report.since_ms.unwrap_or(0)).max(0) as u64)
            )
        },
    );
    let mut rows = vec![
        ("Cost", cost_text(o)),
        (
            "Requests",
            format!(
                "{} · {} failed · {} average",
                tokens(o.requests),
                percent(o.error_rate),
                o.avg_latency_ms
                    .map_or("-".into(), |ms| duration_text(ms as u64))
            ),
        ),
        (
            "Tokens",
            format!(
                "{} in · {} out · {} read from cache",
                tokens(o.input),
                tokens(o.output),
                percent(o.cache_rate)
            ),
        ),
        (
            "Sessions",
            format!(
                "{} in {} · {} active",
                tokens(s.sessions),
                crate::ui::text::counted(s.projects as usize, "project"),
                duration_text(s.active_ms)
            ),
        ),
    ];
    if t.turns > 0 {
        rows.push((
            "Turns",
            format!(
                "{} · {} settled · {} typical",
                tokens(t.turns),
                percent(t.settled_rate),
                t.duration_p50_ms.map_or("-".into(), duration_text)
            ),
        ));
    }
    let mut out = format!(
        "{}\n\n",
        style.paint(Role::Heading, &format!("Dial usage, {range}"))
    );
    for (name, value) in rows {
        out.push_str(&format!(
            "{}  {value}\n",
            style.paint(Role::Muted, &format!("{name:<8}"))
        ));
    }
    if !report.by_model.is_empty() {
        let top = &report.by_model[..report.by_model.len().min(TOP)];
        out.push('\n');
        out.push_str(&groups(style, "MODEL", top));
    }
    out
}

fn breakdown(style: &Style, report: &Report, by: By) -> String {
    match by {
        By::Model => groups(style, "MODEL", &report.by_model),
        By::Project => groups(style, "PROJECT", &report.by_project),
        By::Tool => {
            const COLUMNS: [Column; 5] = [
                Column::new("TOOL").role(Role::Accent).fit(Fit::Middle(12)),
                Column::new("CALLS").right(),
                Column::new("ERRORS").right(),
                Column::new("AVERAGE").right().drop_at(1),
                Column::new("REPAIRED").right().drop_at(2),
            ];
            let rows: Vec<[String; 5]> = report
                .by_tool
                .iter()
                .map(|tool| {
                    [
                        tool.tool.clone(),
                        tool.calls.to_string(),
                        percent(tool.error_rate),
                        tool.avg_ms.map_or("-".into(), |ms| {
                            if ms < 1000.0 {
                                format!("{ms:.0}ms")
                            } else {
                                duration_text(ms as u64)
                            }
                        }),
                        tool.repaired.to_string(),
                    ]
                })
                .collect();
            out::table(style, &COLUMNS, &rows)
        }
        By::Day => {
            const COLUMNS: [Column; 5] = [
                Column::new("DAY").role(Role::Accent),
                Column::new("REQUESTS").right(),
                Column::new("TOKENS").right(),
                Column::new("TOOLS").right().drop_at(2),
                Column::new("COST").fit(Fit::Start(12)).drop_at(1),
            ];
            let rows: Vec<[String; 5]> = report
                .daily
                .iter()
                .map(|day| {
                    [
                        day.day.clone(),
                        day.totals.requests.to_string(),
                        tokens(day.totals.input + day.totals.output),
                        day.tool_calls.to_string(),
                        cost_text(&day.totals),
                    ]
                })
                .collect();
            out::table(style, &COLUMNS, &rows)
        }
    }
}

fn groups(style: &Style, title: &'static str, groups: &[Group]) -> String {
    let columns = [
        Column::new(title).role(Role::Accent).fit(Fit::Middle(16)),
        Column::new("REQUESTS").right(),
        Column::new("INPUT").right().drop_at(2),
        Column::new("OUTPUT").right().drop_at(2),
        Column::new("CACHE").right().drop_at(3),
        Column::new("COST").fit(Fit::Start(12)).drop_at(1),
    ];
    let rows: Vec<[String; 6]> = groups
        .iter()
        .map(|group| {
            let t = &group.totals;
            [
                group.label.clone(),
                t.requests.to_string(),
                tokens(t.input),
                tokens(t.output),
                percent(t.cache_rate),
                cost_text(t),
            ]
        })
        .collect();
    out::table(style, &columns, &rows)
}

#[cfg(test)]
mod tests;
