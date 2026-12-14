//! Functions that enable extracting or streaming a Conda package for objects
//! that implement the [`tokio::io::AsyncRead`] + [`tokio::io::AsyncSeek`] traits.

use std::path::Path;

use async_zip::base::read::seek::ZipFileReader;
use tokio::io::{AsyncRead, AsyncSeek};
use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};

use crate::ExtractError;
use crate::conda::CondaMemberSelector;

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
    let mut selector = CondaMemberSelector::default();
    let mut sections_to_extract = Vec::with_capacity(2);
    for (index, entry) in zip_reader.file().entries().iter().enumerate() {
        let filename = entry.filename().as_str().map_err(|e| {
            ExtractError::IoError(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        })?;
        if selector.visit(filename)?.is_some() {
            sections_to_extract.push(index);
        }
    }
    selector.finish()?;

    // Extract validated inner tar.zst sections
    for index in sections_to_extract {
        let entry_reader = zip_reader
            .reader_with_entry(index)
            .await
            .map_err(|e| ExtractError::IoError(std::io::Error::other(e)))?;

        // Convert from futures traits to tokio traits
        let mut compat_entry = entry_reader.compat();
        extract_tar_zst_entry(&mut compat_entry, &destination).await?;
    }

    Ok(())
}
