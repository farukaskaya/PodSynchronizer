//! Walking the source and destination folders, and copying files with a size check.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// FAT32 cannot store a single file larger than 4 GiB - 1 byte.
pub const FAT32_MAX_FILE_SIZE: u64 = 4 * 1024 * 1024 * 1024 - 1;

/// A file in the source folder.
#[derive(Clone)]
pub struct SourceFile {
    pub relative: PathBuf,
    pub absolute: PathBuf,
    pub size: u64,
}

/// A file already on the iPod.
pub struct DestFile {
    pub relative: PathBuf,
    pub size: u64,
}

/// Everything found in the source folder, keyed by FAT32-comparable name.
pub struct SourceLibrary {
    pub files: BTreeMap<String, SourceFile>,
    pub bytes: u64,
    pub symlinks: usize,
    pub junk: usize,
    pub errors: Vec<String>,
}

/// Everything found in the destination folder, keyed by FAT32-comparable name.
pub struct DestLibrary {
    pub files: BTreeMap<String, DestFile>,
    pub bytes: u64,
    pub symlinks: usize,
    pub junk: usize,
    pub errors: Vec<String>,
}

pub fn scan_source(root: &Path) -> SourceLibrary {
    let mut scan = Scan::default();
    scan.walk(root);

    let mut library = SourceLibrary {
        files: BTreeMap::new(),
        bytes: 0,
        symlinks: scan.symlinks,
        junk: scan.junk,
        errors: scan.errors,
    };

    for absolute in &scan.files {
        let Ok(relative) = absolute.strip_prefix(root) else {
            continue;
        };
        let size = match fs::metadata(absolute) {
            Ok(metadata) => metadata.len(),
            Err(error) => {
                library
                    .errors
                    .push(format!("cannot stat {}: {error}", absolute.display()));
                continue;
            }
        };

        let key = relative_key(relative);
        let file = SourceFile {
            relative: relative.to_path_buf(),
            absolute: absolute.clone(),
            size,
        };
        match library.files.entry(key) {
            Entry::Vacant(slot) => {
                library.bytes += size;
                slot.insert(file);
            }
            Entry::Occupied(existing) => {
                library.errors.push(format!(
                    "two source files map to the same FAT32 name: {} and {}",
                    existing.get().relative.display(),
                    file.relative.display()
                ));
            }
        }
    }

    library
}

pub fn scan_destination(root: &Path) -> DestLibrary {
    let mut scan = Scan::default();
    if root.is_dir() {
        scan.walk(root);
    }

    let mut library = DestLibrary {
        files: BTreeMap::new(),
        bytes: 0,
        symlinks: scan.symlinks,
        junk: scan.junk,
        errors: scan.errors,
    };

    for absolute in &scan.files {
        let Ok(relative) = absolute.strip_prefix(root) else {
            continue;
        };
        let size = match fs::metadata(absolute) {
            Ok(metadata) => metadata.len(),
            Err(error) => {
                library
                    .errors
                    .push(format!("cannot stat {}: {error}", absolute.display()));
                continue;
            }
        };

        let key = relative_key(relative);
        match library.files.entry(key) {
            Entry::Vacant(slot) => {
                library.bytes += size;
                slot.insert(DestFile {
                    relative: relative.to_path_buf(),
                    size,
                });
            }
            Entry::Occupied(_) => {
                library
                    .errors
                    .push(format!("duplicate FAT32 name in destination: {}", relative.display()));
            }
        }
    }

    library
}

/// Copies one file and fails unless the destination has exactly the expected size.
pub fn copy_verified(source: &Path, target: &Path, expected_size: u64) -> io::Result<()> {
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

/// Raw directory walker shared by the source and destination scans.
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
                self.errors
                    .push(format!("cannot read {}: {error}", directory.display()));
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
