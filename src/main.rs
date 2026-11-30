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
//!
//! Module map:
//!  - `cli`     argument parsing and the help text
//!  - `scan`    walking both libraries and the verified file copy
//!  - `plan`    deciding what to add, update or skip
//!  - `device`  finding and validating the iPod's mount point
//!  - `lock`    making sure two syncs never overlap
//!  - `report`  everything printed to the terminal
//!  - `sync`    the single-run orchestration
//!  - `watch`   foreground plug-in listener
//!  - `util`    timestamps and human-readable sizes

mod cli;
mod device;
mod lock;
mod plan;
mod report;
mod scan;
mod sync;
mod util;
mod watch;

use std::env;
use std::process::ExitCode;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let command = match cli::parse_args(env::args().skip(1)) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("Run `podsync --help` for usage.");
            return ExitCode::from(2);
        }
    };

    match command {
        cli::Command::Help => {
            print!("{}", cli::HELP);
            ExitCode::SUCCESS
        }
        cli::Command::Version => {
            println!("podsync {VERSION}");
            ExitCode::SUCCESS
        }
        cli::Command::Run(options) if options.watch => match watch::watch(&options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(2)
            }
        },
        cli::Command::Run(options) => match sync::run(&options) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::from(1),
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::from(2)
            }
        },
    }
}
