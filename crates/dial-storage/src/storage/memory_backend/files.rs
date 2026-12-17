use crate::{config::paths::Layout, platform::fs as platform_fs};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[derive(Clone)]
pub struct PrivateDirectory {
    path: PathBuf,
    handle: Arc<File>,
}

fn missing(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

impl PrivateDirectory {
    fn open_mode(layout: &Layout, id: &str, create: bool) -> Result<Self> {
        #[cfg(windows)]
        windows::component_name(id)?;
        layout.ensure_project_outside_storage()?;
        let base = Self::open_base(layout, create)?;
        if create {
            base.child("memory-backends")?.child(id)
        } else {
            base.existing_child("memory-backends")?.existing_child(id)
        }
    }
    pub fn open(layout: &Layout, id: &str) -> Result<Self> {
        Self::open_mode(layout, id, true)
    }
    pub fn existing(layout: &Layout, id: &str) -> Result<Option<Self>> {
        match Self::open_mode(layout, id, false) {
            Ok(value) => Ok(Some(value)),
            Err(error) if missing(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn database(&self, name: &str) -> Result<Connection> {
        self.database_with_journal(name, "DELETE")
    }
    /// Opens a database that stays in WAL mode. Unlike `database`, it never switches the file
    /// back to rollback-journal mode, which fails with "database is locked" while any other
    /// connection (another session, a maintenance thread) has the WAL database open.
    pub fn database_wal(&self, name: &str) -> Result<Connection> {
        self.database_with_journal(name, "WAL")
    }
    fn database_with_journal(&self, name: &str, journal: &str) -> Result<Connection> {
        let file = self.database_file(name)?;
        let connection = self.open_connection(name, &file, false)?;
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        crate::storage::sqlite::check_version(&connection, 1)?;
        let sync = if journal == "WAL" { "NORMAL" } else { "FULL" };
        connection.execute_batch(&format!(
            "PRAGMA foreign_keys=ON;PRAGMA journal_mode={journal};PRAGMA synchronous={sync};"
        ))?;
        Ok(connection)
    }
    pub fn database_readonly(&self, name: &str) -> Result<Option<Connection>> {
        let file = match self.read_file(name) {
            Ok(file) => file,
            Err(error) if missing(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let connection = self.open_connection(name, &file, true)?;
        connection.busy_timeout(std::time::Duration::from_millis(100))?;
        crate::storage::sqlite::check_version(&connection, 1)?;
        Ok(Some(connection))
    }

    fn open_connection(&self, name: &str, file: &File, readonly: bool) -> Result<Connection> {
        let path = self.checked_database_path(name, file)?;
        #[cfg(windows)]
        let identity = platform_fs::identity(file)?;
        let connection = if readonly {
            Connection::open_with_flags(
                &path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?
        } else {
            Connection::open(&path).context("open private backend database")?
        };
        #[cfg(windows)]
        anyhow::ensure!(
            platform_fs::path_identity(&path)? == identity,
            "memory database path changed"
        );
        Ok(connection)
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        #[cfg(windows)]
        windows::component_name(name)?;
        let temporary = format!(".memory-{:016x}.tmp", rand::random::<u64>());
        let file = self.create_new_file(&temporary)?;
        // Close the temporary handle before cleanup, including on write failure (Windows).
        let result = (|mut file: File| -> Result<()> {
            file.write_all(bytes)?;
            platform_fs::sync_file(&file)?;
            self.rename(&temporary, name)?;
            platform_fs::sync_file(&self.handle)?;
            Ok(())
        })(file);
        if result.is_err() {
            let _ = self.remove(&temporary);
        }
        result
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        #[cfg(unix)]
        unix::component(name)?;
        #[cfg(windows)]
        windows::component_name(name)?;
        if let Err(error) = platform_fs::remove_beneath(&self.handle, Path::new(name))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
        Ok(())
    }

    pub fn read_head(&self, name: &str, max: usize) -> Result<(Vec<u8>, bool)> {
        let file = self.read_file(name)?;
        let mut bytes = Vec::new();
        file.take(max as u64 + 1).read_to_end(&mut bytes)?;
        let truncated = bytes.len() > max;
        if truncated {
            bytes.truncate(max);
        }
        Ok((bytes, truncated))
    }
}

#[cfg(test)]
mod tests;
