//! Deciding what to add, update or skip.

use std::path::PathBuf;

use crate::scan::{DestFile, DestLibrary, SourceFile, SourceLibrary};

#[derive(Clone, Copy)]
pub enum Change {
    Add,
    Update,
}

impl Change {
    pub fn verb(self) -> &'static str {
        match self {
            Change::Add => "add",
            Change::Update => "update",
        }
    }
}

/// One file that has to be written to the iPod.
pub struct Job {
    pub source: SourceFile,
    /// Path relative to the iPod's Music folder. For updates this keeps the
    /// name already used on the iPod, which may differ in case on a
    /// case-sensitive filesystem.
    pub target: PathBuf,
    pub change: Change,
}

pub struct Plan {
    pub jobs: Vec<Job>,
    pub unchanged: usize,
    /// Files that exist only on the iPod. Reported, never deleted.
    pub extras: Vec<DestFile>,
}

impl Plan {
    pub fn added(&self) -> usize {
        self.jobs
            .iter()
            .filter(|job| matches!(job.change, Change::Add))
            .count()
    }

    pub fn updated(&self) -> usize {
        self.jobs.len() - self.added()
    }

    pub fn copy_bytes(&self) -> u64 {
        self.jobs.iter().map(|job| job.source.size).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
}

/// Compares the two libraries: same relative name and same size means synced.
pub fn build(sources: &SourceLibrary, dest: &DestLibrary) -> Plan {
    let mut jobs = Vec::new();
    let mut unchanged = 0;

    for (key, file) in &sources.files {
        match dest.files.get(key) {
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

    let extras = dest
        .files
        .iter()
        .filter(|(key, _)| !sources.files.contains_key(*key))
        .map(|(_, file)| DestFile {
            relative: file.relative.clone(),
            size: file.size,
        })
        .collect();

    Plan {
        jobs,
        unchanged,
        extras,
    }
}
