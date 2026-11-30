//! The single-run orchestration: validate, scan, plan, copy, report.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::cli::Options;
use crate::device;
use crate::lock;
use crate::plan::{self, Plan};
use crate::report;
use crate::scan;

struct Target {
    source: PathBuf,
    dest: PathBuf,
    auto_detected: bool,
}

struct Outcome {
    copied: usize,
    copied_bytes: u64,
}

/// Returns `true` when everything synced (or there was nothing to do).
pub fn run(options: &Options) -> Result<bool, String> {
    let _guard = match lock::acquire()? {
        Some(guard) => guard,
        None => {
            if !options.quiet {
                println!("Another podsync is already running; not starting a second one.");
            }
            return Ok(true);
        }
    };

    let started = Instant::now();
    let verbose = !options.quiet;

    let Some(target) = resolve_targets(options)? else {
        if options.if_mounted {
            return Ok(true);
        }
        return Err(device::not_mounted_message(options.dest.as_deref()));
    };

    if verbose {
        report::heading(&target.source, &target.dest, target.auto_detected);
    }

    let sources = scan::scan_source(&target.source);
    let dest = scan::scan_destination(&target.dest);
    let plan = plan::build(&sources, &dest);

    if verbose {
        report::libraries(&sources, &dest, &plan, options.dry_run);
    }

    let (outcome, mut errors) = if options.dry_run {
        (Outcome { copied: 0, copied_bytes: 0 }, Vec::new())
    } else {
        copy_jobs(&target.dest, &plan, verbose)?
    };

    errors.extend(sources.errors.iter().cloned());
    errors.extend(dest.errors.iter().cloned());

    report::extras(&plan.extras, verbose);
    report::warnings(
        sources.symlinks + dest.symlinks,
        sources.junk + dest.junk,
        verbose,
    );
    report::problems(&errors);

    report::summary(
        &report::Summary {
            plan: &plan,
            copied: outcome.copied,
            copied_bytes: outcome.copied_bytes,
            unchanged: plan.unchanged,
            dry_run: options.dry_run,
            verbose,
        },
        started.elapsed().as_secs_f64(),
    );

    Ok(errors.is_empty())
}

/// Checks the arguments and works out where the music goes.
fn resolve_targets(options: &Options) -> Result<Option<Target>, String> {
    let source = options.source.clone();
    if !source.is_dir() {
        return Err(format!("source folder not found: {}", source.display()));
    }

    let Some((dest, auto_detected)) = device::resolve_dest(options.dest.as_deref())? else {
        return Ok(None);
    };

    if let (Ok(source_real), Ok(dest_real)) =
        (fs::canonicalize(&source), fs::canonicalize(&dest))
        && (dest_real == source_real || dest_real.starts_with(&source_real))
    {
        return Err(format!(
            "destination {} is inside the source folder; pass the iPod's Music folder instead",
            dest.display()
        ));
    }

    Ok(Some(Target {
        source,
        dest,
        auto_detected,
    }))
}

/// Copies every planned file, collecting failures instead of stopping at the first.
fn copy_jobs(dest: &Path, plan: &Plan, verbose: bool) -> Result<(Outcome, Vec<String>), String> {
    let mut outcome = Outcome {
        copied: 0,
        copied_bytes: 0,
    };
    let mut errors = Vec::new();

    if plan.is_empty() {
        return Ok((outcome, errors));
    }
    if verbose {
        println!();
    }

    if let Err(error) = fs::create_dir_all(dest) {
        return Err(format!("cannot create {}: {error}", dest.display()));
    }

    for (index, job) in plan.jobs.iter().enumerate() {
        report::copy_start(index, plan.jobs.len(), job, verbose);

        let result = if job.source.size > scan::FAT32_MAX_FILE_SIZE {
            Err(io::Error::other("file is larger than FAT32's 4 GiB limit"))
        } else {
            scan::copy_verified(&job.source.absolute, &dest.join(&job.target), job.source.size)
        };

        match result {
            Ok(()) => {
                outcome.copied += 1;
                outcome.copied_bytes += job.source.size;
                report::copy_ok();
            }
            Err(error) => {
                report::copy_failed(&error);
                errors.push(format!("{}: {error}", job.target.display()));
            }
        }
    }

    Ok((outcome, errors))
}
