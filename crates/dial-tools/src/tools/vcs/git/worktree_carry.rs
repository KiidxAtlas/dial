//! Carry over ordinary local edits without invoking filters or removing either checkout.
use super::{MAX_CAPTURE, repo_toplevel, worktree_add_guarded, worktree_git, worktree_git_input};
use crate::platform::fs;
use std::{
    fs::File,
    io::Read,
    path::{Component, Path},
};

/// Create a guarded worktree at the source HEAD and carry the effective tracked edits and
/// ordinary untracked files. The destination index stays at HEAD. On a post-registration
/// failure preserve the checkout and branch for inspection, without force or cleanup.
pub fn worktree_add_guarded_carry(root: &Path, path: &Path, branch: &str) -> Result<bool, String> {
    let top = repo_toplevel(root)?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let base = worktree_git(&top, &["rev-parse", "--verify", "HEAD^{commit}"], false)?;
    let base = std::str::from_utf8(&base)
        .map_err(|e| e.to_string())?
        .trim();
    if !matches!(base.len(), 40 | 64) || !base.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("could not pin source HEAD".into());
    }
    for row in records(&worktree_git(
        &top,
        &["ls-files", "--stage", "-v", "-z"],
        false,
    )?) {
        let Some(tab) = row.iter().position(|byte| *byte == b'\t') else {
            return Err("could not inspect Git index".into());
        };
        if !row.starts_with(b"H ") || row.starts_with(b"H 160000 ") || !row[..tab].ends_with(b" 0")
        {
            return Err(
                "cannot safely carry an unmerged, sparse, assumed-unchanged, or submodule index"
                    .into(),
            );
        }
    }
    if records(&worktree_git(&top, &["ls-tree", "-r", "-z", base], false)?)
        .any(|row| row.starts_with(b"160000 "))
    {
        return Err("cannot safely carry edits from a checkout with submodules".into());
    }
    let patch = worktree_git(
        &top,
        &[
            "diff",
            "--binary",
            "--no-color",
            "--no-relative",
            "--no-renames",
            "--no-indent-heuristic",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--ignore-submodules=none",
            base,
            "--",
        ],
        false,
    )?;
    // Never copy Dial's local Cargo build output or leases, even in repositories that do not
    // ignore them. This is anchored to the source root, and applies only to untracked entries.
    let cargo_target = format!(
        "--exclude=/{}/cargo-target/",
        crate::workspace_copy::SCRATCH_DIR
    );
    let untracked = worktree_git(
        &top,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            &cargo_target,
            "-z",
        ],
        false,
    )?;
    let source = fs::open_dir_nofollow(&top).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    let mut total = 0u64;
    for name in records(&untracked) {
        let name = std::str::from_utf8(name)
            .map_err(|_| "cannot safely carry a non-UTF-8 untracked path")?;
        let relative = Path::new(name);
        let size = open_source(&source, relative)?
            .metadata()
            .map_err(|e| e.to_string())?
            .len();
        total = total.saturating_add(size);
        if total > MAX_CAPTURE as u64 {
            return Err("untracked files exceed the 64 MiB worktree carry limit".into());
        }
        files.push((relative, size));
    }
    let carried = !patch.is_empty() || !files.is_empty();
    worktree_add_guarded(&top, path, branch, base)?;
    (|| {
        let target = fs::open_dir_nofollow(path).map_err(|e| e.to_string())?;
        if !patch.is_empty() {
            worktree_git_input(path, &["apply", "--binary", "--whitespace=nowarn", "-"], true, Some(patch))?;
        }
        for (relative, size) in files {
            let input = open_source(&source, relative)?;
            let metadata = input.metadata().map_err(|e| e.to_string())?;
            let (dir, name) = parent(&target, relative, true).map_err(|e| format!("{}: {e}", relative.display()))?;
            let mut output = fs::create_new_beneath(&dir, name, false).map_err(|e| format!("{}: {e}", relative.display()))?;
            if std::io::copy(&mut input.take(size + 1), &mut output).map_err(|e| e.to_string())? != size {
                return Err(format!("{} changed during worktree carry", relative.display()));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                output.set_permissions(std::fs::Permissions::from_mode(metadata.permissions().mode() & 0o777))
                    .map_err(|e| e.to_string())?;
            }
            #[cfg(not(unix))]
            let _ = metadata;
        }
        Ok(carried)
    })().map_err(|error: String| format!("worktree registered at {}, but carry did not complete; source was not cleaned: {error}", path.display()))
}

fn records(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|byte| *byte == 0).filter(|row| !row.is_empty())
}

fn open_source(root: &File, relative: &Path) -> Result<File, String> {
    let open = || -> std::io::Result<File> {
        let (dir, name) = parent(root, relative, false)?;
        let file = fs::open_beneath_handle(&dir, name)?;
        if file.metadata()?.is_file() {
            Ok(file)
        } else {
            Err(std::io::Error::other("not a regular file"))
        }
    };
    open().map_err(|e| {
        format!(
            "cannot safely carry untracked path {}: {e}",
            relative.display()
        )
    })
}

fn parent<'a>(root: &File, relative: &'a Path, create: bool) -> std::io::Result<(File, &'a Path)> {
    let mut dir = root.try_clone()?;
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else { break };
        // Never copy Git administration paths, including case-insensitive aliases.
        if name
            .to_string_lossy()
            .trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(".git")
        {
            break;
        }
        let name = Path::new(name);
        if parts.peek().is_none() {
            return Ok((dir, name));
        }
        dir = match fs::open_dir_beneath_handle(&dir, name) {
            Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir_beneath(&dir, name)?;
                fs::open_dir_beneath_handle(&dir, name)?
            }
            result => result?,
        };
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "invalid checkout-relative path",
    ))
}
