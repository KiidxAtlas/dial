//! An exact project journal selector for a fork performed by the session owner.
use super::*;
use crate::platform::FileIdentity;
use std::path::Component;

/// The request carries an entry name, not an arbitrary path. Keep the capture handle open until
/// the request settles so the filesystem cannot recycle this file identity in the meantime.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkJournal {
    name: String,
    device: u64,
    inode: u64,
    created: SystemTime,
}

impl ForkJournal {
    pub fn capture(layout: &Layout, selector: &Path) -> Result<(Self, File)> {
        let selector = std::path::absolute(selector)?;
        let parent = selector
            .parent()
            .context("fork journal has no parent directory")?;
        let sessions = layout.sessions_dir();
        ensure!(
            parent.canonicalize()? == sessions,
            "fork path is not a journal in this project's sessions directory"
        );
        let name = selector
            .file_name()
            .and_then(|name| name.to_str())
            .context("fork journal requires a valid filename")?;
        let id = file_id(name).context("fork path is not named for a Dial journal")?;
        let dir = open_directory(&sessions)?;
        ensure!(
            platform_fs::identity(&open_directory(parent)?)? == platform_fs::identity(&dir)?,
            "fork journal directory changed"
        );
        let file = open_source(&sessions, &dir, id, name)?;
        verify_header(&file, layout, id)?;
        let FileIdentity { device, inode } = platform_fs::identity(&file)?;
        ensure!(inode != 0, "fork journal has no usable filesystem identity");
        let created = platform_fs::creation_time(&file)?;
        Ok((
            Self {
                name: name.to_owned(),
                device,
                inode,
                created,
            },
            file,
        ))
    }

    pub fn session_id(&self) -> Option<&str> {
        file_id(&self.name)
    }

    /// The authority opens and checks the selected entry itself, then forks the actor's live
    /// session or reads the exact checked handle. It never falls back to another journal by ID.
    pub fn fork(&self, layout: &Layout, id: &str, current: &Session) -> Result<Session> {
        let sessions = layout.sessions_dir();
        let dir = open_directory(&sessions)?;
        let mut file = open_source(&sessions, &dir, id, &self.name)?;
        let identity = FileIdentity {
            device: self.device,
            inode: self.inode,
        };
        ensure!(
            self.inode != 0
                && platform_fs::identity(&file)? == identity
                && platform_fs::creation_time(&file)? == self.created,
            "fork journal changed since it was selected"
        );
        verify_header(&file, layout, id)?;
        let path = sessions.join(&self.name);
        if current.id() == id {
            ensure!(
                current.path.as_deref() == Some(path.as_path())
                    && current
                        .file
                        .as_deref()
                        .map(|file| platform_fs::identity(file))
                        .transpose()?
                        == Some(identity),
                "active session no longer owns the selected fork journal"
            );
            return current.fork(layout);
        }
        file.rewind()?;
        let snapshot = Session::load_file(&path, file)?;
        ensure!(
            snapshot.id() == id,
            "fork journal id changed while reading it"
        );
        snapshot.fork(layout)
    }
}

/// Canonical storage locations use normal components. An explicit relative selector may contain
/// `..`; check the traversed directory before collapsing it so `link/..` is not an alias.
fn open_directory(path: &Path) -> Result<File> {
    let root = path
        .ancestors()
        .last()
        .filter(|part| part.has_root())
        .context("fork journal directory has no filesystem root")?;
    let mut relative = PathBuf::new();
    for component in path.strip_prefix(root)?.components() {
        match component {
            Component::Normal(name) => relative.push(name),
            Component::ParentDir => {
                platform_fs::open_beneath(root, &relative, true)?;
                relative.pop();
            }
            Component::CurDir => {}
            _ => bail!("invalid fork journal directory"),
        }
    }
    platform_fs::open_beneath(root, &relative, true)
        .context("opening fork journal directory without redirects")
}

fn open_source(sessions: &Path, dir: &File, id: &str, name: &str) -> Result<File> {
    let leaf = Path::new(name);
    ensure!(
        valid_id(id)
            && file_id(name) == Some(id)
            && matches!(
                (leaf.components().next(), leaf.components().nth(1)),
                (Some(Component::Normal(_)), None)
            )
            && leaf.as_os_str() == leaf.file_name().unwrap_or_default(),
        "invalid fork journal filename or ID"
    );
    // Count even unreadable or redirected entries with the same filename ID. Do not read any of
    // their contents. Open the uniquely named journal relative to the already-checked directory.
    let mut found = false;
    for entry in fs::read_dir(sessions)? {
        let entry = entry?.file_name();
        if entry.to_str().and_then(file_id) == Some(id) {
            ensure!(
                !found && entry == name,
                "fork journal is ambiguous or no longer has its selected name"
            );
            found = true;
        }
    }
    ensure!(
        found && platform_fs::path_identity(sessions)? == platform_fs::identity(dir)?,
        "fork journal directory changed or the selected journal is missing"
    );
    let file = platform_fs::open_beneath_handle(dir, leaf)
        .context("opening the exact fork journal without redirects")?;
    ensure!(
        file.metadata()?.is_file()
            && platform_fs::owned_by_current_user(&file)?
            && platform_fs::link_count(&file)? == 1,
        "fork journal must be an owner-owned regular file without hard links"
    );
    Ok(file)
}

fn verify_header(file: &File, layout: &Layout, id: &str) -> Result<()> {
    let mut bytes = Vec::new();
    let line = read_bounded_line(&mut BufReader::new(file), &mut bytes)?
        .context("fork journal is missing its session header")?;
    ensure!(
        !line.oversized && line.terminated,
        "invalid fork journal session header"
    );
    let header: Value =
        serde_json::from_slice(&bytes).context("invalid fork journal session header")?;
    ensure!(
        header["type"] == "session"
            && header["id"] == id
            && header["cwd"].as_str().map(Path::new) == Some(layout.project_root.as_path()),
        "fork journal header does not match the project and session ID"
    );
    Ok(())
}
