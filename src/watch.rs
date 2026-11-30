//! Foreground plug-in listener: waits for kernel uevents, syncs once per plug-in.

use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Command as Process, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::VERSION;
use crate::cli::Options;
use crate::device;
use crate::sync;
use crate::util::log;

// Minimal libc binding: the only thing needed is "kill me when my parent dies",
// which std does not expose. Avoids pulling in the libc crate.
unsafe extern "C" {
    fn prctl(option: std::os::raw::c_int, ...) -> std::os::raw::c_int;
}

pub fn watch(options: &Options) -> Result<(), String> {
    if !options.source.is_dir() {
        return Err(format!(
            "source folder not found: {}",
            options.source.display()
        ));
    }

    log(&format!(
        "podsync {VERSION} is watching {}.",
        options.source.display()
    ));
    log("Plug in the iPod to sync. Press Ctrl+C to stop.");

    // Kernel block-device events arrive regardless of what the desktop does,
    // so this reacts the moment the iPod is plugged in, without root access
    // and without checking anything on a timer.
    let mut receiver = start_monitor()?;
    log("Listening for storage devices.");

    // Sync right away if something is already plugged in.
    let mut quiet_until = Instant::now();
    if device::dest_ready(options) {
        log("iPod is already connected.");
        if sync_now(options) {
            quiet_until = Instant::now() + Duration::from_secs(3);
        }
    }

    loop {
        match receiver.recv() {
            Ok(()) => {
                // A plug-in produces several events (disk, partition, mount).
                // Wait until the event stream goes quiet, then sync once.
                settle_events(&receiver);
                if Instant::now() < quiet_until {
                    continue;
                }
                if device::wait_for_mount(options) && device::dest_ready(options) {
                    log("iPod attached, syncing.");
                    if sync_now(options) {
                        // Ignore the trailing events from the same plug-in.
                        quiet_until = Instant::now() + Duration::from_secs(3);
                    }
                }
            }
            Err(_) => {
                // The monitor process died (e.g. it was killed); bring it back.
                log("Storage event listener stopped; restarting it.");
                thread::sleep(Duration::from_millis(500));
                receiver = start_monitor()?;
                log("Listening for storage devices.");
            }
        }
    }
}

/// Drains follow-up events so a single plug-in leads to a single sync.
/// It returns once no new event has arrived for 700 ms, with a hard cap.
fn settle_events(receiver: &mpsc::Receiver<()>) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        match receiver.recv_timeout(Duration::from_millis(700)) {
            Ok(()) => continue,
            Err(_) => return,
        }
    }
}

/// One visible sync run, used by watch mode.
fn sync_now(options: &Options) -> bool {
    let visible = Options {
        source: options.source.clone(),
        dest: options.dest.clone(),
        dry_run: false,
        quiet: false,
        if_mounted: true,
        watch: false,
    };
    match sync::run(&visible) {
        Ok(ok) => ok,
        Err(error) => {
            log(&format!("sync failed: {error}"));
            false
        }
    }
}

fn start_monitor() -> Result<mpsc::Receiver<()>, String> {
    let (sender, receiver) = mpsc::channel::<()>();
    spawn_block_monitor(sender)?;
    Ok(receiver)
}

fn spawn_block_monitor(sender: mpsc::Sender<()>) -> Result<(), String> {
    let mut child = None;
    for binary in ["udevadm", "/usr/bin/udevadm", "/bin/udevadm"] {
        let mut command = Process::new(binary);
        command
            .args([
                "monitor",
                "--udev",
                "--property",
                "--subsystem-match=block",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        // Ctrl+C must not leave a stray udevadm process behind.
        unsafe {
            command.pre_exec(|| {
                // PR_SET_PDEATHSIG = 1, SIGTERM = 15
                prctl(1, 15);
                Ok(())
            });
        }

        match command.spawn() {
            Ok(spawned) => {
                child = Some(spawned);
                break;
            }
            Err(_) => continue,
        }
    }

    let mut child = child.ok_or_else(|| "udevadm is not available".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "cannot read the event stream".to_string())?;

    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        let mut action = String::new();
        let mut filesystem = false;

        for line in reader.lines() {
            let line = match line {
                Ok(line) => line,
                Err(_) => break,
            };
            let line = line.trim();

            // udevadm prints one event as a block of KEY=value lines.
            if line.is_empty() {
                let interesting = action == "add" || (action == "change" && filesystem);
                if interesting && sender.send(()).is_err() {
                    break;
                }
                action.clear();
                filesystem = false;
                continue;
            }
            if let Some(value) = line.strip_prefix("ACTION=") {
                action.clear();
                action.push_str(value);
            } else if line == "ID_FS_USAGE=filesystem" {
                filesystem = true;
            }
        }
        let _ = child.wait();
    });

    Ok(())
}
