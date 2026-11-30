//! Finding and validating the iPod, and waiting for it to appear.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::cli::Options;

/// Resolves where the music should go.
///
/// `Ok(Some((music, auto_detected)))` on success, `Ok(None)` when nothing is
/// attached, and `Err` when the argument is unusable or ambiguous.
pub fn resolve_dest(argument: Option<&Path>) -> Result<Option<(PathBuf, bool)>, String> {
    match argument {
        Some(path) => {
            let candidate = if is_ipod_root(path) {
                path.join("Music")
            } else {
                path.to_path_buf()
            };

            if candidate.is_dir() {
                // Only accept a folder that really sits on a mounted volume.
                // Otherwise an unplugged iPod (whose mountpoint folder can
                // linger) would silently turn into writes on the root disk.
                if mounted_volume_of(&candidate).is_some() {
                    return Ok(Some((candidate, false)));
                }
                return Ok(None);
            }

            if path.exists() {
                return Err(format!(
                    "destination is not a folder: {}",
                    path.display()
                ));
            }

            // Not there yet: fine only when its parent is a mount point, e.g.
            // the iPod's freshly mounted volume without a Music folder.
            if let Some(parent) = candidate.parent()
                && parent.is_dir()
                && is_mount_point(parent)
            {
                return Ok(Some((candidate, false)));
            }
            Ok(None)
        }
        None => Ok(detect_ipod()?.map(|path| (path, true))),
    }
}

pub fn not_mounted_message(argument: Option<&Path>) -> String {
    match argument {
        Some(path) => format!(
            "destination does not exist (is the iPod unmounted?): {}",
            path.display()
        ),
        None => "no Rockbox iPod found (looked for a mounted volume containing a .rockbox folder). \
                 Plug it in or pass --dest <path>."
            .into(),
    }
}

/// Instant check: is the destination usable right now?
pub fn dest_ready(options: &Options) -> bool {
    matches!(resolve_dest(options.dest.as_deref()), Ok(Some(_)))
}

/// After a plug-in event, wait briefly for the desktop to finish mounting.
pub fn wait_for_mount(options: &Options) -> bool {
    for _ in 0..20 {
        match resolve_dest(options.dest.as_deref()) {
            Ok(Some(_)) => return true,
            Ok(None) => thread::sleep(Duration::from_millis(250)),
            Err(_) => return false,
        }
    }
    false
}

fn is_ipod_root(path: &Path) -> bool {
    path.join(".rockbox").is_dir() || path.join("iPod_Control").is_dir()
}

/// Searches the usual mount locations for a volume containing `.rockbox`.
fn detect_ipod() -> Result<Option<PathBuf>, String> {
    let mut users: Vec<OsString> = Vec::new();
    for variable in ["USER", "LOGNAME"] {
        if let Some(value) = env::var_os(variable)
            && !users.contains(&value)
        {
            users.push(value);
        }
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    for base in ["/run/media", "/media"] {
        for user in &users {
            roots.push(Path::new(base).join(user));
        }
    }
    for base in ["/media", "/Volumes", "/mnt"] {
        roots.push(PathBuf::from(base));
    }

    let mut found: Vec<PathBuf> = Vec::new();
    for root in roots {
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join(".rockbox").is_dir() && !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found.sort();

    match found.len() {
        0 => Ok(None),
        1 => Ok(Some(found.remove(0).join("Music"))),
        _ => {
            let list = found
                .iter()
                .map(|path| format!("  - {}", path.display()))
                .collect::<Vec<_>>()
                .join("\n");
            Err(format!(
                "more than one Rockbox iPod is mounted; choose one with --dest:\n{list}"
            ))
        }
    }
}

/// The mount point containing `path`, unless that is the root filesystem.
fn mounted_volume_of(path: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(path).ok()?;
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok()?;

    let mut best: Option<PathBuf> = None;
    for line in mountinfo.lines() {
        let Some(field) = line.split(' ').nth(4) else {
            continue;
        };
        let mount = PathBuf::from(unescape_mountinfo(field));
        if real.starts_with(&mount)
            && best
                .as_ref()
                .map(|current| mount.as_os_str().len() > current.as_os_str().len())
                .unwrap_or(true)
        {
            best = Some(mount);
        }
    }

    best.filter(|mount| mount != Path::new("/"))
}

fn is_mount_point(path: &Path) -> bool {
    match (fs::canonicalize(path), mounted_volume_of(path)) {
        (Ok(real), Some(volume)) => real == volume,
        _ => false,
    }
}

/// `/proc/self/mountinfo` escapes spaces and friends as `\040`, `\011`, ...
fn unescape_mountinfo(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        let digits: String = chars.by_ref().take(3).collect();
        match u8::from_str_radix(&digits, 8) {
            Ok(byte) => out.push(byte as char),
            Err(_) => {
                out.push('\\');
                out.push_str(&digits);
            }
        }
    }
    out
}
