//! One aligned text layout for tabular rows: CSV/TSV, Parquet/Arrow, spreadsheets and SQLite.
//!
//! Every cell is written in full (callers bound cell length); columns are padded to the widest
//! cell up to [`MAX_PAD`] characters, so one long value never stretches a whole column. Control
//! characters and the `|` separator are escaped, so each row is exactly one line.
use std::fmt::Write as _;

#[cfg(test)]
mod tests;

/// Padding stops at this width; a longer cell is written whole and shifts only its own row.
const MAX_PAD: usize = 32;
pub(in crate::tools::fs::documents) const DEFAULT_ROWS: usize = 100;
pub(in crate::tools::fs::documents) const MAX_ROWS: usize = 10_000;

/// A `:rows=O` or `:rows=O+N` selector (zero-based offset, default `0+100`, N at most 10,000).
pub(in crate::tools::fs::documents) fn window(
    member: Option<&str>,
) -> Result<(usize, usize), String> {
    let Some(member) = member else {
        return Ok((0, DEFAULT_ROWS));
    };
    let usage = || format!("row selector must be :rows=O or :rows=O+N (N <= {MAX_ROWS})");
    let spec = member.strip_prefix("rows=").ok_or_else(usage)?;
    let (offset, count) = spec.split_once('+').unwrap_or((spec, "100"));
    let offset = offset.parse().map_err(|_| usage())?;
    let count: usize = count.parse().map_err(|_| usage())?;
    if count == 0 || count > MAX_ROWS {
        return Err(usage());
    }
    Ok((offset, count))
}

/// One line per cell: newlines, tabs and carriage returns become `\n`, `\t`, `\r`; `|` is `\|`.
pub(in crate::tools::fs::documents) fn cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '|' => out.push_str("\\|"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// Render `header` and `rows` (already escaped with [`cell`]) as `a | b` lines under a `-+-`
/// rule. Ragged rows are padded with empty cells; trailing padding is trimmed.
pub(in crate::tools::fs::documents) fn render(header: &[String], rows: &[Vec<String>]) -> String {
    let columns = rows
        .iter()
        .map(Vec::len)
        .chain(std::iter::once(header.len()))
        .max()
        .unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for row in std::iter::once(header).chain(rows.iter().map(Vec::as_slice)) {
        for (width, value) in widths.iter_mut().zip(row) {
            *width = (*width).max(value.chars().count().min(MAX_PAD));
        }
    }
    let line = |out: &mut String, row: &[String]| {
        let mut text = String::new();
        for (index, (value, width)) in row.iter().zip(&widths).enumerate() {
            if index > 0 {
                text.push_str(" | ");
            }
            let _ = write!(text, "{value:<width$}");
        }
        out.push_str(text.trim_end());
        out.push('\n');
    };
    let mut out = String::new();
    line(&mut out, header);
    let rule: Vec<String> = widths.iter().map(|w| "-".repeat((*w).max(1))).collect();
    out.push_str(&rule.join("-+-"));
    out.push('\n');
    for row in rows {
        line(&mut out, row);
    }
    out
}

/// `[rows A..B of T]`, the table, then `[more rows: :rows=B+N]` while rows remain.
pub(in crate::tools::fs::documents) fn page(
    out: &mut String,
    header: &[String],
    rows: &[Vec<String>],
    first: usize,
    count: usize,
    total: usize,
) {
    let end = first + rows.len();
    let _ = writeln!(out, "[rows {first}..{end} of {total}]");
    out.push_str(&render(header, rows));
    if end < total {
        let _ = writeln!(out, "[more rows: :rows={end}+{count}]");
    }
}

// Aggregate the source cells, not the escaped/clipped strings used to render a page.
pub(in crate::tools::fs::documents) const PROFILE_ROWS: usize = 256;
pub(in crate::tools::fs::documents) const PROFILE_COLUMNS: usize = 16;

#[derive(Default)]
pub(in crate::tools::fs::documents) struct Column {
    kinds: std::collections::BTreeMap<&'static str, usize>,
    frequencies: std::collections::HashMap<(&'static str, String), usize>,
    numbers: Vec<f64>,
}

impl Column {
    pub(in crate::tools::fs::documents) fn count(&mut self, kind: &'static str) {
        *self.kinds.entry(kind).or_default() += 1;
    }

    pub(in crate::tools::fs::documents) fn scalar(&mut self, kind: &'static str, value: &str) {
        if value.len() > 256 {
            self.count("oversize");
            return;
        }
        self.count(kind);
        *self
            .frequencies
            .entry((kind, value.to_owned()))
            .or_default() += 1;
        if matches!(kind, "int" | "float")
            && let Ok(n) = value.parse::<f64>()
            && n.is_finite()
        {
            self.numbers.push(n);
        }
    }

    pub(in crate::tools::fs::documents) fn lexical(&mut self, value: &str) {
        let value = value.trim();
        let kind = if value.is_empty() {
            return self.count("blank");
        } else if value.len() > 256 {
            return self.count("oversize");
        } else if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
            "bool"
        } else if value.parse::<i128>().is_ok() {
            "int"
        } else if let Ok(n) = value.parse::<f64>() {
            if n.is_finite() { "float" } else { "nonfinite" }
        } else {
            "text"
        };
        self.scalar(kind, value);
    }

    pub(in crate::tools::fs::documents) fn report(
        mut self,
        out: &mut String,
        name: &str,
        rows: usize,
    ) {
        let missing = rows - self.kinds.values().sum::<usize>();
        let label = cell(&name.chars().take(48).collect::<String>());
        let _ = write!(out, "{label}:");
        for (kind, count) in self.kinds {
            let _ = write!(out, " {kind}={count}");
        }
        if missing != 0 {
            let _ = write!(out, " missing={missing}");
        }
        if let Some(peak) = self.frequencies.values().max() {
            let _ = write!(out, " distinct={} peak={peak}", self.frequencies.len());
        }
        let numbers = &mut self.numbers;
        if numbers.len() >= 8 {
            numbers.sort_unstable_by(f64::total_cmp);
            let q1 = numbers[numbers.len() / 4];
            let q3 = numbers[3 * numbers.len() / 4];
            let fence = 1.5 * (q3 - q1);
            let tails = numbers
                .iter()
                .filter(|&&n| n < q1 - fence || n > q3 + fence)
                .count();
            if tails != 0 {
                let _ = write!(out, " outside_1.5IQR≈{tails}");
            }
        }
        out.push('\n');
    }
}

pub(in crate::tools::fs::documents) fn profile_header(format: &str, rows: usize) -> String {
    format!(
        "{format} profile: first {rows} records (cap {PROFILE_ROWS}; not validation); up to {PROFILE_COLUMNS} columns (names clipped to 48 chars). Distinct/peak frequency: scalar values up to 256 bytes only.\n"
    )
}
