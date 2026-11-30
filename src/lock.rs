//! A filesystem lock so two syncs can never overlap.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Takes the lock, or returns `None` when another live process holds it.
pub fn acquire() -> Result<Option<LockGuard>, String> {
    let dir = lock_dir();
    if let Some(parent) = dir.parent() {
        let _ = fs::create_dir_all(parent);
    }

    for _ in 0..2 {
        match fs::create_dir(&dir) {
            Ok(()) => {
                let _ = fs::write(dir.join("pid"), std::process::id().to_string());
                return Ok(Some(LockGuard { dir }));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let holder = fs::read_to_string(dir.join("pid"))
                    .ok()
                    .and_then(|text| text.trim().parse::<u32>().ok());
                let alive = holder
                    .map(|pid| Path::new("/proc").join(pid.to_string()).exists())
                    .unwrap_or(false);
                if alive {
                    return Ok(None);
                }
                // Stale lock from a crashed run.
                let _ = fs::remove_dir_all(&dir);
            }
            Err(error) => return Err(format!("cannot create a lock file: {error}")),
        }
    }
    Ok(None)
}

fn lock_dir() -> PathBuf {
    let base = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let user = env::var("USER").unwrap_or_else(|_| "user".into());
            env::temp_dir().join(format!("podsync-{user}"))
        });
    base.join("podsync.lock")
}

/// Removes the lock when dropped, including on early returns and panics.
pub struct LockGuard {
    dir: PathBuf,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
