//! The patch grammar: `[PATH#TAG]` sections of `PUT`/`CUT`/`REM`/`MV` operations.

use crate::MAX_INPUT;

#[derive(Debug, Clone, PartialEq)]
pub enum Anchor {
    Range(usize, usize),
    Block(usize),
    Before(usize),
    After(usize),
    AfterBlock(usize),
    Tail,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Src {
    Body(Vec<String>),
    Register(Option<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpKind {
    Put {
        anchor: Anchor,
        src: Src,
    },
    Cut {
        anchor: Anchor,
        name: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Op {
    pub line_no: usize,
    pub kind: OpKind,
    /// Body rows written without the `+` prefix (or as a bare blank line) and taken as content.
    pub bare: usize,
    /// `PUT <anchor>` omitted the trailing `:` before body rows and was repaired.
    pub missing_colon: bool,
}

#[derive(Debug, Clone)]
pub struct Section {
    pub line_no: usize,
    pub path: String,
    pub tag: String,
    pub ops: Vec<Op>,
    pub rem: bool,
    pub mv: Option<String>,
}

pub(crate) fn valid_register_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(crate) fn parse_line_number(text: &str, what: &str) -> Result<usize, String> {
    let n: usize = text
        .trim()
        .parse()
        .map_err(|_| format!("{what}: expected a line number, got {text:?}"))?;
    if n == 0 {
        return Err(format!("{what}: lines are 1-based"));
    }
    Ok(n)
}

pub fn parse_anchor(target: &str) -> Result<Anchor, String> {
    let target = target.trim();
    if let Some(rest) = target.strip_prefix('<') {
        return Ok(Anchor::Before(parse_line_number(rest, "`<N`")?));
    }
    if let Some(rest) = target.strip_prefix('>') {
        if rest.trim() == "$" {
            return Ok(Anchor::Tail);
        }
        if let Some(n) = rest.trim().strip_suffix('*') {
            return Ok(Anchor::AfterBlock(parse_line_number(n, "`>N*`")?));
        }
        return Ok(Anchor::After(parse_line_number(rest, "`>N`")?));
    }
    if target.bytes().all(|c| c.is_ascii_digit()) && !target.is_empty() {
        let n = parse_line_number(target, "line")?;
        return Ok(Anchor::Range(n, n));
    }
    if let Some((a, b)) = target
        .split_once("..=")
        .or_else(|| target.split_once(".."))
        .or_else(|| target.split_once(".="))
        .or_else(|| target.split_once('-'))
        .or_else(|| target.split_once(','))
        .or_else(|| target.split_once(':'))
    {
        let (a, b) = (
            parse_line_number(a, "range start")?,
            parse_line_number(b, "range end").map_err(|error| {
                format!("{error}; ranges require both endpoints: use N.=M (N.=N for one line), for example PUT {a}.={a}: to replace line {a}. Use PUT >{a}: to insert after it. Correct the target before retrying; rereading will not fix patch syntax.")
            })?,
        );
        if b < a {
            return Err(format!(
                "reversed range {a}.={b}: the end must not be before the start"
            ));
        }
        return Ok(Anchor::Range(a, b));
    }
    if let Some(n) = target.strip_suffix('*') {
        return Ok(Anchor::Block(parse_line_number(n, "`N*`")?));
    }
    Err(format!(
        "unknown target {target:?}; use N.=M, N*, <N, >N, >N* or >$ (a single line is N.=N). Example: `PUT 12.=12:` then `+` rows with the new text"
    ))
}

pub(crate) fn parse_put(rest: &str) -> Result<OpKind, String> {
    let rest = rest.trim();
    // A named register already supplies the text. Tolerate a trailing colon but
    // never start collecting a body (or coerce an empty body into a deletion).
    let rest = match rest.strip_suffix(':') {
        Some(target) if target.contains('@') => target,
        Some(target) => {
            return Ok(OpKind::Put {
                anchor: parse_anchor(target)?,
                src: Src::Body(Vec::new()),
            });
        }
        None => rest,
    };
    let (target, name) = match rest.split_once('@') {
        Some((target, name)) => {
            let name = name.trim();
            if !valid_register_name(name) {
                return Err(format!(
                    "invalid register name {name:?}; use ASCII letters, digits, `_` or `-`"
                ));
            }
            (target, Some(name.to_owned()))
        }
        None => (rest, None),
    };
    let anchor = parse_anchor(target)?;
    if name.is_none() && matches!(anchor, Anchor::Range(..) | Anchor::Block(_)) {
        return Err(
            "replacing a range or block from a register needs `@name`; to write new text end the line with `:` and add `+` rows"
                .to_owned(),
        );
    }
    Ok(OpKind::Put {
        anchor,
        src: Src::Register(name),
    })
}

pub(crate) fn parse_cut(rest: &str) -> Result<OpKind, String> {
    let (target, name) = match rest.split_once('@') {
        Some((target, name)) => {
            let name = name.trim();
            if !valid_register_name(name) {
                return Err(format!(
                    "invalid register name {name:?}; use ASCII letters, digits, `_` or `-`"
                ));
            }
            (target, Some(name.to_owned()))
        }
        None => (rest, None),
    };
    let anchor = parse_anchor(target)?;
    if !matches!(anchor, Anchor::Range(..) | Anchor::Block(_)) {
        return Err("CUT takes N.=M or N*".to_owned());
    }
    Ok(OpKind::Cut { anchor, name })
}

pub(crate) fn unquote(text: &str) -> &str {
    let text = text.trim();
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            return &text[1..text.len() - 1];
        }
    }
    text
}

pub fn parse_header(t: &str, line_no: usize) -> Result<Section, String> {
    let Some(inner) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else {
        return Err(format!(
            "line {line_no}: malformed section header {t:?}; expected [PATH#TAG]"
        ));
    };
    let (path, tag) = match inner.rsplit_once('#') {
        Some((path, tag)) => {
            let tag = tag.trim();
            // Resolve malformed tags only after loading the current source and its retained witnesses.
            let tag = if tag.len() == 4 && tag.chars().all(|c| c.is_ascii_hexdigit()) {
                tag
            } else {
                ""
            };
            (path, tag)
        }
        // Tagless `[PATH]` headers flow through the same unchanged-snapshot + witness guard.
        None => (inner, ""),
    };
    let path = path.trim();
    let path = if path.starts_with('"') {
        serde_json::from_str::<String>(path)
            .map_err(|e| format!("line {line_no}: invalid quoted path: {e}"))?
    } else {
        path.to_owned()
    };
    if path.is_empty() {
        return Err(format!("line {line_no}: section header has an empty path"));
    }
    Ok(Section {
        line_no,
        path,
        tag: tag.to_ascii_uppercase(),
        ops: Vec::new(),
        rem: false,
        mv: None,
    })
}

pub(crate) fn close_section(section: Section, out: &mut Vec<Section>) -> Result<(), String> {
    if section.ops.is_empty() && !section.rem && section.mv.is_none() {
        // Treat empty section headers as no-ops instead of aborting the whole batch.
        return Ok(());
    }
    out.push(section);
    Ok(())
}

/// Convert an empty `PUT N.=M:` / `PUT N.block:` into `CUT`, and drop empty pure-insertion `PUT`s
/// (`<N`, `>N`, `>N.block`, `>EOF`) as no-ops instead of aborting the batch.
pub(crate) fn coerce_empty_put(section: Option<&mut Section>) {
    let Some(section) = section else {
        return;
    };
    let Some(last) = section.ops.last_mut() else {
        return;
    };
    let OpKind::Put {
        anchor,
        src: Src::Body(body),
    } = &last.kind
    else {
        return;
    };
    if !body.is_empty() {
        return;
    }
    match anchor {
        Anchor::Range(_, _) | Anchor::Block(_) => {
            last.kind = OpKind::Cut {
                anchor: anchor.clone(),
                name: None,
            };
        }
        Anchor::Before(_) | Anchor::After(_) | Anchor::AfterBlock(_) | Anchor::Tail => {
            section.ops.pop();
        }
    }
}

/// Submitted literal source fragments for pre-execution structural guidance. This uses the
/// actual patch grammar without opening files or resolving mutable source registers.
pub fn proposed_sources(input: &str) -> Result<Vec<(String, String)>, String> {
    let mut sources = Vec::new();
    for section in parse_patch(input)? {
        for op in section.ops {
            if let OpKind::Put { src, .. } = op.kind {
                match src {
                    Src::Body(body) => sources.push((section.path.clone(), body.join("\n"))),
                    Src::Register(_) => return Err("AST rules cannot inspect register-derived source before execution; submit literal PUT rows".into()),
                }
            }
        }
    }
    Ok(sources)
}

pub fn parse_patch(input: &str) -> Result<Vec<Section>, String> {
    if input.len() > MAX_INPUT {
        return Err(format!(
            "patch is {} bytes; the limit is {MAX_INPUT}",
            input.len()
        ));
    }
    let lines: Vec<&str> = input.lines().collect();
    let (mut start, mut end) = (0, lines.len());
    let trim_blanks = |lines: &[&str], start: &mut usize, end: &mut usize| {
        while *start < *end && lines[*start].trim().is_empty() {
            *start += 1;
        }
        while *end > *start && lines[*end - 1].trim().is_empty() {
            *end -= 1;
        }
    };
    trim_blanks(&lines, &mut start, &mut end);
    if end - start >= 2 && lines[start].trim().starts_with("```") && lines[end - 1].trim() == "```"
    {
        start += 1;
        end -= 1;
        trim_blanks(&lines, &mut start, &mut end);
    }
    if start < end && lines[start].trim() == "*** Begin Patch" {
        start += 1;
    }
    if end > start && lines[end - 1].trim() == "*** End Patch" {
        end -= 1;
    }
    let mut sections = Vec::new();
    let mut current: Option<Section> = None;
    let mut collecting = false;
    let rows = &lines[start..end];
    // Inside a PUT body, treat non-command lines as content even when the model forgot `+`.
    // Indented lines (`  * doc`, `  - item`, `  [a, b]`, `  + 1`) stay content; only real
    // operations, `[PATH#TAG]` / tagless `[PATH]` section headers followed by an op, or
    // unindented unified-diff markers terminate the body.
    let is_tagless_section = |idx: usize| -> bool {
        let raw = rows[idx];
        if raw.starts_with([' ', '\t']) {
            return false;
        }
        let t = raw.trim();
        if !(t.starts_with('[') && t.ends_with(']') && t.len() > 2) {
            return false;
        }
        rows[idx + 1..]
            .iter()
            .find(|l| !l.trim().is_empty())
            .is_some_and(|next| is_op_line(next.trim()))
    };
    let bare_row = |idx: usize| {
        let raw = rows[idx];
        let t = raw.trim();
        if t.is_empty() {
            return false;
        }
        let indented = raw.starts_with([' ', '\t']);
        if indented {
            return true;
        }
        if is_body_terminator(t) || is_tagless_section(idx) {
            return false;
        }
        // Only an unindented unified-diff marker ends the body; indented lines stay content.
        !(t.starts_with('-') || t.starts_with('+') || t.starts_with("@@") || t.starts_with("***"))
    };
    for (offset, raw) in rows.iter().enumerate() {
        let line_no = start + offset + 1;
        if collecting {
            let t = raw.trim();
            // A blank line continues the body when more body rows follow it; otherwise it ends the body.
            let continues = t.is_empty()
                && rows[offset + 1..]
                    .iter()
                    .enumerate()
                    .find(|(_, l)| !l.trim().is_empty())
                    .is_some_and(|(rel, next)| next.starts_with('+') || bare_row(offset + 1 + rel));
            let (row, bare) = match raw.strip_prefix('+') {
                Some(text) => (Some(text), false),
                None if bare_row(offset) => (Some(*raw), true),
                None if continues => (Some(""), true),
                None => (None, false),
            };
            if let Some(text) = row {
                if let Some(Op {
                    kind:
                        OpKind::Put {
                            src: Src::Body(body),
                            ..
                        },
                    bare: count,
                    ..
                }) = current.as_mut().and_then(|s| s.ops.last_mut())
                {
                    body.push(text.to_owned());
                    *count += usize::from(bare);
                }
                continue;
            }
            collecting = false;
            if body_is_empty(current.as_ref()) {
                coerce_empty_put(current.as_mut());
            }
        }
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('[') {
            if let Some(section) = current.take() {
                close_section(section, &mut sections)?;
            }
            current = Some(parse_header(t, line_no)?);
            continue;
        }
        let Some(section) = current.as_mut() else {
            return Err(format!(
                "line {line_no}: expected a [PATH#TAG] section header before {t:?}"
            ));
        };
        if let Some(rest) = t.strip_prefix("PUT ") {
            let rest_trimmed = rest.trim();
            let inferred_body = if !rest_trimmed.ends_with(':') && !rest_trimmed.contains('@') {
                parse_anchor(rest_trimmed).ok().filter(|anchor| {
                    rows[offset + 1..]
                        .iter()
                        .enumerate()
                        .find(|(_, l)| !l.trim().is_empty())
                        .is_some_and(|(rel, next)| {
                            next.starts_with('+')
                                || (matches!(anchor, Anchor::Range(..) | Anchor::Block(_))
                                    && bare_row(offset + 1 + rel))
                        })
                })
            } else {
                None
            };
            let (kind, missing_colon) = if let Some(anchor) = inferred_body {
                (
                    OpKind::Put {
                        anchor,
                        src: Src::Body(Vec::new()),
                    },
                    true,
                )
            } else {
                (
                    parse_put(rest).map_err(|e| format!("line {line_no}: {e}"))?,
                    false,
                )
            };
            collecting = matches!(
                &kind,
                OpKind::Put {
                    src: Src::Body(_),
                    ..
                }
            );
            section.ops.push(Op {
                line_no,
                kind,
                bare: 0,
                missing_colon,
            });
        } else if let Some(rest) = t.strip_prefix("CUT ") {
            let kind = parse_cut(rest).map_err(|e| format!("line {line_no}: {e}"))?;
            section.ops.push(Op {
                line_no,
                kind,
                bare: 0,
                missing_colon: false,
            });
        } else if t == "REM" {
            if section.rem {
                return Err(format!("line {line_no}: duplicate REM"));
            }
            section.rem = true;
        } else if let Some(dest) = t.strip_prefix("MV ") {
            let dest = unquote(dest);
            if dest.is_empty() || section.mv.is_some() {
                return Err(format!(
                    "line {line_no}: MV needs exactly one destination path"
                ));
            }
            section.mv = Some(dest.to_owned());
        } else if t.starts_with('+') {
            return Err(format!(
                "line {line_no}: `+` row outside a `PUT ...:` body (blank lines inside a body must be a lone `+`). Choose either `PUT N.=M @name` without body rows or `PUT N.=M:` with `+` rows, not both."
            ));
        } else if t.starts_with('-') || t.starts_with("@@") || t.starts_with("***") {
            return Err(format!(
                "line {line_no}: {t:?} looks like a unified diff; use hashline operations (PUT/CUT/REM/MV) with final-content `+` rows"
            ));
        } else {
            return Err(format!(
                "line {line_no}: unrecognized operation {t:?}; expected PUT, CUT, REM or MV. Example: `PUT 12.=12:` then `+` rows"
            ));
        }
    }
    if collecting && body_is_empty(current.as_ref()) {
        coerce_empty_put(current.as_mut());
    }
    if let Some(section) = current.take() {
        close_section(section, &mut sections)?;
    }
    if sections.is_empty() {
        return Err("empty patch: expected at least one [PATH#TAG] section".to_owned());
    }
    Ok(sections)
}

pub(crate) fn body_is_empty(section: Option<&Section>) -> bool {
    matches!(
        section.and_then(|s| s.ops.last()),
        Some(Op { kind: OpKind::Put { src: Src::Body(body), .. }, .. }) if body.is_empty()
    )
}

pub(crate) fn is_op_line(t: &str) -> bool {
    t.starts_with("PUT ") || t.starts_with("CUT ") || t == "REM" || t.starts_with("MV ")
}

pub fn is_body_terminator(t: &str) -> bool {
    if is_op_line(t) {
        return true;
    }
    let Some(inner) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    let Some((path, tag)) = inner.rsplit_once('#') else {
        return false;
    };
    !path.is_empty()
        && !path.starts_with('"')
        && !path.starts_with('\'')
        && tag.len() == 4
        && tag.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn targets(input: &str) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for section in parse_patch(input)? {
        paths.push(section.path);
        if let Some(dest) = section.mv {
            paths.push(dest);
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}
