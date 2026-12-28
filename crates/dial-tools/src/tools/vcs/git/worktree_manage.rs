//! Rules every client shares for naming, placing and removing the worktrees a person asks for.
use super::{Worktree, default_worktree_branch, repo_toplevel, run_checked, worktree_list};
use std::path::{Path, PathBuf};

/// Where a new worktree goes and the branch it gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorktree {
    pub branch: String,
    pub path: PathBuf,
}

/// Validates `branch` (a generated name when empty) and picks a free folder beside the repository's
/// main checkout, `<repository>-<branch>`. Dial's private storage is not an option: a project inside
/// it cannot be opened.
pub fn plan_worktree(root: &Path, branch: &str) -> Result<NewWorktree, String> {
    let branch = match branch.trim() {
        "" => default_worktree_branch(),
        named => named.to_owned(),
    };
    let reference = format!("refs/heads/{branch}");
    if branch.starts_with('-')
        || run_checked(root, &["check-ref-format", &reference], false).is_err()
    {
        return Err(format!("Invalid branch name: {branch}"));
    }
    if run_checked(
        root,
        &["show-ref", "--verify", "--quiet", &reference],
        false,
    )
    .is_ok()
    {
        return Err(format!(
            "Branch '{branch}' already exists; pick another name."
        ));
    }
    let path = free_worktree_beside(root, &branch)?;
    Ok(NewWorktree { branch, path })
}

/// `<repository>-<label>` beside the repository's main checkout, whether or not it exists.
pub(in crate::tools::vcs) fn worktree_beside(root: &Path, label: &str) -> Result<PathBuf, String> {
    beside(root, &worktree_list(root)?, label)
}

/// [`worktree_beside`], numbered from `-2` when the folder exists or Git still has it registered.
pub(in crate::tools::vcs) fn free_worktree_beside(
    root: &Path,
    label: &str,
) -> Result<PathBuf, String> {
    let trees = worktree_list(root)?;
    let base = beside(root, &trees, label)?;
    let mut path = base.clone();
    let mut n = 2;
    while path.symlink_metadata().is_ok() || trees.iter().any(|tree| tree.path == path) {
        let mut numbered = base.clone().into_os_string();
        numbered.push(format!("-{n}"));
        path = numbered.into();
        n += 1;
    }
    Ok(path)
}

fn beside(root: &Path, trees: &[Worktree], label: &str) -> Result<PathBuf, String> {
    // Git lists a submodule's main checkout as its `.git/modules/<name>` storage.
    let main = match trees.first() {
        Some(tree) if !tree.bare && tree.path.join(".git").exists() => tree.path.clone(),
        _ => repo_toplevel(root)?,
    };
    let main = main.canonicalize().unwrap_or(main);
    let parent = main
        .parent()
        .ok_or("the repository has no parent folder for a worktree")?;
    let name = main.file_name().unwrap_or_default().to_string_lossy();
    Ok(parent.join(format!("{name}-{}", label.replace('/', "-"))))
}

/// The linked worktree `target` names, by branch or path (relative to `root`). Refuses the main
/// checkout and the one `root` is in.
pub fn removable_worktree(root: &Path, target: &str) -> Result<Worktree, String> {
    let trees = worktree_list(root)?;
    let wanted = root.join(target);
    let index = trees
        .iter()
        .position(|tree| tree.branch.as_deref() == Some(target))
        .or_else(|| trees.iter().position(|tree| same_path(&tree.path, &wanted)))
        .ok_or_else(|| format!("no worktree matches {target:?}"))?;
    let tree = trees[index].clone();
    if index == 0 {
        return Err(format!(
            "cannot remove the main checkout {}",
            tree.path.display()
        ));
    }
    let here = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if tree
        .path
        .canonicalize()
        .is_ok_and(|path| here.starts_with(path))
    {
        return Err(format!(
            "this session runs in {}; open another project or worktree first",
            tree.path.display()
        ));
    }
    Ok(tree)
}

fn same_path(a: &Path, b: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    real(a) == real(b)
}
