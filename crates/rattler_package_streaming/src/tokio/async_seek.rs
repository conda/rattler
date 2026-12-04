//! Functions that enable extracting or streaming a Conda package for objects
//! that implement the [`tokio::io::AsyncRead`] + [`tokio::io::AsyncSeek`] traits.

use std::path::Path;

use async_zip::base::read::seek::ZipFileReader;
use tokio::io::{AsyncRead, AsyncSeek};
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};

use crate::ExtractError;
use crate::conda::{CondaZipValidator, SectionPathTracker};

use super::shared::{DEFAULT_BUF_SIZE, extract_tar_zst_entry};

/// Extracts the contents of a `.conda` package archive using the seek-based API.
/// This is more efficient than streaming when the entire file is available (e.g., from disk or memory).
///
/// This function only performs extraction and does NOT compute hashes or track size.
/// Use this when you've already computed hashes separately or don't need them.
pub async fn extract_conda(
    reader: impl AsyncRead + AsyncSeek + Send + Unpin + 'static,
    destination: &Path,
) -> Result<(), ExtractError> {
    // Ensure the destination directory exists
    tokio::fs::create_dir_all(destination)
        .await
        .map_err(ExtractError::CouldNotCreateDestination)?;

    // Clone destination for the async block
    let destination = destination.to_owned();

    // Convert to futures traits for async_zip (which uses futures traits)
    let mut compat_reader = reader.compat();
    let mut buf_reader =
        futures::io::BufReader::with_capacity(DEFAULT_BUF_SIZE, &mut compat_reader);

    // Create a ZIP reader using the seek API
    let mut zip_reader = ZipFileReader::new(&mut buf_reader)
        .await
        .map_err(|e| ExtractError::IoError(std::io::Error::other(e)))?;

    // Validate every member in the Central Directory before unpacking anything.
    let mut validator = CondaZipValidator::default();
    let mut sections_to_extract = Vec::with_capacity(2);
    let mut min_offset = u64::MAX;
    for (index, entry) in zip_reader.file().entries().iter().enumerate() {
        min_offset = min_offset.min(entry.header_offset());
        let filename = entry.filename().as_str().map_err(|e| {
            ExtractError::IoError(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        })?;
        let member = validator.visit(filename)?;
        if let Some(section) = member.section() {
            sections_to_extract.push((index, section));
        }
    }
    validator.ensure_has_component()?;
    if min_offset != 0 {
        return Err(ExtractError::InvalidCondaArchive(
            "unexpected leading bytes before first zip entry".to_owned(),
        ));
    }

    // Extract validated inner tar.zst sections
    let mut section_tracker = SectionPathTracker::default();
    for (index, section) in sections_to_extract {
        let entry_reader = zip_reader
            .reader_with_entry(index)
            .await
            .map_err(|e| ExtractError::IoError(std::io::Error::other(e)))?;

        // Convert from futures traits to tokio traits
        let mut compat_entry = entry_reader.compat();
        extract_tar_zst_entry(
            &mut compat_entry,
            &destination,
            section,
            &mut section_tracker,
        )
        .await?;
    }

    Ok(())
}
