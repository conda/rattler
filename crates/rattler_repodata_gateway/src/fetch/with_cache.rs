use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use cache_control::{Cachability, CacheControl};
use futures::{FutureExt, TryStreamExt, future::ready};
use humansize::{DECIMAL, SizeFormatter};
use rattler_digest::{Blake2b256, HashingWriter, compute_file_digest};
use rattler_networking::{LazyClient, retry_policies::default_retry_policy};
use rattler_redaction::Redact;
use reqwest::{
    Response, StatusCode,
    header::{HeaderMap, HeaderValue},
};
use retry_policies::{RetryDecision, RetryPolicy};
use tempfile::{NamedTempFile, PersistError};
use tokio_util::io::StreamReader;
use tracing::{Level, instrument};
use url::Url;

use crate::{
    Reporter,
    fetch::{
        CacheAction, CacheFreshness, FetchRepoDataError, RepoDataNotFoundError, Variant,
        cache::{CacheHeaders, Expiring, RepoDataState},
    },
    reporter::{DownloadProgressGuard, DownloadReporter, ResponseReporterExt},
    utils::{AsyncEncoding, Encoding, LockedFile},
};

/// Additional knobs that allow you to tweak the behavior of
/// [`fetch_repo_data`].
#[derive(Clone)]
pub struct FetchRepoDataOptions {
    /// How to use the cache. By default it will cache and reuse downloaded
    /// repodata.json (if the server allows it).
    pub cache_action: CacheAction,

    /// Controls how long cached repodata is considered fresh.
    pub cache_freshness: CacheFreshness,

    /// Determines which variant to download. See [`Variant`] for more
    /// information.
    pub variant: Variant,

    /// When enabled, the zstd variant will be used if available
    pub zstd_enabled: bool,

    /// When enabled, the bz2 variant will be used if available
    pub bz2_enabled: bool,

    /// Retry policy to use when streaming the response is interrupted. If this
    /// is `None` the default retry policy is used.
    pub retry_policy: Option<Arc<dyn RetryPolicy + Send + Sync>>,
}

impl Default for FetchRepoDataOptions {
    fn default() -> Self {
        Self {
            cache_action: CacheAction::default(),
            cache_freshness: CacheFreshness::default(),
            variant: Variant::default(),
            zstd_enabled: true,
            bz2_enabled: true,
            retry_policy: None,
        }
    }
}

/// The result of [`fetch_repo_data`].
#[derive(Debug)]
pub struct CachedRepoData {
    /// A lockfile that guards access to any of the repodata.json file or its
    /// cache.
    pub lock_file: LockedFile,

    /// The path to the uncompressed repodata.json file.
    pub repo_data_json_path: PathBuf,

    /// The cache data.
    pub cache_state: RepoDataState,

    /// How the cache was used for this request.
    pub cache_result: CacheResult,
}

/// Indicates whether or not the repodata.json cache was up-to-date or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheResult {
    /// The cache was hit, the data on disk was already valid.
    CacheHit,

    /// The cache was hit, we did have to check with the server, but no data was
    /// downloaded.
    CacheHitAfterFetch,

    /// The cache was present but it was outdated.
    CacheOutdated,

    /// There was no cache available
    CacheNotPresent,
}

/// handle file:/// urls
async fn repodata_from_file(
    subdir_url: Url,
    out_path: PathBuf,
    cache_state_path: PathBuf,
    lock_file: LockedFile,
) -> Result<CachedRepoData, FetchRepoDataError> {
    // copy file from subdir_url to out_path
    if let Err(e) = fs_err::tokio::copy(&subdir_url.to_file_path().unwrap(), &out_path).await {
        return if e.kind() == ErrorKind::NotFound {
            Err(FetchRepoDataError::NotFound(
                RepoDataNotFoundError::FileSystemError(e),
            ))
        } else {
            Err(FetchRepoDataError::IoError(e))
        };
    }

    // create a dummy cache state
    let new_cache_state = RepoDataState {
        url: subdir_url.clone(),
        cache_size: fs_err::tokio::metadata(&out_path)
            .await
            .map_err(FetchRepoDataError::IoError)?
            .len(),
        cache_headers: CacheHeaders {
            etag: None,
            last_modified: None,
            cache_control: None,
        },
        cache_last_modified: SystemTime::now(),
        cache_last_validated: Some(SystemTime::now()),
        blake2_hash: None,
        has_zst: None,
        has_bz2: None,
    };

    // write the cache state
    let new_cache_state = tokio::task::spawn_blocking(move || {
        new_cache_state
            .to_path(&cache_state_path)
            .map(|_| new_cache_state)
            .map_err(FetchRepoDataError::FailedToWriteCacheState)
    })
    .await??;

    Ok(CachedRepoData {
        lock_file,
        repo_data_json_path: out_path.clone(),
        cache_state: new_cache_state,
        cache_result: CacheResult::CacheHit,
    })
}

/// Fetch the repodata.json file for the given subdirectory. The result is
/// cached on disk using the HTTP cache headers returned from the server.
///
/// The successful result of this function also returns a lockfile which ensures
/// that both the state and the repodata that is pointed to remain in sync.
/// However, not releasing the lockfile (by dropping it) could block other
/// threads and processes, it is therefore advisable to release it as quickly as
/// possible.
///
/// This method implements several different methods to download the
/// repodata.json file from the remote:
///
/// * If a `repodata.json.zst` file is available in the same directory that file
///   is downloaded and decompressed.
/// * If a `repodata.json.bz2` file is available in the same directory that file
///   is downloaded and decompressed.
/// * Otherwise the regular `repodata.json` file is downloaded.
///
/// The checks to see if a `.zst` and/or `.bz2` file exist are performed by
/// doing a HEAD request to the respective URLs. The result of these are cached.
#[instrument(err(level = Level::INFO), skip_all, fields(subdir_url, cache_path = % cache_path.display()))]
pub async fn fetch_repo_data(
    subdir_url: Url,
    client: LazyClient,
    cache_path: PathBuf,
    options: FetchRepoDataOptions,
    reporter: Option<Arc<dyn Reporter>>,
) -> Result<CachedRepoData, FetchRepoDataError> {
    let subdir_url = normalize_subdir_url(subdir_url);

    // Compute the cache key from the url
    let cache_key = crate::utils::url_to_cache_filename(
        &subdir_url
            .join(options.variant.file_name())
            .expect("file name is valid"),
    );
    let repo_data_json_path = cache_path.join(format!("{cache_key}.json"));
    let cache_state_path = cache_path.join(format!("{cache_key}.info.json"));

    // Lock all files that have to do with that cache key
    let lock_file_path = cache_path.join(format!("{cache_key}.lock"));
    let lock_file =
        tokio::task::spawn_blocking(move || LockedFile::open_rw(lock_file_path, "repodata cache"))
            .await?
            .map_err(FetchRepoDataError::FailedToAcquireLock)?;

    let cache_action = if subdir_url.scheme() == "file" {
        // If we are dealing with a local file, we can skip the cache entirely.
        return repodata_from_file(
            subdir_url.join(options.variant.file_name()).unwrap(),
            repo_data_json_path,
            cache_state_path,
            lock_file,
        )
        .await;
    } else {
        options.cache_action
    };

    // Validate the current state of the cache
    let cache_state = if cache_action == CacheAction::NoCache {
        None
    } else {
        let owned_subdir_url = subdir_url.clone();
        let owned_cache_path = cache_path.clone();
        let owned_cache_key = cache_key.clone();
        let cache_state = tokio::task::spawn_blocking(move || {
            validate_cached_state(
                &owned_cache_path,
                &owned_subdir_url,
                &owned_cache_key,
                options.cache_freshness,
            )
        })
        .await?;
        match (cache_state, options.cache_action) {
            (ValidatedCacheState::UpToDate(cache_state), _)
            | (ValidatedCacheState::OutOfDate(cache_state), CacheAction::ForceCacheOnly) => {
                // Cache is up to date or we dont care about whether or not its up to date,
                // so just immediately return what we have.
                return Ok(CachedRepoData {
                    lock_file,
                    repo_data_json_path,
                    cache_state,
                    cache_result: CacheResult::CacheHit,
                });
            }
            (ValidatedCacheState::OutOfDate(_), CacheAction::UseCacheOnly)
            | (
                ValidatedCacheState::Mismatched(_) | ValidatedCacheState::InvalidOrMissing,
                CacheAction::UseCacheOnly | CacheAction::ForceCacheOnly,
            ) => {
                // The cache is out of date but we also cant fetch new data
                // OR, The cache doesn't match the repodata.json that is on disk. This means the
                // cache is not usable.
                // OR, No cache available at all, and we cant refresh the data.
                return Err(FetchRepoDataError::NoCacheAvailable(subdir_url.redact()));
            }
            (
                ValidatedCacheState::OutOfDate(cache_state)
                | ValidatedCacheState::Mismatched(cache_state),
                _,
            ) => {
                // The cache is out of date but we can still refresh the data
                // OR, The cache doesn't match the data that is on disk. but it might contain
                // some other interesting cached data as well...
                Some(cache_state)
            }
            (ValidatedCacheState::InvalidOrMissing, _) => {
                // No cache available but we can update it!
                None
            }
        }
    };

    // Determine the availability of variants based on the cache or by querying the
    // remote.
    let mut variant_availability = check_variant_availability(
        &client,
        &subdir_url,
        cache_state.as_ref(),
        options.variant.file_name(),
        &options,
    )
    .await;

    // Now that the caches have been refreshed determine whether or not we can use
    // one of the variants. We don't check the expiration here since we just
    // refreshed it.
    let has_zst = options.zstd_enabled && variant_availability.has_zst();
    let has_bz2 = options.bz2_enabled && variant_availability.has_bz2();

    let default_retry_behavior = default_retry_policy();
    let retry_behavior = options
        .retry_policy
        .as_deref()
        .unwrap_or(&default_retry_behavior);

    let mut candidates = Vec::with_capacity(3);
    if has_zst {
        candidates.push((
            subdir_url
                .join(&format!("{}.zst", options.variant.file_name()))
                .unwrap(),
            Encoding::Zst,
        ));
    }
    if has_bz2 {
        candidates.push((
            subdir_url
                .join(&format!("{}.bz2", options.variant.file_name()))
                .unwrap(),
            Encoding::Bz2,
        ));
    }
    candidates.push((
        subdir_url.join(options.variant.file_name()).unwrap(),
        Encoding::Passthrough,
    ));

    let mut last_not_found = None;
    let (repo_data_url, temp_file, blake2_hash, cache_headers) = 'candidates: loop {
        let Some((repo_data_url, content_encoding)) = candidates.first().cloned() else {
            return Err(FetchRepoDataError::NotFound(
                last_not_found.expect("plain repodata was tried"),
            ));
        };
        candidates.remove(0);

        // Construct the HTTP request
        tracing::debug!("fetching '{}'", repo_data_url.clone().redact());
        let request_builder = client.client().get(repo_data_url.clone());

        let mut headers = HeaderMap::default();

        // We can handle g-zip encoding which is often used. We could also set this
        // option on the client, but that will disable all download progress
        // messages by `reqwest` because the gzipped data is decoded on the fly and
        // the size of the decompressed body is unknown. However, we don't really
        // care about the decompressed size but rather we'd like to know the number
        // of raw bytes that are actually downloaded.
        //
        // To do this we manually set the request header to accept gzip encoding and we
        // use the [`AsyncEncoding`] trait to perform the decoding on the fly.
        headers.insert(
            reqwest::header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip"),
        );

        // Add previous cache headers only when revalidating the same URL. Cache
        // validators for compressed variants are not valid for the plain JSON URL.
        if let Some(cache_headers) = cache_state
            .as_ref()
            .filter(|state| state.url == repo_data_url)
            .map(|state| &state.cache_headers)
        {
            cache_headers.add_to_request(&mut headers);
        }
        // Send the request and wait for a reply
        let download = DownloadProgressGuard::start(
            reporter
                .as_deref()
                .and_then(|reporter| reporter.download_reporter()),
            &repo_data_url,
        );

        let (client, request) = request_builder.headers(headers).build_split();
        let request = request.expect("must have a valid request at this point");
        let mut retry_count = 0;
        loop {
            let request_start_time = SystemTime::now();
            let response = match client.execute(request.try_clone().unwrap()).await {
                Ok(response) => match response.error_for_status() {
                    Ok(response) => response,
                    Err(err) => {
                        // A compressed variant that cannot be fetched is skipped in favor of
                        // the next candidate, but only a 404 proves that it doesn't exist.
                        let is_not_found = err.status() == Some(StatusCode::NOT_FOUND);
                        let availability = is_not_found.then(|| Expiring {
                            value: false,
                            last_checked: jiff::Timestamp::now(),
                        });
                        match content_encoding {
                            Encoding::Zst => variant_availability.has_zst = availability,
                            Encoding::Bz2 => variant_availability.has_bz2 = availability,
                            Encoding::Passthrough | Encoding::GZip => {
                                if !is_not_found {
                                    return Err(err.into());
                                }
                            }
                        }
                        tracing::debug!(
                            "'{}' could not be fetched: {:?}",
                            repo_data_url.clone().redact(),
                            err.status()
                        );
                        last_not_found = Some(RepoDataNotFoundError::from(err));
                        continue 'candidates;
                    }
                },
                Err(e) => {
                    return Err(FetchRepoDataError::from(e));
                }
            };

            // If the content didn't change, simply return whatever we have on disk.
            if response.status() == StatusCode::NOT_MODIFIED {
                tracing::debug!("repodata was unmodified");

                // Update the cache on disk with any new findings. Headers sent
                // with the `304` replace the stored ones, others are kept.
                let cache_state = cache_state.expect("we must have had a cache, otherwise we wouldn't know the previous state of the cache");
                let refreshed_headers = CacheHeaders::from(&response);
                let cache_state = RepoDataState {
                    url: repo_data_url,
                    cache_headers: CacheHeaders {
                        etag: refreshed_headers.etag.or(cache_state.cache_headers.etag),
                        last_modified: refreshed_headers
                            .last_modified
                            .or(cache_state.cache_headers.last_modified),
                        cache_control: refreshed_headers
                            .cache_control
                            .or(cache_state.cache_headers.cache_control),
                    },
                    cache_last_validated: Some(SystemTime::now()),
                    has_zst: variant_availability.has_zst,
                    has_bz2: variant_availability.has_bz2,
                    ..cache_state
                };

                let cache_state = tokio::task::spawn_blocking(move || {
                    cache_state
                        .to_path(&cache_state_path)
                        .map(|_| cache_state)
                        .map_err(FetchRepoDataError::FailedToWriteCacheState)
                })
                .await??;

                return Ok(CachedRepoData {
                    lock_file,
                    repo_data_json_path,
                    cache_state,
                    cache_result: CacheResult::CacheHitAfterFetch,
                });
            }

            // Fail if the status code is not a success
            if !response.status().is_success() {
                let status = response.status();
                let body = response.text().await.ok();
                return Err(FetchRepoDataError::HttpError(
                    reqwest_middleware::Error::Middleware(anyhow::format_err!(
                        "received unexpected status code ({}) when fetching {}.\n\nBody:\n{}",
                        status,
                        repo_data_url.redact(),
                        body.as_deref().unwrap_or("<failed to get body>"),
                    )),
                ));
            }

            // Get cache headers from the response
            let cache_headers = CacheHeaders::from(&response);

            // Stream the content to a temporary file
            let response_url = response.url().clone();
            let stream_result = stream_and_decode_to_file(
                repo_data_url.clone(),
                response,
                content_encoding,
                &cache_path,
                download.reporter(),
            )
            .await;

            match stream_result {
                Ok((file, hash)) => {
                    download.finish(&response_url);
                    break 'candidates (repo_data_url, file, hash, cache_headers);
                }
                Err(FetchRepoDataError::FailedToDownload(url, err)) => {
                    let execute_after =
                        match retry_behavior.should_retry(request_start_time, retry_count) {
                            RetryDecision::Retry { execute_after } => execute_after,
                            RetryDecision::DoNotRetry => {
                                return Err(FetchRepoDataError::FailedToDownload(url, err));
                            }
                        };
                    let duration = execute_after
                        .duration_since(SystemTime::now())
                        .unwrap_or(Duration::ZERO);

                    // Wait for a second to let the remote service restore itself. This increases
                    // the chance of success.
                    tracing::warn!(
                        "failed to download repodata from {}: {}. Retry #{}, Sleeping {:?} until the next attempt...",
                        &url,
                        err,
                        retry_count,
                        duration
                    );
                    tokio::time::sleep(duration).await;
                }
                Err(e) => return Err(e),
            }

            retry_count += 1;
        }
    };

    // Persist the file to its final destination
    let repo_data_destination_path = repo_data_json_path.clone();
    let repo_data_json_metadata = tokio::task::spawn_blocking(move || {
        let file = replace_file(temp_file, &repo_data_destination_path).map_err(|e| {
            FetchRepoDataError::FailedToPersistTemporaryFile(e, repo_data_destination_path)
        })?;

        // Determine the last modified date and size of the repodata.json file. We store
        // these values in the cache to link the cache to the corresponding
        // repodata.json file.
        file.metadata()
            .map_err(FetchRepoDataError::FailedToGetMetadata)
    })
    .await??;

    // Update the cache on disk.
    let had_cache = cache_state.is_some();
    let new_cache_state = RepoDataState {
        url: repo_data_url,
        cache_headers,
        cache_last_modified: repo_data_json_metadata
            .modified()
            .map_err(FetchRepoDataError::FailedToGetMetadata)?,
        cache_size: repo_data_json_metadata.len(),
        cache_last_validated: Some(SystemTime::now()),
        blake2_hash: Some(blake2_hash),
        has_zst: variant_availability.has_zst,
        has_bz2: variant_availability.has_bz2,
    };

    let new_cache_state = tokio::task::spawn_blocking(move || {
        new_cache_state
            .to_path(&cache_state_path)
            .map(|_| new_cache_state)
            .map_err(FetchRepoDataError::FailedToWriteCacheState)
    })
    .await??;

    Ok(CachedRepoData {
        lock_file,
        repo_data_json_path,
        cache_state: new_cache_state,
        cache_result: if had_cache {
            CacheResult::CacheOutdated
        } else {
            CacheResult::CacheNotPresent
        },
    })
}

/// Moves `temp_file` to `path` and replaces the file that is there, also when
/// that file is still in use.
#[cfg(not(windows))]
fn replace_file(temp_file: NamedTempFile, path: &Path) -> Result<std::fs::File, PersistError> {
    temp_file.persist(path)
}

/// Moves `temp_file` to `path` and replaces the file that is there, also when
/// that file is still in use.
///
/// [`NamedTempFile::persist`] cannot replace a file that is open or memory
/// mapped, for example by another process that uses the same cache.
/// [`std::fs::rename`] can, because it uses POSIX semantics where Windows
/// supports them. Whoever uses the old file keeps its old content.
#[cfg(windows)]
fn replace_file(temp_file: NamedTempFile, path: &Path) -> Result<std::fs::File, PersistError> {
    let (file, temp_path) = temp_file.keep()?;
    match std::fs::rename(&temp_path, path) {
        Ok(()) => Ok(file),
        Err(error) => {
            // The temporary file must still be deleted.
            let temp_path = tempfile::TempPath::try_from_path(temp_path)
                .expect("the path of a temporary file is absolute");
            Err(PersistError {
                error,
                file: NamedTempFile::from_parts(file, temp_path),
            })
        }
    }
}

/// Streams and decodes the response to a new temporary file in the given
/// directory. While writing to disk it also computes the BLAKE2 hash of the
/// file.
#[instrument(skip_all)]
async fn stream_and_decode_to_file(
    url: Url,
    response: Response,
    content_encoding: Encoding,
    temp_dir: &Path,
    reporter: Option<(&dyn DownloadReporter, usize)>,
) -> Result<(NamedTempFile, blake2::digest::Output<Blake2b256>), FetchRepoDataError> {
    // Determine the encoding of the response
    let transfer_encoding = Encoding::from(&response);

    // Convert the response into a byte stream
    let mut total_bytes = 0;
    let bytes_stream = response
        .byte_stream_with_progress(reporter)
        .inspect_ok(|bytes| {
            total_bytes += bytes.len();
        })
        .map_err(std::io::Error::other);

    // Create a new stream from the byte stream that decodes the bytes using the
    // transfer encoding on the fly.
    let decoded_byte_stream = StreamReader::new(bytes_stream).decode(transfer_encoding);

    // Create yet another stream that decodes the bytes yet again but this time
    // using the content encoding.
    let mut decoded_repo_data_json_bytes =
        tokio::io::BufReader::new(decoded_byte_stream).decode(content_encoding);

    tracing::trace!(
        "decoding repodata (content: {:?}, transfer: {:?})",
        content_encoding,
        transfer_encoding
    );

    // Construct a temporary file
    let temp_file = rattler_conda_types::utils::shared_tempfile_in(temp_dir)
        .map_err(FetchRepoDataError::FailedToCreateTemporaryFile)?;

    // Clone the file handle and create a hashing writer so we can compute a hash
    // while the content is being written to disk.
    let file = fs_err::tokio::File::from_std(fs_err::File::from_parts(
        temp_file
            .as_file()
            .try_clone()
            .map_err(FetchRepoDataError::IoError)?,
        temp_file.path(),
    ));
    let mut hashing_file_writer = HashingWriter::<_, Blake2b256>::new(file);

    // Decode, hash and write the data to the file.
    let bytes = tokio::io::copy(&mut decoded_repo_data_json_bytes, &mut hashing_file_writer)
        .await
        .map_err(|e| FetchRepoDataError::FailedToDownload(url.redact(), e))?;

    // Finalize the hash
    let (_, hash) = hashing_file_writer.finalize();

    tracing::debug!(
        "downloaded {}, decoded that into {}, BLAKE2 hash: {}",
        SizeFormatter::new(total_bytes, DECIMAL),
        SizeFormatter::new(bytes, DECIMAL),
        hex::encode(hash)
    );

    Ok((temp_file, hash))
}

/// Describes the availability of certain `repodata.json`.
#[derive(Debug)]
pub struct VariantAvailability {
    has_zst: Option<Expiring<bool>>,
    has_bz2: Option<Expiring<bool>>,
}

impl VariantAvailability {
    /// Returns true if there is a Zst variant available, regardless of when it
    /// was checked
    pub fn has_zst(&self) -> bool {
        self.has_zst.as_ref().is_some_and(|state| state.value)
    }

    /// Returns true if there is a Bz2 variant available, regardless of when it
    /// was checked
    pub fn has_bz2(&self) -> bool {
        self.has_bz2.as_ref().is_some_and(|state| state.value)
    }
}

/// Determine the availability of `repodata.json` variants (like a `.zst` or
/// `.bz2`) by checking a cache or the internet.
pub async fn check_variant_availability(
    client: &LazyClient,
    subdir_url: &Url,
    cache_state: Option<&RepoDataState>,
    filename: &str,
    options: &FetchRepoDataOptions,
) -> VariantAvailability {
    // Determine from the cache which variant are available. This is currently
    // cached for a maximum of 14 days.
    let expiration_duration = jiff::SignedDuration::from_hours(14 * 24);
    let has_zst = if options.zstd_enabled {
        cache_state
            .and_then(|state| state.has_zst.as_ref())
            .and_then(|value| value.value(expiration_duration))
            .copied()
    } else {
        Some(false)
    };
    let has_bz2 = if options.bz2_enabled {
        cache_state
            .and_then(|state| state.has_bz2.as_ref())
            .and_then(|value| value.value(expiration_duration))
            .copied()
    } else {
        Some(false)
    };

    // Create a future to possibly refresh the zst state.
    let zst_repodata_url = subdir_url.join(&format!("{filename}.zst")).unwrap();
    let bz2_repodata_url = subdir_url.join(&format!("{filename}.bz2")).unwrap();

    let zst_future = match has_zst {
        Some(_) => {
            // The last cached value was valid, so we simply copy that
            ready(cache_state.and_then(|state| state.has_zst.clone())).left_future()
        }
        None => check_valid_download_target(&zst_repodata_url, client).right_future(),
    };

    // Create a future to determine if bz2 is available. We only check this if we
    // dont already know that zst is available because if that's available we're
    // going to use that anyway.
    let bz2_future = if has_zst == Some(true) {
        // If we already know that zst is available we simply copy the availability
        // value from the last time we checked.
        ready(cache_state.and_then(|state| state.has_bz2.clone())).right_future()
    } else {
        // If the zst variant might not be available we need to check whether bz2 is
        // available.
        async {
            match has_bz2 {
                Some(_) => {
                    // The last cached value was value so we simply copy that.
                    cache_state.and_then(|state| state.has_bz2.clone())
                }
                None => check_valid_download_target(&bz2_repodata_url, client).await,
            }
        }
        .left_future()
    };

    // Await all futures so they happen concurrently. Note that a request might not
    // actually happen if the cache is still valid.
    let (has_zst, has_bz2) = futures::join!(zst_future, bz2_future);

    VariantAvailability { has_zst, has_bz2 }
}

/// Performs a HEAD request on the given URL to see if it is available.
///
/// Returns `None` if the check was inconclusive, for example because of a
/// network failure or a `503` response. Such a result may be temporary so it
/// must not be cached.
async fn check_valid_download_target(url: &Url, client: &LazyClient) -> Option<Expiring<bool>> {
    let redacted_url = url.clone().redact();
    tracing::debug!("checking availability of '{redacted_url}'");

    let is_available = if url.scheme() == "file" {
        // If the url is a file url we can simply check if the file exists.
        let path = url.to_file_path().unwrap();
        match fs_err::tokio::metadata(path).await {
            Ok(_) => Some(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Some(false),
            Err(e) => {
                tracing::warn!(
                    "failed to determine if '{redacted_url}' exists: {e}. Assuming its unavailable.."
                );
                None
            }
        }
    } else {
        // Otherwise, perform a HEAD request to determine whether the url seems valid.
        match client.client().head(url.clone()).send().await {
            Ok(response) if response.status().is_success() => Some(true),
            Ok(response) if response.status() == StatusCode::NOT_FOUND => Some(false),
            Ok(response) => {
                tracing::debug!(
                    "HEAD request on '{redacted_url}' returned {}. Assuming its unavailable for now..",
                    response.status()
                );
                None
            }
            Err(e) => {
                tracing::warn!(
                    "failed to perform HEAD request on '{redacted_url}': {}. Assuming its unavailable..",
                    e.redact()
                );
                None
            }
        }
    };

    is_available.map(|value| {
        tracing::debug!(
            "'{redacted_url}' seems to be {}",
            if value { "available" } else { "unavailable" }
        );
        Expiring {
            value,
            last_checked: jiff::Timestamp::now(),
        }
    })
}

// Ensures that the URL contains a trailing slash. This is important for the
// [`Url::join`] function.
fn normalize_subdir_url(url: Url) -> Url {
    let mut path = url.path();
    path = path.trim_end_matches('/');
    let mut url = url.clone();
    url.set_path(&format!("{path}/"));
    url
}

/// A value returned from [`validate_cached_state`] which indicates the state of
/// a repodata.json cache.
#[derive(Debug)]
enum ValidatedCacheState {
    /// There is no cache, the cache could not be parsed, or the cache does not
    /// reference the same request. We can completely ignore any cached
    /// data.
    InvalidOrMissing,

    /// The cache does not match the repodata.json file that is on disk. This
    /// usually indicates that the repodata.json was modified without
    /// updating the cache.
    Mismatched(RepoDataState),

    /// The cache could be read and corresponds to the repodata.json file that
    /// is on disk but the cached data is (partially) out of date.
    OutOfDate(RepoDataState),

    /// The cache is up to date.
    UpToDate(RepoDataState),
}

/// Tries to determine if the cache state for the repodata.json for the given
/// `subdir_url` is considered to be up-to-date.
///
/// This functions reads multiple files from the `cache_path`, it is left up to
/// the user to ensure that these files stay synchronized during the execution
/// of this function.
fn validate_cached_state(
    cache_path: &Path,
    subdir_url: &Url,
    cache_key: &str,
    cache_freshness: CacheFreshness,
) -> ValidatedCacheState {
    let repo_data_json_path = cache_path.join(format!("{cache_key}.json"));
    let cache_state_path = cache_path.join(format!("{cache_key}.info.json"));

    // Check if we have cached repodata.json file
    let json_metadata = match std::fs::metadata(&repo_data_json_path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return ValidatedCacheState::InvalidOrMissing,
        Err(e) => {
            tracing::warn!(
                "failed to get metadata of repodata.json file '{}': {e}. Ignoring cached files...",
                repo_data_json_path.display()
            );
            return ValidatedCacheState::InvalidOrMissing;
        }
        Ok(metadata) => metadata,
    };

    // Try to read the repodata state cache
    let cache_state = match RepoDataState::from_path(&cache_state_path) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // Ignore, the cache just doesn't exist
            tracing::debug!("repodata cache state is missing. Ignoring cached files...");
            return ValidatedCacheState::InvalidOrMissing;
        }
        Err(e) => {
            // An error occurred while reading the cached state.
            tracing::warn!(
                "invalid repodata cache state '{}': {e}. Ignoring cached files...",
                cache_state_path.display()
            );
            return ValidatedCacheState::InvalidOrMissing;
        }
        Ok(state) => state,
    };

    // Do the URLs match?
    let cached_subdir_url = if cache_state.url.path().ends_with('/') {
        cache_state.url.clone()
    } else {
        let path = cache_state.url.path();
        let (subdir_path, _) = path.rsplit_once('/').unwrap_or(("", path));
        let mut url = cache_state.url.clone();
        url.set_path(&format!("{subdir_path}/"));
        url
    };
    if &cached_subdir_url != subdir_url {
        tracing::warn!(
            "cache state refers to a different repodata.json url. Ignoring cached files..."
        );
        return ValidatedCacheState::InvalidOrMissing;
    }

    // Determine last modified date of the repodata.json file.
    let cache_last_modified = match json_metadata.modified() {
        Err(_) => {
            tracing::warn!(
                "could not determine last modified date of repodata.json file. Ignoring cached files..."
            );
            return ValidatedCacheState::Mismatched(cache_state);
        }
        Ok(last_modified) => last_modified,
    };

    // Make sure that the repodata state cache refers to the repodata that exists on
    // disk.
    //
    // Check the blake hash of the repodata.json file if we have a similar hash in
    // the state.
    if let Some(cached_hash) = cache_state.blake2_hash.as_ref() {
        match compute_file_digest::<Blake2b256>(&repo_data_json_path) {
            Err(e) => {
                tracing::warn!(
                    "could not compute BLAKE2 hash of repodata.json file: {e}. Ignoring cached files..."
                );
                return ValidatedCacheState::Mismatched(cache_state);
            }
            Ok(hash) => {
                if &hash != cached_hash {
                    tracing::warn!(
                        "BLAKE2 hash of repodata.json does not match cache state. Ignoring cached files..."
                    );
                    return ValidatedCacheState::InvalidOrMissing;
                }
            }
        }
    } else {
        // The state cache records the size and last modified date of the original file.
        // If those do not match, the repodata.json file has been modified.
        if json_metadata.len() != cache_state.cache_size
            || Some(cache_last_modified) != json_metadata.modified().ok()
        {
            tracing::warn!(
                "repodata cache state mismatches the existing repodatajson file. Ignoring cached files..."
            );
            return ValidatedCacheState::Mismatched(cache_state);
        }
    }

    // Determine the age of the cache
    let cache_age = match SystemTime::now().duration_since(
        cache_state
            .cache_last_validated
            .unwrap_or(cache_last_modified),
    ) {
        Ok(duration) => duration,
        Err(e) => {
            tracing::warn!("failed to determine cache age: {e}. Ignoring cached files...");
            return ValidatedCacheState::Mismatched(cache_state);
        }
    };

    match cache_freshness {
        CacheFreshness::AlwaysRevalidate => {
            return ValidatedCacheState::OutOfDate(cache_state);
        }
        CacheFreshness::Override(max_age) => {
            return if cache_age < max_age {
                ValidatedCacheState::UpToDate(cache_state)
            } else {
                ValidatedCacheState::OutOfDate(cache_state)
            };
        }
        CacheFreshness::HttpCacheControl => {}
    }

    // Parse the cache control header, and determine if the cache is out of date or
    // not.
    if let Some(cache_control) = cache_state.cache_headers.cache_control.as_deref() {
        match CacheControl::from_value(cache_control) {
            None => {
                tracing::warn!(
                    "could not parse cache_control from repodata cache state. Ignoring cached files..."
                );
                return ValidatedCacheState::Mismatched(cache_state);
            }
            Some(
                CacheControl { no_store: true, .. }
                | CacheControl {
                    cachability: Some(Cachability::NoCache),
                    ..
                },
            ) => {
                tracing::debug!("Cache-Control requires revalidation. Assuming out of date...");
                return ValidatedCacheState::OutOfDate(cache_state);
            }
            Some(CacheControl {
                max_age: Some(duration),
                ..
            }) => {
                if cache_age >= duration {
                    tracing::debug!(
                        "Cache is {} old but can at most be {} old. Assuming out of date...",
                        humantime::format_duration(cache_age),
                        humantime::format_duration(duration),
                    );
                    return ValidatedCacheState::OutOfDate(cache_state);
                }
            }
            Some(_) => {
                tracing::debug!(
                    "Unsupported cache-control value '{}'. Assuming out of date...",
                    cache_control
                );
                return ValidatedCacheState::OutOfDate(cache_state);
            }
        }
    } else {
        tracing::warn!(
            "previous cache state does not contain cache_control header. Assuming out of date..."
        );
        return ValidatedCacheState::OutOfDate(cache_state);
    }

    // Well then! If we get here, it means the cache must be up to date!
    ValidatedCacheState::UpToDate(cache_state)
}

#[cfg(test)]
mod test {
    use std::{
        future::IntoFuture,
        net::SocketAddr,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, SystemTime},
    };

    use assert_matches::assert_matches;
    use axum::{
        Router,
        body::Body,
        extract::State,
        http::{Method, Request, StatusCode},
        middleware,
        middleware::Next,
        response::{IntoResponse, Response},
        routing::get,
    };
    use bytes::Bytes;
    use fs_err::tokio as tokio_fs;
    use futures::{StreamExt, stream};
    use hex_literal::hex;
    use rattler_networking::{AuthenticationMiddleware, LazyClient};
    use reqwest::Client;
    use tempfile::TempDir;
    use tokio::{io::AsyncWriteExt, sync::Mutex};
    use tokio_util::io::ReaderStream;
    use tower_http::services::ServeDir;
    use url::Url;

    use crate::{
        DownloadReporter, Reporter,
        fetch::{
            CacheAction, CacheFreshness, FetchRepoDataError, RepoDataNotFoundError,
            cache::{CacheHeaders, RepoDataState},
            with_cache::{
                CacheResult, CachedRepoData, FetchRepoDataOptions, ValidatedCacheState,
                fetch_repo_data, validate_cached_state,
            },
        },
        utils::{Encoding, simple_channel_server::SimpleChannelServer},
    };

    async fn write_encoded(
        mut input: &[u8],
        destination: &Path,
        encoding: Encoding,
    ) -> Result<(), std::io::Error> {
        // Open the file for writing
        let mut file = tokio_fs::File::create(destination).await.unwrap();

        match encoding {
            Encoding::Passthrough => {
                tokio::io::copy(&mut input, &mut file).await?;
            }
            Encoding::GZip => {
                let mut encoder = async_compression::tokio::write::GzipEncoder::new(file);
                tokio::io::copy(&mut input, &mut encoder).await?;
                encoder.shutdown().await?;
            }
            Encoding::Bz2 => {
                let mut encoder = async_compression::tokio::write::BzEncoder::new(file);
                tokio::io::copy(&mut input, &mut encoder).await?;
                encoder.shutdown().await?;
            }
            Encoding::Zst => {
                let mut encoder = async_compression::tokio::write::ZstdEncoder::new(file);
                tokio::io::copy(&mut input, &mut encoder).await?;
                encoder.shutdown().await?;
            }
        }

        Ok(())
    }

    #[test]
    pub fn test_normalize_url() {
        assert_eq!(
            super::normalize_subdir_url(Url::parse("http://localhost/channels/empty").unwrap()),
            Url::parse("http://localhost/channels/empty/").unwrap(),
        );
        assert_eq!(
            super::normalize_subdir_url(Url::parse("http://localhost/channels/empty/").unwrap()),
            Url::parse("http://localhost/channels/empty/").unwrap(),
        );
    }

    fn validate_cache_with_cache_control(cache_control: &str) -> ValidatedCacheState {
        validate_cache(cache_control, CacheFreshness::HttpCacheControl)
    }

    fn validate_cache(cache_control: &str, cache_freshness: CacheFreshness) -> ValidatedCacheState {
        let cache_dir = TempDir::new().unwrap();
        let cache_key = "test-cache";
        let repo_data_path = cache_dir.path().join(format!("{cache_key}.json"));
        std::fs::write(&repo_data_path, "{}").unwrap();
        let metadata = std::fs::metadata(&repo_data_path).unwrap();
        let subdir_url = Url::parse("https://example.com/channel/linux-64/").unwrap();

        RepoDataState {
            url: subdir_url.join("repodata.json").unwrap(),
            cache_headers: CacheHeaders {
                etag: None,
                last_modified: None,
                cache_control: Some(cache_control.to_string()),
            },
            cache_last_modified: metadata.modified().unwrap(),
            cache_last_validated: Some(metadata.modified().unwrap()),
            cache_size: metadata.len(),
            blake2_hash: None,
            has_zst: None,
            has_bz2: None,
        }
        .to_path(&cache_dir.path().join(format!("{cache_key}.info.json")))
        .unwrap();

        validate_cached_state(cache_dir.path(), &subdir_url, cache_key, cache_freshness)
    }

    #[test]
    fn test_cache_control_max_age_does_not_require_public() {
        assert_matches!(
            validate_cache_with_cache_control("max-age=30, must-revalidate"),
            ValidatedCacheState::UpToDate(_)
        );
        assert_matches!(
            validate_cache_with_cache_control("private, max-age=30"),
            ValidatedCacheState::UpToDate(_)
        );
    }

    #[test]
    fn test_cache_freshness_overrides_http_headers() {
        assert_matches!(
            validate_cache(
                "no-cache",
                CacheFreshness::Override(Duration::from_secs(30))
            ),
            ValidatedCacheState::UpToDate(_)
        );
        assert_matches!(
            validate_cache("max-age=3600", CacheFreshness::AlwaysRevalidate),
            ValidatedCacheState::OutOfDate(_)
        );
        assert_matches!(
            validate_cache("max-age=3600", CacheFreshness::Override(Duration::ZERO)),
            ValidatedCacheState::OutOfDate(_)
        );
    }

    #[test]
    fn test_cache_control_revalidation_directives_are_not_fresh() {
        assert_matches!(
            validate_cache_with_cache_control("no-cache, max-age=30"),
            ValidatedCacheState::OutOfDate(_)
        );
        assert_matches!(
            validate_cache_with_cache_control("no-store, max-age=30"),
            ValidatedCacheState::OutOfDate(_)
        );
    }

    const FAKE_REPO_DATA: &str = r#"{
        "packages.conda": {
            "asttokens-2.2.1-pyhd8ed1ab_0.conda": {
                "arch": null,
                "build": "pyhd8ed1ab_0",
                "build_number": 0,
                "build_string": "pyhd8ed1ab_0",
                "constrains": [],
                "depends": [
                    "python >=3.5",
                    "six"
                ],
                "fn": "asttokens-2.2.1-pyhd8ed1ab_0.conda",
                "license": "Apache-2.0",
                "license_family": "Apache",
                "md5": "bf7f54dd0f25c3f06ecb82a07341841a",
                "name": "asttokens",
                "noarch": "python",
                "platform": null,
                "sha256": "7ed530efddd47a96c11197906b4008405b90e3bc2f4e0df722a36e0e6103fd9c",
                "size": 27831,
                "subdir": "noarch",
                "timestamp": 1670264089059,
                "track_features": "",
                "url": "https://conda.anaconda.org/conda-forge/noarch/asttokens-2.2.1-pyhd8ed1ab_0.conda",
                "version": "2.2.1"
            }
        }
    }
    "#;

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_fetch_repo_data() {
        // Create a directory with some repodata.
        let subdir_path = TempDir::new().unwrap();
        std::fs::write(subdir_path.path().join("repodata.json"), FAKE_REPO_DATA).unwrap();
        let server = SimpleChannelServer::new(subdir_path.path()).await;

        // Download the data from the channel with an empty cache.
        let cache_dir = TempDir::new().unwrap().keep();
        let result = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.clone(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            result.cache_state.blake2_hash.unwrap()[..],
            hex!("a1861e448e4a62b88dce47c95351bfbe7fc22451a73f89a09d782492540e0675")[..]
        );
        assert_eq!(
            std::fs::read_to_string(&result.repo_data_json_path).unwrap(),
            FAKE_REPO_DATA
        );

        // The cache may be shared, so it must respect the umask like
        // `File::create`.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            let reference = cache_dir.join("reference");
            std::fs::File::create(&reference).unwrap();
            assert_eq!(mode(&result.repo_data_json_path), mode(&reference));
        }
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_cache_works() {
        // Create a directory with some repodata.
        let subdir_path = TempDir::new().unwrap();
        std::fs::write(subdir_path.path().join("repodata.json"), FAKE_REPO_DATA).unwrap();
        let server = SimpleChannelServer::new(subdir_path.path()).await;

        // Download the data from the channel with an empty cache.
        let cache_dir = TempDir::new().unwrap();
        let CachedRepoData { cache_result, .. } = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.path().to_owned(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await
        .unwrap();

        assert_matches!(cache_result, CacheResult::CacheNotPresent);

        // Download the data from the channel with a filled cache.
        let CachedRepoData { cache_result, .. } = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.path().to_owned(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await
        .unwrap();

        assert_matches!(
            cache_result,
            CacheResult::CacheHit | CacheResult::CacheHitAfterFetch
        );

        // I know this is terrible but without the sleep rust is too blazingly fast and
        // the server doesn't think the file was actually updated.. This is
        // because the time send by the server has seconds precision.
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

        // Update the original repodata.json file
        std::fs::write(subdir_path.path().join("repodata.json"), FAKE_REPO_DATA).unwrap();

        // Download the data from the channel with a filled cache.
        let CachedRepoData { cache_result, .. } = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.keep(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await
        .unwrap();

        assert_matches!(cache_result, CacheResult::CacheOutdated);
    }

    /// Another process can use the cached file for a long time, because
    /// `SparseRepoData` keeps it memory mapped.
    #[cfg(feature = "sparse")]
    #[tokio::test]
    async fn outdated_cache_is_replaced_while_it_is_in_use() {
        const NEW_REPO_DATA: &str = r#"{"packages": {}}"#;

        let subdir_path = TempDir::new().unwrap();
        std::fs::write(subdir_path.path().join("repodata.json"), FAKE_REPO_DATA).unwrap();
        let server = SimpleChannelServer::new(subdir_path.path()).await;
        let cache_dir = TempDir::new().unwrap();
        let fetch = || {
            fetch_repo_data(
                server.url(),
                LazyClient::default(),
                cache_dir.path().to_owned(),
                FetchRepoDataOptions {
                    cache_action: crate::fetch::CacheAction::NoCache,
                    ..FetchRepoDataOptions::default()
                },
                None,
            )
        };

        let path = fetch().await.unwrap().repo_data_json_path;
        let in_use = crate::sparse::SparseRepoData::from_file(
            rattler_conda_types::Channel::from_url(server.url()),
            "noarch",
            &path,
            None,
        )
        .unwrap();

        std::fs::write(subdir_path.path().join("repodata.json"), NEW_REPO_DATA).unwrap();
        assert_eq!(fetch().await.unwrap().repo_data_json_path, path);

        assert_eq!(std::fs::read_to_string(&path).unwrap(), NEW_REPO_DATA);
        drop(in_use);
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    async fn revalidation_refreshes_the_override_ttl() {
        let subdir_path = TempDir::new().unwrap();
        std::fs::write(subdir_path.path().join("repodata.json"), FAKE_REPO_DATA).unwrap();
        let server = SimpleChannelServer::new(subdir_path.path()).await;
        let cache_dir = TempDir::new().unwrap();
        let fetch = |cache_freshness| {
            fetch_repo_data(
                server.url(),
                LazyClient::default(),
                cache_dir.path().to_owned(),
                FetchRepoDataOptions {
                    cache_freshness,
                    ..FetchRepoDataOptions::default()
                },
                None,
            )
        };
        let ttl = CacheFreshness::Override(Duration::from_secs(3600));

        let downloaded = fetch(CacheFreshness::default()).await.unwrap();
        let state_path = cache_dir.path().join(format!(
            "{}.info.json",
            downloaded
                .repo_data_json_path
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap()
        ));
        drop(downloaded);

        // Make the cache older than the TTL.
        let backdated = SystemTime::now() - Duration::from_secs(2 * 3600);
        RepoDataState {
            cache_last_validated: Some(backdated),
            ..RepoDataState::from_path(&state_path).unwrap()
        }
        .to_path(&state_path)
        .unwrap();

        let revalidated = fetch(ttl).await.unwrap();
        assert_matches!(revalidated.cache_result, CacheResult::CacheHitAfterFetch);
        drop(revalidated);
        let refreshed = RepoDataState::from_path(&state_path)
            .unwrap()
            .cache_last_validated
            .unwrap();
        assert!(refreshed > backdated + Duration::from_secs(3600));

        let cached = fetch(ttl).await.unwrap();
        assert_matches!(cached.cache_result, CacheResult::CacheHit);
    }

    /// Headers sent with a `304` replace the stored ones; others are kept.
    #[tokio::test]
    async fn not_modified_updates_cache_headers() {
        let app = Router::new().route(
            "/repodata.json",
            get(|headers: axum::http::HeaderMap| async move {
                if headers.contains_key("if-none-match") {
                    Response::builder()
                        .status(StatusCode::NOT_MODIFIED)
                        .header("Cache-Control", "max-age=600")
                        .body(Body::empty())
                        .unwrap()
                } else {
                    Response::builder()
                        .header("Cache-Control", "max-age=60")
                        .header("ETag", "\"v1\"")
                        .body(Body::from(FAKE_REPO_DATA))
                        .unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(axum::serve(listener, app).into_future());
        let cache_dir = TempDir::new().unwrap();
        let fetch = |cache_freshness| {
            fetch_repo_data(
                url.clone(),
                LazyClient::default(),
                cache_dir.path().to_owned(),
                FetchRepoDataOptions {
                    cache_freshness,
                    ..FetchRepoDataOptions::default()
                },
                None,
            )
        };

        fetch(CacheFreshness::default()).await.unwrap();
        let revalidated = fetch(CacheFreshness::AlwaysRevalidate).await.unwrap();
        assert_matches!(revalidated.cache_result, CacheResult::CacheHitAfterFetch);
        let headers = &revalidated.cache_state.cache_headers;
        assert_eq!(headers.cache_control.as_deref(), Some("max-age=600"));
        assert_eq!(headers.etag.as_deref(), Some("\"v1\""));
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_zst_works() {
        let subdir_path = TempDir::new().unwrap();
        write_encoded(
            FAKE_REPO_DATA.as_bytes(),
            &subdir_path.path().join("repodata.json.zst"),
            Encoding::Zst,
        )
        .await
        .unwrap();

        let server = SimpleChannelServer::new(subdir_path.path()).await;

        // Download the data from the channel with an empty cache.
        let cache_dir = TempDir::new().unwrap();
        let result = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.keep(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(result.repo_data_json_path).unwrap(),
            FAKE_REPO_DATA
        );
        assert_matches!(
            result.cache_state.has_zst, Some(super::Expiring {
                value, ..
            }) if value
        );
        assert_matches!(
            result.cache_state.has_bz2, Some(super::Expiring {
                value, ..
            }) if !value
        );
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_bz2_works() {
        let subdir_path = TempDir::new().unwrap();
        write_encoded(
            FAKE_REPO_DATA.as_bytes(),
            &subdir_path.path().join("repodata.json.bz2"),
            Encoding::Bz2,
        )
        .await
        .unwrap();

        let server = SimpleChannelServer::new(subdir_path.path()).await;

        // Download the data from the channel with an empty cache.
        let cache_dir = TempDir::new().unwrap();
        let result = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.keep(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(result.repo_data_json_path).unwrap(),
            FAKE_REPO_DATA
        );
        assert_matches!(
            result.cache_state.has_zst, Some(super::Expiring {
                value, ..
            }) if !value
        );
        assert_matches!(
            result.cache_state.has_bz2, Some(super::Expiring {
                value, ..
            }) if value
        );
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_bz2_404_falls_back_to_repodata_json() {
        let subdir_path = TempDir::new().unwrap();
        write_encoded(
            FAKE_REPO_DATA.as_bytes(),
            &subdir_path.path().join("repodata.json.bz2"),
            Encoding::Bz2,
        )
        .await
        .unwrap();

        let server = SimpleChannelServer::new(subdir_path.path()).await;
        let cache_dir = TempDir::new().unwrap();
        let options = FetchRepoDataOptions {
            zstd_enabled: false,
            ..FetchRepoDataOptions::default()
        };

        let result = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.path().to_owned(),
            options.clone(),
            None,
        )
        .await
        .unwrap();
        assert!(result.cache_state.url.path().ends_with("repodata.json.bz2"));
        drop(result);

        std::fs::remove_file(subdir_path.path().join("repodata.json.bz2")).unwrap();
        std::fs::write(subdir_path.path().join("repodata.json"), FAKE_REPO_DATA).unwrap();

        // Let the local HTTP cache entry expire while keeping the compressed variant
        // availability cache fresh.
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

        let result = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.keep(),
            options,
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(result.repo_data_json_path).unwrap(),
            FAKE_REPO_DATA
        );
        assert!(result.cache_state.url.path().ends_with("repodata.json"));
        assert_matches!(
            result.cache_state.has_bz2, Some(super::Expiring {
                value, ..
            }) if !value
        );
    }

    /// Serves a channel that has both `repodata.json` and `repodata.json.zst`,
    /// and that can be told to fail requests for the latter.
    struct ZstChannel {
        url: Url,
        /// When set, requests for `repodata.json.zst` return this status.
        zst_failure: Arc<Mutex<Option<StatusCode>>>,
        /// The number of `HEAD` requests received for `repodata.json.zst`.
        zst_probes: Arc<AtomicUsize>,
        cache_dir: TempDir,
        _subdir_path: TempDir,
    }

    impl ZstChannel {
        async fn new() -> Self {
            let subdir_path = TempDir::new().unwrap();
            std::fs::write(subdir_path.path().join("repodata.json"), FAKE_REPO_DATA).unwrap();
            write_encoded(
                FAKE_REPO_DATA.as_bytes(),
                &subdir_path.path().join("repodata.json.zst"),
                Encoding::Zst,
            )
            .await
            .unwrap();

            let zst_failure = Arc::new(Mutex::new(None::<StatusCode>));
            let zst_probes = Arc::new(AtomicUsize::new(0));
            let (failure, probes) = (zst_failure.clone(), zst_probes.clone());
            let app = Router::new()
                .fallback_service(ServeDir::new(subdir_path.path()))
                .layer(middleware::from_fn(
                    move |req: Request<Body>, next: Next| {
                        let (failure, probes) = (failure.clone(), probes.clone());
                        async move {
                            if req.uri().path().ends_with(".zst") {
                                if req.method() == Method::HEAD {
                                    probes.fetch_add(1, Ordering::SeqCst);
                                }
                                if let Some(status) = *failure.lock().await {
                                    return status.into_response();
                                }
                            }
                            next.run(req).await
                        }
                    },
                ));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
            tokio::spawn(axum::serve(listener, app).into_future());

            Self {
                url,
                zst_failure,
                zst_probes,
                cache_dir: TempDir::new().unwrap(),
                _subdir_path: subdir_path,
            }
        }

        /// Fetches the repodata, bypassing the freshness of cached repodata.
        /// Returns the name of the fetched file and the cached availability of
        /// the zst variant.
        async fn fetch(&self) -> (String, Option<bool>) {
            let result = fetch_repo_data(
                self.url.clone(),
                LazyClient::default(),
                self.cache_dir.path().to_owned(),
                FetchRepoDataOptions {
                    cache_freshness: CacheFreshness::AlwaysRevalidate,
                    bz2_enabled: false,
                    ..FetchRepoDataOptions::default()
                },
                None,
            )
            .await
            .unwrap();
            assert_eq!(
                std::fs::read_to_string(&result.repo_data_json_path).unwrap(),
                FAKE_REPO_DATA
            );
            (
                result.cache_state.url.path().to_owned(),
                result.cache_state.has_zst.map(|state| state.value),
            )
        }

        /// Makes the cached availability of the zst variant look older.
        fn age_zst_availability(&self, age: jiff::SignedDuration) {
            let state_path = std::fs::read_dir(self.cache_dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.to_string_lossy().ends_with(".info.json"))
                .unwrap();
            let mut state = RepoDataState::from_path(&state_path).unwrap();
            state.has_zst.as_mut().unwrap().last_checked = jiff::Timestamp::now() - age;
            state.to_path(&state_path).unwrap();
        }

        fn zst_probes(&self) -> usize {
            self.zst_probes.load(Ordering::SeqCst)
        }
    }

    /// Regression test for <https://github.com/conda/rattler/issues/3435>.
    #[tracing_test::traced_test]
    #[tokio::test]
    async fn test_variant_availability_is_cached_for_14_days() {
        for (failure, expected) in [
            (None, ("/repodata.json.zst".to_owned(), Some(true))),
            (
                Some(StatusCode::NOT_FOUND),
                ("/repodata.json".to_owned(), Some(false)),
            ),
        ] {
            let channel = ZstChannel::new().await;
            *channel.zst_failure.lock().await = failure;

            assert_eq!(channel.fetch().await, expected);
            assert_eq!(channel.zst_probes(), 1);

            channel.age_zst_availability(jiff::SignedDuration::from_hours(13 * 24));
            assert_eq!(channel.fetch().await, expected);
            assert_eq!(channel.zst_probes(), 1);

            channel.age_zst_availability(jiff::SignedDuration::from_hours(15 * 24));
            assert_eq!(channel.fetch().await, expected);
            assert_eq!(channel.zst_probes(), 2);
        }
    }

    /// Only a `404` proves that a variant does not exist. Any other failure may
    /// be temporary and must not disable the variant for later fetches.
    #[tracing_test::traced_test]
    #[tokio::test]
    async fn test_inconclusive_variant_probe_is_not_cached() {
        let channel = ZstChannel::new().await;
        *channel.zst_failure.lock().await = Some(StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(channel.fetch().await, ("/repodata.json".to_owned(), None));

        *channel.zst_failure.lock().await = None;
        assert_eq!(
            channel.fetch().await,
            ("/repodata.json.zst".to_owned(), Some(true))
        );
    }

    /// A variant that is cached as available is requested without a probe, so
    /// the request itself must fall back when the variant cannot be fetched.
    #[tracing_test::traced_test]
    #[tokio::test]
    async fn test_failing_cached_variant_falls_back_to_repodata_json() {
        let channel = ZstChannel::new().await;
        assert_eq!(
            channel.fetch().await,
            ("/repodata.json.zst".to_owned(), Some(true))
        );

        *channel.zst_failure.lock().await = Some(StatusCode::FORBIDDEN);
        assert_eq!(channel.fetch().await, ("/repodata.json".to_owned(), None));
        assert_eq!(channel.zst_probes(), 1);
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    async fn test_credentials_are_redacted_from_logs() {
        // Nothing listens on the port once the listener is dropped, so every
        // request fails and is logged.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!(
            "http://user:secret-password@{}/t/secret-token/channel/",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        drop(listener);

        for cache_action in [CacheAction::CacheOrFetch, CacheAction::UseCacheOnly] {
            let cache_dir = TempDir::new().unwrap();
            let result = fetch_repo_data(
                url.clone(),
                LazyClient::default(),
                cache_dir.path().to_owned(),
                FetchRepoDataOptions {
                    cache_action,
                    ..FetchRepoDataOptions::default()
                },
                None,
            )
            .await;
            assert!(result.is_err());
        }

        assert!(logs_contain("failed to perform HEAD request"));
        assert!(logs_contain("no usable repodata cache"));
        assert!(!logs_contain("secret-password"));
        assert!(!logs_contain("secret-token"));
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_zst_is_preferred() {
        let subdir_path = TempDir::new().unwrap();
        write_encoded(
            FAKE_REPO_DATA.as_bytes(),
            &subdir_path.path().join("repodata.json.bz2"),
            Encoding::Bz2,
        )
        .await
        .unwrap();
        write_encoded(
            FAKE_REPO_DATA.as_bytes(),
            &subdir_path.path().join("repodata.json.zst"),
            Encoding::Zst,
        )
        .await
        .unwrap();

        let server = SimpleChannelServer::new(subdir_path.path()).await;

        // Download the data from the channel with an empty cache.
        let cache_dir = TempDir::new().unwrap();
        let result = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.keep(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(result.repo_data_json_path).unwrap(),
            FAKE_REPO_DATA
        );
        assert!(result.cache_state.url.path().ends_with("repodata.json.zst"));
        assert_matches!(
            result.cache_state.has_zst, Some(super::Expiring {
                value, ..
            }) if value
        );
        assert_matches!(
            result.cache_state.has_bz2, Some(super::Expiring {
                value, ..
            }) if value
        );
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_gzip_transfer_encoding() {
        // Create a directory with some repodata.
        let subdir_path = TempDir::new().unwrap();
        write_encoded(
            FAKE_REPO_DATA.as_ref(),
            &subdir_path.path().join("repodata.json.gz"),
            Encoding::GZip,
        )
        .await
        .unwrap();

        // The server is configured in such a way that if file `a` is requested but a
        // file called `a.gz` is available it will stream the `a.gz` file and
        // report that its a `gzip` encoded stream.
        let server = SimpleChannelServer::new(subdir_path.path()).await;

        // Download the data from the channel
        let cache_dir = TempDir::new().unwrap();

        let client = Client::builder().no_gzip().build().unwrap();
        let authenticated_client = reqwest_middleware::ClientBuilder::new(client)
            .with_arc(Arc::new(
                AuthenticationMiddleware::from_env_and_defaults().unwrap(),
            ))
            .build();

        let result = fetch_repo_data(
            server.url(),
            authenticated_client.into(),
            cache_dir.keep(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(result.repo_data_json_path).unwrap(),
            FAKE_REPO_DATA
        );
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_progress() {
        // Create a directory with some repodata.
        let subdir_path = TempDir::new().unwrap();
        std::fs::write(subdir_path.path().join("repodata.json"), FAKE_REPO_DATA).unwrap();
        let server = SimpleChannelServer::new(subdir_path.path()).await;

        struct BasicReporter {
            last_download_progress: AtomicUsize,
        }

        impl Reporter for BasicReporter {
            fn download_reporter(&self) -> Option<&dyn DownloadReporter> {
                Some(self)
            }
        }

        impl DownloadReporter for BasicReporter {
            fn on_download_progress(
                &self,
                _url: &Url,
                _index: usize,
                bytes_downloaded: usize,
                total_bytes: Option<usize>,
            ) {
                self.last_download_progress
                    .store(bytes_downloaded, Ordering::SeqCst);
                assert_eq!(total_bytes, Some(1110));
            }
        }

        let reporter = Arc::new(BasicReporter {
            last_download_progress: AtomicUsize::new(0),
        });

        // Download the data from the channel with an empty cache.
        let cache_dir = TempDir::new().unwrap();
        let _result = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.keep(),
            FetchRepoDataOptions::default(),
            Some(reporter.clone()),
        )
        .await
        .unwrap();

        assert_eq!(reporter.last_download_progress.load(Ordering::SeqCst), 1110);
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_repodata_not_found() {
        // Create a directory with some repodata.
        let subdir_path = TempDir::new().unwrap();
        // Don't add repodata to the channel.

        // Download the "data" from the local file-based channel.
        let cache_dir = TempDir::new().unwrap();
        let result = fetch_repo_data(
            Url::parse(format!("file://{}", subdir_path.path().to_str().unwrap()).as_str())
                .unwrap(),
            LazyClient::default(),
            cache_dir.keep(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await;

        assert!(result.is_err());
        assert!(matches!(
            result,
            Err(FetchRepoDataError::NotFound(
                RepoDataNotFoundError::FileSystemError(_)
            ))
        ));

        // Start a server to test the http error
        let server = SimpleChannelServer::new(subdir_path.path()).await;

        // Download the "data" from the channel.
        let cache_dir = TempDir::new().unwrap();
        let result = fetch_repo_data(
            server.url(),
            LazyClient::default(),
            cache_dir.keep(),
            FetchRepoDataOptions::default(),
            None,
        )
        .await;

        assert!(result.is_err());
        assert!(matches!(
            result,
            Err(FetchRepoDataError::NotFound(
                RepoDataNotFoundError::HttpError(_)
            ))
        ));
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    async fn test_flaky_package_cache() {
        fn get_test_data_dir() -> PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data")
        }

        async fn redirect_to_prefix(
            axum::extract::Path((file,)): axum::extract::Path<(String,)>,
        ) -> impl IntoResponse {
            let path = get_test_data_dir()
                .join("channels/pytorch/linux-64/")
                .join(file);
            if !path.exists() {
                return Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::empty())
                    .unwrap();
            }
            let file = tokio::fs::File::open(path).await.unwrap();
            let body = Body::from_stream(ReaderStream::new(file));
            Response::builder()
                .status(StatusCode::OK)
                .body(body)
                .unwrap()
        }

        /// A helper middleware function that fails the first two requests.
        #[allow(clippy::type_complexity)]
        async fn fail_with_half_package(
            State((count, bytes)): State<(Arc<Mutex<i32>>, Arc<Mutex<usize>>)>,
            req: Request<Body>,
            next: Next,
        ) -> Result<Response, StatusCode> {
            let count = {
                let mut count = count.lock().await;
                *count += 1;
                *count
            };

            println!("Running middleware for request #{count} for {}", req.uri());
            let response = next.run(req).await;

            if count < 2 {
                println!("Cutting response body in half");
                let body = response.into_body();
                let mut body = body.into_data_stream();
                let mut buffer = Vec::new();
                while let Some(Ok(chunk)) = body.next().await {
                    buffer.extend(chunk);
                }

                let byte_count = *bytes.lock().await;
                let bytes = buffer.into_iter().take(byte_count).collect::<Vec<u8>>();
                // Create a stream that ends prematurely
                let stream = stream::iter(vec![
                    Ok(bytes.into_iter().collect::<Bytes>()),
                    Err(std::io::Error::other("premature close")),
                    // The stream ends after sending partial data, simulating a premature close
                ]);
                let body = Body::from_stream(stream);
                return Ok(Response::new(body));
            }

            Ok(response)
        }

        let request_count = Arc::new(Mutex::new(0));
        let router = Router::new()
            .route("/{file}", get(redirect_to_prefix))
            .layer(middleware::from_fn_with_state(
                (request_count.clone(), Arc::new(Mutex::new(1024 * 1024))),
                fail_with_half_package,
            ));

        // Construct the server that will listen on localhost but with a *random port*.
        // The random port is very important because it enables creating
        // multiple instances at the same time. We need this to be able to run
        // tests in parallel.
        let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let service = router.into_make_service();
        tokio::spawn(axum::serve(listener, service).into_future());

        let server_url = Url::parse(&format!("http://localhost:{}", addr.port())).unwrap();

        let cache_dir = TempDir::new().unwrap();
        let result = fetch_repo_data(
            server_url,
            LazyClient::default(),
            cache_dir.path().into(),
            FetchRepoDataOptions {
                bz2_enabled: false,
                zstd_enabled: false,
                ..FetchRepoDataOptions::default()
            },
            None,
        )
        .await;

        // Unwrap the result because at this point we should have a valid result.
        result.unwrap();

        assert_eq!(
            *request_count.lock().await,
            2,
            "there must have been exactly two requests"
        );
    }

    /// Regression test for <https://github.com/conda/rattler/issues/1952>.
    ///
    /// On Windows, memory-mapped files cannot be deleted unless they were
    /// opened with `FILE_SHARE_DELETE`.  `SparseRepoData::from_file` sets
    /// that flag.  This verifies the file can be deleted while mapped.
    #[test]
    #[cfg(feature = "sparse")]
    fn test_can_delete_mmap_opened_via_sparse_repodata() {
        use rattler_conda_types::{Channel, ChannelConfig};

        let temp = TempDir::new().unwrap();
        let json_path = temp.path().join("repodata.json");
        std::fs::write(
            &json_path,
            r#"{"info":{"subdir":"noarch"},"packages":{},"packages.conda":{}}"#,
        )
        .unwrap();

        let channel_config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());
        let channel = Channel::from_str("test", &channel_config).unwrap();

        let _sparse =
            crate::sparse::SparseRepoData::from_file(channel, "noarch", &json_path, None).unwrap();

        // Must succeed even while the file is memory-mapped.
        std::fs::remove_file(&json_path)
            .expect("should be able to delete a file opened with FILE_SHARE_DELETE");
    }
}
