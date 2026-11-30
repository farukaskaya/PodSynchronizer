//! Command line parsing and the help text.

use std::env;
use std::path::{Path, PathBuf};

pub const HELP: &str = "\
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

pub struct Options {
    pub source: PathBuf,
    pub dest: Option<PathBuf>,
    pub dry_run: bool,
    pub quiet: bool,
    pub if_mounted: bool,
    pub watch: bool,
}

pub enum Command {
    Run(Options),
    Help,
    Version,
}

pub fn parse_args<I: Iterator<Item = String>>(mut args: I) -> Result<Command, String> {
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
