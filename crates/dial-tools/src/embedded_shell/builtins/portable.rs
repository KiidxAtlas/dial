//! Cross-platform implementations of high-drift shell utilities: `readlink`, `stat`, `date`,
//! and `diff`.
//!
//! Each command supports the portable subset used across macOS/BSD, Linux/GNU, and Windows, and
//! calls [`Io::decline`] for unsupported options or format specifiers so the dispatcher delegates
//! to `PATH` when available.

use std::fs;
use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use super::files::err_text;
use super::{Io, usage_error};

/// `readlink [-f] FILE...`
pub(super) fn readlink(io: &mut Io<'_>, args: &[String]) -> i32 {
    let mut canonicalize = false;
    let mut literal = false;
    let mut files = Vec::new();
    for arg in args {
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        if !literal && arg.starts_with('-') && arg.len() > 1 {
            for ch in arg[1..].chars() {
                match ch {
                    'f' => canonicalize = true,
                    _ => return io.decline(format!("invalid option -- '{ch}'")),
                }
            }
            continue;
        }
        files.push(arg.as_str());
    }
    if files.is_empty() {
        return usage_error(io, "missing operand");
    }
    let mut status = 0;
    for file in files {
        let path = io.path(file);
        let result = if canonicalize {
            fs::canonicalize(&path)
        } else {
            fs::read_link(&path)
        };
        match result {
            Ok(target) => {
                if writeln!(io.stdout, "{}", target.display()).is_err() {
                    return 1;
                }
            }
            Err(_) => {
                status = 1;
            }
        }
    }
    status
}

/// Converts Unix epoch seconds (days since 1970-01-01) to `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

fn format_utc(secs: u64, fmt: &str) -> Result<String, char> {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let mut out = String::new();
    let mut chars = fmt.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            break;
        };
        match spec {
            '%' => out.push('%'),
            'Y' => out.push_str(&format!("{year:04}")),
            'm' => out.push_str(&format!("{month:02}")),
            'd' => out.push_str(&format!("{day:02}")),
            'H' => out.push_str(&format!("{hour:02}")),
            'M' => out.push_str(&format!("{min:02}")),
            'S' => out.push_str(&format!("{sec:02}")),
            's' => out.push_str(&secs.to_string()),
            'F' => out.push_str(&format!("{year:04}-{month:02}-{day:02}")),
            'T' => out.push_str(&format!("{hour:02}:{min:02}:{sec:02}")),
            'Z' => out.push_str("UTC"),
            'z' => out.push_str("+0000"),
            other => return Err(other),
        }
    }
    Ok(out)
}

/// `date [-u] [+FORMAT]`
pub(super) fn date(io: &mut Io<'_>, args: &[String]) -> i32 {
    let mut utc = false;
    let mut format: Option<&str> = None;
    for arg in args {
        if arg == "-u" || arg == "--utc" {
            utc = true;
            continue;
        }
        if let Some(fmt) = arg.strip_prefix('+') {
            if format.is_some() {
                return io.decline("multiple format operands");
            }
            format = Some(fmt);
            continue;
        }
        return io.decline(format!("unsupported argument '{arg}'"));
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let fmt = match format {
        Some(f) if utc || !f.contains("%Z") && !f.contains("%z") => f,
        Some(_) => return io.decline("local timezone formatting requires system date"),
        None if utc => "%Y-%m-%dT%H:%M:%SZ",
        None => return io.decline("local timezone default format requires system date"),
    };
    let rendered = match format_utc(now, fmt) {
        Ok(s) => s,
        Err(spec) => return io.decline(format!("unsupported format specifier '%{spec}'")),
    };
    if writeln!(io.stdout, "{rendered}").is_err() {
        return 1;
    }
    0
}

fn file_type_label(ft: fs::FileType) -> &'static str {
    if ft.is_file() {
        "regular file"
    } else if ft.is_dir() {
        "directory"
    } else if ft.is_symlink() {
        "symbolic link"
    } else {
        "other"
    }
}

fn format_stat(name: &str, meta: &fs::Metadata, fmt: &str) -> Result<String, char> {
    let mut out = String::new();
    let mut chars = fmt.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            break;
        };
        match spec {
            '%' => out.push('%'),
            'n' => out.push_str(name),
            's' => out.push_str(&meta.len().to_string()),
            'F' => out.push_str(file_type_label(meta.file_type())),
            'Y' => {
                let secs = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                out.push_str(&secs.to_string());
            }
            'a' => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    out.push_str(&format!("{:o}", meta.permissions().mode() & 0o7777));
                }
                #[cfg(not(unix))]
                {
                    out.push_str(if meta.permissions().readonly() {
                        "444"
                    } else {
                        "644"
                    });
                }
            }
            other => return Err(other),
        }
    }
    Ok(out)
}

/// `stat [-L] [-c FORMAT] FILE...`
pub(super) fn stat(io: &mut Io<'_>, args: &[String]) -> i32 {
    let mut follow = false;
    let mut format: Option<String> = None;
    let mut files = Vec::new();
    let mut i = 0;
    let mut literal = false;
    while i < args.len() {
        let arg = &args[i];
        if !literal && arg == "--" {
            literal = true;
            i += 1;
            continue;
        }
        if !literal && arg == "-L" {
            follow = true;
            i += 1;
            continue;
        }
        if !literal && arg == "-c" {
            let Some(fmt) = args.get(i + 1) else {
                return usage_error(io, "option requires an argument -- 'c'");
            };
            format = Some(fmt.clone());
            i += 2;
            continue;
        }
        if !literal && let Some(fmt) = arg.strip_prefix("-c") {
            format = Some(fmt.to_owned());
            i += 1;
            continue;
        }
        if !literal && arg.starts_with('-') && arg.len() > 1 {
            return io.decline(format!("unsupported option '{arg}'"));
        }
        files.push(arg.as_str());
        i += 1;
    }
    if files.is_empty() {
        return usage_error(io, "missing operand");
    }
    let mut status = 0;
    for file in files {
        let path = io.path(file);
        let meta = if follow {
            fs::metadata(&path)
        } else {
            fs::symlink_metadata(&path)
        };
        let meta = match meta {
            Ok(m) => m,
            Err(err) => {
                let _ = writeln!(io.stderr, "stat: cannot stat '{file}': {}", err_text(&err));
                status = 1;
                continue;
            }
        };
        let line = if let Some(fmt) = &format {
            match format_stat(file, &meta, fmt) {
                Ok(s) => s,
                Err(spec) => return io.decline(format!("unsupported format specifier '%{spec}'")),
            }
        } else {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            let stamp = format_utc(mtime, "%Y-%m-%dT%H:%M:%SZ").unwrap_or_default();
            format!(
                "  File: {file}\n  Size: {}\t{}\nModify: {stamp}",
                meta.len(),
                file_type_label(meta.file_type())
            )
        };
        if writeln!(io.stdout, "{line}").is_err() {
            return 1;
        }
    }
    status
}

fn normalize_ws(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_ws = false;
    for ch in line.chars() {
        if ch == ' ' || ch == '\t' {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            in_ws = false;
            out.push(ch);
        }
    }
    out.trim_end_matches(' ').to_owned()
}

/// `diff [-u] [-q] [-b] FILE1 FILE2`
pub(super) fn diff(io: &mut Io<'_>, args: &[String]) -> i32 {
    let mut unified = false;
    let mut brief = false;
    let mut ignore_ws = false;
    let mut literal = false;
    let mut files = Vec::new();
    for arg in args {
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        if !literal && arg.starts_with('-') && arg.len() > 1 {
            for ch in arg[1..].chars() {
                match ch {
                    'u' => unified = true,
                    'q' => brief = true,
                    'b' => ignore_ws = true,
                    _ => return io.decline(format!("invalid option -- '{ch}'")),
                }
            }
            continue;
        }
        files.push(arg.as_str());
    }
    if files.len() != 2 {
        return usage_error(io, "requires two file operands");
    }
    let read_side = |io: &mut Io<'_>, name: &str| -> Result<String, i32> {
        if name == "-" {
            let mut s = String::new();
            if let Err(err) = io::Read::read_to_string(&mut io.stdin, &mut s) {
                let _ = writeln!(io.stderr, "diff: -: {}", err_text(&err));
                return Err(2);
            }
            return Ok(s);
        }
        let path = io.path(name);
        if io.guard_inprocess_lock_file(&path) {
            return Err(2);
        }
        match fs::read_to_string(&path) {
            Ok(s) => Ok(s),
            Err(err) => {
                let _ = writeln!(io.stderr, "diff: {name}: {}", err_text(&err));
                Err(2)
            }
        }
    };
    let left_text = match read_side(io, files[0]) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let right_text = match read_side(io, files[1]) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let left_lines: Vec<&str> = left_text.lines().collect();
    let right_lines: Vec<&str> = right_text.lines().collect();
    let same = if ignore_ws {
        left_lines.len() == right_lines.len()
            && left_lines
                .iter()
                .zip(right_lines.iter())
                .all(|(a, b)| normalize_ws(a) == normalize_ws(b))
    } else {
        left_lines == right_lines && left_text.ends_with('\n') == right_text.ends_with('\n')
    };
    if same {
        return 0;
    }
    if brief {
        let _ = writeln!(io.stdout, "Files {} and {} differ", files[0], files[1]);
        return 1;
    }
    // Simple LCS-free prefix/suffix diff hunk for clean, bounded unified or normal output.
    let mut prefix = 0;
    let eq = |a: &str, b: &str| {
        if ignore_ws {
            normalize_ws(a) == normalize_ws(b)
        } else {
            a == b
        }
    };
    while prefix < left_lines.len()
        && prefix < right_lines.len()
        && eq(left_lines[prefix], right_lines[prefix])
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < left_lines.len().saturating_sub(prefix)
        && suffix < right_lines.len().saturating_sub(prefix)
        && eq(
            left_lines[left_lines.len() - 1 - suffix],
            right_lines[right_lines.len() - 1 - suffix],
        )
    {
        suffix += 1;
    }
    let l_end = left_lines.len() - suffix;
    let r_end = right_lines.len() - suffix;
    if unified {
        let ctx_start = prefix.saturating_sub(3);
        let l_ctx_end = (l_end + 3).min(left_lines.len());
        let r_ctx_end = (r_end + 3).min(right_lines.len());
        let _ = writeln!(io.stdout, "--- {}", files[0]);
        let _ = writeln!(io.stdout, "+++ {}", files[1]);
        let _ = writeln!(
            io.stdout,
            "@@ -{},{} +{},{} @@",
            ctx_start + 1,
            l_ctx_end - ctx_start,
            ctx_start + 1,
            r_ctx_end - ctx_start
        );
        for line in &left_lines[ctx_start..prefix] {
            let _ = writeln!(io.stdout, " {line}");
        }
        for line in &left_lines[prefix..l_end] {
            let _ = writeln!(io.stdout, "-{line}");
        }
        for line in &right_lines[prefix..r_end] {
            let _ = writeln!(io.stdout, "+{line}");
        }
        for line in &left_lines[l_end..l_ctx_end] {
            let _ = writeln!(io.stdout, " {line}");
        }
    } else {
        for line in &left_lines[prefix..l_end] {
            let _ = writeln!(io.stdout, "< {line}");
        }
        let _ = writeln!(io.stdout, "---");
        for line in &right_lines[prefix..r_end] {
            let _ = writeln!(io.stdout, "> {line}");
        }
    }
    1
}

#[cfg(test)]
mod tests;
