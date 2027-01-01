use super::*;
use std::path::Path;

use brush_builtins::{BuiltinSet, ShellBuilderExt};
use brush_core::{ProfileLoadBehavior, RcLoadBehavior, SourceInfo};

/// Runs `script` in a fresh embedded shell whose working directory is `dir`. Returns the exit
/// status of the script's last command.
pub(super) fn run_script(dir: &Path, script: &str) -> u8 {
    // Parallel shells each hold a runtime, pipes and redirect files; macOS's default 256
    // descriptors run out (`Too many open files`), which surfaces as exit 126 or lost output.
    crate::llm::fake::raise_fd_limit();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut shell = brush_core::Shell::builder()
            .default_builtins(BuiltinSet::BashMode)
            .builtins(crate::embedded_shell::builtins::registrations())
            .profile(ProfileLoadBehavior::Skip)
            .rc(RcLoadBehavior::Skip)
            .interactive(false)
            .shell_name("bash".to_owned())
            .build()
            .await
            .unwrap();
        let params = shell.default_exec_params();
        let cwd = dir.display().to_string().replace('\'', r"'\''");
        let script = format!("cd '{cwd}' || exit 3\n{script}");
        let result = shell
            .run_string(script, &SourceInfo::default(), &params)
            .await
            .unwrap();
        u8::from(&result.exit_code)
    })
}

/// Runs one builtin in `cwd` with `args` and `stdin`. Returns `(status, stdout, stderr)`.
pub(super) fn run(f: RunFn, cwd: &Path, args: &[&str], stdin: &str) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let mut input = stdin.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut err: Vec<u8> = Vec::new();
    let code = f(
        &mut Io {
            name: "cmd",
            cwd,
            env: &[],
            synopsis: "",
            stdin: &mut input,
            stdout: &mut out,
            stderr: &mut err,
            fds: &[],
            declined: None,
        },
        &args,
    );
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn every_command_has_a_unique_name_and_synopsis() {
    let mut names: Vec<&str> = UTILS.iter().map(|u| u.name).collect();
    names.sort_unstable();
    let unique = names.len();
    names.dedup();
    assert_eq!(names.len(), unique);
    assert!(UTILS.iter().all(|u| u.synopsis.starts_with(u.name)));
}

#[test]
fn registrations_cover_every_command() {
    assert_eq!(registrations().len(), UTILS.len());
}

/// Dial's `kill` replaces brush's on every OS: it sends `TERM` by default, as bash does.
#[cfg(unix)]
#[test]
fn kill_sends_term_by_default_and_reports_missing_processes() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"sleep 30 & p=$!
kill -0 "$p" || exit 10
kill "$p"; wait "$p"
[ $? -eq 143 ] || exit 11
kill "$p" 2>/dev/null && exit 12
[ "$(kill -l TERM)" = 15 ] || exit 13
kill -s KILL nope 2>/dev/null; [ $? -eq 2 ] || exit 14"#;
    assert_eq!(run_script(dir.path(), script), 0);
}

/// Options outside a bundled command's subset run the `PATH` program of the same name with the
/// unchanged arguments, standard input and redirections. Without one, the usage error stands.
#[cfg(unix)]
#[test]
fn declined_options_run_the_path_program_or_report_usage() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("grep");
    std::fs::write(
        &fake,
        "#!/bin/sh\nread line\necho \"system grep $* <$line>\"\nexit 7\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = r#"PATH="$PWD/bin"
out=$(echo input | grep -P 'a b')
[ $? -eq 7 ] || exit 10
[ "$out" = "system grep -P a b <input>" ] || exit 11
[ "$(echo abc | grep b)" = abc ] || exit 12
PATH=/nonexistent
grep -P x </dev/null 2>err; [ $? -eq 2 ] || exit 13
[ "$(head -1 err)" = "grep: invalid option -- 'P'" ] || exit 14
sed -i s/a/b/ nofile 2>/dev/null; [ $? -eq 2 ] || exit 15"#;
    assert_eq!(run_script(dir.path(), script), 0);
}

/// A declined builtin in an earlier pipeline stage starts a program while a later stage blocks
/// in `read`. The shell must still reap it and close the pipe. Runs the real host entry point,
/// because the hang depends on its runtime.
#[cfg(unix)]
#[test]
fn declined_program_feeding_a_read_loop_does_not_hang() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script.sh");
    std::fs::write(
        &script,
        "find /dev/null -iname zzz | while read -r f; do :; done\n",
    )
    .unwrap();
    let (done, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        done.send(crate::embedded_shell::run_host_with_state(&script, None))
    });
    assert_eq!(
        result.recv_timeout(std::time::Duration::from_secs(30)),
        Ok(0)
    );
}

/// Runs `script` in its own host process, as a command does: the runtime decides whether it can
/// hang, and descriptors opened by other tests must not be visible as `/dev/fd/N`.
/// Returns `None` when it is still running after 30 seconds.
fn run_on_host(dir: &Path, script: &str) -> Option<i32> {
    use crate::embedded_shell::{HOST_ARG, host_exe};
    let cwd = dir.display().to_string().replace('\'', r"'\''");
    let path = dir.join("script.sh");
    std::fs::write(&path, format!("cd '{cwd}' || exit 3\n{script}")).unwrap();
    let mut host = std::process::Command::new(host_exe().unwrap())
        .arg(HOST_ARG)
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if let Some(status) = host.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    host.kill().unwrap();
    host.wait().unwrap();
    None
}

/// A loop, group or function that writes more than a pipe holds needs its reader running.
#[test]
fn compound_pipeline_stages_run_alongside_their_readers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big"), "0123456789abcde\n".repeat(20_000)).unwrap();
    for (name, script) in [
        (
            "loop",
            "[ $(for i in 1 2 3; do cat big; done | wc -l) -eq 60000 ]",
        ),
        (
            "group",
            "[ $({ cat big; cat big; } | grep -c abc) -eq 40000 ]",
        ),
        ("subshell", "[ $( (cat big; cat big) | wc -l) -eq 40000 ]"),
        (
            "function",
            "f() { cat big; cat big; }; [ $(f | wc -l) -eq 40000 ]",
        ),
        (
            "middle",
            "[ $(cat big | while read -r l; do echo \"$l\"; done | wc -l) -eq 20000 ]",
        ),
        (
            "nested",
            "x=$(for a in 1 2; do n=$(for b in 1 2; do cat big; done | grep -c abc); echo $n; done | sort -u); [ \"$x\" = 40000 ]",
        ),
        (
            "early reader exit",
            "[ \"$(while :; do echo y; done | head -1)\" = y ]",
        ),
        (
            "status",
            "for i in 1; do exit 4; done | cat; [ \"${PIPESTATUS[0]}\" = 4 ]",
        ),
        ("exit stays inside", "true | { exit 5; }; [ $? -eq 5 ]"),
        ("builtin exit stays inside", "true | exit 6; [ $? -eq 6 ]"),
        ("variables stay inside", "v=1; { v=2; } | cat; [ $v = 1 ]"),
    ] {
        assert_eq!(run_on_host(dir.path(), script), Some(0), "{name}: {script}");
    }
}

/// An unfinished background stage ends with its job, and does not keep the shell from exiting.
#[cfg(unix)]
#[test]
fn background_compound_stages_end_with_their_job_or_shell() {
    let dir = tempfile::tempdir().unwrap();
    for (name, script) in [
        (
            "killed",
            "while :; do /bin/sleep 0.1; done | cat & sleep 0.3; kill %1; wait %1; true",
        ),
        (
            "shell exit",
            "while :; do /bin/sleep 0.1; done | cat & true",
        ),
        (
            "unread substitution",
            "true <(while :; do /bin/sleep 0.1; done)",
        ),
    ] {
        assert_eq!(run_on_host(dir.path(), script), Some(0), "{name}: {script}");
    }
}

/// `<(…)` names a descriptor of the shell, which every bundled reader must resolve.
#[test]
fn bundled_commands_read_process_substitutions() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big"), "0123456789abcde\n".repeat(20_000)).unwrap();
    for script in [
        "printf 'a\\n' > f; diff <(echo a) f",
        "diff <(echo a) <(echo b) > /dev/null; [ $? -eq 1 ]",
        "diff <(cat big) big && diff big <(cat big)",
        "[ \"$(cat <(echo a) <(echo b))\" = \"$(printf 'a\\nb')\" ]",
        "[ $(grep -c a <(echo a)) = 1 ]",
        "[ \"$(sort <(echo b; echo a))\" = \"$(printf 'a\\nb')\" ]",
        "[ \"$(head -c 1 <(echo ab))\" = a ] && [ \"$(tail -n 1 <(echo a; echo b))\" = b ]",
        "[ $(cat big | wc -l) -eq $(for i in 1; do wc -l < <(cat big); done) ]",
        "echo hi | tee >(cat > copy) > /dev/null; for i in 1 2 3 4 5 6 7 8 9; do [ -s copy ] && break; sleep 0.2; done; [ \"$(cat copy)\" = hi ]",
        "cat /dev/fd/77 2>err; [ $? -eq 1 ] && [ -s err ]",
    ] {
        assert_eq!(run_on_host(dir.path(), script), Some(0), "{script}");
    }
}

/// Common options that the agent's own checks use: `grep -x/-w/-s`, `cp -f`, `mv -f`, `rm -R`,
/// `tail -n +N`.
#[test]
fn common_coreutils_options_are_bundled() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"PATH=/nonexistent
printf 'ab\na\nab a\nfoo_a\n' > f
[ "$(grep -x a f)" = a ] || exit 10
[ "$(grep -c -w a f)" = 2 ] || exit 11
[ "$(grep -o -w a f | wc -l)" -eq 2 ] || exit 12
[ "$(echo 'x-a-y' | grep -o -w a)" = a ] || exit 13
grep -s a missing 2>err; [ $? -eq 2 ] || exit 14
[ ! -s err ] || exit 15
cp -f f g && mv -f g h && [ -f h ] && [ ! -e g ] || exit 16
mkdir -p d/e && rm -R d && [ ! -e d ] || exit 17
[ "$(tail -n +3 f)" = "$(printf 'ab a\nfoo_a')" ] || exit 18
[ "$(tail -n+4 f)" = foo_a ] || exit 19"#;
    assert_eq!(run_script(dir.path(), script), 0);
}

#[test]
fn windows_drive_paths_normalize_msys_and_wsl_prefixes() {
    let cases = [
        ("/c", Some("C:/")),
        ("/C", Some("C:/")),
        ("/c/", Some("C:/")),
        ("/c/Users/dev/file.rs", Some("C:/Users/dev/file.rs")),
        ("/d/src/main.rs", Some("D:/src/main.rs")),
        ("/mnt/c", Some("C:/")),
        ("/mnt/c/", Some("C:/")),
        ("/mnt/c/work/repo", Some("C:/work/repo")),
        ("/mnt/Z/data", Some("Z:/data")),
        ("/", None),
        ("/etc/passwd", None),
        ("/tmp/foo", None),
        ("/cat/dog", None),
        ("/c_dir/foo", None),
        ("/mnt/data/foo", None),
        ("/mnt/cc/foo", None),
        ("relative/path", None),
    ];
    for (input, expected) in cases {
        assert_eq!(
            normalize_windows_drive_path(input).as_deref(),
            expected,
            "input: {input}"
        );
    }
}
