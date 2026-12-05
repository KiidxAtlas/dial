//! Opt-in native dispatch benchmark; no model, network, or timing threshold.
//!
//! `cargo test --offline -p dial-tools --no-default-features --test search_performance -- --ignored --nocapture`
//! Keep the Cargo profile and filesystem consistent when comparing runs.

use dial_tools::tools::{Workspace, execute};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::time::{Duration, Instant, UNIX_EPOCH};

const DIRECTORIES: usize = 60;
const FILES_PER_DIRECTORY: usize = 200;
const TOTAL_FILES: usize = DIRECTORIES * FILES_PER_DIRECTORY;
const LINES: usize = 64;
const HIT: usize = 24;
const GLOB_LIMIT: usize = 20;
const SAMPLES: usize = 9;

fn file_path(index: usize) -> String {
    format!(
        "dir_{:02}{}file_{:03}.txt",
        index / FILES_PER_DIRECTORY,
        std::path::MAIN_SEPARATOR,
        index % FILES_PER_DIRECTORY,
    )
}

fn line_text(line: usize) -> String {
    if line == HIT {
        "needle matched payload".to_string()
    } else {
        format!("line {line:02} ordinary nonmatching payload")
    }
}

fn grep_body(limit: usize, context: usize) -> String {
    let mut expected = String::new();
    for file in 0..limit {
        let path = file_path(file);
        if file > 0 && context > 0 {
            expected.push_str("--\n");
        }
        for line in HIT - context..=HIT + context {
            let separator = if line == HIT { ':' } else { '-' };
            expected.push_str(&format!(
                "{path}{separator}{line}{separator}{}\n",
                line_text(line)
            ));
        }
    }
    expected
}

struct Case {
    label: &'static str,
    tool: &'static str,
    args: Value,
    body: String,
    cursor: Option<String>,
}

impl Case {
    fn sample(&self, ws: &Workspace) -> Duration {
        let start = Instant::now();
        let out = execute(ws, self.tool, &self.args, 20);
        let elapsed = start.elapsed();
        assert!(!out.is_error, "{}: {}", self.label, out.text);
        let (body, footer) = out.text.split_once("[coverage: ").unwrap();
        // Hashline headers may accompany grep's editable rows; measure rendering,
        // then compare all user-visible search rows and separators exactly.
        let rows: String = body
            .split_inclusive('\n')
            .filter(|row| {
                !row.trim_end().strip_prefix('[').is_some_and(|header| {
                    header
                        .strip_suffix(']')
                        .and_then(|header| header.rsplit_once('#'))
                        .is_some_and(|(path, tag)| {
                            !path.is_empty()
                                && tag.len() == 4
                                && tag.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                })
            })
            .collect();
        assert_eq!(rows, self.body, "{}", self.label);
        assert_eq!(out.text.matches("[coverage: ").count(), 1);
        let pages: Vec<Value> = footer
            .lines()
            .filter_map(|line| line.strip_prefix("[page: "))
            .map(|page| serde_json::from_str(page.strip_suffix(']').unwrap()).unwrap())
            .collect();
        if let Some(cursor) = &self.cursor {
            assert_eq!(pages.len(), 1, "{footer}");
            assert_eq!(pages[0]["next_cursor"], json!(cursor), "{footer}");
            assert!(pages[0].get("unused_skip").is_none(), "{footer}");
        } else {
            assert!(pages.is_empty(), "{footer}");
            assert!(footer.contains("results=0; walk complete"), "{footer}");
        }
        elapsed
    }
}

#[test]
#[ignore = "opt-in timing on a generated 12,000-file tree"]
fn search_performance() {
    let temp_base = std::env::temp_dir().canonicalize().unwrap();
    let tree = tempfile::tempdir_in(temp_base).unwrap();
    let ws = Workspace::new(tree.path()).unwrap();
    let contents: String = (1..=LINES).map(|n| line_text(n) + "\n").collect();
    // Shuffled timestamp buckets with ties deliberately exercise the path tie-break.
    let mut by_time = vec![Vec::new(); TOTAL_FILES / 2];
    for dir in 0..DIRECTORIES {
        fs::create_dir(tree.path().join(format!("dir_{dir:02}"))).unwrap();
    }
    for index in 0..TOTAL_FILES {
        let path = file_path(index);
        let bucket = ((index * 7_919) % TOTAL_FILES) / 2;
        let mut file = File::create(tree.path().join(&path)).unwrap();
        file.write_all(contents.as_bytes()).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + bucket as u64))
            .unwrap();
        // Fixture generation visits every path in lexical order.
        by_time[bucket].push(path + "\n");
    }
    let ranked: Vec<String> = by_time.into_iter().rev().flatten().collect();
    let glob = |label, skip: usize| Case {
        label,
        tool: "glob",
        args: json!({"pattern": "*.txt", "sort": "mtime", "limit": GLOB_LIMIT, "cursor": skip.to_string()}),
        body: ranked[skip..skip + GLOB_LIMIT].concat(),
        cursor: Some((skip + GLOB_LIMIT).to_string()),
    };
    let grep = |label, limit, context| Case {
        label,
        tool: "grep",
        args: json!({"pattern": "needle", "glob": "*.txt", "limit": limit, "context": context}),
        body: grep_body(limit, context),
        cursor: Some(format!("0:0:{}", file_path(limit))),
    };
    let cases = [
        glob("glob mtime first page", 0),
        glob("glob mtime deep page", 11_000),
        Case {
            label: "grep literal miss",
            tool: "grep",
            args: json!({"pattern": "absent-needle", "literal": true, "glob": "*.txt"}),
            body: "no matches\n".to_string(),
            cursor: None,
        },
        grep("grep first page", 8, 0),
        grep("grep first page with context=2", 8, 2),
        grep("grep wide page with context=2", 128, 2),
    ];
    let mut samples = vec![Vec::new(); cases.len()];
    // Round-robin including one unreported warmup; do not time fixture setup or assertions.
    for round in 0..=SAMPLES {
        for (case, elapsed) in cases.iter().zip(&mut samples) {
            let duration = case.sample(&ws);
            if round != 0 {
                elapsed.push(duration);
            }
        }
    }
    for (case, elapsed) in cases.iter().zip(&mut samples) {
        elapsed.sort_unstable();
        let millis = |sample: usize| elapsed[sample].as_secs_f64() * 1_000.0;
        println!(
            "{}: min={:.3} median={:.3} max={:.3} ms (n={SAMPLES})",
            case.label,
            millis(0),
            millis(SAMPLES / 2),
            millis(SAMPLES - 1)
        );
    }
}
