//! IPodSynchronizer: one-way, incremental music sync to a Rockbox iPod.
//!
//! No external crates, no deletions, safe to run as often as you like.
//!
//! Two modes:
//!  - a single sync (the default), and
//!  - `--watch`, a foreground listener: it waits for kernel uevents and syncs
//!    whenever a storage device is attached. Nothing runs in the background and
//!    nothing is re-checked on a timer.
//!
//! A source file is considered "already synced" when a file with the same
//! relative path (case-insensitive, because the iPod uses FAT32) and the same
//! byte size exists in the destination. Everything else is copied or
//! overwritten, and files that exist only on the iPod are reported but never
//! removed.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::env;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, ExitCode, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

// Minimal libc binding: the only thing needed is "kill me when my parent dies",
// which std does not expose. Avoids pulling in the libc crate.
unsafe extern "C" {
    fn prctl(option: std::os::raw::c_int, ...) -> std::os::raw::c_int;
}

/// FAT32 cannot store a single file larger than 4 GiB - 1 byte.
const FAT32_MAX_FILE_SIZE: u64 = 4 * 1024 * 1024 * 1024 - 1;

const HELP: &str = "\
podsync - copy new music to a Rockbox iPod

USAGE:
    podsync [OPTIONS]

OPTIONS:
    -s, --source <DIR>   Source music folder [default: ~/Documents/Music]
    -d, --dest <DIR>     iPod Music folder, or the iPod root (Music/ is appended)
                         [default: auto-detect a mounted volume containing .rockbox]
    -n, --dry-run        Show what would happen without changing anything
    -q, --quiet          Only print files that are copied, plus warnings and errors
        --if-mounted     Exit successfully and silently when no iPod is attached
    -w, --watch          Stay running in this terminal and sync whenever a USB
                         storage device appears. Waits for events, checks nothing
                         on a timer. Ctrl+C stops it
    -h, --help           Print this help
    -V, --version        Print the version

HOW IT WORKS:
    Files are compared by relative path and byte size. Files already present
    with the same size are skipped. Subfolders are preserved. Files that exist
    only on the iPod are listed at the end but never deleted.

EXIT STATUS:
    0  everything synced
    1  some files could not be copied
    2  bad arguments or a missing source/destination
";

struct Options {
    source: PathBuf,
    dest: Option<PathBuf>,
    dry_run: bool,
    quiet: bool,
    if_mounted: bool,
    watch: bool,
}

enum Command {
    Run(Options),
    Help,
    Version,
}

fn main() -> ExitCode {
    let command = match parse_args(env::args().skip(1)) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("Run `podsync --help` for usage.");
            return ExitCode::from(2);
        }
    };

    match command {
        Command::Help => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Command::Version => {
            println!("podsync {VERSION}");
            ExitCode::SUCCESS
        }
        Command::Run(options) if options.watch => match watch(&options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(2)
            }
        },
        Command::Run(options) => match run(&options) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::from(1),
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(2)
            }
        },
    }
}

fn parse_args<I: Iterator<Item = String>>(mut args: I) -> Result<Command, String> {
    let mut source: Option<PathBuf> = None;
    let mut dest: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut quiet = false;
    let mut if_mounted = false;
    let mut watch = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "-n" | "--dry-run" => dry_run = true,
            "-q" | "--quiet" => quiet = true,
            "--if-mounted" => if_mounted = true,
            "-w" | "--watch" => watch = true,
            "-s" | "--source" => source = Some(PathBuf::from(next_value(&mut args, &arg)?)),
            "-d" | "--dest" => dest = Some(PathBuf::from(next_value(&mut args, &arg)?)),
            _ => {
                if let Some(value) = arg.strip_prefix("--source=") {
                    if value.is_empty() {
                        return Err("--source needs a non-empty value".into());
                    }
                    source = Some(PathBuf::from(value));
                } else if let Some(value) = arg.strip_prefix("--dest=") {
                    if value.is_empty() {
                        return Err("--dest needs a non-empty value".into());
                    }
                    dest = Some(PathBuf::from(value));
                } else {
                    return Err(format!("unknown argument '{arg}'"));
                }
            }
        }
    }

    let source = match source {
        Some(path) => expand_tilde(&path),
        None => match env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join("Documents").join("Music"),
            None => return Err("cannot find your home folder; pass --source <DIR>".into()),
        },
    };
    let dest = dest.map(|path| expand_tilde(&path));

    Ok(Command::Run(Options {
        source,
        dest,
        dry_run,
        quiet,
        if_mounted,
        watch,
    }))
}

fn next_value<I: Iterator<Item = String>>(args: &mut I, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn expand_tilde(path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    path.to_path_buf()
}

fn run(options: &Options) -> Result<bool, String> {
    let _guard = match acquire_lock()? {
        Some(guard) => guard,
        None => {
            if !options.quiet {
                println!("Another podsync is already running; not starting a second one.");
            }
            return Ok(true);
        }
    };

    let started = Instant::now();
    let source = &options.source;
    let verbose = !options.quiet;

    if !source.is_dir() {
        return Err(format!("source folder not found: {}", source.display()));
    }

    let resolved = resolve_dest(options.dest.as_deref())?;
    let Some((dest, auto_detected)) = resolved else {
        if options.if_mounted {
            return Ok(true);
        }
        return Err(not_mounted_message(options.dest.as_deref()));
    };

    if let (Ok(source_real), Ok(dest_real)) =
        (fs::canonicalize(source), fs::canonicalize(&dest))
        && (dest_real == source_real || dest_real.starts_with(&source_real))
    {
        return Err(format!(
            "destination {} is inside the source folder; pass the iPod's Music folder instead",
            dest.display()
        ));
    }

    if verbose {
        println!("Source:      {}", source.display());
        println!(
            "Destination: {}{}",
            dest.display(),
            if auto_detected {
                "  (auto-detected)"
            } else {
                ""
            }
        );
    }

    // ---- scan the source -------------------------------------------------
    let mut source_scan = Scan::default();
    source_scan.walk(source);

    let mut sources: BTreeMap<String, SourceFile> = BTreeMap::new();
    let mut source_bytes: u64 = 0;

    for absolute in &source_scan.files {
        let relative = match absolute.strip_prefix(source) {
            Ok(relative) => relative.to_path_buf(),
            Err(_) => continue,
        };
        let size = match fs::metadata(absolute) {
            Ok(metadata) => metadata.len(),
            Err(error) => {
                source_scan
                    .errors
                    .push(format!("cannot stat {}: {error}", absolute.display()));
                continue;
            }
        };
        let key = relative_key(&relative);
        match sources.entry(key) {
            Entry::Vacant(slot) => {
                source_bytes += size;
                slot.insert(SourceFile {
                    relative,
                    absolute: absolute.clone(),
                    size,
                });
            }
            Entry::Occupied(existing) => {
                source_scan.errors.push(format!(
                    "two source files map to the same FAT32 name: {} and {}",
                    existing.get().relative.display(),
                    relative.display()
                ));
            }
        }
    }

    // ---- scan the destination --------------------------------------------
    let mut dest_scan = Scan::default();
    let mut dest_index: BTreeMap<String, DestFile> = BTreeMap::new();
    let mut dest_bytes: u64 = 0;

    if dest.is_dir() {
        dest_scan.walk(&dest);
    }

    for absolute in &dest_scan.files {
        let relative = match absolute.strip_prefix(&dest) {
            Ok(relative) => relative.to_path_buf(),
            Err(_) => continue,
        };
        let size = match fs::metadata(absolute) {
            Ok(metadata) => metadata.len(),
            Err(error) => {
                dest_scan
                    .errors
                    .push(format!("cannot stat {}: {error}", absolute.display()));
                continue;
            }
        };
        let key = relative_key(&relative);
        match dest_index.entry(key) {
            Entry::Vacant(slot) => {
                dest_bytes += size;
                slot.insert(DestFile { relative, size });
            }
            Entry::Occupied(_) => {
                dest_scan.errors.push(format!(
                    "duplicate FAT32 name in destination: {}",
                    relative.display()
                ));
            }
        }
    }

    // ---- decide what to do -----------------------------------------------
    let mut jobs: Vec<Job> = Vec::new();
    let mut unchanged = 0;

    for (key, file) in &sources {
        match dest_index.get(key) {
            Some(existing) if existing.size == file.size => unchanged += 1,
            Some(existing) => jobs.push(Job {
                source: file.clone(),
                target: existing.relative.clone(),
                change: Change::Update,
            }),
            None => jobs.push(Job {
                source: file.clone(),
                target: file.relative.clone(),
                change: Change::Add,
            }),
        }
    }

    let added = jobs
        .iter()
        .filter(|job| matches!(job.change, Change::Add))
        .count();
    let updated = jobs.len() - added;
    let copy_bytes: u64 = jobs.iter().map(|job| job.source.size).sum();

    let extras: Vec<&DestFile> = dest_index
        .iter()
        .filter(|(key, _)| !sources.contains_key(*key))
        .map(|(_, file)| file)
        .collect();

    // ---- report ----------------------------------------------------------
    if verbose {
        println!(
            "Source files: {} ({})",
            sources.len(),
            format_bytes(source_bytes)
        );
        println!(
            "On iPod:      {} ({})",
            dest_index.len(),
            format_bytes(dest_bytes)
        );

        if jobs.is_empty() {
            println!();
            println!("Everything is already up to date.");
        } else {
            println!();
            println!(
                "To copy: {} new, {} updated ({})",
                added,
                updated,
                format_bytes(copy_bytes)
            );
            if options.dry_run {
                for (index, job) in jobs.iter().enumerate() {
                    println!(
                        "  [{}/{}] would {} {} ({})",
                        index + 1,
                        jobs.len(),
                        verb(job.change),
                        job.target.display(),
                        format_bytes(job.source.size)
                    );
                }
            }
        }
    }

    // ---- copy ------------------------------------------------------------
    let mut errors: Vec<String> = source_scan
        .errors
        .iter()
        .chain(dest_scan.errors.iter())
        .cloned()
        .collect();
    let mut copied_count = 0;
    let mut copied_bytes = 0;

    if !options.dry_run && !jobs.is_empty() {
        if verbose {
            println!();
        }
        if let Err(error) = fs::create_dir_all(&dest) {
            return Err(format!("cannot create {}: {error}", dest.display()));
        }

        for (index, job) in jobs.iter().enumerate() {
            let target = dest.join(&job.target);
            if verbose {
                print!(
                    "[{}/{}] {:<6} {} ({}) ... ",
                    index + 1,
                    jobs.len(),
                    verb(job.change),
                    job.target.display(),
                    format_bytes(job.source.size)
                );
            } else {
                print!(
                    "{:<6} {} ({}) ... ",
                    verb(job.change),
                    job.target.display(),
                    format_bytes(job.source.size)
                );
            }
            let _ = io::stdout().flush();

            let result = if job.source.size > FAT32_MAX_FILE_SIZE {
                Err(io::Error::other("file is larger than FAT32's 4 GiB limit"))
            } else {
                copy_file(&job.source.absolute, &target, job.source.size)
            };

            match result {
                Ok(()) => {
                    copied_count += 1;
                    copied_bytes += job.source.size;
                    println!("ok");
                }
                Err(error) => {
                    println!("FAILED: {error}");
                    errors.push(format!("{}: {error}", job.target.display()));
                }
            }
        }
    }

    // ---- leftovers, warnings, summary ------------------------------------
    if verbose && !extras.is_empty() {
        println!();
        println!(
            "On the iPod but not in the source (left untouched): {}",
            extras.len()
        );
        const LIMIT: usize = 15;
        for file in extras.iter().take(LIMIT) {
            println!("  - {}", file.relative.display());
        }
        if extras.len() > LIMIT {
            println!("  ... and {} more", extras.len() - LIMIT);
        }
    }

    let skipped = source_scan.symlinks + dest_scan.symlinks;
    let ignored = source_scan.junk + dest_scan.junk;
    if verbose && skipped > 0 {
        println!();
        println!("Skipped {skipped} symlink(s).");
    }
    if verbose && ignored > 0 {
        println!();
        println!("Ignored {ignored} OS metadata file(s).");
    }

    if !errors.is_empty() {
        println!();
        println!("Problems ({}):", errors.len());
        for error in &errors {
            println!("  ! {error}");
        }
    }

    if verbose {
        println!();
    }
    if options.dry_run {
        if verbose {
            if jobs.is_empty() {
                println!("Dry run: nothing would change.");
            } else {
                println!(
                    "Dry run: {} file(s) would be copied, nothing was changed.",
                    jobs.len()
                );
            }
        }
    } else if jobs.is_empty() {
        if verbose {
            println!("Nothing to do.");
        }
    } else {
        println!(
            "Done: copied {} of {} file(s) ({}), {} already up to date, in {:.1}s.",
            copied_count,
            jobs.len(),
            format_bytes(copied_bytes),
            unchanged,
            started.elapsed().as_secs_f64()
        );
        if verbose && copied_count > 0 {
            println!(
                "Tip: if you browse by database in Rockbox, run its database update (Database -> Update Now)."
            );
        }
    }

    Ok(errors.is_empty())
}

fn copy_file(source: &Path, target: &Path, expected_size: u64) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(source, target)?;

    let actual_size = fs::metadata(target)?.len();
    if actual_size != expected_size {
        return Err(io::Error::other(format!(
            "size check failed: expected {expected_size} bytes, found {actual_size}"
        )));
    }
    Ok(())
}

fn resolve_dest(argument: Option<&Path>) -> Result<Option<(PathBuf, bool)>, String> {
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

fn not_mounted_message(argument: Option<&Path>) -> String {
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

/// Instant check: is the destination usable right now?
fn dest_ready(options: &Options) -> bool {
    matches!(resolve_dest(options.dest.as_deref()), Ok(Some(_)))
}

/// After a plug-in event, wait briefly for the desktop to finish mounting.
fn wait_for_mount(options: &Options) -> bool {
    for _ in 0..20 {
        match resolve_dest(options.dest.as_deref()) {
            Ok(Some(_)) => return true,
            Ok(None) => thread::sleep(Duration::from_millis(250)),
            Err(_) => return false,
        }
    }
    false
}

/// Serialises syncs so a manual run cannot collide with the watch daemon.
fn acquire_lock() -> Result<Option<LockGuard>, String> {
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

struct LockGuard {
    dir: PathBuf,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn watch(options: &Options) -> Result<(), String> {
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
    if dest_ready(options) {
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
                if wait_for_mount(options)
                    && dest_ready(options)
                {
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
    match run(&visible) {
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

fn log(message: &str) {
    println!("[{}] {message}", timestamp());
    let _ = io::stdout().flush();
}

fn timestamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let days = seconds / 86_400;
    let day_seconds = seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        day_seconds / 3_600,
        (day_seconds % 3_600) / 60,
        day_seconds % 60
    )
}

/// Howard Hinnant's days-to-civil conversion, so no chrono dependency is needed.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn is_ipod_root(path: &Path) -> bool {
    path.join(".rockbox").is_dir() || path.join("iPod_Control").is_dir()
}

fn relative_key(relative: &Path) -> String {
    relative.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn is_junk(path: &Path) -> bool {
    let name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
    name == ".DS_Store"
        || name == "Thumbs.db"
        || name == "desktop.ini"
        || name.starts_with("._")
}

fn verb(change: Change) -> &'static str {
    match change {
        Change::Add => "add",
        Change::Update => "update",
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[derive(Clone)]
struct SourceFile {
    relative: PathBuf,
    absolute: PathBuf,
    size: u64,
}

struct DestFile {
    relative: PathBuf,
    size: u64,
}

#[derive(Clone, Copy)]
enum Change {
    Add,
    Update,
}

struct Job {
    source: SourceFile,
    target: PathBuf,
    change: Change,
}

#[derive(Default)]
struct Scan {
    files: Vec<PathBuf>,
    symlinks: usize,
    junk: usize,
    errors: Vec<String>,
}

impl Scan {
    fn walk(&mut self, directory: &Path) {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) => {
                self.errors.push(format!(
                    "cannot read {}: {error}",
                    directory.display()
                ));
                return;
            }
        };

        let mut children: Vec<fs::DirEntry> = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => children.push(entry),
                Err(error) => self.errors.push(format!(
                    "cannot read an entry in {}: {error}",
                    directory.display()
                )),
            }
        }
        children.sort_by_key(|entry| entry.file_name());

        for child in children {
            let path = child.path();
            let file_type = match child.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    self.errors
                        .push(format!("cannot inspect {}: {error}", path.display()));
                    continue;
                }
            };

            if file_type.is_symlink() {
                self.symlinks += 1;
            } else if file_type.is_dir() {
                self.walk(&path);
            } else if file_type.is_file() {
                if is_junk(&path) {
                    self.junk += 1;
                } else {
                    self.files.push(path);
                }
            }
        }
    }
}
