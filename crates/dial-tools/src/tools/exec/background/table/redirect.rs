//! Failure lines a command sends to a file. `cargo test > log` prints nothing, so without this a
//! failing run stays unnoticed until it exits, and a hung one never does.

use super::LiveFailure;
use crate::tools::exec::output_index::Index;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Time between reads of the targets.
const READ_EVERY: Duration = Duration::from_secs(1);
/// Most bytes scanned per read; a faster writer is followed from its newest output.
const READ_LIMIT: u64 = 256 * 1024;
const MAX_TARGETS: usize = 3;

pub(super) struct Redirects {
    targets: Vec<Target>,
    last: Option<Instant>,
    /// When the command started: a file not written since holds someone else's output.
    since: SystemTime,
}

struct Target {
    path: PathBuf,
    /// An append target keeps older runs' output, which is not this job's news.
    append: bool,
    offset: Option<u64>,
    scan: LiveFailure,
    lines: Index,
}

impl Redirects {
    pub(super) fn new(command: &str, cwd: &Path, root: &Path, running_for: Duration) -> Self {
        let targets = targets(command, cwd, root)
            .into_iter()
            .map(|(path, append)| Target {
                offset: append.then(|| std::fs::metadata(&path).map_or(0, |meta| meta.len())),
                path,
                append,
                scan: LiveFailure::default(),
                lines: Index::default(),
            })
            .collect();
        Self {
            targets,
            last: None,
            // File times are coarser than the clock, so allow a second.
            since: SystemTime::now() - running_for - Duration::from_secs(1),
        }
    }

    /// Where the output goes and how fresh it is, for a job whose own output says nothing.
    pub(super) fn describe(&self) -> Option<String> {
        let files: Vec<String> = self
            .targets
            .iter()
            .filter_map(|target| {
                let meta = std::fs::metadata(&target.path).ok()?;
                let written = meta.modified().ok()?;
                (meta.is_file() && written >= self.since).then(|| {
                    format!(
                        "{} ({} bytes, last written {} ago)",
                        target.path.display(),
                        meta.len(),
                        super::idle::duration(written.elapsed().unwrap_or_default())
                    )
                })
            })
            .collect();
        (!files.is_empty()).then(|| files.join(", "))
    }

    /// New failure lines, each naming its file. `observe` sees every new line, for progress.
    pub(super) fn poll(&mut self, mut observe: impl FnMut(&str)) -> Vec<String> {
        if self.targets.is_empty() || self.last.is_some_and(|at| at.elapsed() < READ_EVERY) {
            return Vec::new();
        }
        self.last = Some(Instant::now());
        let mut found = Vec::new();
        for target in &mut self.targets {
            target.read(self.since, &mut observe);
            let name = target.path.display();
            found.extend(
                std::mem::take(&mut target.scan.pending)
                    .into_iter()
                    .map(|(_, line)| format!("{line} (in {name})")),
            );
        }
        found
    }
}

impl Target {
    fn read(&mut self, since: SystemTime, observe: impl FnMut(&str)) {
        // Never block on a FIFO or device named as a target.
        let Ok(meta) = std::fs::metadata(&self.path) else {
            return;
        };
        if !meta.is_file() || meta.modified().is_ok_and(|at| at < since) {
            return;
        }
        let len = meta.len();
        let mut offset = self.offset.unwrap_or(0);
        if len < offset {
            // Truncated and rewritten.
            offset = 0;
            self.scan.partial.clear();
            self.lines = Index::default();
        }
        if len - offset > READ_LIMIT {
            offset = len - READ_LIMIT;
            self.scan.partial.clear();
            self.scan.dropping_line = true;
            self.lines = Index::default();
        }
        let mut bytes = Vec::new();
        let read = File::open(&self.path).and_then(|mut file| {
            file.seek(SeekFrom::Start(offset))?;
            file.take(len - offset).read_to_end(&mut bytes)
        });
        if read.is_ok() {
            self.scan.push(offset, &bytes);
            self.lines.feed_with(&bytes, observe);
            self.offset = Some(offset + bytes.len() as u64);
        } else if self.append {
            self.offset = Some(offset);
        }
    }
}

/// Files that receive stdout or stderr, with whether they are appended to. Only literal paths and
/// a leading `$TMPDIR` are followed: anything else would need the shell to expand it. Relative
/// paths start at `cwd`; `$TMPDIR` is the scratch folder under the workspace `root`.
fn targets(command: &str, cwd: &Path, root: &Path) -> Vec<(PathBuf, bool)> {
    let script = command.split("<<").next().unwrap_or(command);
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    let mut chars = script.chars().peekable();
    let mut quote = None;
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (None, '\'' | '"') => quote = Some(ch),
            (Some(open), _) if ch == open => quote = None,
            (None, '>') => {
                let append = chars.next_if_eq(&'>').is_some();
                chars.next_if_eq(&'|');
                if chars.peek() == Some(&'&') {
                    continue;
                }
                while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
                let mut word = String::new();
                let mut inner = None;
                let mut literal = true;
                while let Some(&c) = chars.peek() {
                    match (inner, c) {
                        (None, ' ' | '\t' | '\n' | ';' | '&' | '|' | ')' | '<' | '>') => break,
                        (None, '\'' | '"') => inner = Some(c),
                        (Some(open), _) if c == open => inner = None,
                        _ => {
                            literal &= !matches!(c, '`' | '*' | '?' | '\\');
                            word.push(c);
                        }
                    }
                    chars.next();
                }
                let (base, rest) = match ["$TMPDIR/", "${TMPDIR}/"]
                    .iter()
                    .find_map(|prefix| word.strip_prefix(prefix))
                {
                    Some(rest) => (root.join(crate::workspace_copy::SCRATCH_DIR), rest),
                    None => (cwd.to_path_buf(), word.as_str()),
                };
                if !literal || rest.is_empty() || rest.contains(['$', '~']) || rest == "/dev/null" {
                    continue;
                }
                let path = base.join(rest);
                if found.len() < MAX_TARGETS && !found.iter().any(|(seen, _)| *seen == path) {
                    found.push((path, append));
                }
            }
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests;
