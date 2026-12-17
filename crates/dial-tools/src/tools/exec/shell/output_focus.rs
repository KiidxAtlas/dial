//! Explicit final-view selection over a complete retained shell log, never over display excerpts.

use super::*;
use regex::{Regex, RegexBuilder};
use std::fmt::Write as _;
use std::ops::Range;

const MAX_VIEW_BYTES: usize = 16 * 1024;

pub(super) enum Focus {
    Head(usize),
    Tail(usize),
    Matching {
        regex: Regex,
        context: usize,
        limit: usize,
    },
}

impl Focus {
    pub(super) fn parse(args: &Value) -> Result<Option<Self>, String> {
        let Some(value) = args.get("output").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let fields = value
            .as_object()
            .ok_or("output needs an object with exactly one of head, tail or pattern")?;
        for field in ["pty", "trace"] {
            if opt_bool(args, field)? {
                return Err(format!(
                    "output is for foreground inspection, not {field}=true"
                ));
            }
        }
        if opt_bool(args, "background")? {
            return Ok(None);
        }
        let select = ["head", "tail", "pattern"]
            .into_iter()
            .filter(|key| fields.get(*key).is_some_and(|value| !value.is_null()))
            .collect::<Vec<_>>();
        let [mode] = select.as_slice() else {
            return Err("output needs exactly one of head, tail or pattern".into());
        };
        for (key, value) in fields {
            if value.is_null() {
                continue;
            }
            if key.as_str() != *mode
                && !(*mode == "pattern" && matches!(key.as_str(), "context" | "limit"))
            {
                return Err(format!("output.{key} is not supported with output.{mode}"));
            }
        }
        let integer = |key, min, max, default| {
            fields
                .get(key)
                .filter(|value| !value.is_null())
                .map_or(Ok(default), |value| {
                    value
                        .as_u64()
                        .filter(|n| *n >= min)
                        .map(|n| n.min(max) as usize)
                        .ok_or_else(|| format!("output.{key} needs an integer >= {min}"))
                })
        };
        Ok(Some(match *mode {
            "head" => Self::Head(integer("head", 1, 200, 0)?),
            "tail" => Self::Tail(integer("tail", 1, 200, 0)?),
            _ => {
                let pattern = fields["pattern"]
                    .as_str()
                    .filter(|pattern| !pattern.is_empty() && pattern.len() <= 512)
                    .ok_or("output.pattern needs a regex of 1..512 bytes")?;
                let regex = RegexBuilder::new(pattern)
                    .size_limit(256 * 1024)
                    .build()
                    .map_err(|e| format!("invalid output.pattern: {e}"))?;
                Self::Matching {
                    regex,
                    context: integer("context", 0, 10, 0)?,
                    limit: integer("limit", 1, 100, 40)?,
                }
            }
        }))
    }

    /// Replaces only the stdout/stderr body. Controller notes (including the raw artifact and
    /// process status) stay intact. Err keeps the existing bounded view and explains why.
    pub(super) fn apply(
        &self,
        command: &str,
        body_len: usize,
        text: &mut String,
        source: Result<&str, &'static str>,
    ) -> bool {
        let view = source.and_then(|raw| {
            if super::super::minimizer::masked_failure(command, raw).is_some() {
                return Err("output reports a failure despite exit 0");
            }
            Ok(self.render(raw))
        });
        match view {
            Ok(view) => {
                text.replace_range(..body_len, &view);
                true
            }
            Err(why) => {
                let _ = writeln!(
                    text,
                    "[output focus not applied: {why}; showing the usual bounded output]"
                );
                false
            }
        }
    }

    fn render(&self, raw: &str) -> String {
        let count = raw.lines().count();
        let mut ranges: Vec<Range<usize>> = Vec::new();
        let (mode, excess) = match self {
            Self::Head(n) => {
                ranges.push(0..(*n).min(count));
                ("head", false)
            }
            Self::Tail(n) => {
                ranges.push(count.saturating_sub(*n)..count);
                ("tail", false)
            }
            Self::Matching {
                regex,
                context,
                limit,
            } => {
                let mut excess = false;
                for (matches, (index, _)) in raw
                    .lines()
                    .enumerate()
                    .filter(|(_, line)| regex.is_match(line))
                    .enumerate()
                {
                    if matches == *limit {
                        excess = true;
                        break;
                    }
                    let start = index.saturating_sub(*context);
                    let end = (index + 1 + context).min(count);
                    if let Some(last) = ranges.last_mut().filter(|last| last.end >= start) {
                        last.end = end;
                    } else {
                        ranges.push(start..end);
                    }
                }
                ("matching lines", excess)
            }
        };
        let selected: usize = ranges.iter().map(Range::len).sum();
        let mut body = String::new();
        let mut scanned = raw.lines().enumerate();
        let mut clipped = false;
        'render: for range in ranges {
            let start = range.start;
            let mut row = scanned.by_ref().skip_while(|(index, _)| *index < start);
            for _ in range {
                let Some((index, line)) = row.next() else {
                    break;
                };
                let prefix = format!("{}: ", index + 1);
                let space = MAX_VIEW_BYTES.saturating_sub(body.len());
                if prefix.len() + line.len() + 1 > space {
                    if space > prefix.len() + 1 {
                        body.push_str(&prefix);
                        body.push_str(&line[..line.floor_char_boundary(space - prefix.len() - 1)]);
                        body.push('\n');
                    }
                    clipped = true;
                    break 'render;
                }
                let _ = writeln!(body, "{prefix}{line}");
            }
        }
        let match_note = if excess {
            "; more matches were not selected"
        } else {
            ""
        };
        let byte_note = if clipped {
            "; view clipped at 16 KiB"
        } else {
            ""
        };
        let _ = writeln!(
            body,
            "[output focus ({mode}): {selected} of {count} lines selected{match_note}{byte_note}; raw output in the artifact below]"
        );
        body
    }
}
