mod index;

#[cfg(test)]
pub(crate) use index::set_cached_index_modified;

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use rattler_conda_types::Subdir;

use super::{
    add_trailing_slash, decode_verified_shard_async, is_missing_sharded_repodata_status,
    parse_records,
};
use crate::{
    GatewayError, Reporter,
    fetch::{CacheAction, CacheFreshness, FetchRepoDataError},
    gateway::{
        error::SubdirNotFoundError,
        subdir::{FetchedPackage, SubdirClient},
    },
    reporter::{DownloadProgressGuard, ResponseReporterExt},
    sparse::{FormatBucketSet, PackageFormatSelection},
};
use fs_err::tokio as tokio_fs;
use futures::future::OptionFuture;
use http::{HeaderValue, header::CACHE_CONTROL};
use rattler_conda_types::{
    Channel, ChannelRelations, DetectorRegistrationMetadata, PackageName, RepodataRevisions,
    ShardedRepodata,
};
use rattler_networking::LazyClient;
use simple_spawn_blocking::tokio::run_blocking_task;
use url::Url;

pub(crate) const REPODATA_SHARDS_FILENAME: &str = "repodata_shards.msgpack.zst";
const SHARDS_CACHE_SUFFIX: &str = ".shards-cache-v1";

/// Returns the path of the file that caches the shard index downloaded from
/// `canonical_shards_url`.
///
/// The file is named after the full SHA-256 hash of the URL. Unlike the
/// conda-compatible names used for `repodata.json` caches (a truncated MD5 of
/// the URL), this makes it practically impossible for two channels to map to
/// the same cache file.
pub(crate) fn shard_index_cache_path(cache_dir: &Path, canonical_shards_url: &Url) -> PathBuf {
    let hash = rattler_digest::compute_bytes_digest::<rattler_digest::Sha256>(
        canonical_shards_url.as_str(),
    );
    let hash = hex::encode(hash);
    cache_dir.join(format!("{hash}{SHARDS_CACHE_SUFFIX}"))
}

/// The directory inside the cache that holds decompressed shards, named
/// `<sha256>.msgpack` after the hash of the compressed shard. The directory is
/// shared by all channels, so a shard is only written after its compressed
/// bytes were verified against that hash; files in it are trusted without
/// verifying them again.
const SHARDS_CACHE_DIR: &str = "shards-v1";

/// How a [`ShardedSubdir`] may use its on-disk shard cache.
#[derive(Debug, Clone, Copy)]
pub struct ShardCachePolicy {
    /// How fetching shards should interact with the cache.
    pub action: CacheAction,

    /// Controls how long the cached shard index is considered fresh.
    pub freshness: CacheFreshness,

    /// See [`crate::SourceConfig::missing_shards_are_empty`].
    pub missing_shards_are_empty: bool,
}

impl ShardCachePolicy {
    /// Whether shards may only be read from the cache, never downloaded.
    fn is_cache_only(self) -> bool {
        matches!(
            self.action,
            CacheAction::UseCacheOnly | CacheAction::ForceCacheOnly
        )
    }
}

pub struct ShardedSubdir {
    channel: Channel,
    client: LazyClient,
    shards_base_url: Url,
    package_base_url: Url,
    sharded_repodata: ShardedRepodata,
    concurrent_requests_semaphore: Option<Arc<tokio::sync::Semaphore>>,
    io_concurrency_semaphore: Option<Arc<tokio::sync::Semaphore>>,
    cache_dir: PathBuf,
    cache_policy: ShardCachePolicy,
}

impl ShardedSubdir {
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        channel: Channel,
        subdir: String,
        client: LazyClient,
        cache_dir: PathBuf,
        cache_policy: ShardCachePolicy,
        concurrent_requests_semaphore: Option<Arc<tokio::sync::Semaphore>>,
        io_concurrency_semaphore: Option<Arc<tokio::sync::Semaphore>>,
        reporter: Option<&dyn Reporter>,
    ) -> Result<Self, GatewayError> {
        // Construct the base url for the shards (e.g. `<channel>/<subdir>`).
        let index_base_url = channel
            .base_url
            .url()
            .join(&format!("{subdir}/"))
            .expect("invalid subdir url");

        // Fetch the shard index
        let sharded_repodata = index::fetch_index(
            client.clone(),
            &index_base_url,
            &cache_dir,
            cache_policy.action,
            cache_policy.freshness,
            concurrent_requests_semaphore.clone(),
            reporter,
        )
        .await
        .map_err(|e| match e {
            GatewayError::ReqwestError(e)
                if e.status().is_some_and(is_missing_sharded_repodata_status) =>
            {
                GatewayError::SubdirNotFoundError(Box::new(SubdirNotFoundError {
                    channel: channel.clone(),
                    subdir: subdir.clone(),
                    source: e.into(),
                }))
            }
            e => e,
        })?;

        // Convert the URLs
        let shards_base_url = Url::options()
            .base_url(Some(&index_base_url))
            .parse(&sharded_repodata.info.shards_base_url)
            .map_err(|_e| {
                GatewayError::Generic(format!(
                    "shard index contains invalid `shards_base_url`: {}",
                    sharded_repodata.info.shards_base_url
                ))
            })?;
        let package_base_url = Url::options()
            .base_url(Some(&index_base_url))
            .parse(&sharded_repodata.info.base_url)
            .map_err(|_e| {
                GatewayError::Generic(format!(
                    "shard index contains invalid `base_url`: {}",
                    sharded_repodata.info.base_url
                ))
            })?;

        // Determine the cache directory and make sure it exists.
        let cache_dir = cache_dir.join(SHARDS_CACHE_DIR);
        tokio_fs::create_dir_all(&cache_dir)
            .await
            .map_err(FetchRepoDataError::IoError)?;

        Ok(Self {
            channel,
            client,
            shards_base_url: add_trailing_slash(&shards_base_url).into_owned(),
            package_base_url: add_trailing_slash(&package_base_url).into_owned(),
            sharded_repodata,
            cache_dir,
            cache_policy,
            concurrent_requests_semaphore,
            io_concurrency_semaphore,
        })
    }

    /// Clears the on-disk cache for the sharded repodata index of the given
    /// channel and platform.
    ///
    /// This acquires an exclusive lock on the cache file before removing it
    /// to prevent race conditions with concurrent readers/writers.
    ///
    /// If the cache file doesn't exist, this is a no-op since there's nothing
    /// to clear.
    pub fn clear_cache(
        cache_dir: &Path,
        channel: &Channel,
        platform: Subdir,
    ) -> Result<(), std::io::Error> {
        let index_base_url = channel
            .base_url
            .url()
            .join(&format!("{}/", platform.as_str()))
            .expect("invalid subdir url");
        let canonical_shards_url = index_base_url
            .join(REPODATA_SHARDS_FILENAME)
            .expect("invalid shard base url");
        let cache_path = shard_index_cache_path(cache_dir, &canonical_shards_url);

        if cache_path.exists() {
            // Acquire an exclusive lock before removing the file.
            // This uses flock() on Unix (same as async_fd_lock used in normal flow).
            // On Unix, the file can be deleted while locked and will be removed
            // when the last handle is closed.
            let mut lock = fslock::LockFile::open(&cache_path).map_err(std::io::Error::other)?;
            lock.lock().map_err(std::io::Error::other)?;

            // Now remove the file while holding the lock
            fs_err::remove_file(&cache_path)?;
            tracing::debug!("deleted shard index cache: {:?}", cache_path);
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl SubdirClient for ShardedSubdir {
    async fn fetch_package_records(
        &self,
        name: &PackageName,
        _buckets: FormatBucketSet,
        reporter: Option<&dyn Reporter>,
    ) -> Result<FetchedPackage, GatewayError> {
        // Find the shard that contains the package
        let Some(shard) = self.sharded_repodata.shards.get(name.as_normalized()) else {
            return Ok(FetchedPackage::empty());
        };

        // Check if we already have the shard in the cache.
        let shard_cache_path = self
            .cache_dir
            .join(format!("{}.msgpack", hex::encode(shard)));

        // Read the cached shard.
        // Acquire the IO semaphore permit before opening the file to avoid
        // exhausting the OS file-descriptor limit when many shards are fetched
        // concurrently (e.g. when querying for `*`).
        if self.cache_policy.action != CacheAction::NoCache {
            let _io_permit = OptionFuture::from(
                self.io_concurrency_semaphore
                    .as_deref()
                    .map(tokio::sync::Semaphore::acquire),
            )
            .await;
            match tokio_fs::read(&shard_cache_path).await {
                Ok(cached_bytes) => {
                    // Decode the cached shard
                    return parse_records(
                        cached_bytes,
                        name.clone(),
                        self.channel.base_url.clone(),
                        self.package_base_url.clone(),
                    )
                    .await;
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    // The file is missing from the cache, we need to download
                    // it.
                }
                Err(err) => return Err(FetchRepoDataError::IoError(err).into()),
            }
        }

        if self.cache_policy.is_cache_only() {
            // The cache holds the packages earlier queries walked, so a shard
            // that was never fetched means this query found nothing about the
            // package, not that the subdir is broken. Callers opt in to that
            // reading; see `SourceConfig::missing_shards_are_empty`. A missing
            // shard *index* is a different matter and stays an error either
            // way: without it nothing is known about the subdir at all.
            if self.cache_policy.missing_shards_are_empty {
                return Ok(FetchedPackage::empty());
            }
            return Err(GatewayError::ShardNotCached(name.as_source().to_string()));
        }

        // Download the shard
        let shard_url = self
            .shards_base_url
            .join(&format!("{}.msgpack.zst", hex::encode(shard)))
            .expect("invalid shard url");

        let shard_request = self
            .client
            .client()
            .get(shard_url.clone())
            .header(CACHE_CONTROL, HeaderValue::from_static("no-store"))
            .build()
            .expect("failed to build shard request");

        let shard_bytes = {
            let _request_permit = OptionFuture::from(
                self.concurrent_requests_semaphore
                    .as_deref()
                    .map(tokio::sync::Semaphore::acquire),
            )
            .await;
            let download = DownloadProgressGuard::start(
                reporter.and_then(Reporter::download_reporter),
                &shard_url,
            );
            let shard_response = self
                .client
                .client()
                .execute(shard_request)
                .await
                .and_then(|r| r.error_for_status().map_err(Into::into))
                .map_err(FetchRepoDataError::from)?;

            let bytes = shard_response
                .bytes_with_progress(download.reporter())
                .await
                .map_err(FetchRepoDataError::from)?;

            download.finish(&shard_url);

            bytes
        };

        let shard_bytes = decode_verified_shard_async(shard_bytes, *shard, shard_url).await?;

        // Create a future to write the cached bytes to disk
        let write_to_cache_fut = write_shard_to_cache(shard_cache_path, shard_bytes.clone());

        // Create a future to parse the records from the shard
        let parse_records_fut = parse_records(
            shard_bytes,
            name.clone(),
            self.channel.base_url.clone(),
            self.package_base_url.clone(),
        );

        // Await both futures concurrently.
        let (_, records) = tokio::try_join!(write_to_cache_fut, parse_records_fut)?;

        Ok(records)
    }

    fn package_names(&self, _selection: PackageFormatSelection) -> Vec<String> {
        self.sharded_repodata.shards.keys().cloned().collect()
    }

    fn repodata_revisions(&self) -> &RepodataRevisions {
        &self.sharded_repodata.info.repodata_revisions
    }

    fn channel_relations(&self) -> Option<&ChannelRelations> {
        self.sharded_repodata.info.channel_relations.as_ref()
    }

    fn virtual_package_detectors(&self) -> Option<&DetectorRegistrationMetadata> {
        self.sharded_repodata
            .info
            .virtual_package_detectors
            .as_ref()
    }
}

/// Atomically writes the shard bytes to the cache.
async fn write_shard_to_cache(
    shard_cache_path: PathBuf,
    shard_bytes: Vec<u8>,
) -> Result<(), GatewayError> {
    run_blocking_task(move || {
        let shard_cache_parent_path = shard_cache_path
            .parent()
            .expect("file path must have a parent");
        let mut temp_file = rattler_conda_types::utils::shared_tempfile_builder()
            .tempfile_in(
                shard_cache_path
                    .parent()
                    .expect("file path must have a parent"),
            )
            .map_err(|e| {
                GatewayError::IoError(
                    format!(
                        "failed to create temporary file to write shard in {}",
                        shard_cache_parent_path.display()
                    ),
                    e,
                )
            })?;
        temp_file.write_all(&shard_bytes).map_err(|e| {
            GatewayError::IoError(
                format!(
                    "failed to write shard to temporary file in {}",
                    shard_cache_parent_path.display()
                ),
                e,
            )
        })?;
        match temp_file.persist(&shard_cache_path) {
            Ok(_) => Ok(()),
            Err(e) => {
                if shard_cache_path.is_file() {
                    // The file already exists, we can ignore the error.
                    Ok(())
                } else {
                    Err(GatewayError::IoError(
                        format!("failed to persist shard to {}", shard_cache_path.display()),
                        e.error,
                    ))
                }
            }
        }
    })
    .await
}
