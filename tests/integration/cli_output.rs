//! What `dial <command>` prints: it fits a real terminal, colour never changes the text, `--json`
//! keeps its documented top-level keys, and commands that only read start quickly.

use dial::config::paths::Layout;
use dial::storage::session::{Session, SessionMeta};
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for name in ["home", "dial", "project"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        let skill = root
            .path()
            .join("project/.dial/skills/a-skill-with-a-long-name");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            format!(
                "---\nname: a-skill-with-a-long-name\ndescription: {}\n---\nBody.\n",
                "Explains one thing at length. ".repeat(8)
            ),
        )
        .unwrap();
        let layout =
            Layout::with_user_dir(&root.path().join("project"), root.path().join("dial")).unwrap();
        let meta = SessionMeta {
            model: "a-provider/a-model-with-a-long-name".into(),
        };
        let mut session = Session::create(&layout, meta).unwrap();
        for (role, content) in [
            ("user", "A long first request. ".repeat(8)),
            ("assistant", "An answer.".into()),
        ] {
            session
                .append(json!({"role": role, "content": content}))
                .unwrap();
        }
        let fixture = Self { root };
        let added = fixture
            .command(&["schedule", "add", "--every", "1h", "check the build"])
            .output()
            .unwrap();
        assert!(added.status.success(), "{added:?}");
        fixture
    }

    /// Only the fixture's own directories are visible, so results do not depend on the host.
    fn command(&self, args: &[&str]) -> Command {
        let path = |name: &str| self.root.path().join(name);
        let mut command = Command::new(env!("CARGO_BIN_EXE_dial"));
        command
            .args(args)
            .current_dir(path("project"))
            .env("HOME", path("home"))
            .env("USERPROFILE", path("home"))
            .env("DIAL_HOME", path("dial"))
            .env("TERM", "xterm-256color")
            .env("LANG", "en_US.UTF-8")
            .env_remove("LC_ALL")
            .env_remove("NO_COLOR")
            .env_remove("CI")
            .stdin(Stdio::null());
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.command(args).arg("--json").output().unwrap();
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): {}",
                String::from_utf8_lossy(&output.stderr)
            )
        })
    }
}

/// The documented top-level keys, in `docs/scripting.md`. Scripts depend on them: adding a key is
/// compatible, removing or renaming one is not.
#[test]
fn json_output_keeps_its_top_level_keys() {
    let fixture = Fixture::new();
    let docs = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/scripting.md"),
    )
    .unwrap();
    for (command, keys) in [
        ("sessions", &["sessions", "total"][..]),
        ("config list", &["settings"]),
        ("config get approval", &["key", "value"]),
        ("models status", &["models", "memory_bytes", "stats"]),
        ("skills", &["skills"]),
        ("skills installed", &["packages"]),
        ("skills search", &["registries"]),
        ("schedule", &["schedules"]),
        ("auth accounts", &["providers"]),
        ("stats", &["overall", "by_model", "by_project", "by_tool"]),
        ("doctor", &["capabilities", "notes"]),
        ("lsp", &["candidates", "sessions"]),
        ("images", &["count", "bytes", "store"]),
        ("rules", &["enabled", "rules", "warnings"]),
    ] {
        let args: Vec<_> = command.split(' ').collect();
        let value = fixture.json(&args);
        let documented = docs
            .lines()
            .find(|line| line.starts_with(&format!("| `dial {command}` ")))
            .unwrap_or_else(|| panic!("docs/scripting.md does not document `dial {command}`"));
        for key in keys {
            assert!(value.get(key).is_some(), "{command}: no {key:?} in {value}");
            assert!(
                documented.contains(&format!("`{key}`")),
                "docs/scripting.md does not name {key:?} for `dial {command}`"
            );
        }
    }
    assert!(fixture.json(&["ps"]).is_array());
    let failed = fixture.json(&["sessions", "show", "missing"]);
    assert!(failed["error"].is_string(), "{failed}");
}

/// Previewing a removal says what would go and leaves it there.
#[test]
fn a_dry_run_removes_nothing() {
    let fixture = Fixture::new();
    let run = |args: &[&str]| {
        let output = fixture.command(args).output().unwrap();
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };
    assert!(run(&["config", "set", "ui.show_tools", "false"]).0);
    for (preview, names, read) in [
        (
            &["schedule", "remove", "s1", "--dry-run"][..],
            "s1 (every 1h): check the build",
            &["schedule", "list", "--json"][..],
        ),
        (
            &["config", "reset", "ui.show_tools", "--dry-run"],
            "ui.show_tools = false",
            &["config", "get", "ui.show_tools"],
        ),
        (
            &["sessions", "delete", "latest", "--dry-run"],
            "A long first request.",
            &["sessions", "--json"],
        ),
        (
            &["auth", "logout", "kimi-code", "--dry-run"],
            "Kimi Code",
            &["auth", "accounts", "--json"],
        ),
    ] {
        let before = run(read);
        let (ok, text) = run(preview);
        assert!(ok && text.contains("Would"), "{preview:?}: {text}");
        assert!(text.contains(names), "{preview:?}: {text}");
        assert_eq!(run(read), before, "{preview:?} changed something");
    }
    // A name that does not exist fails in a preview just as it would for real.
    for args in [
        ["schedule", "remove", "missing", "--dry-run"],
        ["skills", "remove", "missing", "--dry-run"],
    ] {
        assert!(!run(&args).0, "{args:?}");
    }
}

/// Generous for a debug build on a busy machine: it catches network calls, full catalog loads and
/// server starts on commands that should only parse arguments and read a few files.
#[test]
fn commands_that_only_read_start_quickly() {
    const LIMIT: Duration = Duration::from_secs(2);
    let fixture = Fixture::new();
    for args in [&["--version"][..], &["--help"], &["sessions"]] {
        // The best of three ignores one-off costs such as the first load of the executable.
        let best = (0..3)
            .map(|_| {
                let started = Instant::now();
                let output = fixture.command(args).output().unwrap();
                assert!(output.status.success(), "{args:?}");
                started.elapsed()
            })
            .min()
            .unwrap();
        assert!(best < LIMIT, "{args:?} took {best:?}");
    }
}

#[cfg(unix)]
mod terminal {
    use super::*;
    use dial::platform::terminal;
    use std::io::{ErrorKind, Read};

    /// Room for the `label:` that can precede a path on its row.
    const LABEL: usize = 12;

    /// Standard output of a command whose stdout is a terminal of this width.
    fn on_terminal(fixture: &Fixture, columns: u16, args: &[&str]) -> String {
        let (mut master, slave) = terminal::open(40, columns).unwrap();
        let mut child = fixture
            .command(args)
            .arg("--no-pager")
            .stdout(slave)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut bytes = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            // Sampled before reading, so output written just before the exit is still drained.
            let exited = child.try_wait().unwrap().is_some();
            match master.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    bytes.extend_from_slice(&buffer[..read]);
                    continue;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                // Linux reports EIO once the child has closed the terminal.
                Err(_) => break,
            }
            if exited {
                break;
            }
            assert!(Instant::now() < deadline, "{args:?} did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        child.wait().unwrap();
        String::from_utf8(bytes).unwrap().replace('\r', "")
    }

    fn without_colour(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once("\x1b[") {
            out.push_str(before);
            let end = after.find('m').expect("only colour sequences are printed");
            assert!(
                after[..end].chars().all(|c| c.is_ascii_digit() || c == ';'),
                "not a colour sequence: {after:?}"
            );
            rest = &after[end + 1..];
        }
        out + rest
    }

    #[test]
    fn output_fits_the_terminal_and_colour_only_adds_colour() {
        let fixture = Fixture::new();
        let mut wide = Vec::new();
        for command in [
            "sessions",
            "sessions show latest",
            "config list",
            "config list --changed",
            "models status",
            "skills",
            "skills installed",
            "schedule",
            "auth",
            "auth accounts",
            "login",
            "stats",
            "doctor",
            "lsp",
            "images",
            "rules",
            "gc",
            "config get approval",
            "config path",
            "models",
            "models ls --all",
            "models find qwen",
            "models recommend",
            "models favorites",
            "sessions search request",
            "skills --verbose",
            "schedule log s1",
            "schedule remove s1 --dry-run",
            "stats --by model",
            "understanding",
            "experience",
            "images doctor",
            "help approvals",
            "help scripting",
            "help sessions",
            "-h",
            "--help",
        ] {
            let args: Vec<_> = command.split(' ').collect();
            for columns in [60, 80, 120] {
                let plain = on_terminal(
                    &fixture,
                    columns,
                    &[&args[..], &["--color", "never"]].concat(),
                );
                assert!(!plain.contains('\x1b'), "{command}: {plain:?}");
                for line in plain.lines() {
                    // A link or path too long for a labelled row stays whole, so it can be copied.
                    let breakable = line
                        .split(' ')
                        .all(|word| dial::ui::text::width(word) + LABEL <= usize::from(columns));
                    let width = dial::ui::text::width(line);
                    if breakable && width > usize::from(columns) {
                        wide.push(format!(
                            "`dial {command}` is {width} wide at {columns} columns: {line}"
                        ));
                    }
                }
                let coloured = on_terminal(
                    &fixture,
                    columns,
                    &[&args[..], &["--color", "always"]].concat(),
                );
                assert_eq!(without_colour(&coloured), plain, "{command} at {columns}");
            }
        }
        assert!(wide.is_empty(), "{}", wide.join("\n"));
    }
}
