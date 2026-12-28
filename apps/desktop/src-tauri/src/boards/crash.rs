//! Turning a crash on the console into places in the source: finds the newest panic or Python
//! traceback in the output, and looks its addresses up in the firmware image the project built.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A code address the crash named, and how to look it up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Address {
    shown: u64,
    /// The address inside the instruction to blame: a return address points just past its call.
    lookup: u64,
}

/// A crash as the console printed it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Crash {
    pub reason: String,
    addresses: Vec<Address>,
    /// Places the output names itself (Python tracebacks, Rust panics).
    named: Vec<Place>,
    /// The start of the running firmware's SHA-256, when the panic printed it.
    firmware: Option<String>,
    /// How many crashes the output holds; several mean the board keeps restarting.
    pub count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Place {
    pub address: Option<String>,
    pub function: Option<String>,
    /// Relative to the project when `in_project`.
    pub file: Option<String>,
    pub line: Option<u32>,
    pub in_project: bool,
}

/// A crash with its addresses looked up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub reason: String,
    /// What this kind of crash usually means.
    pub meaning: Option<&'static str>,
    pub places: Vec<Place>,
    pub count: usize,
    /// Why places are missing or may be wrong.
    pub note: Option<String>,
}

const MAX_ADDRESSES: usize = 32;
const MAX_IMAGE: u64 = 256 * 1024 * 1024;
const NO_IMAGE: &str = "No built firmware image was found in this project, so the addresses could not be looked up. Build it here first.";
const WRONG_IMAGE: &str = "The board runs different firmware from the one built in this project, so these addresses cannot be looked up. Upload this project, then reproduce the crash.";
const UNCONFIRMED: &str = "Looked up in the newest build. The crash output does not say which build is running, so upload again if these lines look wrong.";

fn hex_at(text: &str) -> Option<u64> {
    let digits = text.trim_start().strip_prefix("0x")?;
    let end = digits
        .find(|c: char| !c.is_ascii_hexdigit())
        .unwrap_or(digits.len());
    u64::from_str_radix(&digits[..end], 16).ok()
}

/// The hex value after `label`, allowing the padding and colon register dumps use.
fn register(line: &str, label: &str) -> Option<u64> {
    let (before, after) = line.split_once(label)?;
    if before.ends_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    hex_at(after.trim_start().strip_prefix(':')?)
}

/// `src/main.rs:12:5` as a file and line.
fn file_line(text: &str) -> Option<(String, u32)> {
    let mut parts = text.trim().trim_end_matches(':').rsplitn(3, ':');
    let _column = parts.next()?.parse::<u32>().ok()?;
    let line = parts.next()?.parse().ok()?;
    Some((parts.next()?.to_owned(), line))
}

/// The reason a line starts a crash with.
fn trigger(line: &str) -> Option<String> {
    if let Some(at) = line.find("Guru Meditation Error") {
        let detail = line[at..]
            .split_once('(')
            .and_then(|(_, r)| r.split_once(')'));
        return Some(
            detail
                .map_or(line[at..].trim(), |(r, _)| r.trim())
                .to_owned(),
        );
    }
    for start in [
        "abort() was called",
        "assert failed:",
        "***ERROR*** A stack overflow in task",
        "Brownout detector was triggered",
        ">>> ZEPHYR FATAL ERROR",
        "panicked at ",
    ] {
        if let Some(at) = line.find(start) {
            return Some(line[at..].trim().to_owned());
        }
    }
    line.trim_start()
        .starts_with("Traceback (most recent call last):")
        .then(|| "Python error".to_owned())
}

/// The newest crash in `text` (plain console output).
pub fn find(text: &str) -> Option<Crash> {
    let mut found: Option<Crash> = None;
    // Whether lines still belong to the crash in `found`.
    let mut open = false;
    let mut python = false;
    let mut count = 0;
    for line in text.lines() {
        if let Some(reason) = trigger(line)
            && !(open && !python)
        {
            count += 1;
            python = reason == "Python error";
            let mut crash = Crash {
                reason,
                ..Crash::default()
            };
            if let Some(pc) = line.split_once("at PC ").and_then(|(_, pc)| hex_at(pc)) {
                crash.addresses.push(Address {
                    shown: pc,
                    lookup: pc.saturating_sub(1),
                });
            }
            if let Some((_, place)) = line.split_once("panicked at ")
                && let Some((file, line)) = file_line(place)
            {
                crash.named.push(Place {
                    file: Some(file),
                    line: Some(line),
                    ..Place::default()
                });
            }
            found = Some(crash);
            open = true;
            continue;
        }
        let Some(crash) = found.as_mut().filter(|_| open) else {
            continue;
        };
        if python {
            let row = line.trim();
            if let Some(rest) = row.strip_prefix("File \"") {
                if let Some((file, rest)) = rest.split_once("\", line ") {
                    let (number, function) = rest.split_once(", in ").unwrap_or((rest, ""));
                    crash.named.push(Place {
                        file: Some(file.to_owned()),
                        line: number.trim().parse().ok(),
                        function: (!function.is_empty()).then(|| function.to_owned()),
                        ..Place::default()
                    });
                }
            } else if !row.is_empty() && !line.starts_with(' ') {
                crash.reason = row.to_owned();
                // The innermost call comes last in a traceback; crashes list it first.
                crash.named.reverse();
                open = false;
            }
            continue;
        }
        if line.contains("Rebooting...") || line.contains("rst:0x") || line.contains("ESP-ROM:") {
            open = false;
            continue;
        }
        if let Some((_, hash)) = line.split_once("ELF file SHA256:") {
            let hash: String = hash
                .trim()
                .chars()
                .take_while(char::is_ascii_hexdigit)
                .collect();
            crash.firmware = (hash.len() >= 8).then(|| hash.to_ascii_lowercase());
        }
        let mut add = |shown: u64, back: u64| {
            if shown != 0
                && crash.addresses.len() < MAX_ADDRESSES
                && !crash.addresses.iter().any(|a| a.shown == shown)
            {
                crash.addresses.push(Address {
                    shown,
                    lookup: shown.saturating_sub(back),
                });
            }
        };
        if let Some((_, trace)) = line.split_once("Backtrace:") {
            // ESP-IDF already moved these PCs back into the calling instruction.
            for pair in trace.split_whitespace() {
                if let Some(pc) = hex_at(pair) {
                    add(pc, 0);
                }
            }
        }
        // RISC-V registers, then Zephyr's Arm ones (whose low bit marks Thumb code).
        if let Some(pc) = register(line, "MEPC") {
            add(pc, 0);
        }
        if let Some(ra) = register(line, "RA") {
            add(ra, 1);
        }
        if let Some(pc) = register(line, "Faulting instruction address (r15/pc)") {
            add(pc & !1, 0);
        }
        if let Some(lr) = register(line, "r14/lr") {
            add(lr & !1, 1);
        }
    }
    found.map(|crash| Crash { count, ..crash })
}

fn meaning(reason: &str) -> Option<&'static str> {
    let reason = reason.to_ascii_lowercase();
    [
        (
            &["loadprohibited", "storeprohibited", "load access fault", "store access fault", "instrfetchprohibited", "instruction access fault"][..],
            "The program used an address it may not, often through a null or freed pointer.",
        ),
        (
            &["stack canary", "stack overflow", "stack protection"][..],
            "A task ran out of stack. Give it a larger stack or keep big buffers off it.",
        ),
        (
            &["wdt", "watchdog"][..],
            "Code ran too long without yielding, or an interrupt handler blocked.",
        ),
        (
            &["brownout"][..],
            "The supply voltage dropped. Suspect the USB cable, the power source or a part that draws too much, not the code.",
        ),
        (
            &["integerdividebyzero", "divide by zero"][..],
            "The program divided by zero.",
        ),
        (
            &["illegalinstruction", "illegal instruction"][..],
            "The processor met invalid code, often after a bad function pointer or a function that never returns a value.",
        ),
    ]
    .into_iter()
    .find(|(words, _)| words.iter().any(|w| reason.contains(w)))
    .map(|(_, text)| text)
}

fn children(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

fn is_elf(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && magic == *b"\x7fELF"
}

/// Firmware images where each toolchain leaves them, newest first.
fn images(root: &Path) -> Vec<PathBuf> {
    let mut dirs = children(&root.join(".pio/build"));
    let build = root.join("build");
    dirs.extend(children(&build));
    dirs.push(build);
    let mut files: Vec<PathBuf> = dirs
        .iter()
        .flat_map(|dir| children(dir))
        .filter(|p| p.extension().is_some_and(|x| x == "elf"))
        .collect();
    // Embedded Rust images have no extension and sit under their target's name.
    for target in children(&root.join("target")) {
        for profile in ["release", "debug"] {
            files.extend(
                children(&target.join(profile))
                    .into_iter()
                    .filter(|p| p.extension().is_none()),
            );
        }
    }
    let mut found: Vec<(SystemTime, PathBuf)> = files
        .into_iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            (meta.is_file()
                && meta.len() <= MAX_IMAGE
                && !path.ends_with("bootloader.elf")
                && is_elf(&path))
            .then(|| meta.modified().ok().map(|at| (at, path)))?
        })
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, path)| path).collect()
}

/// The image the crash came from, and whether its hash proves it.
fn choose(root: &Path, firmware: Option<&str>) -> Result<(Vec<u8>, bool), &'static str> {
    let images = images(root);
    let Some(hash) = firmware else {
        return images
            .iter()
            .find_map(|p| std::fs::read(p).ok())
            .map(|bytes| (bytes, false))
            .ok_or(NO_IMAGE);
    };
    if images.is_empty() {
        return Err(NO_IMAGE);
    }
    images
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .find(|bytes| {
            let digest: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            digest.starts_with(hash)
        })
        .map(|bytes| (bytes, true))
        .ok_or(WRONG_IMAGE)
}

/// `file` relative to the project, when it names a file in it.
fn localise(root: &Path, place: &mut Place) {
    let Some(file) = place.file.as_deref() else {
        return;
    };
    let local = crate::files::resolve(root, file).ok().and_then(|real| {
        let root = root.canonicalize().ok()?;
        let parts: Vec<_> = real
            .strip_prefix(root)
            .ok()?
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        real.is_file().then(|| parts.join("/"))
    });
    if let Some(local) = local {
        // Downloaded libraries live in the project folder but are not the user's code.
        place.in_project = !local.starts_with('.') && !local.starts_with("managed_components/");
        place.file = Some(local);
    }
}

fn look_up(image: &[u8], addresses: &[Address]) -> Result<Vec<Place>, String> {
    // The reader maps its file; a private copy stays intact if a build replaces the original.
    let mut copy = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    copy.write_all(image).map_err(|e| e.to_string())?;
    let loader = addr2line::Loader::new(copy.path()).map_err(|e| e.to_string())?;
    let mut places = Vec::new();
    for address in addresses {
        let shown = Some(format!("{:#x}", address.shown));
        let before = places.len();
        if let Ok(mut frames) = loader.find_frames(address.lookup) {
            while let Ok(Some(frame)) = frames.next() {
                let function = frame
                    .function
                    .as_ref()
                    .and_then(|f| f.demangle().ok().map(|name| name.into_owned()));
                let (file, line) = frame
                    .location
                    .map_or((None, None), |l| (l.file.map(str::to_owned), l.line));
                if function.is_some() || file.is_some() {
                    places.push(Place {
                        address: shown.clone(),
                        function,
                        file,
                        line,
                        in_project: false,
                    });
                }
            }
        }
        if places.len() == before {
            places.push(Place {
                address: shown,
                function: loader.find_symbol(address.lookup).map(str::to_owned),
                ..Place::default()
            });
        }
    }
    Ok(places)
}

/// Look the crash up in the firmware project at `root`.
pub fn explain(root: &Path, crash: &Crash) -> Report {
    let mut places = crash.named.clone();
    let mut note = None;
    if !crash.addresses.is_empty() {
        let bare = || {
            crash.addresses.iter().map(|a| Place {
                address: Some(format!("{:#x}", a.shown)),
                ..Place::default()
            })
        };
        match choose(root, crash.firmware.as_deref()) {
            Ok((image, proven)) => match look_up(&image, &crash.addresses) {
                Ok(found) => {
                    places.extend(found);
                    note = (!proven).then(|| UNCONFIRMED.to_owned());
                }
                Err(e) => {
                    places.extend(bare());
                    note = Some(format!("The firmware image could not be read: {e}"));
                }
            },
            Err(why) => {
                places.extend(bare());
                note = Some(why.to_owned());
            }
        }
    }
    for place in &mut places {
        localise(root, place);
    }
    Report {
        reason: crash.reason.clone(),
        meaning: meaning(&crash.reason),
        places,
        count: crash.count,
        note,
    }
}

impl Report {
    /// The report as the agent reads it.
    pub fn text(&self) -> String {
        let mut out = format!("CRASH: {}\n", self.reason);
        if self.count > 1 {
            out.push_str(&format!(
                "It crashed {} times in this output: the board is probably restarting in a loop.\n",
                self.count
            ));
        }
        if let Some(meaning) = self.meaning {
            out.push_str(meaning);
            out.push('\n');
        }
        for place in &self.places {
            out.push_str("  ");
            if let Some(address) = &place.address {
                out.push_str(&format!("{address} "));
            }
            out.push_str(place.function.as_deref().unwrap_or("?"));
            if let Some(file) = &place.file {
                out.push_str(&format!(" at {file}"));
                if let Some(line) = place.line {
                    out.push_str(&format!(":{line}"));
                }
            }
            if place.in_project {
                out.push_str("  <- your code");
            }
            out.push('\n');
        }
        if let Some(note) = &self.note {
            out.push_str(note);
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests;
