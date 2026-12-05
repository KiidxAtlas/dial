//! Namespace checks for learning databases addressed by an interactive project controller.
use super::*;
use crate::{config::paths::Layout, platform::atomic};
use rusqlite::OpenFlags;
use std::{io, path::Component};

#[derive(Clone, Copy)]
pub(super) enum Access {
    Observe,
    Update,
    Initialize,
}

pub(super) fn connect(layout: &Layout, state: &Path, access: Access) -> Result<Option<Connection>> {
    let id = state
        .parent()
        .filter(|parent| *parent == layout.state_dir.join("models"))
        .and_then(|_| state.file_name())
        .and_then(|id| id.to_str())
        .context("learning store must be a direct child of the project's models directory")?;
    ensure!(
        id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid model state ID"
    );
    layout.ensure_project_outside_storage()?;
    let project = layout.state_dir.strip_prefix(&layout.user_dir)?;
    ensure!(
        !project.as_os_str().is_empty(),
        "missing private project directory"
    );
    // Layout resolves configured system aliases when it selects the private home. Never
    // canonicalize a model path before checking it: that would bless a redirect.
    atomic::validate_private_path(&layout.user_dir)?;
    #[cfg(windows)]
    let open_home = if matches!(access, Access::Initialize) {
        platform_fs::open_dir_nofollow_write
    } else {
        platform_fs::open_dir_nofollow
    };
    #[cfg(not(windows))]
    let open_home = platform_fs::open_dir_nofollow;
    let home = open_home(&layout.user_dir)?;
    check_directory(&home)?;
    let mut directory = home;
    let relative = project.join("models").join(id);
    let open_child = |dir: &fs::File, name: &Path| {
        #[cfg(windows)]
        if matches!(access, Access::Initialize) {
            return platform_fs::open_dir_beneath_handle_write(dir, name);
        }
        platform_fs::open_dir_beneath_handle(dir, name)
    };
    for component in relative.components() {
        let Component::Normal(name) = component else {
            bail!("invalid private learning directory");
        };
        let name = Path::new(name);
        let opened = match open_child(&directory, name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !matches!(access, Access::Initialize) {
                    return Ok(None);
                }
                match platform_fs::create_dir_beneath(&directory, name) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
                open_child(&directory, name)
            }
            opened => opened,
        };
        directory = opened.context("opening private learning directory without following links")?;
        check_directory(&directory)?;
    }
    let name = Path::new("state.sqlite3");
    // SQLite opens the database and its WAL sidecars by name, not by descriptor. Keep
    // creation handle-relative, and require the owner-controlled namespace to resolve to the
    // same directory and file before permitting the connection to run any statements.
    let verify = || -> Result<_> {
        let named = platform_fs::open_beneath(&layout.user_dir, &relative, true)?;
        ensure!(
            platform_fs::identity(&named)? == platform_fs::identity(&directory)?,
            "learning directory changed during open"
        );
        for sidecar in [
            "state.sqlite3-wal",
            "state.sqlite3-shm",
            "state.sqlite3-journal",
        ] {
            checked_entry(state, &named, Path::new(sidecar))?;
        }
        checked_entry(state, &named, name)
    };
    let id = match verify()? {
        Some(id) => id,
        None if matches!(access, Access::Initialize) => {
            match platform_fs::create_new_beneath(&directory, name, true) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            verify()?.context("learning database disappeared during initialization")?
        }
        None => return Ok(None),
    };
    let flags = match access {
        Access::Observe => OpenFlags::SQLITE_OPEN_READ_ONLY,
        Access::Update | Access::Initialize => OpenFlags::SQLITE_OPEN_READ_WRITE,
    } | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(state.join(name), flags)?;
    ensure!(
        verify()? == Some(id),
        "learning database changed during open"
    );
    Ok(Some(conn))
}

fn check_directory(dir: &fs::File) -> Result<()> {
    // Existing Dial homes can be searchable/readable by others. For SQLite's pathname
    // handoff, the relevant guarantee is that only the owner can change entries.
    #[cfg(unix)]
    let protected = platform_fs::mode(&dir.metadata()?) & 0o022 == 0;
    #[cfg(windows)]
    let protected = platform_fs::is_owner_only(dir)?;
    ensure!(
        platform_fs::owned_by_current_user(dir)? && protected,
        "learning directory must be owner-controlled"
    );
    #[cfg(target_os = "macos")]
    ensure!(
        platform_fs::has_no_extended_acl(dir)?,
        "learning directory has an extended ACL"
    );
    Ok(())
}

// On Unix, closing a separate descriptor to the database or SHM can release SQLite's
// process-wide POSIX locks. Inspect entries without opening additional file descriptors.
#[cfg(unix)]
fn checked_entry(state: &Path, _dir: &fs::File, name: &Path) -> Result<Option<(u64, u64)>> {
    use std::os::unix::fs::MetadataExt;
    let metadata = match fs::symlink_metadata(state.join(name)) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        metadata.is_file() && metadata.nlink() == 1,
        "learning database and sidecars must be regular files without links"
    );
    Ok(Some((metadata.dev(), metadata.ino())))
}

#[cfg(windows)]
fn checked_entry(
    _state: &Path,
    dir: &fs::File,
    name: &Path,
) -> Result<Option<platform_fs::FileIdentity>> {
    let file = match platform_fs::open_beneath_handle(dir, name) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        file.metadata()?.is_file()
            && platform_fs::owned_by_current_user(&file)?
            && platform_fs::link_count(&file)? == 1,
        "learning database and sidecars must be owner-owned regular files without hard links"
    );
    Ok(Some(platform_fs::identity(&file)?))
}
