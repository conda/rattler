//! Shared validation helpers for `.conda` outer ZIP containers and inner tar sections.
//!
//! A `.conda` archive (format version 2, CEP 35) is a flat ZIP container containing:
//! - at most one `metadata.json`,
//! - at most one `info-<stem>.tar.zst`, and
//! - at most one `pkg-<stem>.tar.zst`,
//!
//! with matching non-empty `<stem>` whenever both tar components are present.
//! Rejecting unknown, nested, duplicate, or stem-mismatched members prevents
//! interpretation differentials with `conda` and `mamba`.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path};

use crate::ExtractError;

/// Which inner tar section of a `.conda` archive an entry belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CondaZipSection {
    /// Metadata archive (`info-<stem>.tar.zst`).
    Info,
    /// Package payload archive (`pkg-<stem>.tar.zst`).
    Pkg,
}

/// Classification of a top-level ZIP member inside a `.conda` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CondaZipMember<'a> {
    /// Outer container metadata (`metadata.json`).
    Metadata,
    /// Metadata tar archive (`info-<stem>.tar.zst`) with its non-empty stem.
    Info(&'a str),
    /// Payload tar archive (`pkg-<stem>.tar.zst`) with its non-empty stem.
    Pkg(&'a str),
}

impl CondaZipMember<'_> {
    /// Returns the tar section if this member is an inner `.tar.zst` archive.
    pub(crate) fn section(self) -> Option<CondaZipSection> {
        match self {
            Self::Metadata => None,
            Self::Info(_) => Some(CondaZipSection::Info),
            Self::Pkg(_) => Some(CondaZipSection::Pkg),
        }
    }
}

/// Classifies a single `.conda` ZIP member name, rejecting any unexpected or
/// non-top-level entry.
pub(crate) fn classify_conda_zip_member(name: &str) -> Result<CondaZipMember<'_>, ExtractError> {
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(ExtractError::InvalidCondaArchive(format!(
            "unexpected conda archive member `{name}`"
        )));
    }

    if name == "metadata.json" {
        return Ok(CondaZipMember::Metadata);
    }

    if let Some(stem) = name
        .strip_prefix("info-")
        .and_then(|rest| rest.strip_suffix(".tar.zst"))
        && !stem.is_empty()
    {
        return Ok(CondaZipMember::Info(stem));
    }

    if let Some(stem) = name
        .strip_prefix("pkg-")
        .and_then(|rest| rest.strip_suffix(".tar.zst"))
        && !stem.is_empty()
    {
        return Ok(CondaZipMember::Pkg(stem));
    }

    Err(ExtractError::InvalidCondaArchive(format!(
        "unexpected conda archive member `{name}`"
    )))
}

/// Validates the set of ZIP members in a `.conda` archive.
///
/// Enforces that each allowed member type appears at most once and that
/// `info-<stem>.tar.zst` and `pkg-<stem>.tar.zst` share the same `<stem>`.
#[derive(Debug, Default)]
pub(crate) struct CondaZipValidator {
    seen_metadata: bool,
    info_stem: Option<String>,
    pkg_stem: Option<String>,
}

impl CondaZipValidator {
    /// Validates and records a ZIP member name.
    pub(crate) fn visit<'a>(&mut self, name: &'a str) -> Result<CondaZipMember<'a>, ExtractError> {
        let member = classify_conda_zip_member(name)?;
        match member {
            CondaZipMember::Metadata => {
                if self.seen_metadata {
                    return Err(ExtractError::InvalidCondaArchive(
                        "duplicate `metadata.json` member in conda archive".to_owned(),
                    ));
                }
                self.seen_metadata = true;
            }
            CondaZipMember::Info(stem) => {
                if self.info_stem.is_some() {
                    return Err(ExtractError::InvalidCondaArchive(format!(
                        "duplicate `info-*.tar.zst` member in conda archive: `{name}`"
                    )));
                }
                if let Some(ref pkg_stem) = self.pkg_stem
                    && pkg_stem != stem
                {
                    return Err(ExtractError::InvalidCondaArchive(format!(
                        "mismatched component stems in conda archive: `info-{stem}.tar.zst` vs `pkg-{pkg_stem}.tar.zst`"
                    )));
                }
                self.info_stem = Some(stem.to_owned());
            }
            CondaZipMember::Pkg(stem) => {
                if self.pkg_stem.is_some() {
                    return Err(ExtractError::InvalidCondaArchive(format!(
                        "duplicate `pkg-*.tar.zst` member in conda archive: `{name}`"
                    )));
                }
                if let Some(ref info_stem) = self.info_stem
                    && info_stem != stem
                {
                    return Err(ExtractError::InvalidCondaArchive(format!(
                        "mismatched component stems in conda archive: `pkg-{stem}.tar.zst` vs `info-{info_stem}.tar.zst`"
                    )));
                }
                self.pkg_stem = Some(stem.to_owned());
            }
        }
        Ok(member)
    }

    /// Ensures that at least one tar component (`info-` or `pkg-`) was present.
    pub(crate) fn ensure_has_component(&self) -> Result<(), ExtractError> {
        if self.info_stem.is_none() && self.pkg_stem.is_none() {
            return Err(ExtractError::MissingComponent);
        }
        Ok(())
    }
}

/// Core conda metadata files under `info/` that must never be supplied or
/// overwritten by the `pkg-*.tar.zst` component.
///
/// Note that real packages built by `conda-build` legitimately place
/// `info/licenses/...` inside `pkg-*.tar.zst`, so we do not forbid all `info/`
/// entries in `pkg-`; instead we block these core metadata files and reject any
/// non-directory collision between `info-` and `pkg-`.
const CORE_INFO_METADATA_FILES: &[&str] = &[
    "index.json",
    "paths.json",
    "files",
    "link.json",
    "has_prefix",
    "no_link",
    "about.json",
    "run_exports.json",
    "repodata_record.json",
];

/// Produces a flat normalized key for cross-section collision detection, or
/// `None` if `entry_path` contains `..` (which tar unpackers skip).
///
/// Components are ASCII-lowercased and separated by `\0` (which cannot appear
/// in a path component on Unix or Windows), using a single allocation per
/// tracked `info/` entry.
fn collision_key(entry_path: &Path) -> Option<Vec<u8>> {
    let mut key = Vec::with_capacity(entry_path.as_os_str().len());
    for component in entry_path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return None,
            Component::Normal(part) => {
                if !key.is_empty() {
                    key.push(0);
                }
                let start = key.len();
                key.extend_from_slice(part.as_encoded_bytes());
                key[start..].make_ascii_lowercase();
            }
        }
    }
    if key.is_empty() { None } else { Some(key) }
}

/// Tracks extracted non-directory paths under `info/` across the `info-` and
/// `pkg-` sections of a `.conda` archive and enforces section isolation.
///
/// Because `info-*.tar.zst` is forbidden from containing any path outside
/// `info/`, cross-section collisions can only occur for paths whose first
/// component is `info` (ASCII case-insensitively). Non-`info/` payload paths
/// in `pkg-*.tar.zst` return immediately with zero allocations and zero
/// `HashSet` operations.
#[derive(Debug, Default)]
pub(crate) struct SectionPathTracker {
    info_paths: HashSet<Vec<u8>>,
    pkg_info_paths: HashSet<Vec<u8>>,
}

impl SectionPathTracker {
    /// Validates that `entry_path` is allowed in `section` and does not collide
    /// with a non-directory entry extracted by the other section, then records
    /// non-directory `info/` entries for subsequent collision checks.
    pub(crate) fn check_and_record(
        &mut self,
        section: CondaZipSection,
        entry_path: &Path,
        is_dir: bool,
    ) -> Result<(), ExtractError> {
        let mut comps = entry_path.components();
        let mut first = None;
        for c in comps.by_ref() {
            match c {
                Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
                Component::ParentDir => return Ok(()),
                Component::Normal(part) => {
                    first = Some(part);
                    break;
                }
            }
        }
        let Some(first) = first else {
            return Ok(());
        };

        // Fast path for `pkg-*.tar.zst`: 99.99% of payload files are outside
        // `info/`, where `info-*.tar.zst` is never permitted to write. Skip
        // remaining component parsing, allocation, and hashing altogether.
        if section == CondaZipSection::Pkg
            && first
                .to_str()
                .is_none_or(|s| !s.eq_ignore_ascii_case("info"))
        {
            return Ok(());
        }

        let mut second = None;
        let mut has_third = false;
        for c in comps {
            match c {
                Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
                Component::ParentDir => return Ok(()),
                Component::Normal(part) => {
                    if second.is_none() {
                        second = Some(part);
                    } else {
                        has_third = true;
                    }
                }
            }
        }

        match section {
            CondaZipSection::Info => {
                // Every entry inside `info-*.tar.zst` must live under `info/`,
                // and `info` itself must be a directory (never a symlink/file).
                if first.to_str() != Some("info") {
                    return Err(ExtractError::InvalidCondaArchive(format!(
                        "`info` component contains path outside `info/`: `{}`",
                        entry_path.display()
                    )));
                }
                if second.is_none() && !is_dir {
                    return Err(ExtractError::InvalidCondaArchive(
                        "`info` component contains a non-directory `info` entry".to_owned(),
                    ));
                }
            }
            CondaZipSection::Pkg => {
                // We already know `first` is `info` (ASCII case-insensitively).
                if second.is_none() && !is_dir {
                    return Err(ExtractError::InvalidCondaArchive(format!(
                        "`pkg` component contains a non-directory `{}` entry",
                        entry_path.display()
                    )));
                }
                // `pkg-*.tar.zst` must never supply core `info/` metadata files.
                if let (Some(c1), false) = (second.and_then(|s| s.to_str()), has_third)
                    && CORE_INFO_METADATA_FILES
                        .iter()
                        .any(|meta| c1.eq_ignore_ascii_case(meta))
                {
                    return Err(ExtractError::InvalidCondaArchive(format!(
                        "`pkg` component contains metadata path `{}`",
                        entry_path.display()
                    )));
                }
            }
        }

        if !is_dir && let Some(key) = collision_key(entry_path) {
            let (own, other) = match section {
                CondaZipSection::Info => (&mut self.info_paths, &self.pkg_info_paths),
                CondaZipSection::Pkg => (&mut self.pkg_info_paths, &self.info_paths),
            };
            if other.contains(&key) {
                return Err(ExtractError::InvalidCondaArchive(format!(
                    "path `{}` appears in both `info` and `pkg` components",
                    entry_path.display()
                )));
            }
            own.insert(key);
        }

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Streaming ZIP Central Directory + EOCD verification
// ---------------------------------------------------------------------------

const LOCAL_HEADER_SIG: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];
const CD_HEADER_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const ZIP64_EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const ZIP64_LOCATOR_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];

/// Maximum number of bytes accepted for the trailing ZIP Central Directory +
/// EOCD of a `.conda` archive. A valid `.conda` archive has at most 3 entries
/// and a maximum ZIP comment of 64 KiB, so 1 MiB leaves ample headroom while
/// preventing unbounded buffering on malicious streams.
const MAX_CENTRAL_DIRECTORY_BYTES: usize = 1024 * 1024;

/// Metadata captured from a Local File Header while streaming a `.conda` ZIP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamedZipEntry {
    pub name: String,
    pub header_offset: u64,
    pub compression_method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
}

/// Converts a [`zip::CompressionMethod`] to its raw ZIP specification `u16` code.
pub(crate) fn compression_method_to_u16(
    method: zip::CompressionMethod,
) -> Result<u16, ExtractError> {
    match method {
        zip::CompressionMethod::Stored => Ok(0),
        zip::CompressionMethod::Deflated => Ok(8),
        other => Err(ExtractError::InvalidCondaArchive(format!(
            "unsupported zip compression method in conda archive: {other:?}"
        ))),
    }
}

/// Reader wrapper that counts bytes read and retains the last 4 bytes seen.
///
/// When `zip::read::read_zipfile_from_stream` encounters the Central Directory
/// signature (`PK\x01\x02`), it consumes those 4 bytes and returns `Ok(None)`.
/// Retaining the last 4 bytes lets us reconstruct the exact start of the
/// Central Directory without buffering the entire archive.
pub(crate) struct TrackingReader<R> {
    inner: R,
    bytes_read: u64,
    tail: [u8; 4],
    tail_len: usize,
}

impl<R> TrackingReader<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            bytes_read: 0,
            tail: [0; 4],
            tail_len: 0,
        }
    }

    pub(crate) fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    pub(crate) fn last_four_bytes(&self) -> Option<[u8; 4]> {
        (self.tail_len == 4).then_some(self.tail)
    }

    pub(crate) fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for TrackingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read += n as u64;
        if n >= 4 {
            self.tail.copy_from_slice(&buf[n - 4..n]);
            self.tail_len = 4;
        } else if n > 0 {
            let keep = self.tail_len.min(4 - n);
            if keep > 0 {
                self.tail
                    .copy_within(self.tail_len - keep..self.tail_len, 0);
            }
            self.tail[keep..keep + n].copy_from_slice(&buf[..n]);
            self.tail_len = keep + n;
        }
        Ok(n)
    }
}

fn read_u16_le(buf: &[u8], pos: usize) -> Result<u16, ExtractError> {
    let bytes: [u8; 2] = buf
        .get(pos..pos + 2)
        .ok_or_else(|| {
            ExtractError::InvalidCondaArchive("truncated zip central directory".to_owned())
        })?
        .try_into()
        .unwrap();
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32_le(buf: &[u8], pos: usize) -> Result<u32, ExtractError> {
    let bytes: [u8; 4] = buf
        .get(pos..pos + 4)
        .ok_or_else(|| {
            ExtractError::InvalidCondaArchive("truncated zip central directory".to_owned())
        })?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64_le(buf: &[u8], pos: usize) -> Result<u64, ExtractError> {
    let bytes: [u8; 8] = buf
        .get(pos..pos + 8)
        .ok_or_else(|| {
            ExtractError::InvalidCondaArchive("truncated zip central directory".to_owned())
        })?
        .try_into()
        .unwrap();
    Ok(u64::from_le_bytes(bytes))
}

struct Zip64EntryFields {
    uncompressed_size: u64,
    compressed_size: u64,
    header_offset: u64,
    disk_start: u32,
}

fn resolve_zip64_entry_fields(
    extra: &[u8],
    raw_uncompressed_size: u32,
    raw_compressed_size: u32,
    raw_header_offset: u32,
    raw_disk_start: u16,
) -> Result<Zip64EntryFields, ExtractError> {
    let need_uncompressed = raw_uncompressed_size == u32::MAX;
    let need_compressed = raw_compressed_size == u32::MAX;
    let need_offset = raw_header_offset == u32::MAX;
    let need_disk = raw_disk_start == u16::MAX;

    if !(need_uncompressed || need_compressed || need_offset || need_disk) {
        return Ok(Zip64EntryFields {
            uncompressed_size: u64::from(raw_uncompressed_size),
            compressed_size: u64::from(raw_compressed_size),
            header_offset: u64::from(raw_header_offset),
            disk_start: u32::from(raw_disk_start),
        });
    }

    let mut pos = 0;
    while pos + 4 <= extra.len() {
        let header_id = read_u16_le(extra, pos)?;
        let data_size = usize::from(read_u16_le(extra, pos + 2)?);
        let data_start = pos + 4;
        let data_end = data_start + data_size;
        if data_end > extra.len() {
            return Err(ExtractError::InvalidCondaArchive(
                "truncated zip64 extra field in central directory".to_owned(),
            ));
        }
        if header_id == 0x0001 {
            let block = &extra[data_start..data_end];
            let mut cursor = 0;
            let uncompressed_size = if need_uncompressed {
                let v = read_u64_le(block, cursor)?;
                cursor += 8;
                v
            } else {
                u64::from(raw_uncompressed_size)
            };
            let compressed_size = if need_compressed {
                let v = read_u64_le(block, cursor)?;
                cursor += 8;
                v
            } else {
                u64::from(raw_compressed_size)
            };
            let header_offset = if need_offset {
                let v = read_u64_le(block, cursor)?;
                cursor += 8;
                v
            } else {
                u64::from(raw_header_offset)
            };
            let disk_start = if need_disk {
                read_u32_le(block, cursor)?
            } else {
                u32::from(raw_disk_start)
            };
            return Ok(Zip64EntryFields {
                uncompressed_size,
                compressed_size,
                header_offset,
                disk_start,
            });
        }
        pos = data_end;
    }

    Err(ExtractError::InvalidCondaArchive(
        "missing zip64 extra field in central directory entry".to_owned(),
    ))
}

/// Parses consecutive Central Directory File Headers from the start of `buf`,
/// returning the parsed entries keyed by local header offset and the byte
/// offset immediately after the last entry.
fn parse_central_directory_entries(
    buf: &[u8],
) -> Result<(HashMap<u64, StreamedZipEntry>, usize), ExtractError> {
    let mut pos = 0usize;
    let mut cd_entries: HashMap<u64, StreamedZipEntry> = HashMap::new();

    while buf.get(pos..pos + 4) == Some(&CD_HEADER_SIG) {
        if pos + 46 > buf.len() {
            return Err(ExtractError::InvalidCondaArchive(
                "truncated central directory header".to_owned(),
            ));
        }

        let compression_method = read_u16_le(buf, pos + 10)?;
        let crc32 = read_u32_le(buf, pos + 16)?;
        let raw_compressed_size = read_u32_le(buf, pos + 20)?;
        let raw_uncompressed_size = read_u32_le(buf, pos + 24)?;
        let name_len = usize::from(read_u16_le(buf, pos + 28)?);
        let extra_len = usize::from(read_u16_le(buf, pos + 30)?);
        let comment_len = usize::from(read_u16_le(buf, pos + 32)?);
        let raw_disk_start = read_u16_le(buf, pos + 34)?;
        let raw_header_offset = read_u32_le(buf, pos + 42)?;

        let name_start = pos + 46;
        let extra_start = name_start + name_len;
        let comment_start = extra_start + extra_len;
        let next_pos = comment_start + comment_len;
        if next_pos > buf.len() {
            return Err(ExtractError::InvalidCondaArchive(
                "truncated central directory entry payload".to_owned(),
            ));
        }

        let name = std::str::from_utf8(&buf[name_start..extra_start])
            .map_err(|err| {
                ExtractError::InvalidCondaArchive(format!(
                    "non-utf8 member name in zip central directory: {err}"
                ))
            })?
            .to_owned();
        let extra = &buf[extra_start..comment_start];

        let fields = resolve_zip64_entry_fields(
            extra,
            raw_uncompressed_size,
            raw_compressed_size,
            raw_header_offset,
            raw_disk_start,
        )?;

        if fields.disk_start != 0 {
            return Err(ExtractError::InvalidCondaArchive(
                "multi-disk zip archives are not supported".to_owned(),
            ));
        }

        let cd_entry = StreamedZipEntry {
            name,
            header_offset: fields.header_offset,
            compression_method,
            crc32,
            compressed_size: fields.compressed_size,
            uncompressed_size: fields.uncompressed_size,
        };
        if cd_entries.insert(fields.header_offset, cd_entry).is_some() {
            return Err(ExtractError::InvalidCondaArchive(
                "duplicate local header offset in zip central directory".to_owned(),
            ));
        }

        pos = next_pos;
    }

    Ok((cd_entries, pos))
}

/// Validates the raw ZIP Central Directory of a seekable `.conda` archive.
///
/// Unlike [`zip::ZipArchive`] (which silently deduplicates entries with
/// identical filenames in its internal map), this inspects every raw Central
/// Directory entry directly, rejecting duplicate filenames, unknown/nested
/// members, mismatched stems, and prepended/concatenated archives.
pub(crate) fn validate_seekable_conda_zip<R: Read + Seek>(
    reader: &mut R,
) -> Result<(), ExtractError> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    if file_len < 22 {
        reader.seek(SeekFrom::Start(0))?;
        return Ok(());
    }

    // Fast path for comment-free ZIPs (almost all `.conda` packages): read just
    // the last 42 bytes (20-byte optional Zip64 locator + 22-byte EOCD) on the
    // stack without allocating a 64 KiB search buffer.
    let mut small_buf = [0u8; 42];
    let small_len = usize::try_from(file_len.min(42)).unwrap_or(42);
    let small_start = file_len - small_len as u64;
    reader.seek(SeekFrom::Start(small_start))?;
    reader.read_exact(&mut small_buf[..small_len])?;

    let fast_eocd_pos = small_len - 22;
    let fast_match = small_buf[fast_eocd_pos..fast_eocd_pos + 4] == EOCD_SIG
        && read_u16_le(&small_buf[..small_len], fast_eocd_pos + 20)? == 0;

    let mut fallback_tail;
    let (tail, tail_start, eocd_pos): (&[u8], u64, usize) = if fast_match {
        (&small_buf[..small_len], small_start, fast_eocd_pos)
    } else {
        // Fallback: full EOCD search window (max comment 65535 + EOCD 22 + Zip64 locator 20).
        let tail_len = usize::try_from(file_len.min(65535 + 22 + 20)).unwrap_or(65535 + 22 + 20);
        let tail_start = file_len - tail_len as u64;
        reader.seek(SeekFrom::Start(tail_start))?;
        fallback_tail = vec![0u8; tail_len];
        reader.read_exact(&mut fallback_tail)?;

        // Locate the EOCD whose comment reaches the exact end of the file.
        let mut eocd_pos = None;
        let mut found_any_eocd_sig = false;
        for candidate in (0..=fallback_tail.len() - 22).rev() {
            if fallback_tail[candidate..candidate + 4] == EOCD_SIG {
                found_any_eocd_sig = true;
                let comment_len = usize::from(read_u16_le(&fallback_tail, candidate + 20)?);
                if candidate + 22 + comment_len == fallback_tail.len() {
                    eocd_pos = Some(candidate);
                    break;
                }
            }
        }
        let Some(eocd_pos) = eocd_pos else {
            if found_any_eocd_sig {
                return Err(ExtractError::InvalidCondaArchive(
                    "unexpected trailing bytes after zip end of central directory".to_owned(),
                ));
            }
            // Not a ZIP archive; let `ZipArchive::new` return its standard `ZipError`.
            reader.seek(SeekFrom::Start(0))?;
            return Ok(());
        };
        (&fallback_tail, tail_start, eocd_pos)
    };

    let eocd_abs_offset = tail_start + eocd_pos as u64;
    let raw_entries_on_disk = read_u16_le(tail, eocd_pos + 8)?;
    let raw_total_entries = read_u16_le(tail, eocd_pos + 10)?;
    let raw_cd_size = read_u32_le(tail, eocd_pos + 12)?;
    let raw_cd_offset = read_u32_le(tail, eocd_pos + 16)?;

    let (total_entries, cd_size, cd_offset, expected_cd_end) =
        if eocd_pos >= 20 && tail[eocd_pos - 20..eocd_pos - 16] == ZIP64_LOCATOR_SIG {
            let zip64_eocd_offset = read_u64_le(tail, eocd_pos - 12)?;
            if zip64_eocd_offset
                .checked_add(56)
                .is_none_or(|end| end > file_len)
            {
                return Err(ExtractError::InvalidCondaArchive(
                    "zip64 end of central directory offset exceeds archive size".to_owned(),
                ));
            }
            reader.seek(SeekFrom::Start(zip64_eocd_offset))?;
            let mut z64 = [0u8; 56];
            reader.read_exact(&mut z64)?;
            if z64[0..4] != ZIP64_EOCD_SIG {
                return Err(ExtractError::InvalidCondaArchive(
                    "invalid zip64 end of central directory signature".to_owned(),
                ));
            }
            let z64_entries_on_disk = read_u64_le(&z64, 24)?;
            let z64_total_entries = read_u64_le(&z64, 32)?;
            let z64_cd_size = read_u64_le(&z64, 40)?;
            let z64_cd_offset = read_u64_le(&z64, 48)?;
            if z64_entries_on_disk != z64_total_entries {
                return Err(ExtractError::InvalidCondaArchive(
                    "multi-disk zip64 archive is not supported".to_owned(),
                ));
            }
            (
                z64_total_entries,
                z64_cd_size,
                z64_cd_offset,
                zip64_eocd_offset,
            )
        } else {
            if raw_entries_on_disk != raw_total_entries {
                return Err(ExtractError::InvalidCondaArchive(
                    "multi-disk zip archive is not supported".to_owned(),
                ));
            }
            (
                u64::from(raw_total_entries),
                u64::from(raw_cd_size),
                u64::from(raw_cd_offset),
                eocd_abs_offset,
            )
        };

    if cd_size > MAX_CENTRAL_DIRECTORY_BYTES as u64 {
        return Err(ExtractError::InvalidCondaArchive(
            "zip central directory exceeds maximum allowed size".to_owned(),
        ));
    }
    if cd_offset.checked_add(cd_size) != Some(expected_cd_end) {
        return Err(ExtractError::InvalidCondaArchive(
            "zip central directory bounds do not match end of central directory".to_owned(),
        ));
    }

    reader.seek(SeekFrom::Start(cd_offset))?;
    let mut cd_buf = vec![0u8; cd_size as usize];
    reader.read_exact(&mut cd_buf)?;

    let (cd_entries, parsed_len) = parse_central_directory_entries(&cd_buf)?;
    if parsed_len != cd_buf.len() || cd_entries.len() as u64 != total_entries {
        return Err(ExtractError::InvalidCondaArchive(
            "zip central directory entry count does not match directory size".to_owned(),
        ));
    }

    let mut validator = CondaZipValidator::default();
    let mut min_offset = u64::MAX;
    for entry in cd_entries.values() {
        min_offset = min_offset.min(entry.header_offset);
        validator.visit(&entry.name)?;
    }
    validator.ensure_has_component()?;
    if min_offset != 0 {
        return Err(ExtractError::InvalidCondaArchive(
            "unexpected leading bytes before first zip entry".to_owned(),
        ));
    }

    // Verify each Central Directory entry matches its Local File Header's
    // signature, compression method, and filename (prevents LFH-vs-CD
    // filename/method differentials even when data descriptors are used).
    for entry in cd_entries.values() {
        if entry
            .header_offset
            .checked_add(30)
            .is_none_or(|end| end > cd_offset)
        {
            return Err(ExtractError::InvalidCondaArchive(
                "zip local file header offset exceeds central directory".to_owned(),
            ));
        }
        reader.seek(SeekFrom::Start(entry.header_offset))?;
        let mut lfh = [0u8; 30];
        reader.read_exact(&mut lfh)?;
        if lfh[0..4] != LOCAL_HEADER_SIG {
            return Err(ExtractError::InvalidCondaArchive(
                "invalid zip local file header signature".to_owned(),
            ));
        }
        let lfh_method = read_u16_le(&lfh, 8)?;
        let lfh_name_len = usize::from(read_u16_le(&lfh, 26)?);
        if lfh_method != entry.compression_method || lfh_name_len != entry.name.len() {
            return Err(ExtractError::InvalidCondaArchive(format!(
                "zip local file header does not match central directory for `{}`",
                entry.name
            )));
        }
        let mut name_stack = [0u8; 256];
        let mut name_heap;
        let lfh_name: &[u8] = if lfh_name_len <= name_stack.len() {
            reader.read_exact(&mut name_stack[..lfh_name_len])?;
            &name_stack[..lfh_name_len]
        } else {
            name_heap = vec![0u8; lfh_name_len];
            reader.read_exact(&mut name_heap)?;
            &name_heap
        };
        if lfh_name != entry.name.as_bytes() {
            return Err(ExtractError::InvalidCondaArchive(format!(
                "zip local file header name does not match central directory for `{}`",
                entry.name
            )));
        }
    }

    reader.seek(SeekFrom::Start(0))?;
    Ok(())
}

/// Parses and verifies the trailing ZIP Central Directory and EOCD after
/// streaming Local File Headers, ensuring a 1-to-1 match with `streamed_entries`
/// and rejecting any unreferenced, mismatched, or trailing data.
pub(crate) fn verify_streamed_central_directory<R: Read>(
    reader: &mut R,
    cd_start_offset: u64,
    first_four_bytes: [u8; 4],
    streamed_entries: &[StreamedZipEntry],
) -> Result<(), ExtractError> {
    if first_four_bytes != CD_HEADER_SIG {
        return Err(ExtractError::InvalidCondaArchive(
            "expected zip central directory immediately after streamed entries".to_owned(),
        ));
    }

    // Read the remaining Central Directory + EOCD with an upper bound.
    let mut tail = Vec::with_capacity(512);
    tail.extend_from_slice(&first_four_bytes);
    let mut limited = reader.take((MAX_CENTRAL_DIRECTORY_BYTES - 4 + 1) as u64);
    limited.read_to_end(&mut tail)?;
    if tail.len() > MAX_CENTRAL_DIRECTORY_BYTES {
        return Err(ExtractError::InvalidCondaArchive(
            "zip central directory exceeds maximum allowed size".to_owned(),
        ));
    }

    let (cd_entries, mut pos) = parse_central_directory_entries(&tail)?;

    let actual_cd_size = pos as u64;
    let expected_entry_count = streamed_entries.len() as u64;

    // Optional Zip64 EOCD + Zip64 EOCD Locator.
    let mut has_zip64_eocd = false;
    if tail.get(pos..pos + 4) == Some(&ZIP64_EOCD_SIG) {
        has_zip64_eocd = true;
        let zip64_eocd_offset = cd_start_offset + pos as u64;
        if pos + 56 > tail.len() {
            return Err(ExtractError::InvalidCondaArchive(
                "truncated zip64 end of central directory record".to_owned(),
            ));
        }
        let record_size = read_u64_le(&tail, pos + 4)?;
        if record_size < 44 {
            return Err(ExtractError::InvalidCondaArchive(
                "invalid zip64 end of central directory record size".to_owned(),
            ));
        }
        let disk_num = read_u32_le(&tail, pos + 16)?;
        let cd_disk = read_u32_le(&tail, pos + 20)?;
        let entries_on_disk = read_u64_le(&tail, pos + 24)?;
        let total_entries = read_u64_le(&tail, pos + 32)?;
        let cd_size = read_u64_le(&tail, pos + 40)?;
        let cd_offset = read_u64_le(&tail, pos + 48)?;

        if disk_num != 0 || cd_disk != 0 {
            return Err(ExtractError::InvalidCondaArchive(
                "multi-disk zip64 archive is not supported".to_owned(),
            ));
        }
        if entries_on_disk != expected_entry_count
            || total_entries != expected_entry_count
            || cd_size != actual_cd_size
            || cd_offset != cd_start_offset
        {
            return Err(ExtractError::InvalidCondaArchive(
                "zip64 central directory metadata does not match streamed entries".to_owned(),
            ));
        }

        let record_total = usize::try_from(record_size)
            .ok()
            .and_then(|s| s.checked_add(12))
            .ok_or_else(|| {
                ExtractError::InvalidCondaArchive("invalid zip64 EOCD length".to_owned())
            })?;
        pos = pos
            .checked_add(record_total)
            .ok_or_else(|| ExtractError::InvalidCondaArchive("truncated zip64 EOCD".to_owned()))?;
        if pos > tail.len() {
            return Err(ExtractError::InvalidCondaArchive(
                "truncated zip64 EOCD".to_owned(),
            ));
        }

        // Immediately followed by Zip64 EOCD Locator (20 bytes).
        if tail.get(pos..pos + 4) != Some(&ZIP64_LOCATOR_SIG) || pos + 20 > tail.len() {
            return Err(ExtractError::InvalidCondaArchive(
                "missing or truncated zip64 end of central directory locator".to_owned(),
            ));
        }
        let locator_disk = read_u32_le(&tail, pos + 4)?;
        let locator_offset = read_u64_le(&tail, pos + 8)?;
        let total_disks = read_u32_le(&tail, pos + 16)?;
        if locator_disk != 0 || total_disks > 1 || locator_offset != zip64_eocd_offset {
            return Err(ExtractError::InvalidCondaArchive(
                "zip64 end of central directory locator mismatch".to_owned(),
            ));
        }
        pos += 20;
    }

    // Standard End of Central Directory Record (22 bytes + comment).
    if tail.get(pos..pos + 4) != Some(&EOCD_SIG) || pos + 22 > tail.len() {
        return Err(ExtractError::InvalidCondaArchive(
            "missing or truncated zip end of central directory record".to_owned(),
        ));
    }

    let disk_num = read_u16_le(&tail, pos + 4)?;
    let cd_disk = read_u16_le(&tail, pos + 6)?;
    let entries_on_disk = read_u16_le(&tail, pos + 8)?;
    let total_entries = read_u16_le(&tail, pos + 10)?;
    let cd_size = read_u32_le(&tail, pos + 12)?;
    let cd_offset = read_u32_le(&tail, pos + 16)?;
    let comment_len = usize::from(read_u16_le(&tail, pos + 20)?);

    if (disk_num != 0 && !(has_zip64_eocd && disk_num == u16::MAX))
        || (cd_disk != 0 && !(has_zip64_eocd && cd_disk == u16::MAX))
    {
        return Err(ExtractError::InvalidCondaArchive(
            "multi-disk zip archive is not supported".to_owned(),
        ));
    }

    let entries_match =
        |raw: u16| (has_zip64_eocd && raw == u16::MAX) || u64::from(raw) == expected_entry_count;
    let u32_match =
        |raw: u32, actual: u64| (has_zip64_eocd && raw == u32::MAX) || u64::from(raw) == actual;

    if !entries_match(entries_on_disk)
        || !entries_match(total_entries)
        || !u32_match(cd_size, actual_cd_size)
        || !u32_match(cd_offset, cd_start_offset)
    {
        return Err(ExtractError::InvalidCondaArchive(
            "zip central directory metadata does not match streamed entries".to_owned(),
        ));
    }

    let expected_end = pos + 22 + comment_len;
    if expected_end != tail.len() {
        return Err(ExtractError::InvalidCondaArchive(
            "unexpected trailing or truncated bytes after zip end of central directory".to_owned(),
        ));
    }

    // Verify 1-to-1 identity between streamed LFHs and Central Directory entries.
    if cd_entries.len() != streamed_entries.len() {
        return Err(ExtractError::InvalidCondaArchive(
            "zip central directory entry count does not match streamed entries".to_owned(),
        ));
    }
    for streamed in streamed_entries {
        match cd_entries.get(&streamed.header_offset) {
            Some(cd) if cd == streamed => {}
            _ => {
                return Err(ExtractError::InvalidCondaArchive(format!(
                    "zip central directory entry does not match streamed local header for `{}`",
                    streamed.name
                )));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_valid_members() {
        assert_eq!(
            classify_conda_zip_member("metadata.json").unwrap(),
            CondaZipMember::Metadata
        );
        assert_eq!(
            classify_conda_zip_member("info-foo-1.0-0.tar.zst").unwrap(),
            CondaZipMember::Info("foo-1.0-0")
        );
        assert_eq!(
            classify_conda_zip_member("pkg-foo-1.0-0.tar.zst").unwrap(),
            CondaZipMember::Pkg("foo-1.0-0")
        );
    }

    #[test]
    fn test_classify_rejects_invalid_members() {
        for bad in [
            "zz-extra.tar.zst",
            "extra.txt",
            "info-.tar.zst",
            "pkg-.tar.zst",
            "info-foo-1.0-0.tar.bz2",
            "pkg-foo-1.0-0.tar.bz2",
            "dir/info-foo-1.0-0.tar.zst",
            "dir\\pkg-foo-1.0-0.tar.zst",
            "info-foo/bar.tar.zst",
            "metadata.json/",
            "info-foo\0.tar.zst",
        ] {
            assert!(
                matches!(
                    classify_conda_zip_member(bad),
                    Err(ExtractError::InvalidCondaArchive(_))
                ),
                "expected `{bad}` to be rejected"
            );
        }
    }

    #[test]
    fn test_validator_rejects_duplicates_and_stem_mismatch() {
        let mut v = CondaZipValidator::default();
        v.visit("metadata.json").unwrap();
        v.visit("pkg-labpkg-1.0-0.tar.zst").unwrap();
        v.visit("info-labpkg-1.0-0.tar.zst").unwrap();
        v.ensure_has_component().unwrap();

        let mut dup_pkg = CondaZipValidator::default();
        dup_pkg.visit("pkg-a-1.0-0.tar.zst").unwrap();
        assert!(matches!(
            dup_pkg.visit("pkg-a-1.0-0.tar.zst"),
            Err(ExtractError::InvalidCondaArchive(_))
        ));

        let mut dup_info = CondaZipValidator::default();
        dup_info.visit("info-a-1.0-0.tar.zst").unwrap();
        assert!(matches!(
            dup_info.visit("info-a-1.0-0.tar.zst"),
            Err(ExtractError::InvalidCondaArchive(_))
        ));

        let mut dup_meta = CondaZipValidator::default();
        dup_meta.visit("metadata.json").unwrap();
        assert!(matches!(
            dup_meta.visit("metadata.json"),
            Err(ExtractError::InvalidCondaArchive(_))
        ));

        let mut mismatch = CondaZipValidator::default();
        mismatch.visit("pkg-a-1.0-0.tar.zst").unwrap();
        assert!(matches!(
            mismatch.visit("info-b-1.0-0.tar.zst"),
            Err(ExtractError::InvalidCondaArchive(_))
        ));

        let empty = CondaZipValidator::default();
        assert!(matches!(
            empty.ensure_has_component(),
            Err(ExtractError::MissingComponent)
        ));
    }

    #[test]
    fn test_section_path_tracker() {
        let mut tracker = SectionPathTracker::default();

        // Legitimate info and pkg paths, including conda-build's info/licenses in pkg.
        tracker
            .check_and_record(CondaZipSection::Info, Path::new("info/index.json"), false)
            .unwrap();
        tracker
            .check_and_record(CondaZipSection::Info, Path::new("info/paths.json"), false)
            .unwrap();
        tracker
            .check_and_record(CondaZipSection::Pkg, Path::new("bin/labpkg"), false)
            .unwrap();
        tracker
            .check_and_record(
                CondaZipSection::Pkg,
                Path::new("info/licenses/LICENSE"),
                false,
            )
            .unwrap();

        // info- cannot write outside info/.
        assert!(matches!(
            tracker.check_and_record(CondaZipSection::Info, Path::new("bin/evil"), false),
            Err(ExtractError::InvalidCondaArchive(_))
        ));

        // pkg- cannot supply core metadata files (even case variants).
        assert!(matches!(
            tracker.check_and_record(CondaZipSection::Pkg, Path::new("info/paths.json"), false),
            Err(ExtractError::InvalidCondaArchive(_))
        ));
        assert!(matches!(
            tracker.check_and_record(CondaZipSection::Pkg, Path::new("INFO/Paths.json"), false),
            Err(ExtractError::InvalidCondaArchive(_))
        ));

        // Cross-section collision on non-core info/ path is also rejected.
        assert!(matches!(
            tracker.check_and_record(
                CondaZipSection::Info,
                Path::new("info/licenses/LICENSE"),
                false,
            ),
            Err(ExtractError::InvalidCondaArchive(_))
        ));

        // Shared `info` directory entry is permitted.
        tracker
            .check_and_record(CondaZipSection::Info, Path::new("info"), true)
            .unwrap();
        tracker
            .check_and_record(CondaZipSection::Pkg, Path::new("info"), true)
            .unwrap();
    }
}
