//! This module contains the logic to link a give file from the package cache into the target directory.
//! See [`link_file`] for more information.
use fs_err as fs;
use memmap2::Mmap;
use rattler_conda_types::Subdir;
use rattler_conda_types::package::{FileMode, PathType, PathsEntry, PrefixPlaceholder};
use rattler_digest::Sha256;
use rattler_digest::{HashingWriter, Sha256Hash};
use reflink_copy::reflink;
use std::borrow::Cow;
use std::fmt;
use std::fmt::Formatter;
use std::fs::Permissions;
use std::io::{BufWriter, ErrorKind, Read, Seek};
use std::path::{Path, PathBuf};

use super::apple_codesign::{AppleCodeSignBehavior, codesign};
use super::prefix_replacement;
use super::{ExternalSymlinkPolicy, Prefix};

// Re-exported so that the prefix replacement functions are reachable from this public module.
pub use prefix_replacement::{
    CStringOccurrences, InconsistentOffsetsError, OffsetReplaceError, TextOccurrence,
    copy_and_replace_cstring_placeholder, copy_and_replace_cstring_placeholder_offsets,
    copy_and_replace_placeholders, copy_and_replace_placeholders_with_offsets,
    copy_and_replace_textual_placeholder, copy_and_replace_textual_placeholder_offsets,
    find_cstring_occurrences, find_text_occurrences, replace_shebang_region,
};

/// Describes the method to "link" a file from the source directory (or the cache directory) to the
/// destination directory.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum LinkMethod {
    /// A ref link is created from the cache to the destination. This ensures that the file does
    /// not take up more disk-space and that the file is not accidentally modified in the cache.
    Reflink,

    /// A hard link is created from the cache to the destination. This ensures that the file does
    /// not take up more disk-space but has the downside that if the file is accidentally modified
    /// it is also modified in the cache.
    Hardlink,

    /// A soft link is created. The link does not refer to the original file in the cache directory
    /// but instead it points to another file in the destination.
    Softlink,

    /// A copy of a file is created from a file in the cache directory to a file in the destination
    /// directory.
    Copy,

    /// A copy of a file is created and it is also patched.
    Patched(FileMode),
}

impl fmt::Display for LinkMethod {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            LinkMethod::Hardlink => write!(f, "hardlink"),
            LinkMethod::Softlink => write!(f, "softlink"),
            LinkMethod::Reflink => write!(f, "reflink"),
            LinkMethod::Copy => write!(f, "copy"),
            LinkMethod::Patched(FileMode::Binary) => write!(f, "binary patched"),
            LinkMethod::Patched(FileMode::Text) => write!(f, "text patched"),
        }
    }
}

/// Errors that can occur when calling [`link_file`].
#[derive(Debug, thiserror::Error)]
pub enum LinkFileError {
    /// An IO error occurred.
    #[error("unexpected io operation while {0}")]
    IoError(String, #[source] std::io::Error),

    /// The source file could not be opened.
    #[error("could not open source file for reading")]
    FailedToOpenSourceFile(#[source] std::io::Error),

    /// The source file could not be opened.
    #[error("failed to read the source file")]
    FailedToReadSourceFile(#[source] std::io::Error),

    /// Unable to read the contents of a symlink
    #[error("could not open source file")]
    FailedToReadSymlink(#[source] std::io::Error),

    /// Linking the file from the source to the destination failed.
    #[error("failed to {0} file to destination")]
    FailedToLink(LinkMethod, #[source] std::io::Error),

    /// The source file metadata could not be read.
    #[error("could not source file metadata")]
    FailedToReadSourceFileMetadata(#[source] std::io::Error),

    /// The destination file could not be opened.
    #[error("could not open destination file for writing")]
    FailedToOpenDestinationFile(#[source] std::io::Error),

    /// The permissions could not be updated on the destination file.
    #[error("could not update destination file permissions")]
    FailedToUpdateDestinationFilePermissions(#[source] std::io::Error),

    /// The atime/mtime could not be updated on the destination file.
    #[error("could not update file modification and access time")]
    FailedToUpdateDestinationFileTimestamps(#[source] std::io::Error),

    /// The binary (dylib or executable) could not be signed (codesign -f -s -) on
    /// macOS ARM64 (Apple Silicon).
    #[error("failed to sign Apple binary")]
    FailedToSignAppleBinary,

    /// The symlink target escapes the target prefix directory.
    #[error("symlink target escapes the target prefix")]
    SymlinkTargetEscapesPrefix,

    /// No Python version was specified when installing a noarch package.
    #[error("cannot install noarch python files because there is no python version specified ")]
    MissingPythonInfo,

    /// The hash of the file could not be computed.
    #[error("failed to compute the sha256 hash of the file")]
    FailedToComputeSha(#[source] std::io::Error),
}

/// The successful result of calling [`link_file`].
#[derive(Debug)]
pub struct LinkedFile {
    /// True if an existing file already existed and linking overwrote the original file.
    pub clobbered: bool,

    /// The SHA256 hash of the resulting file.
    pub sha256: rattler_digest::Sha256Hash,

    /// The size of the final file in bytes.
    pub file_size: u64,

    /// The relative path of the file in the destination directory. This might be different from the
    /// relative path in the source directory for python noarch packages.
    pub relative_path: PathBuf,

    /// The way the file was linked
    pub method: LinkMethod,

    /// The original prefix placeholder that was replaced
    pub prefix_placeholder: Option<String>,
}

/// Installs a single file from a `package_dir` to the the `target_dir`. Replaces any
/// `prefix_placeholder` in the file with the `prefix`.
///
/// `relative_path` is the path of the file in the `package_dir` (and the `target_dir`).
///
/// Note that usually the `target_prefix` is equal to `target_dir` but it might differ. See
/// [`crate::install::InstallOptions::target_prefix`] for more information.
///
/// The `modification_time` is a timestamp we set on all files we modify. We want a value
/// we control here to make the generated filesystem tree more reproducible. `modification_time`
/// should be greater than any of the modification times of any of the files that were packaged
/// up (ignoring any data conda stores).
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
pub fn link_file(
    path_json_entry: &PathsEntry,
    destination_relative_path: PathBuf,
    package_dir: &Path,
    target_dir: &Prefix,
    target_prefix: &str,
    allow_symbolic_links: bool,
    allow_hard_links: bool,
    allow_ref_links: bool,
    target_platform: Subdir,
    apple_codesign_behavior: AppleCodeSignBehavior,
    modification_time: filetime::FileTime,
    external_symlink_policy: ExternalSymlinkPolicy,
) -> Result<Option<LinkedFile>, LinkFileError> {
    let source_path = package_dir.join(&path_json_entry.relative_path);

    let destination_path = target_dir.path().join(&destination_relative_path);

    // Temporary variables to store intermediate computations in. If we already computed the file
    // size or the sha hash we don't have to recompute them at the end of the function.
    let mut sha256 = None;
    let mut file_size = path_json_entry.size_in_bytes;

    let link_method = if let Some(PrefixPlaceholder {
        file_mode,
        placeholder,
        experimental_offsets,
    }) = path_json_entry.prefix_placeholder.as_ref()
    {
        // Memory map the source file. This provides us with easy access to a continuous stream of
        // bytes which makes it easier to search for the placeholder prefix.
        let source = map_or_read_source_file(&source_path)?;

        // Detect file type from the content
        let file_type = FileType::detect(source.as_ref());

        // Open the destination file. An existing file is replaced rather than truncated: in a
        // shared prefix it may belong to another user, and then setting its permissions below
        // would fail after the content has already been written (see
        // `remove_existing_destination`). `create_new` detects this in the same syscall, so a
        // fresh install does not pay for it.
        let create_destination = || {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination_path)
        };
        let destination = match create_destination() {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                remove_existing_destination(&destination_path)?;
                create_destination()
            }
            result => result,
        }
        .map_err(LinkFileError::FailedToOpenDestinationFile)?;
        let destination = BufWriter::with_capacity(50 * 1024, destination);
        let mut destination_writer = HashingWriter::<_, rattler_digest::Sha256>::new(destination);

        // Convert back-slashes (\) on windows with forward-slashes (/) to avoid problems with
        // string escaping. For instance if we replace the prefix in the following text
        //
        // ```text
        // string = "c:\\old_prefix"
        // ```
        //
        // with the path `c:\new_prefix` the text will become:
        //
        // ```text
        // string = "c:\new_prefix"
        // ```
        //
        // In this case the literal string is not properly escape. This is fixed by using
        // forward-slashes on windows instead.
        let target_prefix = if target_platform.is_windows() {
            Cow::Owned(target_prefix.replace('\\', "/"))
        } else {
            Cow::Borrowed(target_prefix)
        };

        // The offsets come from the (untrusted) `paths.json`. If they are invalid or inconsistent
        // with the file contents we do not fail the install: we fall back to the search-based path
        // with a warning. The offset function guarantees it wrote nothing before reporting an
        // inconsistency, so the fallback reuses the same (empty) destination.
        let offsets = match experimental_offsets {
            Some(Ok(offsets)) => Some(offsets),
            Some(Err(error)) => {
                tracing::warn!(
                    path = %path_json_entry.relative_path.display(),
                    %error,
                    "prefix replacement offsets are invalid; falling back to search-based replacement"
                );
                None
            }
            None => None,
        };
        let spliced = match offsets {
            Some(offsets) => match copy_and_replace_placeholders_with_offsets(
                source.as_ref(),
                &mut destination_writer,
                placeholder,
                &target_prefix,
                &target_platform,
                *file_mode,
                offsets,
            ) {
                Ok(()) => true,
                Err(OffsetReplaceError::InconsistentMetadata(error)) => {
                    tracing::warn!(
                        path = %path_json_entry.relative_path.display(),
                        %error,
                        "prefix replacement offsets are inconsistent with the file; falling back \
                         to search-based replacement"
                    );
                    false
                }
                Err(OffsetReplaceError::Io(err)) => {
                    return Err(LinkFileError::IoError(
                        String::from("replacing placeholders"),
                        err,
                    ));
                }
            },
            None => false,
        };
        if !spliced {
            // Replace the prefix placeholder in the file with the new placeholder
            copy_and_replace_placeholders(
                source.as_ref(),
                &mut destination_writer,
                placeholder,
                &target_prefix,
                &target_platform,
                *file_mode,
            )
            .map_err(|err| LinkFileError::IoError(String::from("replacing placeholders"), err))?;
        }

        let (mut file, current_hash) = destination_writer.finalize();

        // We computed the hash of the file while writing and from the file we can also infer the
        // size of it.
        sha256 = Some(current_hash);
        file_size = file.stream_position().ok();

        // We no longer need the file.
        drop(file);

        let metadata = fs::symlink_metadata(&source_path)
            .map_err(LinkFileError::FailedToReadSourceFileMetadata)?;

        let executable = has_executable_permissions(&metadata.permissions());

        // (re)sign the binary if the file is executable or is a Mach-O binary (e.g., dylib)
        // This is required for all macOS and iOS platforms because prefix replacement modifies
        // the binary content, which invalidates existing signatures. We need to preserve
        // entitlements. On arm64 an invalid signature does not just emit a warning, the binary
        // is killed on load, so iOS (device and simulator) binaries need this just as much as
        // macOS ones.
        if (executable || file_type == Some(FileType::MachO))
            && (target_platform.is_osx() || target_platform.is_ios())
            && *file_mode == FileMode::Binary
        {
            // Did the binary actually change?
            let mut content_changed = false;
            if let Some(original_hash) = &path_json_entry.sha256 {
                content_changed = original_hash != &current_hash;
            }

            // If the binary changed it requires resigning.
            if content_changed && apple_codesign_behavior != AppleCodeSignBehavior::DoNothing {
                match codesign(&destination_path) {
                    Ok(_) => {}
                    Err(e) => {
                        if apple_codesign_behavior == AppleCodeSignBehavior::Fail {
                            return Err(e);
                        }
                    }
                }

                // The file on disk changed from the original file so the hash and file size
                // also became invalid. Let's recompute them.
                sha256 = Some(
                    rattler_digest::compute_file_digest::<Sha256>(&destination_path)
                        .map_err(LinkFileError::FailedToComputeSha)?,
                );
                file_size = Some(
                    fs::symlink_metadata(&destination_path)
                        .map_err(LinkFileError::FailedToOpenDestinationFile)?
                        .len(),
                );
            }
        }

        // Binary placeholders are replaced at the same length, so even after re-signing the file
        // differs from the cached one in only a few blocks. Share the rest with the cache.
        if *file_mode == FileMode::Binary && allow_ref_links {
            share_unchanged_blocks(&source_path, &destination_path);
        }

        // Copy file permissions and timestamps
        fs::set_permissions(&destination_path, metadata.permissions())
            .map_err(LinkFileError::FailedToUpdateDestinationFilePermissions)?;
        let modification_time = std::time::SystemTime::from(modification_time);
        std::fs::set_times(
            &destination_path,
            std::fs::FileTimes::new()
                .set_accessed(modification_time)
                .set_modified(modification_time),
        )
        .map_err(LinkFileError::FailedToUpdateDestinationFileTimestamps)?;

        LinkMethod::Patched(*file_mode)
    } else if path_json_entry.path_type == PathType::HardLink && allow_ref_links {
        reflink_to_destination(&source_path, &destination_path, allow_hard_links)?
    } else if path_json_entry.path_type == PathType::HardLink && allow_hard_links {
        hardlink_to_destination(&source_path, &destination_path)?
    } else if path_json_entry.path_type == PathType::SoftLink {
        // The source for a SoftLink may be missing if extraction skipped it (this
        // happens on Windows when the user lacks the privileges required to create
        // symlinks; see `rattler_package_streaming::tokio::shared`). Convert the
        // resulting NotFound into a skip rather than failing the whole install.
        let dispatch = if allow_symbolic_links {
            symlink_to_destination(
                &source_path,
                &destination_path,
                target_dir.path(),
                external_symlink_policy,
            )
        } else {
            copy_symlink_target_to_destination(&source_path, &destination_path)
        };
        match dispatch {
            Ok(method) => method,
            Err(LinkFileError::FailedToReadSymlink(io) | LinkFileError::FailedToLink(_, io))
                if io.kind() == ErrorKind::NotFound =>
            {
                tracing::warn!(
                    "skipping symlink entry '{}': source missing in package cache (likely skipped during extraction)",
                    path_json_entry.relative_path.display()
                );
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
    } else {
        copy_to_destination(&source_path, &destination_path)?
    };

    // Compute the final SHA256 if we didn't already or if its not stored in the paths.json entry.
    let sha256 = if let Some(sha256) = sha256 {
        sha256
    } else if link_method == LinkMethod::Softlink {
        // we hash the content of the symlink file. Note that this behavior is different from
        // conda or mamba (where the target of the symlink is hashed). However, hashing the target
        // of the symlink is more tricky in our case as we link everything in parallel and would have to
        // potentially "wait" for dependencies to be available.
        // This needs to be taken into account when verifying an installation.
        let linked_path = destination_path
            .read_link()
            .map_err(LinkFileError::FailedToReadSymlink)?;
        rattler_digest::compute_bytes_digest::<Sha256>(
            linked_path.as_os_str().to_string_lossy().as_bytes(),
        )
    } else if let Some(sha256) = path_json_entry.sha256 {
        sha256
    } else if path_json_entry.path_type == PathType::HardLink {
        rattler_digest::compute_file_digest::<Sha256>(&destination_path)
            .map_err(LinkFileError::FailedToComputeSha)?
    } else {
        // This is either a softlink or a directory.
        // Computing the hash for a directory is not possible.
        // This hash is `0000...0000`
        Sha256Hash::default()
    };

    // Compute the final file size if we didn't already.
    let file_size = if let Some(file_size) = file_size {
        file_size
    } else if let Some(size_in_bytes) = path_json_entry.size_in_bytes {
        size_in_bytes
    } else {
        let metadata = fs::symlink_metadata(&destination_path)
            .map_err(LinkFileError::FailedToOpenDestinationFile)?;
        metadata.len()
    };

    let prefix_placeholder: Option<String> = path_json_entry
        .prefix_placeholder
        .as_ref()
        .map(|p| p.placeholder.clone());

    Ok(Some(LinkedFile {
        clobbered: false,
        sha256,
        file_size,
        relative_path: destination_relative_path,
        method: link_method,
        prefix_placeholder,
    }))
}

/// Either a memory mapped file or the complete contents of a file read to memory.
enum MmapOrBytes {
    Mmap(Mmap),
    Bytes(Vec<u8>),
}

impl AsRef<[u8]> for MmapOrBytes {
    fn as_ref(&self) -> &[u8] {
        match &self {
            MmapOrBytes::Mmap(mmap) => mmap.as_ref(),
            MmapOrBytes::Bytes(bytes) => bytes.as_slice(),
        }
    }
}

/// Either memory maps, or reads the contents of the file at the specified location.
///
/// This method prefers to memory map the file to reduce the memory load but if memory mapping fails
/// it falls back to reading the contents of the file.
///
/// This fallback exists because we've seen that in some particular situations memory mapping is not
/// allowed. A particular dubious case we've encountered is described in the this issue:
/// <https://github.com/prefix-dev/pixi/issues/234>
#[allow(clippy::verbose_file_reads)]
fn map_or_read_source_file(source_path: &Path) -> Result<MmapOrBytes, LinkFileError> {
    let mut file = fs::File::open(source_path).map_err(LinkFileError::FailedToOpenSourceFile)?;

    // Try to memory map the file
    let mmap = unsafe { Mmap::map(&file) };

    // If memory mapping the file failed for whatever reason, try reading it directly to
    // memory instead.
    Ok(match mmap {
        Ok(memory) => MmapOrBytes::Mmap(memory),
        Err(err) => {
            tracing::warn!(
                "failed to memory map {}: {err}. Reading the file to memory instead.",
                source_path.display()
            );
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .map_err(LinkFileError::FailedToReadSourceFile)?;
            MmapOrBytes::Bytes(bytes)
        }
    })
}

/// Reflink (Copy-On-Write) the specified file from the source (or cached) directory. If the file
/// already exists it is removed and the operation is retried.
/// Replace `destination`, a patched copy of `source`, with a clone of `source` that has the
/// differing blocks written into it: same content, but unchanged blocks share storage with
/// `source`. Best effort: without clone support or on any error, `destination` stays as it is.
fn share_unchanged_blocks(source: &Path, destination: &Path) {
    let (Some(dir), Some(file_name)) = (destination.parent(), destination.file_name()) else {
        return;
    };
    let mut prefix = std::ffi::OsString::from(".");
    prefix.push(file_name);
    prefix.push(".");
    // A sibling with a unique name: on the same filesystem, so the rename is atomic, and no
    // existing file is touched. It is removed again unless it replaces `destination`.
    let Ok(staged) = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".rattler-clone")
        .make_in(dir, |path| reflink(source, path))
    else {
        return;
    };
    let result = write_differing_blocks(destination, staged.path())
        .and_then(|()| staged.persist(destination).map_err(|err| err.error));
    if let Err(err) = result {
        tracing::debug!(
            "could not share the unchanged blocks of {} with the package cache: {err}",
            destination.display()
        );
    }
}

/// Make `clone` byte-identical to `content` by writing only the 4 KiB blocks that differ.
fn write_differing_blocks(content: &Path, clone: &Path) -> std::io::Result<()> {
    use std::io::{SeekFrom, Write};
    const BLOCK: usize = 4096;
    const CHUNK: usize = 64 * BLOCK;

    // The clone has the source's permissions, which may be read-only.
    let mut permissions = std::fs::metadata(clone)?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(permissions.mode() | 0o600);
    }
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(clone, permissions)?;

    let mut wanted = std::fs::File::open(content)?;
    let mut existing = std::fs::File::open(clone)?;
    let mut writer = std::fs::OpenOptions::new().write(true).open(clone)?;
    let (mut wanted_buf, mut existing_buf) = (vec![0; CHUNK], vec![0; CHUNK]);
    let mut offset = 0;
    loop {
        let len = read_up_to(&mut wanted, &mut wanted_buf)?;
        if len == 0 {
            break;
        }
        // Read at `offset` explicitly: writes past the clone's end move its end.
        existing.seek(SeekFrom::Start(offset))?;
        let existing_len = read_up_to(&mut existing, &mut existing_buf[..len])?;
        for start in (0..len).step_by(BLOCK) {
            let end = (start + BLOCK).min(len);
            if end > existing_len || wanted_buf[start..end] != existing_buf[start..end] {
                writer.seek(SeekFrom::Start(offset + start as u64))?;
                writer.write_all(&wanted_buf[start..end])?;
            }
        }
        offset += len as u64;
    }
    writer.set_len(offset)
}

/// Read until `buf` is full or the file ends; returns the number of bytes read.
fn read_up_to(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

fn reflink_to_destination(
    source_path: &Path,
    destination_path: &Path,
    allow_hard_links: bool,
) -> Result<LinkMethod, LinkFileError> {
    loop {
        match reflink(source_path, destination_path) {
            Ok(_) => {
                #[cfg(not(target_os = "macos"))]
                {
                    // Mac is documented to clone the file attributes and extended attributes. Linux and Windows
                    // both do not guarantee that, so copy permissions and timestamps
                    let metadata = fs::symlink_metadata(source_path)
                        .map_err(LinkFileError::FailedToReadSourceFileMetadata)?;
                    fs::set_permissions(destination_path, metadata.permissions())
                        .map_err(LinkFileError::FailedToUpdateDestinationFilePermissions)?;
                    let file_time = metadata
                        .modified()
                        .map_err(LinkFileError::FailedToReadSourceFileMetadata)?;
                    std::fs::set_times(
                        destination_path,
                        std::fs::FileTimes::new()
                            .set_accessed(file_time)
                            .set_modified(file_time),
                    )
                    .map_err(LinkFileError::FailedToUpdateDestinationFileTimestamps)?;
                }

                return Ok(LinkMethod::Reflink);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                fs::remove_file(destination_path).map_err(|err| {
                    LinkFileError::IoError(String::from("removing clobbered file"), err)
                })?;
            }
            Err(e) if e.kind() == ErrorKind::Unsupported && allow_hard_links => {
                return hardlink_to_destination(source_path, destination_path);
            }
            Err(e) if e.kind() == ErrorKind::Unsupported && !allow_hard_links => {
                return copy_to_destination(source_path, destination_path);
            }
            Err(_) => {
                return if allow_hard_links {
                    hardlink_to_destination(source_path, destination_path)
                } else {
                    copy_to_destination(source_path, destination_path)
                };
            }
        }
    }
}

/// Hard link the specified file from the source (or cached) directory. If the file already exists
/// it is removed and the operation is retried.
fn hardlink_to_destination(
    source_path: &Path,
    destination_path: &Path,
) -> Result<LinkMethod, LinkFileError> {
    loop {
        match fs::hard_link(source_path, destination_path) {
            Ok(_) => {
                // No need to copy file permissions, hard links share those anyway
                return Ok(LinkMethod::Hardlink);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                fs::remove_file(destination_path).map_err(|err| {
                    LinkFileError::IoError(String::from("removing clobbered file"), err)
                })?;
            }
            Err(e) => {
                tracing::debug!(
                    "failed to hardlink {}: {e}, falling back to copying.",
                    destination_path.display()
                );
                return copy_to_destination(source_path, destination_path);
            }
        }
    }
}

/// Symlink the specified file from the source (or cached) directory. If the file already exists it
/// is removed and the operation is retried.
fn symlink_to_destination(
    source_path: &Path,
    destination_path: &Path,
    target_prefix: &Path,
    external_symlink_policy: ExternalSymlinkPolicy,
) -> Result<LinkMethod, LinkFileError> {
    let linked_path = source_path
        .read_link()
        .map_err(LinkFileError::FailedToReadSymlink)?;

    // Resolve the symlink target relative to the destination's parent and
    // verify it stays inside the target prefix.
    let resolved = destination_path
        .parent()
        .unwrap_or(destination_path)
        .join(&linked_path);

    let mut normalized = PathBuf::new();
    for component in resolved.components() {
        match component {
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            std::path::Component::CurDir => {}
            other => normalized.push(other),
        }
    }

    if !normalized.starts_with(target_prefix) {
        match external_symlink_policy {
            ExternalSymlinkPolicy::Allow => {}
            ExternalSymlinkPolicy::Warn => {
                tracing::warn!(
                    "symlink {} points outside the target prefix: {}",
                    destination_path.display(),
                    linked_path.display()
                );
            }
            ExternalSymlinkPolicy::Deny => {
                return Err(LinkFileError::SymlinkTargetEscapesPrefix);
            }
        }
    }

    loop {
        match symlink(&linked_path, destination_path) {
            Ok(_) => {
                // Copy timestamps as permissions are not relevant on soft links
                let metadata = fs::symlink_metadata(source_path)
                    .map_err(LinkFileError::FailedToReadSourceFileMetadata)?;
                let file_time = metadata
                    .modified()
                    .map_err(LinkFileError::FailedToReadSourceFileMetadata)?;
                std::fs::set_times_nofollow(
                    destination_path,
                    std::fs::FileTimes::new()
                        .set_accessed(file_time)
                        .set_modified(file_time),
                )
                .map_err(LinkFileError::FailedToUpdateDestinationFileTimestamps)?;

                return Ok(LinkMethod::Softlink);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                fs::remove_file(destination_path).map_err(|err| {
                    LinkFileError::IoError(String::from("removing clobbered file"), err)
                })?;
            }
            Err(e) => {
                tracing::debug!(
                    "failed to symlink {}: {e}, falling back to copying.",
                    destination_path.display()
                );
                return copy_symlink_target_to_destination(source_path, destination_path);
            }
        }
    }
}

/// Copy the specified file from the source (or cached) directory. If an existing file cannot be
/// overwritten it is removed and the copy is retried.
fn copy_to_destination(
    source_path: &Path,
    destination_path: &Path,
) -> Result<LinkMethod, LinkFileError> {
    // `fs::copy` overwrites an existing file in place and then sets its permissions, which
    // requires owning (or being able to write) that file. If that is denied, replace the file
    // instead (see `remove_existing_destination`).
    match fs::copy(source_path, destination_path) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            remove_existing_destination(destination_path)?;
            fs::copy(source_path, destination_path)
        }
        result => result,
    }
    .map_err(|e| LinkFileError::FailedToLink(LinkMethod::Copy, e))?;

    // Copy file modification times, fs::copy transfers file permissions automatically
    let metadata =
        fs::symlink_metadata(source_path).map_err(LinkFileError::FailedToReadSourceFileMetadata)?;
    let file_time = metadata
        .modified()
        .map_err(LinkFileError::FailedToReadSourceFileMetadata)?;
    std::fs::set_times(
        destination_path,
        std::fs::FileTimes::new()
            .set_accessed(file_time)
            .set_modified(file_time),
    )
    .map_err(LinkFileError::FailedToUpdateDestinationFileTimestamps)?;

    Ok(LinkMethod::Copy)
}

/// Removes a file or symlink that exists at `destination_path`, so that it is replaced
/// rather than overwritten in place. Replacing only requires write access to the directory, while
/// overwriting a file and setting its permissions and timestamps requires owning it. This matters
/// in shared prefixes, where the file may belong to another user of the same group.
fn remove_existing_destination(destination_path: &Path) -> Result<(), LinkFileError> {
    match fs::remove_file(destination_path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(LinkFileError::IoError(
            String::from("removing clobbered file"),
            e,
        )),
        _ => Ok(()),
    }
}

/// Copy the file a cached symlink points to. `fs::copy` on the symlink itself
/// fails when its target is only valid in the install prefix, so we resolve
/// through the cache first.
fn copy_symlink_target_to_destination(
    source_path: &Path,
    destination_path: &Path,
) -> Result<LinkMethod, LinkFileError> {
    let resolved = fs::canonicalize(source_path).map_err(LinkFileError::FailedToReadSymlink)?;
    copy_to_destination(&resolved, destination_path)
}

fn symlink(source_path: &Path, destination_path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    return fs_err::os::windows::fs::symlink_file(source_path, destination_path);
    #[cfg(unix)]
    return fs_err::os::unix::fs::symlink(source_path, destination_path);
}

#[allow(unused_variables)]
fn has_executable_permissions(permissions: &Permissions) -> bool {
    #[cfg(windows)]
    return false;
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(permissions) & 0o111 != 0;
}

/// Represents the type of file detected from its content
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum FileType {
    /// A Mach-O binary (executable, dylib, bundle, etc.)
    MachO,
}

impl FileType {
    // Mach-O magic bytes constants
    const MACHO_FAT_MAGIC: u32 = 0xcafebabe; // Fat/Universal binary (big-endian)
    const MACHO_FAT_CIGAM: u32 = 0xbebafeca; // Fat/Universal binary (little-endian)
    const MACHO_MAGIC_32: u32 = 0xfeedface; // Mach-O 32-bit (big-endian)
    const MACHO_CIGAM_32: u32 = 0xcefaedfe; // Mach-O 32-bit (little-endian)
    const MACHO_MAGIC_64: u32 = 0xfeedfacf; // Mach-O 64-bit (big-endian)
    const MACHO_CIGAM_64: u32 = 0xcffaedfe; // Mach-O 64-bit (little-endian)

    /// Detects the file type by checking its magic bytes.
    /// Returns `Some(FileType)` if a known file type is detected, `None` otherwise.
    fn detect(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 4 {
            return None;
        }

        let magic = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);

        match magic {
            Self::MACHO_FAT_MAGIC
            | Self::MACHO_FAT_CIGAM
            | Self::MACHO_MAGIC_32
            | Self::MACHO_CIGAM_32
            | Self::MACHO_MAGIC_64
            | Self::MACHO_CIGAM_64 => Some(FileType::MachO),
            _ => None,
        }
    }
}

#[cfg(test)]
mod test {
    use super::ExternalSymlinkPolicy;
    use fs_err as fs;
    use rattler_conda_types::Subdir;
    use rattler_conda_types::package::{FileMode, PathType, PathsEntry, PrefixPlaceholder};
    use rattler_conda_types::prefix::Prefix;
    use std::path::{Path, PathBuf};

    /// Patched files must receive `modification_time` rather than preserving
    /// the source file's mtime. Without this, Python reuses stale .pyc files
    /// whose headers record the original source mtime, even though the .py
    /// content was changed by prefix replacement.
    #[test]
    fn test_patched_file_receives_modification_time() {
        use super::AppleCodeSignBehavior;
        use rattler_conda_types::package::{FileMode, PathType, PathsEntry, PrefixPlaceholder};
        use rattler_conda_types::prefix::Prefix;
        use std::path::PathBuf;

        let temp_dir = tempfile::tempdir().unwrap();

        let package_dir = temp_dir.path().join("package");
        fs::create_dir_all(&package_dir).unwrap();
        fs::write(
            package_dir.join("config.py"),
            "prefix = '/old/placeholder/path'\n",
        )
        .unwrap();

        let source_time = filetime::FileTime::from_unix_time(1_000_000, 0);
        let source_system_time = std::time::SystemTime::from(source_time);
        std::fs::set_times(
            package_dir.join("config.py"),
            std::fs::FileTimes::new()
                .set_accessed(source_system_time)
                .set_modified(source_system_time),
        )
        .unwrap();

        let target_dir = Prefix::create(temp_dir.path().join("target")).unwrap();
        let modification_time = filetime::FileTime::from_unix_time(2_000_000, 0);

        let entry = PathsEntry {
            relative_path: PathBuf::from("config.py"),
            no_link: false,
            path_type: PathType::HardLink,
            prefix_placeholder: Some(PrefixPlaceholder {
                file_mode: FileMode::Text,
                placeholder: "/old/placeholder/path".to_string(),
                experimental_offsets: None,
            }),
            sha256: None,
            size_in_bytes: None,
        };

        let result = super::link_file(
            &entry,
            PathBuf::from("config.py"),
            &package_dir,
            &target_dir,
            target_dir.path().to_str().unwrap(),
            true,
            true,
            true,
            Subdir::Linux64,
            AppleCodeSignBehavior::DoNothing,
            modification_time,
            ExternalSymlinkPolicy::Deny,
        )
        .unwrap()
        .unwrap();

        assert_eq!(result.method, super::LinkMethod::Patched(FileMode::Text));

        let content = fs::read_to_string(target_dir.path().join("config.py")).unwrap();
        assert!(content.contains(target_dir.path().to_str().unwrap()));
        assert!(!content.contains("/old/placeholder/path"));

        let dest_metadata = fs::metadata(target_dir.path().join("config.py")).unwrap();
        let dest_mtime = filetime::FileTime::from_system_time(dest_metadata.modified().unwrap());
        assert_eq!(
            dest_mtime, modification_time,
            "patched file should have modification_time ({modification_time}), not source mtime ({source_time})",
        );
    }

    /// A package directory with a 1 MiB binary that has the placeholder written in twice
    /// (NUL-terminated, as in real binaries), and its `paths.json` entry.
    fn binary_with_placeholder(dir: &Path) -> (PathBuf, PathsEntry) {
        let package_dir = dir.join("package");
        fs::create_dir_all(package_dir.join("lib")).unwrap();
        // Real placeholders are long (conda uses 255 characters), longer than any target prefix.
        let placeholder = format!("/opt/{}", "placeholder_".repeat(20));
        let mut content: Vec<u8> = (0..1_048_576_u32).map(|i| (i % 251) as u8).collect();
        for offset in [100_000, 700_000] {
            content[offset..offset + placeholder.len()].copy_from_slice(placeholder.as_bytes());
            content[offset + placeholder.len()] = 0;
        }
        fs::write(package_dir.join("lib/libtest.so"), &content).unwrap();
        let entry = PathsEntry {
            relative_path: PathBuf::from("lib/libtest.so"),
            no_link: false,
            path_type: PathType::HardLink,
            prefix_placeholder: Some(PrefixPlaceholder {
                file_mode: FileMode::Binary,
                placeholder,
                experimental_offsets: None,
            }),
            sha256: None,
            size_in_bytes: None,
        };
        (package_dir, entry)
    }

    fn link_binary(
        entry: &PathsEntry,
        package_dir: &Path,
        target_dir: &Prefix,
        allow_ref_links: bool,
    ) -> super::LinkedFile {
        super::link_file(
            entry,
            entry.relative_path.clone(),
            package_dir,
            target_dir,
            target_dir.path().to_str().unwrap(),
            false,
            false,
            allow_ref_links,
            Subdir::Linux64,
            super::AppleCodeSignBehavior::DoNothing,
            filetime::FileTime::from_unix_time(2_000_000, 0),
            ExternalSymlinkPolicy::Deny,
        )
        .unwrap()
        .unwrap()
    }

    /// Sharing blocks with the source leaves the patched bytes, hash and size unchanged.
    #[test]
    fn test_patched_binary_with_shared_blocks_matches_a_fresh_copy() {
        let temp_dir = tempfile::tempdir().unwrap();
        let (package_dir, entry) = binary_with_placeholder(temp_dir.path());
        let target_dir = Prefix::create(temp_dir.path().join("target")).unwrap();
        // The installer creates directories before linking files into them.
        fs::create_dir_all(target_dir.path().join("lib")).unwrap();
        let destination = target_dir.path().join("lib/libtest.so");

        let fresh = link_binary(&entry, &package_dir, &target_dir, false);
        let fresh_bytes = fs::read(&destination).unwrap();
        let cloned = link_binary(&entry, &package_dir, &target_dir, true);
        let cloned_bytes = fs::read(&destination).unwrap();

        assert_eq!(fresh.method, super::LinkMethod::Patched(FileMode::Binary));
        assert_eq!(cloned.method, super::LinkMethod::Patched(FileMode::Binary));
        assert!(cloned_bytes == fresh_bytes, "patched contents differ");
        assert_eq!(cloned.sha256, fresh.sha256);
        assert_eq!(cloned.file_size, fresh.file_size);
        let target = target_dir.path().to_str().unwrap().as_bytes();
        assert!(
            cloned_bytes
                .windows(target.len())
                .filter(|window| *window == target)
                .count()
                == 2
        );
    }

    /// On APFS the patched binary shares every block it does not change with the package cache.
    #[cfg(target_os = "macos")]
    #[test]
    fn test_patched_binary_shares_unchanged_blocks() {
        use std::os::fd::AsRawFd;

        /// Bytes at the same offsets stored in the same physical blocks.
        fn shared_bytes(a: &std::fs::File, b: &std::fs::File, len: u64) -> u64 {
            let extent = |file: &std::fs::File, offset: u64| {
                let mut request = libc::log2phys {
                    l2p_flags: 0,
                    l2p_contigbytes: i64::try_from(len - offset).unwrap(),
                    l2p_devoffset: i64::try_from(offset).unwrap(),
                };
                // SAFETY: F_LOG2PHYS_EXT reads and writes exactly one `log2phys`.
                let result =
                    unsafe { libc::fcntl(file.as_raw_fd(), libc::F_LOG2PHYS_EXT, &mut request) };
                (result != -1).then_some((request.l2p_devoffset, request.l2p_contigbytes))
            };
            let (mut offset, mut shared) = (0, 0);
            while offset < len {
                let (Some((pa, ca)), Some((pb, cb))) = (extent(a, offset), extent(b, offset))
                else {
                    break;
                };
                let step = u64::try_from(ca.min(cb)).unwrap();
                if step == 0 {
                    break;
                }
                if pa == pb {
                    shared += step;
                }
                offset += step;
            }
            shared
        }

        let temp_dir = tempfile::tempdir().unwrap();
        let (package_dir, entry) = binary_with_placeholder(temp_dir.path());
        let target_dir = Prefix::create(temp_dir.path().join("target")).unwrap();
        fs::create_dir_all(target_dir.path().join("lib")).unwrap();
        link_binary(&entry, &package_dir, &target_dir, true);

        let source = std::fs::File::open(package_dir.join("lib/libtest.so")).unwrap();
        let patched = std::fs::File::open(target_dir.path().join("lib/libtest.so")).unwrap();
        source.sync_all().unwrap();
        patched.sync_all().unwrap();
        let len = patched.metadata().unwrap().len();

        // An unmodified clone in the same place shows whether clones and the extent query work
        // here (the temp dir may not be on APFS).
        let control_path = target_dir.path().join("lib/control.so");
        if reflink_copy::reflink(package_dir.join("lib/libtest.so"), &control_path).is_err() {
            return;
        }
        let control = std::fs::File::open(&control_path).unwrap();
        control.sync_all().unwrap();
        if shared_bytes(&source, &control, len) != len {
            return;
        }

        let shared = shared_bytes(&source, &patched, len);
        // Each of the two placeholders changes one block; the kernel writes back whole memory
        // pages (16 KiB on Apple Silicon), so allow two pages per change.
        assert!(
            shared >= len - 2 * 2 * 16384,
            "only {shared} of {len} bytes shared"
        );
    }

    /// The clone ends up byte-identical to the content, whether that is longer or shorter.
    #[test]
    fn test_write_differing_blocks_handles_length_changes() {
        let pattern = |len: usize| -> Vec<u8> { (0..len).map(|i| (i % 251) as u8).collect() };
        let cases = [
            // Grows past a chunk boundary with blocks equal to the ones before it.
            (vec![b'A'; 258_048], vec![b'A'; 266_240]),
            (pattern(10_000), pattern(600_000)),
            (pattern(600_000), pattern(10_000)),
            (pattern(300_000), {
                let mut content = pattern(300_000);
                content[150_000] ^= 0xff;
                content
            }),
        ];
        let dir = tempfile::tempdir().unwrap();
        for (existing, content) in cases {
            let (clone, wanted) = (dir.path().join("clone"), dir.path().join("content"));
            fs::write(&clone, &existing).unwrap();
            fs::write(&wanted, &content).unwrap();
            super::write_differing_blocks(&wanted, &clone).unwrap();
            assert!(fs::read(&clone).unwrap() == content);
        }
    }

    /// Sharing blocks leaves other files next to the destination alone and nothing behind.
    #[test]
    fn test_sharing_blocks_leaves_siblings_alone() {
        let temp_dir = tempfile::tempdir().unwrap();
        let (package_dir, entry) = binary_with_placeholder(temp_dir.path());
        let target_dir = Prefix::create(temp_dir.path().join("target")).unwrap();
        let lib = target_dir.path().join("lib");
        fs::create_dir_all(&lib).unwrap();
        fs::write(lib.join(".libtest.so.rattler-clone"), "unrelated").unwrap();

        link_binary(&entry, &package_dir, &target_dir, true);

        let mut names: Vec<_> = fs::read_dir(&lib)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, [".libtest.so.rattler-clone", "libtest.so"]);
        assert_eq!(
            fs::read_to_string(lib.join(".libtest.so.rattler-clone")).unwrap(),
            "unrelated"
        );
    }

    /// A patched, re-signed executable that shares blocks with the cache still verifies and runs.
    #[cfg(target_os = "macos")]
    #[test]
    fn test_resigned_executable_with_shared_blocks_runs() {
        let temp_dir = tempfile::tempdir().unwrap();
        let package_dir = temp_dir.path().join("package");
        fs::create_dir_all(package_dir.join("bin")).unwrap();
        let placeholder = format!("/opt/{}", "placeholder_".repeat(20));
        let source = temp_dir.path().join("main.c");
        fs::write(
            &source,
            format!(
                "int main(void) {{ const char *p = \"{placeholder}\"; return p[0] != '/'; }}\n"
            ),
        )
        .unwrap();
        let compiled = std::process::Command::new("cc")
            .arg("-o")
            .arg(package_dir.join("bin/main"))
            .arg(&source)
            .status()
            .is_ok_and(|status| status.success());
        if !compiled {
            // No C compiler: nothing to test.
            return;
        }
        let entry = PathsEntry {
            relative_path: PathBuf::from("bin/main"),
            no_link: false,
            path_type: PathType::HardLink,
            prefix_placeholder: Some(PrefixPlaceholder {
                file_mode: FileMode::Binary,
                placeholder,
                experimental_offsets: None,
            }),
            sha256: Some(
                rattler_digest::compute_file_digest::<rattler_digest::Sha256>(
                    package_dir.join("bin/main"),
                )
                .unwrap(),
            ),
            size_in_bytes: None,
        };
        let target_dir = Prefix::create(temp_dir.path().join("target")).unwrap();
        fs::create_dir_all(target_dir.path().join("bin")).unwrap();
        let linked = super::link_file(
            &entry,
            entry.relative_path.clone(),
            &package_dir,
            &target_dir,
            target_dir.path().to_str().unwrap(),
            false,
            false,
            true,
            Subdir::OsxArm64,
            super::AppleCodeSignBehavior::Fail,
            filetime::FileTime::from_unix_time(2_000_000, 0),
            ExternalSymlinkPolicy::Deny,
        )
        .unwrap()
        .unwrap();

        let destination = target_dir.path().join("bin/main");
        assert_eq!(
            Some(linked.sha256),
            Some(
                rattler_digest::compute_file_digest::<rattler_digest::Sha256>(&destination)
                    .unwrap()
            )
        );
        let verified = std::process::Command::new("/usr/bin/codesign")
            .arg("--verify")
            .arg(&destination)
            .status()
            .unwrap();
        assert!(verified.success());
        let status = std::process::Command::new(&destination).status().unwrap();
        assert!(status.success(), "the patched executable failed: {status}");
    }

    /// Files without `prefix_placeholder` are reflinked/hardlinked/copied and
    /// must keep their original mtime, not receive `modification_time`.
    #[test]
    fn test_unpatched_file_keeps_source_mtime() {
        use super::AppleCodeSignBehavior;
        use rattler_conda_types::package::{PathType, PathsEntry};
        use rattler_conda_types::prefix::Prefix;
        use std::path::PathBuf;

        let temp_dir = tempfile::tempdir().unwrap();

        let package_dir = temp_dir.path().join("package");
        fs::create_dir_all(&package_dir).unwrap();
        fs::write(package_dir.join("data.txt"), "no prefix here\n").unwrap();

        let source_time = filetime::FileTime::from_unix_time(1_000_000, 0);
        let source_system_time = std::time::SystemTime::from(source_time);
        std::fs::set_times(
            package_dir.join("data.txt"),
            std::fs::FileTimes::new()
                .set_accessed(source_system_time)
                .set_modified(source_system_time),
        )
        .unwrap();

        let target_dir = Prefix::create(temp_dir.path().join("target")).unwrap();
        let modification_time = filetime::FileTime::from_unix_time(2_000_000, 0);

        let entry = PathsEntry {
            relative_path: PathBuf::from("data.txt"),
            no_link: false,
            path_type: PathType::HardLink,
            prefix_placeholder: None,
            sha256: None,
            size_in_bytes: None,
        };

        let result = super::link_file(
            &entry,
            PathBuf::from("data.txt"),
            &package_dir,
            &target_dir,
            target_dir.path().to_str().unwrap(),
            true,
            true,
            true,
            Subdir::Linux64,
            AppleCodeSignBehavior::DoNothing,
            modification_time,
            ExternalSymlinkPolicy::Deny,
        )
        .unwrap()
        .unwrap();

        assert_ne!(
            result.method,
            super::LinkMethod::Patched(rattler_conda_types::package::FileMode::Text)
        );
        assert_ne!(
            result.method,
            super::LinkMethod::Patched(rattler_conda_types::package::FileMode::Binary)
        );

        let dest_metadata = fs::metadata(target_dir.path().join("data.txt")).unwrap();
        let dest_mtime = filetime::FileTime::from_system_time(dest_metadata.modified().unwrap());
        assert_eq!(
            dest_mtime, source_time,
            "unpatched file should keep source mtime ({source_time}), not modification_time ({modification_time})",
        );
    }

    /// A `SoftLink` entry whose source is missing on disk (because extraction
    /// skipped it, e.g. on Windows without symlink privileges) should be
    /// skipped with `Ok(None)` instead of failing the whole install.
    #[test]
    fn test_missing_symlink_source_is_skipped() {
        use super::AppleCodeSignBehavior;
        use rattler_conda_types::package::{PathType, PathsEntry};
        use rattler_conda_types::prefix::Prefix;
        use std::path::PathBuf;

        let temp_dir = tempfile::tempdir().unwrap();

        let package_dir = temp_dir.path().join("package");
        fs::create_dir_all(&package_dir).unwrap();
        // Intentionally do NOT create `missing-link` in package_dir.

        let target_dir = Prefix::create(temp_dir.path().join("target")).unwrap();
        let modification_time = filetime::FileTime::from_unix_time(2_000_000, 0);

        let entry = PathsEntry {
            relative_path: PathBuf::from("missing-link"),
            no_link: false,
            path_type: PathType::SoftLink,
            prefix_placeholder: None,
            sha256: None,
            size_in_bytes: None,
        };

        let result = super::link_file(
            &entry,
            PathBuf::from("missing-link"),
            &package_dir,
            &target_dir,
            target_dir.path().to_str().unwrap(),
            true,
            true,
            true,
            Subdir::Linux64,
            AppleCodeSignBehavior::DoNothing,
            modification_time,
            ExternalSymlinkPolicy::Deny,
        )
        .unwrap();

        assert!(
            result.is_none(),
            "expected Ok(None) for missing symlink source"
        );
        assert!(
            !target_dir.path().join("missing-link").exists(),
            "no destination file should have been created"
        );
    }

    #[test]
    fn test_detect_file_type() {
        use super::FileType;

        // Test Mach-O 64-bit magic (big-endian)
        let macho_64_be = [0xfe, 0xed, 0xfa, 0xcf, 0x00, 0x00];
        assert_eq!(FileType::detect(&macho_64_be), Some(FileType::MachO));

        // Test Mach-O 64-bit magic (little-endian)
        let macho_64_le = [0xcf, 0xfa, 0xed, 0xfe, 0x00, 0x00];
        assert_eq!(FileType::detect(&macho_64_le), Some(FileType::MachO));

        // Test Mach-O 32-bit magic (big-endian)
        let macho_32_be = [0xfe, 0xed, 0xfa, 0xce, 0x00, 0x00];
        assert_eq!(FileType::detect(&macho_32_be), Some(FileType::MachO));

        // Test Mach-O 32-bit magic (little-endian)
        let macho_32_le = [0xce, 0xfa, 0xed, 0xfe, 0x00, 0x00];
        assert_eq!(FileType::detect(&macho_32_le), Some(FileType::MachO));

        // Test Fat/Universal binary magic (big-endian)
        let fat_be = [0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00];
        assert_eq!(FileType::detect(&fat_be), Some(FileType::MachO));

        // Test Fat/Universal binary magic (little-endian)
        let fat_le = [0xbe, 0xba, 0xfe, 0xca, 0x00, 0x00];
        assert_eq!(FileType::detect(&fat_le), Some(FileType::MachO));

        // Test non-Mach-O file
        let not_macho = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05];
        assert_eq!(FileType::detect(&not_macho), None);

        // Test short file
        let short = [0xfe, 0xed];
        assert_eq!(FileType::detect(&short), None);

        // Test empty file
        let empty: [u8; 0] = [];
        assert_eq!(FileType::detect(&empty), None);
    }

    #[test]
    fn test_symlink_escape_rejected() {
        use super::{LinkFileError, symlink_to_destination};

        let tmp = tempfile::tempdir().unwrap();
        let prefix = tmp.path().join("prefix");
        let cache = tmp.path().join("cache");
        fs::create_dir_all(prefix.join("lib")).unwrap();
        fs::create_dir_all(cache.join("lib")).unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink("../../../../escape_target", cache.join("lib/sneaky-link"))
            .unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(
            "..\\..\\..\\..\\escape_target",
            cache.join("lib\\sneaky-link"),
        )
        .unwrap();

        let result = symlink_to_destination(
            &cache.join("lib/sneaky-link"),
            &prefix.join("lib/sneaky-link"),
            &prefix,
            ExternalSymlinkPolicy::Deny,
        );
        assert!(matches!(
            result.unwrap_err(),
            LinkFileError::SymlinkTargetEscapesPrefix
        ));
    }

    #[test]
    fn test_symlink_within_prefix_allowed() {
        let tmp = tempfile::tempdir().unwrap();
        let prefix = tmp.path().join("prefix");
        let cache = tmp.path().join("cache");
        fs::create_dir_all(prefix.join("lib")).unwrap();
        fs::create_dir_all(cache.join("lib")).unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink("../bin/real_file", cache.join("lib/safe-link")).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file("..\\bin\\real_file", cache.join("lib\\safe-link"))
            .unwrap();

        let result = super::symlink_to_destination(
            &cache.join("lib/safe-link"),
            &prefix.join("lib/safe-link"),
            &prefix,
            ExternalSymlinkPolicy::Deny,
        );
        assert!(result.is_ok());
    }

    /// An existing destination file that cannot be overwritten in place (here:
    /// read-only; in shared prefixes: owned by another user) must be replaced,
    /// as long as the directory is writable.
    #[cfg(unix)]
    #[test]
    fn test_copy_replaces_read_only_destination() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let dest = tmp.path().join("dest");
        fs::write(&source, b"new").unwrap();
        fs::write(&dest, b"old").unwrap();
        fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o444)).unwrap();

        let method = super::copy_to_destination(&source, &dest)
            .expect("replacing a read-only file in a writable directory should succeed");

        assert_eq!(method, super::LinkMethod::Copy);
        assert_eq!(fs::read(&dest).unwrap(), b"new");
    }

    /// Same as above for files whose prefix placeholder is patched on install.
    #[cfg(unix)]
    #[test]
    fn test_patched_file_replaces_read_only_destination() {
        use super::AppleCodeSignBehavior;
        use rattler_conda_types::package::{FileMode, PathType, PathsEntry, PrefixPlaceholder};
        use rattler_conda_types::prefix::Prefix;
        use std::os::unix::fs::PermissionsExt;
        use std::path::PathBuf;

        let temp_dir = tempfile::tempdir().unwrap();

        let package_dir = temp_dir.path().join("package");
        fs::create_dir_all(&package_dir).unwrap();
        fs::write(
            package_dir.join("config.py"),
            "prefix = '/old/placeholder/path'\n",
        )
        .unwrap();

        let target_dir = Prefix::create(temp_dir.path().join("target")).unwrap();
        let destination = target_dir.path().join("config.py");
        fs::write(&destination, "old content\n").unwrap();
        fs::set_permissions(&destination, std::fs::Permissions::from_mode(0o444)).unwrap();

        let entry = PathsEntry {
            relative_path: PathBuf::from("config.py"),
            no_link: false,
            path_type: PathType::HardLink,
            prefix_placeholder: Some(PrefixPlaceholder {
                file_mode: FileMode::Text,
                placeholder: "/old/placeholder/path".to_string(),
                experimental_offsets: None,
            }),
            sha256: None,
            size_in_bytes: None,
        };

        let result = super::link_file(
            &entry,
            PathBuf::from("config.py"),
            &package_dir,
            &target_dir,
            target_dir.path().to_str().unwrap(),
            true,
            true,
            true,
            Subdir::Linux64,
            AppleCodeSignBehavior::DoNothing,
            filetime::FileTime::now(),
            ExternalSymlinkPolicy::Deny,
        )
        .expect("replacing a read-only file in a writable directory should succeed")
        .unwrap();

        assert_eq!(result.method, super::LinkMethod::Patched(FileMode::Text));
        let content = fs::read_to_string(&destination).unwrap();
        assert!(content.contains(target_dir.path().to_str().unwrap()));
    }

    #[cfg_attr(
        windows,
        ignore = "creating symlinks on Windows requires elevated privileges"
    )]
    #[test]
    fn test_copy_symlink_target_to_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let dest_dir = tmp.path().join("dest");
        fs::create_dir_all(cache.join("bin")).unwrap();
        fs::create_dir_all(cache.join("lib")).unwrap();
        fs::create_dir_all(&dest_dir).unwrap();

        let real_file = cache.join("bin/real_file");
        fs::write(&real_file, b"hello world").unwrap();

        let symlink_path = cache.join("lib/link");
        #[cfg(unix)]
        std::os::unix::fs::symlink("../bin/real_file", &symlink_path).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file("..\\bin\\real_file", &symlink_path).unwrap();

        let dest_path = dest_dir.join("link");
        let method = super::copy_symlink_target_to_destination(&symlink_path, &dest_path)
            .expect("copying through a symlink source should succeed");

        assert_eq!(method, super::LinkMethod::Copy);
        assert!(
            !dest_path
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink(),
            "destination should be a regular file, not a symlink"
        );
        assert_eq!(fs::read(&dest_path).unwrap(), b"hello world");
    }
}
