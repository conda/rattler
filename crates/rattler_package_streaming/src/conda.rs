//! Rules for which members of a `.conda` archive are read.
//!
//! A `.conda` archive (CEP 35) is a ZIP container with an
//! `info-<stem>.tar.zst` member holding the package metadata and a
//! `pkg-<stem>.tar.zst` member holding the payload. Every reader takes at most
//! one of each, with matching stems, rejects a member name that appears twice,
//! and ignores members whose names start with neither `info-` nor `pkg-`.
//! Extraction and the [`crate::seek`] readers also require both members.
//! `PackageArchive` and the full-download fallback do not: they treat a
//! missing member as a section without files and only fail when that section
//! is read. Streaming readers (which walk local headers) and seekable readers
//! (which use the central directory) therefore agree on which bytes make up
//! the package, as long as the archive's headers agree with each other.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Take};

use zip::read::ZipFile;
use zip::{CompressionMethod, ZipArchive};

use crate::ExtractError;

/// One of the two inner tar archives of a `.conda` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CondaZipSection {
    /// Metadata archive (`info-<stem>.tar.zst`).
    Info,
    /// Package payload archive (`pkg-<stem>.tar.zst`).
    Pkg,
}

impl CondaZipSection {
    /// The member name prefix, without the trailing `-`, also used in error
    /// messages.
    fn name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Pkg => "pkg",
        }
    }
}

/// A top-level `info-<stem>.tar.zst` or `pkg-<stem>.tar.zst` ZIP member
/// name, split into its section and its non-empty stem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CondaMember<'a> {
    section: CondaZipSection,
    stem: &'a str,
}

impl<'a> CondaMember<'a> {
    /// Parses a ZIP member name.
    ///
    /// Returns `None` for a member whose name starts with neither `info-` nor
    /// `pkg-`; readers ignore those. A name with one of those prefixes that is
    /// not a top-level `<prefix>-<stem>.tar.zst` is an error: conda selects
    /// members by prefix and the package's file name, so such a member could
    /// be read by conda while rattler skips it.
    pub(crate) fn parse(name: &'a str) -> Result<Option<Self>, ExtractError> {
        let Some((section, rest)) = [CondaZipSection::Info, CondaZipSection::Pkg]
            .into_iter()
            .find_map(|section| {
                let rest = name.strip_prefix(section.name())?.strip_prefix('-')?;
                Some((section, rest))
            })
        else {
            return Ok(None);
        };
        match rest.strip_suffix(".tar.zst") {
            Some(stem) if !stem.is_empty() && !name.contains(['/', '\\', '\0']) => {
                Ok(Some(Self { section, stem }))
            }
            Some(_) | None => Err(ExtractError::InvalidCondaArchive(format!(
                "member `{name}` is not a valid `{}` component name",
                section.name()
            ))),
        }
    }
}

/// Selects the `info-` and `pkg-` members of a `.conda` archive, fed its ZIP
/// member names one at a time in any order.
///
/// Rejects a member name seen before, a second `info-` or `pkg-` member, and
/// stems that differ between them as soon as it sees them, so a streaming
/// reader can abort early.
#[derive(Debug, Default)]
pub(crate) struct CondaMemberSelector {
    info_stem: Option<String>,
    pkg_stem: Option<String>,
    /// Every member name seen so far, including ignored ones.
    names: HashSet<String>,
}

impl CondaMemberSelector {
    /// Records the ZIP member `name` and returns the section it holds, or
    /// `None` for a member that readers ignore.
    pub(crate) fn visit(&mut self, name: &str) -> Result<Option<CondaZipSection>, ExtractError> {
        if !self.names.insert(name.to_owned()) {
            return Err(ExtractError::InvalidCondaArchive(format!(
                "archive lists member `{name}` twice"
            )));
        }
        let Some(member) = CondaMember::parse(name)? else {
            return Ok(None);
        };
        let (own, other) = match member.section {
            CondaZipSection::Info => (&mut self.info_stem, &self.pkg_stem),
            CondaZipSection::Pkg => (&mut self.pkg_stem, &self.info_stem),
        };
        if own.is_some() {
            return Err(ExtractError::InvalidCondaArchive(format!(
                "`{name}` is a second `{}` member",
                member.section.name()
            )));
        }
        if let Some(other) = other
            && other != member.stem
        {
            return Err(ExtractError::InvalidCondaArchive(format!(
                "member `{name}` does not match the stem `{other}` of the other component"
            )));
        }
        *own = Some(member.stem.to_owned());
        Ok(Some(member.section))
    }

    /// Errors unless both the `info-` and the `pkg-` member were seen.
    pub(crate) fn finish(&self) -> Result<(), ExtractError> {
        if self.info_stem.is_none() || self.pkg_stem.is_none() {
            return Err(ExtractError::MissingComponent);
        }
        Ok(())
    }
}

/// A seekable `.conda` ZIP archive whose `info-` and `pkg-` members have been
/// selected by the [`CondaMemberSelector`] rules.
///
/// Every blocking seekable reader goes through this type, so they all read
/// the same two members.
pub(crate) struct CondaZipArchive<R> {
    archive: ZipArchive<R>,
    info_index: usize,
    pkg_index: usize,
}

impl<R: Read + Seek> CondaZipArchive<R> {
    /// Opens the archive in `reader` and selects its members, rejecting
    /// archives that list a member name twice.
    pub(crate) fn open(reader: R) -> Result<Self, ExtractError> {
        let archive = ZipArchive::new(reader)?;
        // `ZipArchive` keeps one entry per name, so a repeated name would
        // otherwise never reach the selector.
        if archive.has_duplicate_names() {
            return Err(ExtractError::InvalidCondaArchive(
                "archive lists a member name twice".to_owned(),
            ));
        }
        let mut selector = CondaMemberSelector::default();
        let mut info_index = None;
        let mut pkg_index = None;
        for index in 0..archive.len() {
            match selector.visit(archive.by_index_data(index)?.name()?.as_ref())? {
                Some(CondaZipSection::Info) => info_index = Some(index),
                Some(CondaZipSection::Pkg) => pkg_index = Some(index),
                None => {}
            }
        }
        selector.finish()?;
        let (Some(info_index), Some(pkg_index)) = (info_index, pkg_index) else {
            return Err(ExtractError::MissingComponent);
        };
        Ok(Self {
            archive,
            info_index,
            pkg_index,
        })
    }

    fn index(&self, section: CondaZipSection) -> usize {
        match section {
            CondaZipSection::Info => self.info_index,
            CondaZipSection::Pkg => self.pkg_index,
        }
    }

    /// Returns a decompressing reader over the member holding `section`.
    pub(crate) fn section(
        &mut self,
        section: CondaZipSection,
    ) -> Result<ZipFile<'_, R>, ExtractError> {
        Ok(self.archive.by_index(self.index(section))?)
    }

    /// Consumes the archive and returns the raw bytes of the member holding
    /// `section`, which must be stored without ZIP compression.
    pub(crate) fn into_stored_section(
        mut self,
        section: CondaZipSection,
    ) -> Result<Take<R>, ExtractError> {
        let (offset, size) = {
            let entry = self.archive.by_index(self.index(section))?;
            if entry.compression() != CompressionMethod::Stored {
                return Err(ExtractError::UnsupportedCompressionMethod);
            }
            let offset = entry.data_start().ok_or_else(|| {
                ExtractError::InvalidCondaArchive(format!(
                    "unknown data offset of the `{}` member",
                    section.name()
                ))
            })?;
            (offset, entry.size())
        };
        let mut reader = self.archive.into_inner();
        reader.seek(SeekFrom::Start(offset))?;
        Ok(reader.take(size))
    }
}
