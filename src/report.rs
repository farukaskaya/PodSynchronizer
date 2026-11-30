//! Everything printed to the terminal.

use std::io::{self, Write};
use std::path::Path;

use crate::plan::{Job, Plan};
use crate::scan::{DestFile, DestLibrary, SourceLibrary};
use crate::util::format_bytes;

/// The two paths a run works on.
pub fn heading(source: &Path, dest: &Path, auto_detected: bool) {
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

/// Counts on both sides, plus what is about to happen.
pub fn libraries(
    sources: &SourceLibrary,
    dest: &DestLibrary,
    plan: &Plan,
    dry_run: bool,
) {
    println!(
        "Source files: {} ({})",
        sources.files.len(),
        format_bytes(sources.bytes)
    );
    println!(
        "On iPod:      {} ({})",
        dest.files.len(),
        format_bytes(dest.bytes)
    );

    if plan.is_empty() {
        println!();
        println!("Everything is already up to date.");
        return;
    }

    println!();
    println!(
        "To copy: {} new, {} updated ({})",
        plan.added(),
        plan.updated(),
        format_bytes(plan.copy_bytes())
    );

    if dry_run {
        for (index, job) in plan.jobs.iter().enumerate() {
            println!(
                "  [{}/{}] would {} {} ({})",
                index + 1,
                plan.jobs.len(),
                job.change.verb(),
                job.target.display(),
                format_bytes(job.source.size)
            );
        }
    }
}

/// The start of one copy line, without a trailing newline.
pub fn copy_start(index: usize, total: usize, job: &Job, verbose: bool) {
    if verbose {
        print!(
            "[{}/{}] {:<6} {} ({}) ... ",
            index + 1,
            total,
            job.change.verb(),
            job.target.display(),
            format_bytes(job.source.size)
        );
    } else {
        print!(
            "{:<6} {} ({}) ... ",
            job.change.verb(),
            job.target.display(),
            format_bytes(job.source.size)
        );
    }
    let _ = io::stdout().flush();
}

pub fn copy_ok() {
    println!("ok");
}

pub fn copy_failed(error: &io::Error) {
    println!("FAILED: {error}");
}

/// Files that are on the iPod but not in the source. Never deleted.
pub fn extras(files: &[DestFile], verbose: bool) {
    if !verbose || files.is_empty() {
        return;
    }

    println!();
    println!(
        "On the iPod but not in the source (left untouched): {}",
        files.len()
    );
    const LIMIT: usize = 15;
    for file in files.iter().take(LIMIT) {
        println!("  - {}", file.relative.display());
    }
    if files.len() > LIMIT {
        println!("  ... and {} more", files.len() - LIMIT);
    }
}

/// Things that were intentionally skipped.
pub fn warnings(symlinks: usize, junk: usize, verbose: bool) {
    if !verbose {
        return;
    }
    if symlinks > 0 {
        println!();
        println!("Skipped {symlinks} symlink(s).");
    }
    if junk > 0 {
        println!();
        println!("Ignored {junk} OS metadata file(s).");
    }
}

pub fn problems(errors: &[String]) {
    if errors.is_empty() {
        return;
    }
    println!();
    println!("Problems ({}):", errors.len());
    for error in errors {
        println!("  ! {error}");
    }
}

/// Inputs for the closing summary line.
pub struct Summary<'a> {
    pub plan: &'a Plan,
    pub copied: usize,
    pub copied_bytes: u64,
    pub unchanged: usize,
    pub dry_run: bool,
    pub verbose: bool,
}

pub fn summary(summary: &Summary, elapsed_seconds: f64) {
    let verbose = summary.verbose;
    let plan = summary.plan;

    if verbose {
        println!();
    }

    if summary.dry_run {
        if !verbose {
            return;
        }
        if plan.is_empty() {
            println!("Dry run: nothing would change.");
        } else {
            println!(
                "Dry run: {} file(s) would be copied, nothing was changed.",
                plan.jobs.len()
            );
        }
    } else if plan.is_empty() {
        if verbose {
            println!("Nothing to do.");
        }
    } else {
        println!(
            "Done: copied {} of {} file(s) ({}), {} already up to date, in {:.1}s.",
            summary.copied,
            plan.jobs.len(),
            format_bytes(summary.copied_bytes),
            summary.unchanged,
            elapsed_seconds
        );
        if verbose && summary.copied > 0 {
            println!(
                "Tip: if you browse by database in Rockbox, run its database update (Database -> Update Now)."
            );
        }
    }
}
