//! Rules for which parts of a `.conda` archive are read and where they may
//! write.
//!
//! A `.conda` archive (CEP 35) is a ZIP container with an
//! `info-<stem>.tar.zst` member holding the package metadata under `info/`
//! and a `pkg-<stem>.tar.zst` member holding the payload. Like
//! `conda-package-streaming`, we read exactly one of each, require their
//! stems to match, and ignore every other member, so every reader agrees on
//! which bytes make up the package.

use std::io::{Read, Seek};
use std::path::{Component, Path};

use zip::ZipArchive;
use zip::result::ZipError;

use crate::ExtractError;

/// Which inner tar archive of a `.conda` archive an entry comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CondaZipSection {
    /// Metadata archive (`info-<stem>.tar.zst`).
    Info,
    /// Package payload archive (`pkg-<stem>.tar.zst`).
    Pkg,
}

/// Selects the `info-` and `pkg-` members of a `.conda` archive from its ZIP
/// member names.
///
/// Rejects a second `info-` or `pkg-` member and stems that differ between
/// them, so that readers walking local headers and readers using the central
/// directory cannot pick different members.
#[derive(Debug, Default)]
pub(crate) struct CondaZipValidator {
    info_stem: Option<String>,
    pkg_stem: Option<String>,
}

impl CondaZipValidator {
    /// Records the ZIP member `name` and returns the section it holds, or
    /// `None` for a member that readers ignore.
    pub(crate) fn visit(&mut self, name: &str) -> Result<Option<CondaZipSection>, ExtractError> {
        let Some((section, stem)) = classify_member(name) else {
            return Ok(None);
        };
        let (own, other) = match section {
            CondaZipSection::Info => (&mut self.info_stem, &self.pkg_stem),
            CondaZipSection::Pkg => (&mut self.pkg_stem, &self.info_stem),
        };
        if own.is_some() {
            return Err(ExtractError::InvalidCondaArchive(format!(
                "duplicate member `{name}`"
            )));
        }
        if let Some(other) = other
            && other != stem
        {
            return Err(ExtractError::InvalidCondaArchive(format!(
                "member `{name}` does not match the stem `{other}` of the other component"
            )));
        }
        *own = Some(stem.to_owned());
        Ok(Some(section))
    }

    /// Errors unless both the `info-` and the `pkg-` member were seen.
    pub(crate) fn finish(&self) -> Result<(), ExtractError> {
        if self.info_stem.is_none() || self.pkg_stem.is_none() {
            return Err(ExtractError::MissingComponent);
        }
        Ok(())
    }
}

/// Returns the section and stem of a top-level `info-<stem>.tar.zst` or
/// `pkg-<stem>.tar.zst` member name.
fn classify_member(name: &str) -> Option<(CondaZipSection, &str)> {
    if name.contains(['/', '\\']) {
        return None;
    }
    let stem = name.strip_suffix(".tar.zst")?;
    if let Some(stem) = stem.strip_prefix("info-") {
        (!stem.is_empty()).then_some((CondaZipSection::Info, stem))
    } else if let Some(stem) = stem.strip_prefix("pkg-") {
        (!stem.is_empty()).then_some((CondaZipSection::Pkg, stem))
    } else {
        None
    }
}

/// Opens a seekable `.conda` archive, rejecting archives whose local headers
/// disagree with the central directory, that list a name twice, that have
/// overlapping or unlisted entries, or that have bytes before the first entry.
pub(crate) fn open_conda_zip<R: Read + Seek>(reader: R) -> Result<ZipArchive<R>, ExtractError> {
    let mut archive = ZipArchive::new(reader)?;
    if archive.offset() != 0 {
        return Err(ExtractError::InvalidCondaArchive(
            "unexpected bytes before the first zip entry".to_owned(),
        ));
    }
    archive
        .validate_header_consistency()
        .map_err(|err| match err {
            ZipError::InvalidArchive(_) => ExtractError::InvalidCondaArchive(err.to_string()),
            err => ExtractError::from(err),
        })?;
    Ok(archive)
}

/// The kind of an inner tar entry, as far as [`check_section_entry`] is
/// concerned.
#[derive(Debug, Clone, Copy)]
pub(crate) enum TarEntryKind {
    Directory,
    File,
    /// Symlinks, hard links, and special files.
    Other,
}

/// Errors when an entry of the `section` tar archive writes where that
/// section may not.
///
/// `info-` entries must live under `info/`. `pkg-` entries may only add
/// directories and regular files under `info/licenses/`, where `conda-build`
/// puts license files. This keeps the payload from replacing package
/// metadata, and keeps it from planting links under `info/` that redirect
/// later `info-` entries.
///
/// Entries with a `..` component are not checked: the unpacker skips them.
pub(crate) fn check_section_entry(
    section: CondaZipSection,
    entry_path: &Path,
    kind: TarEntryKind,
) -> Result<(), ExtractError> {
    let mut first = None;
    let mut second = None;
    for component in entry_path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return Ok(()),
            Component::Normal(part) => {
                if first.is_none() {
                    first = Some(part);
                } else if second.is_none() {
                    second = Some(part);
                }
            }
        }
    }
    let Some(first) = first else {
        return Ok(());
    };
    let is_directory = match kind {
        TarEntryKind::Directory => true,
        TarEntryKind::File | TarEntryKind::Other => false,
    };

    let allowed = match section {
        CondaZipSection::Info => first == "info" && (second.is_some() || is_directory),
        CondaZipSection::Pkg => {
            if first.eq_ignore_ascii_case("info") {
                match second {
                    None => is_directory,
                    Some(second) => {
                        second.eq_ignore_ascii_case("licenses")
                            && match kind {
                                TarEntryKind::Directory | TarEntryKind::File => true,
                                TarEntryKind::Other => false,
                            }
                    }
                }
            } else {
                true
            }
        }
    };
    if allowed {
        Ok(())
    } else {
        let component = match section {
            CondaZipSection::Info => "info",
            CondaZipSection::Pkg => "pkg",
        };
        Err(ExtractError::InvalidCondaArchive(format!(
            "`{component}` component may not contain `{}`",
            entry_path.display()
        )))
    }
}
