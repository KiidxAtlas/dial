//! The conservative bracket, indentation and Markdown heading heuristic behind `N*` block anchors.

pub(crate) const HASH_COMMENT_EXTS: &[&str] = &[
    "py", "sh", "bash", "zsh", "rb", "toml", "yaml", "yml", "pl", "r", "mk", "cfg", "ini", "conf",
    "ex", "exs", "nim",
];
pub(crate) const CHAR_LITERAL_EXTS: &[&str] = &[
    "rs", "c", "h", "cc", "cpp", "hpp", "cs", "java", "go", "kt", "swift", "scala", "zig",
];

pub(crate) struct Scanner {
    balance: i64,
    in_block_comment: bool,
    hash_comments: bool,
    char_literals: bool,
}

impl Scanner {
    pub(crate) fn new(ext: &str) -> Scanner {
        Scanner {
            balance: 0,
            in_block_comment: false,
            hash_comments: HASH_COMMENT_EXTS.contains(&ext),
            char_literals: CHAR_LITERAL_EXTS.contains(&ext),
        }
    }

    /// Feed one line. Returns the line with strings/comments blanked is not
    /// needed; only the running balance and the "ends with colon" flag matter.
    pub(crate) fn line(&mut self, text: &str) -> bool {
        let cs: Vec<char> = text.chars().collect();
        let mut i = 0;
        let mut last_significant = None;
        while i < cs.len() {
            let c = cs[i];
            let next = cs.get(i + 1).copied();
            if self.in_block_comment {
                if c == '*' && next == Some('/') {
                    self.in_block_comment = false;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            match c {
                '/' if !self.hash_comments && next == Some('/') => break,
                '/' if !self.hash_comments && next == Some('*') => {
                    self.in_block_comment = true;
                    i += 2;
                    continue;
                }
                '#' if self.hash_comments => break,
                '"' | '`' => {
                    i = skip_string(&cs, i, c);
                    last_significant = Some(c);
                    continue;
                }
                '\'' => {
                    if self.char_literals {
                        i = skip_char_literal(&cs, i);
                    } else {
                        i = skip_string(&cs, i, '\'');
                    }
                    last_significant = Some(c);
                    continue;
                }
                '(' | '[' | '{' => self.balance += 1,
                ')' | ']' | '}' => self.balance -= 1,
                _ => {}
            }
            if !c.is_whitespace() {
                last_significant = Some(c);
            }
            i += 1;
        }
        last_significant == Some(':')
    }
}

pub(crate) fn skip_string(cs: &[char], start: usize, quote: char) -> usize {
    let mut i = start + 1;
    while i < cs.len() {
        match cs[i] {
            '\\' => i += 2,
            c if c == quote => return i + 1,
            _ => i += 1,
        }
    }
    cs.len()
}

pub(crate) fn skip_char_literal(cs: &[char], start: usize) -> usize {
    // 'x' or '\n' / '\u{..}' ; anything else (a lifetime like 'a) is one char.
    if cs.get(start + 1) == Some(&'\\') {
        let end = (start + 12).min(cs.len());
        if let Some(offset) = cs
            .get(start + 2..end)
            .and_then(|window| window.iter().position(|&c| c == '\''))
        {
            return start + 2 + offset + 1;
        }
    } else if cs.get(start + 2) == Some(&'\'') {
        return start + 3;
    }
    start + 1
}

/// Width of `line`'s leading whitespace (a tab counts as 4).
pub fn indent_of(line: &str) -> usize {
    let mut width = 0;
    for c in line.chars() {
        match c {
            ' ' => width += 1,
            '\t' => width += 4,
            _ => break,
        }
    }
    width
}

/// Whether `line` is empty or whitespace.
pub fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

pub(crate) fn is_prefix_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('@') || t.starts_with("#[") || t.starts_with("#![") || t.starts_with("///")
}

pub(crate) fn heading_level(line: &str) -> Option<usize> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            return Some(hashes);
        }
    }
    None
}

/// Last line (1-based, inclusive) of the construct that starts on line `n`.
pub fn block_end<S: AsRef<str>>(lines: &[S], n: usize, ext: &str) -> Result<usize, String> {
    let len = lines.len();
    if n == 0 || n > len {
        return Err(format!("line {n} is outside the file ({len} lines)"));
    }
    let at = |i: usize| lines[i - 1].as_ref();
    if is_blank(at(n)) {
        return Err(format!(
            "line {n} is blank; anchor the first line of the construct (or use an explicit range)"
        ));
    }
    if matches!(ext, "md" | "markdown" | "mdx")
        && let Some(level) = heading_level(at(n))
    {
        return markdown_end(lines, n, level);
    }
    let mut open = n;
    while open < len && is_prefix_line(at(open)) {
        open += 1;
    }
    if is_prefix_line(at(open)) {
        return Err(format!(
            "line {n} is a decorator/attribute with no declaration after it; use an explicit range"
        ));
    }
    let mut scanner = Scanner::new(ext);
    scanner.line(at(open));
    let mut end;
    if scanner.balance < 0 {
        return Err(format!(
            "line {n} starts with a closing delimiter; anchor the line that OPENS the block (or use an explicit range)"
        ));
    }
    if scanner.balance > 0 {
        end = scan_until_balanced(lines, &mut scanner, open, n)?;
        if ends_with_colon_at(lines, end, ext) {
            end = end.max(indent_end(lines, end, indent_of(at(open))));
        }
    } else {
        let allman = open < len
            && at(open + 1).trim_start().starts_with('{')
            && indent_of(at(open + 1)) <= indent_of(at(open));
        if allman {
            end = scan_until_balanced(lines, &mut scanner, open + 1, n).map(|e| e.max(open + 1))?;
        } else {
            end = indent_end(lines, open, indent_of(at(open)));
        }
    }
    if end <= n {
        return Err(format!(
            "line {n} is a single-line construct; use the explicit range form `{n}.={n}` instead of `{n}*`"
        ));
    }
    Ok(end)
}

pub(crate) fn ends_with_colon_at<S: AsRef<str>>(lines: &[S], end: usize, ext: &str) -> bool {
    let mut scanner = Scanner::new(ext);
    scanner.line(lines[end - 1].as_ref())
}

/// Continue feeding lines from `from` (the scanner already consumed `from` or,
/// for Allman style, will consume it now) until the balance returns to zero.
pub(crate) fn scan_until_balanced<S: AsRef<str>>(
    lines: &[S],
    scanner: &mut Scanner,
    from: usize,
    anchor: usize,
) -> Result<usize, String> {
    let len = lines.len();
    let mut i = from;
    if scanner.balance == 0 {
        // Allman: the opener line itself has not been scanned yet.
        scanner.line(lines[i - 1].as_ref());
        if scanner.balance <= 0 {
            return Ok(i);
        }
    }
    while i < len {
        i += 1;
        scanner.line(lines[i - 1].as_ref());
        if scanner.balance < 0 {
            return Err(format!(
                "line {anchor}: brackets are unbalanced near line {i}; use an explicit range"
            ));
        }
        if scanner.balance == 0 {
            return Ok(i);
        }
    }
    Err(format!(
        "line {anchor}: the bracket opened there is never closed; use an explicit range"
    ))
}

/// Last non-blank line after `open` that belongs to an indented body; `open` if none.
pub(crate) fn indent_end<S: AsRef<str>>(lines: &[S], open: usize, base_indent: usize) -> usize {
    let mut end = open;
    for i in open + 1..=lines.len() {
        let line = lines[i - 1].as_ref();
        if is_blank(line) {
            continue;
        }
        if indent_of(line) > base_indent {
            end = i;
        } else {
            break;
        }
    }
    end
}

pub(crate) fn markdown_end<S: AsRef<str>>(
    lines: &[S],
    n: usize,
    level: usize,
) -> Result<usize, String> {
    let mut in_fence = false;
    let mut end = lines.len();
    for i in n + 1..=lines.len() {
        let line = lines[i - 1].as_ref();
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence && heading_level(line).is_some_and(|l| l <= level) {
            end = i - 1;
            break;
        }
    }
    while end > n && is_blank(lines[end - 1].as_ref()) {
        end -= 1;
    }
    if end <= n {
        return Err(format!(
            "heading on line {n} has no body; use the explicit range form `{n}.={n}` instead of `{n}*`"
        ));
    }
    Ok(end)
}
