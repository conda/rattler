//! Keeps the files that the installer writes inside the prefix.
//!
//! A path from a package is joined to the prefix, and the file is written
//! wherever that path leads. If one of the directories on the way is a symlink
//! that another package (or the user) placed in the prefix, that can be
//! anywhere on the machine. The clobber registry only notices this when both
//! packages spell the path the same way, so it cannot be relied on: on a
//! case-insensitive file system `share/ESC` is the symlink `share/esc`.

use std::{
    cell::OnceCell,
    io,
    path::{Path, PathBuf},
};

/// Checks that directories in a prefix do not lead out of it.
pub(crate) struct PrefixBoundary<'a> {
    prefix: &'a Path,
    /// The prefix with all symlinks resolved. Only computed once a symlink is
    /// found, which is rare.
    canonical_prefix: OnceCell<PathBuf>,
}

impl<'a> PrefixBoundary<'a> {
    pub(crate) fn new(prefix: &'a Path) -> Self {
        Self {
            prefix,
            canonical_prefix: OnceCell::new(),
        }
    }

    /// Checks a directory that files are about to be linked into, and returns
    /// whether it exists. A directory that is a symlink has to resolve to a
    /// location inside the prefix (`lib64 -> lib` is fine).
    ///
    /// Only the last component of `directory` is inspected, which is all that
    /// is needed when the directories of a package are checked parents first.
    pub(crate) fn check_directory(&self, directory: &Path) -> io::Result<bool> {
        match directory.symlink_metadata() {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                self.check_resolves_inside(directory)?;
                Ok(true)
            }
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Checks that `path` is inside the prefix once all symlinks in it are
    /// resolved.
    pub(crate) fn check_resolves_inside(&self, path: &Path) -> io::Result<()> {
        let resolved = path.canonicalize().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot tell whether it is inside the prefix: {e}"),
            )
        })?;
        let canonical_prefix = if let Some(canonical_prefix) = self.canonical_prefix.get() {
            canonical_prefix
        } else {
            let canonical_prefix = self.prefix.canonicalize()?;
            self.canonical_prefix.get_or_init(|| canonical_prefix)
        };
        if resolved.starts_with(canonical_prefix) {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "it resolves to '{}', which is outside of the prefix '{}'",
                resolved.display(),
                self.prefix.display()
            )))
        }
    }
}
