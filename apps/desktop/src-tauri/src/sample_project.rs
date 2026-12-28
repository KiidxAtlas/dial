//! A small project to try Dial on, for people who have no code at hand.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

const FOLDER: &str = "dial-sample";
const FILES: &[(&str, &str)] = &[
    ("README.md", include_str!("../sample-project/README.md")),
    (
        "package.json",
        include_str!("../sample-project/package.json"),
    ),
    ("index.html", include_str!("../sample-project/index.html")),
    ("prices.js", include_str!("../sample-project/prices.js")),
    (
        "prices.test.mjs",
        include_str!("../sample-project/prices.test.mjs"),
    ),
];

/// Create the sample in the home folder, or return the one made earlier, and give its path.
#[tauri::command]
pub async fn create_sample_project() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let home = crate::launcher::home_dir().ok_or("Dial could not find your home folder.")?;
        create(&home).map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// An earlier sample is reused with the user's changes. Any other folder of that name is left alone.
fn create(parent: &Path) -> Result<PathBuf, String> {
    let title = FILES[0].1.lines().next().unwrap_or_default();
    for number in 1..100 {
        let folder = parent.join(if number == 1 {
            FOLDER.to_owned()
        } else {
            format!("{FOLDER}-{number}")
        });
        match fs::create_dir(&folder) {
            Ok(()) => {
                if let Err(error) = fill(&folder) {
                    // Only this call's new folder; a half-written sample would be reused later.
                    let _ = fs::remove_dir_all(&folder);
                    return Err(format!("Could not write {}: {error}", folder.display()));
                }
                return Ok(folder);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                let ours = fs::read_to_string(folder.join("README.md"))
                    .is_ok_and(|readme| readme.lines().next() == Some(title));
                if ours {
                    return Ok(folder);
                }
            }
            Err(error) => return Err(format!("Could not create {}: {error}", folder.display())),
        }
    }
    Err(format!(
        "Too many folders named {FOLDER} in {}",
        parent.display()
    ))
}

fn fill(folder: &Path) -> std::io::Result<()> {
    for (name, text) in FILES {
        fs::File::create_new(folder.join(name))?.write_all(text.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
