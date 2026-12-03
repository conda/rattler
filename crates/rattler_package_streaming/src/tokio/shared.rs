//! Shared functionality for async extraction operations.

use std::path::Path;

use async_compression::tokio::bufread::ZstdDecoder;
use futures_util::stream::StreamExt;

use crate::ExtractError;
use crate::conda::{CondaZipSection, SectionPathTracker, sanitized_relative_path};

/// Buffer size for async I/O operations (128KB).
pub(super) const DEFAULT_BUF_SIZE: usize = 128 * 1024;

/// Unix permission bits for executable files (user, group, and other execute bits).
#[cfg(unix)]
const EXECUTABLE_MODE_BITS: u32 = 0o111;

/// The minimum safe timestamp (1980-01-01T00:00:00 UTC) for filesystems like exFAT
/// that do not support timestamps before 1980.
const SAFE_MTIME_FLOOR: u64 = 315_532_800;

/// Unpacks a tar archive, preserving only the executable bit on Unix.
/// Mtimes are set manually with clamping to avoid fatal failures on
/// filesystems that do not support pre-1980 timestamps (e.g. exFAT).
pub(super) async fn unpack_tar_archive<R: tokio::io::AsyncRead + Unpin>(
    mut archive: tokio_tar::Archive<R>,
    destination: &Path,
    section: CondaZipSection,
    section_tracker: &mut SectionPathTracker,
) -> Result<(), ExtractError> {
    // Canonicalize the destination to ensure consistent path handling
    let destination = tokio::fs::canonicalize(destination)
        .await
        .map_err(ExtractError::IoError)?;

    let mut entries = archive.entries().map_err(ExtractError::IoError)?;

    // Memoize filesystem calls to canonicalize paths
    #[allow(clippy::default_trait_access)] // So we dont have to import rustc_hash
    let mut memo = Default::default();

    while let Some(entry) = entries.next().await {
        let mut file = entry.map_err(ExtractError::IoError)?;
        let entry_path = file.path().map_err(ExtractError::IoError)?.into_owned();
        let entry_type = file.header().entry_type();
        let is_old_dir = entry_type.is_file()
            && file.header().as_ustar().is_none()
            && file
                .path_bytes()
                .map_err(ExtractError::IoError)?
                .ends_with(b"/");
        let is_dir = entry_type.is_dir() || is_old_dir;

        if let Some(rel_path) = sanitized_relative_path(&entry_path) {
            section_tracker.check_and_record(section, &rel_path, is_dir)?;
        }

        // On Windows, skip symlink entries as they require special privileges
        if cfg!(windows) && entry_type.is_symlink() {
            tracing::warn!("Skipping symlink in tar archive: {}", entry_path.display());
            continue;
        }

        let mtime = file.header().mtime().unwrap_or(0);
        let is_symlink = file.header().entry_type().is_symlink();

        // Unpack the file into the destination directory
        let unpacked_path = match file.unpack_in_raw(&destination, &mut memo).await {
            Ok(path) => path,
            Err(e) => {
                // On Windows, creating symlinks requires Developer Mode, admin
                // privileges, or a Dev Drive. If unpacking a symlink fails (typically
                // permission denied), warn and skip the entry rather than failing the
                // whole extraction. Users with the right setup still get the symlink.
                #[cfg(windows)]
                if file.header().entry_type().is_symlink() {
                    tracing::warn!(
                        "skipping symlink in tar archive: {}: {e}",
                        file.path().map_err(ExtractError::IoError)?.display()
                    );
                    continue;
                }
                return Err(ExtractError::IoError(e));
            }
        };

        if let Some(ref path) = unpacked_path {
            // Manually set mtime with clamping to a safe floor.
            // This avoids fatal errors on filesystems like exFAT that
            // cannot represent timestamps before 1980-01-01.
            let clamped = std::cmp::max(mtime, SAFE_MTIME_FLOOR);
            let file_time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(clamped);
            let times = std::fs::FileTimes::new().set_modified(file_time);

            let result = if is_symlink {
                std::fs::set_times_nofollow(path, times.set_accessed(file_time))
            } else {
                std::fs::set_times(path, times)
            };

            if let Err(e) = result {
                tracing::warn!(
                    "Failed to set mtime for '{}': {}. \
                     The target filesystem may not support this timestamp. \
                     This does not affect package integrity.",
                    path.display(),
                    e
                );
            }
        }

        // Preserve the executable bit on Unix systems
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let entry_type = file.header().entry_type();
            if entry_type.is_file() || entry_type.is_hard_link() {
                let mode = file.header().mode().map_err(ExtractError::IoError)?;
                let has_any_executable_bit = mode & EXECUTABLE_MODE_BITS;

                if has_any_executable_bit != 0
                    && let Some(path) = unpacked_path
                {
                    let metadata = tokio::fs::metadata(&path)
                        .await
                        .map_err(ExtractError::IoError)?;
                    let permissions = metadata.permissions();

                    // Only update if not already executable
                    if permissions.mode() & EXECUTABLE_MODE_BITS != EXECUTABLE_MODE_BITS {
                        tokio::fs::set_permissions(
                            &path,
                            std::fs::Permissions::from_mode(
                                permissions.mode() | EXECUTABLE_MODE_BITS,
                            ),
                        )
                        .await
                        .map_err(ExtractError::IoError)?;
                    }
                }
            }
        }
    }

    Ok(())
}

/// Extracts a single tar.zst entry from a ZIP file
pub(super) async fn extract_tar_zst_entry<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    destination: &Path,
    section: CondaZipSection,
    section_tracker: &mut SectionPathTracker,
) -> Result<(), ExtractError> {
    // Create a buffered reader for better performance
    let buf_reader = tokio::io::BufReader::with_capacity(DEFAULT_BUF_SIZE, &mut reader);

    // Decompress zstd asynchronously
    let decoder = ZstdDecoder::new(buf_reader);

    // Build archive with optimized settings
    // Mtime is set manually in unpack_tar_archive with safe clamping
    let archive = tokio_tar::ArchiveBuilder::new(decoder)
        .set_preserve_mtime(false)
        .set_preserve_permissions(false)
        .set_unpack_xattrs(false)
        // We need this setting otherwise some packages in conda-forge will
        // not extract. However, we are checking much better in rattler-build and hopefully
        // one day can remove this.
        .set_allow_external_symlinks(true)
        .build();

    // Unpack the tar archive
    unpack_tar_archive(archive, destination, section, section_tracker).await?;

    Ok(())
}
