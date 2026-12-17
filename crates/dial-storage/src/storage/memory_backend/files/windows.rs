use super::{PrivateDirectory, missing};
use crate::{config::paths::Layout, platform::fs as platform_fs};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

pub(super) fn component_name(value: &str) -> Result<PathBuf> {
    ensure!(
        !value.is_empty()
            && value != "."
            && value != ".."
            && !value
                .chars()
                .any(|ch| matches!(ch, '/' | '\\' | ':' | '\0')),
        "invalid private memory file name"
    );
    Ok(PathBuf::from(value))
}

fn already_exists(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists)
}

fn private_directory(handle: &File, change_acl: bool) -> Result<()> {
    ensure!(
        handle.metadata()?.is_dir(),
        "private storage target is not a directory"
    );
    ensure!(
        platform_fs::owned_by_current_user(handle)?,
        "private memory directory has another owner"
    );
    if change_acl {
        platform_fs::set_owner_only_file(handle)?;
    } else {
        ensure!(
            platform_fs::is_owner_only(handle)?,
            "private storage directory has unsafe permissions"
        );
    }
    Ok(())
}

fn open_directory_path(path: &Path, create: bool) -> Result<File> {
    ensure!(path.is_absolute(), "private memory path must be absolute");
    let mut anchor = PathBuf::new();
    let mut names = Vec::new();
    for part in path.components() {
        match part {
            Component::Prefix(prefix) => anchor.push(prefix.as_os_str()),
            Component::RootDir => anchor.push(part.as_os_str()),
            Component::Normal(name) => names.push(name.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                anyhow::bail!("private memory path must not contain parent traversal")
            }
        }
    }
    ensure!(
        anchor.is_absolute(),
        "private memory path has no filesystem root"
    );
    let mut current_path = anchor.clone();
    let mut current = platform_fs::open_dir_nofollow(&anchor)?;
    for component in names {
        let relative = Path::new(&component);
        let next = match platform_fs::open_dir_beneath_handle(&current, relative) {
            Ok(next) => next,
            Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => {
                let parent = platform_fs::open_dir_nofollow_write(&current_path)?;
                ensure!(
                    platform_fs::identity(&parent)? == platform_fs::identity(&current)?,
                    "private memory directory path changed"
                );
                match platform_fs::create_dir_beneath(&parent, relative) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
                platform_fs::open_dir_beneath_handle(&parent, relative)?
            }
            Err(error) => return Err(error.into()),
        };
        current_path.push(&component);
        current = next;
    }
    let writable = platform_fs::open_dir_nofollow_write(&current_path)?;
    ensure!(
        platform_fs::identity(&writable)? == platform_fs::identity(&current)?,
        "private memory directory path changed"
    );
    private_directory(&writable, create)?;
    Ok(writable)
}

impl PrivateDirectory {
    pub(super) fn open_base(layout: &Layout, create: bool) -> Result<Self> {
        let base = Self {
            path: layout.user_dir.clone(),
            handle: Arc::new(open_directory_path(&layout.user_dir, create)?),
        };
        let resolved = std::fs::canonicalize(&layout.user_dir)?;
        ensure!(
            !layout.project_root.starts_with(&resolved),
            "workspace resolves inside private memory directory"
        );
        Ok(base)
    }

    pub fn child(&self, child_name: &str) -> Result<Self> {
        let child_name = component_name(child_name)?;
        match platform_fs::create_dir_beneath(&self.handle, &child_name) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let read_handle = platform_fs::open_dir_beneath_handle(&self.handle, &child_name)?;
        let path = self.path.join(&child_name);
        let handle = platform_fs::open_dir_nofollow_write(&path)?;
        ensure!(
            platform_fs::identity(&handle)? == platform_fs::identity(&read_handle)?,
            "private memory directory path changed"
        );
        private_directory(&handle, true)?;
        self.handle.sync_all()?;
        Ok(Self {
            path,
            handle: Arc::new(handle),
        })
    }

    pub fn existing_child(&self, child_name: &str) -> Result<Self> {
        let child_name = component_name(child_name)?;
        let read_handle = platform_fs::open_dir_beneath_handle(&self.handle, &child_name)?;
        private_directory(&read_handle, false)?;
        let path = self.path.join(&child_name);
        let handle = platform_fs::open_dir_nofollow_write(&path)?;
        ensure!(
            platform_fs::identity(&handle)? == platform_fs::identity(&read_handle)?,
            "private memory directory path changed"
        );
        Ok(Self {
            path,
            handle: Arc::new(handle),
        })
    }

    fn file(&self, name: &str, write: bool, create_new: bool) -> Result<File> {
        let relative = component_name(name)?;
        let file = if create_new {
            platform_fs::create_new_beneath(&self.handle, &relative, true)?
        } else {
            platform_fs::open_file_beneath(&self.handle, &relative, write)?
        };
        ensure!(
            file.metadata()?.is_file(),
            "private memory target is not a regular file"
        );
        ensure!(
            platform_fs::owned_by_current_user(&file)? && platform_fs::link_count(&file)? == 1,
            "unsafe private memory file"
        );
        if write {
            platform_fs::set_owner_only_file(&file)?;
        } else {
            ensure!(
                platform_fs::is_owner_only(&file)?,
                "private read file has unsafe permissions"
            );
        }
        Ok(file)
    }

    pub(super) fn checked_database_path(&self, name: &str, file: &File) -> Result<PathBuf> {
        let path = self.path.join(name);
        let identity = platform_fs::identity(file)?;
        ensure!(
            platform_fs::path_identity(&path)? == identity,
            "memory database path changed"
        );
        Ok(path)
    }

    pub(super) fn database_file(&self, name: &str) -> Result<File> {
        match self.file(name, true, false) {
            Err(error) if missing(&error) => match self.create_new_file(name) {
                Err(error) if already_exists(&error) => self.file(name, true, false),
                result => result,
            },
            result => result,
        }
    }

    pub(super) fn read_file(&self, name: &str) -> Result<File> {
        self.file(name, false, false)
    }

    pub(super) fn create_new_file(&self, name: &str) -> Result<File> {
        self.file(name, true, true)
    }

    pub(super) fn rename(&self, from: &str, to: &str) -> Result<()> {
        platform_fs::replace_beneath(&self.handle, &component_name(from)?, &component_name(to)?)?;
        Ok(())
    }

    pub fn remove_tree(&self, name: &str) -> Result<()> {
        let name = component_name(name)?;
        self.remove_tree_entry(&self.handle, &name)?;
        self.handle.sync_all()?;
        Ok(())
    }

    fn remove_tree_entry(&self, parent: &File, name: &Path) -> Result<()> {
        let read_handle = match platform_fs::open_dir_beneath_handle(parent, name) {
            Ok(directory) => directory,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return platform_fs::remove_beneath(parent, name).map_err(Into::into);
            }
            Err(error) => return Err(error.into()),
        };
        private_directory(&read_handle, false)?;
        let directory = platform_fs::open_dir_beneath_handle_write(parent, name)?;
        ensure!(
            platform_fs::identity(&directory)? == platform_fs::identity(&read_handle)?,
            "private cleanup directory changed"
        );
        for child in platform_fs::read_dir_beneath(&directory)? {
            if child == "." || child == ".." {
                continue;
            }
            self.remove_tree_entry(&directory, Path::new(&child))?;
        }
        platform_fs::remove_dir_beneath(parent, name)?;
        Ok(())
    }
}
