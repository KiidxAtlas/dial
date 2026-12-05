//! Discovery paths for optional external CLI plugins such as `dial-learn`.

use std::env;
use std::path::{Path, PathBuf};

/// Resolves optional external `dial-<name>` plugin executables from `$DIAL_HOME/plugins/` or `PATH`.
#[derive(Debug, Clone, Default)]
pub struct PluginPaths {
    search_dirs: Vec<PathBuf>,
}

impl PluginPaths {
    pub fn from_env(dial_home: Option<&Path>) -> Self {
        let mut search_dirs = Vec::new();
        if let Some(home) = dial_home {
            search_dirs.push(home.join("plugins"));
        } else if let Some(home) = env::var_os("DIAL_HOME") {
            search_dirs.push(PathBuf::from(home).join("plugins"));
        }
        if let Some(path) = env::var_os("PATH") {
            search_dirs.extend(env::split_paths(&path));
        }
        Self { search_dirs }
    }

    pub fn from_dirs(search_dirs: Vec<PathBuf>) -> Self {
        Self { search_dirs }
    }

    /// Finds an executable named `dial-<plugin>` (or `dial-<plugin>.exe` on Windows).
    pub fn resolve(&self, plugin: &str) -> Option<PathBuf> {
        let binary = format!("dial-{plugin}");
        for dir in &self.search_dirs {
            let direct = dir.join(&binary);
            if direct.is_file() {
                return Some(direct);
            }
            #[cfg(windows)]
            {
                let exe = dir.join(format!("{binary}.exe"));
                if exe.is_file() {
                    return Some(exe);
                }
            }
        }
        None
    }
}
