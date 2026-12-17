use std::{path::Path, str::FromStr, sync::Arc, time::SystemTime};

use super::{REPODATA_SHARDS_FILENAME, SHARDS_CACHE_SUFFIX, ShardedRepodata};
use crate::{
    GatewayError, Reporter,
    fetch::{CacheAction, CacheFreshness},
    gateway::{
        error::SubdirNotFoundError,
        sharded_subdir::{decode_zst_bytes_async, is_missing_sharded_repodata_status},
    },
    reporter::{DownloadProgressGuard, ResponseReporterExt},
    utils::url_to_cache_filename,
};
use async_fd_lock::{LockWrite, RwLockWriteGuard};
use bytes::Bytes;
use fs_err::tokio as tokio_fs;
use futures::{TryFutureExt, future::OptionFuture};
use http::{HeaderMap, Method, Uri};
use http_cache_semantics::{AfterResponse, BeforeRequest, CachePolicy, RequestLike};
use rattler_conda_types::Channel;
use rattler_networking::LazyClient;
use rattler_redaction::Redact;
use reqwest::Response;
use serde::{Deserialize, Serialize};
use simple_spawn_blocking::tokio::run_blocking_task;
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader, BufWriter},
};
use url::Url;

/// Creates a `SubdirNotFoundError` for when sharded repodata is not available.
fn create_subdir_not_found_error(channel_base_url: &Url) -> GatewayError {
    GatewayError::SubdirNotFoundError(Box::new(SubdirNotFoundError {
        channel: Channel::from_url(channel_base_url.clone()),
        subdir: channel_base_url
            .path_segments()
            .and_then(|mut s| s.next_back())
            .unwrap_or("unknown")
            .to_string(),
        source: std::io::Error::new(std::io::ErrorKind::NotFound, "sharded repodata not found")
            .into(),
    }))
}

// Fetches the shard index from the url or read it from the cache.
pub async fn fetch_index(
    client: LazyClient,
    channel_base_url: &Url,
    cache_dir: &Path,
    cache_action: CacheAction,
    cache_freshness: CacheFreshness,
    concurrent_requests_semaphore: Option<Arc<tokio::sync::Semaphore>>,
    reporter: Option<&dyn Reporter>,
) -> Result<ShardedRepodata, GatewayError> {
    async fn from_response(
        mut cache_file: RwLockWriteGuard<File>,
        cache_path: &Path,
        policy: CachePolicy,
        response: Response,
        download: DownloadProgressGuard<'_>,
        permit: Option<tokio::sync::SemaphorePermit<'_>>,
    ) -> Result<ShardedRepodata, GatewayError> {
        let response = response.error_for_status()?;
        if !response.status().is_success() {
            let mut url = response.url().clone().redact();
            url.set_query(None);
            url.set_fragment(None);
            let status = response.status();
            let body = response.text().await.ok();
            return Err(GatewayError::ReqwestMiddlewareError(anyhow::format_err!(
                "received unexpected status code ({}) when fetching {}.\n\nBody:\n{}",
                status,
                url,
                body.as_deref().unwrap_or("<failed to get body>")
            )));
        }

        // Read the bytes of the response
        let response_url = response.url().clone();
        let bytes = response.bytes_with_progress(download.reporter()).await?;

        download.finish(&response_url);

        // Decompress the bytes
        let decoded_bytes = Bytes::from(decode_zst_bytes_async(bytes, response_url.clone()).await?);

        // The response is in, so we can drop the permit
        drop(permit);

        // Write the cache to disk if the policy allows it.
        let cache_fut =
            write_shard_index_cache(cache_file.inner_mut(), policy, decoded_bytes.clone())
                .map_ok(Some)
                .map_err(|e| {
                    GatewayError::IoError(
                        format!(
                            "failed to create temporary file to cache shard index to {}",
                            cache_path.display()
                        ),
                        e,
                    )
                });

        // Parse the bytes
        let parse_fut = run_blocking_task(move || {
            rmp_serde::from_slice(&decoded_bytes)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
                .map_err(|e| {
                    GatewayError::IoError(
                        format!("failed to parse shard index from {response_url}"),
                        e,
                    )
                })
        });

        // Parse and write the file to disk concurrently
        let (_, sharded_index) = tokio::try_join!(cache_fut, parse_fut)?;

        Ok(sharded_index)
    }

    // Fetch the sharded repodata from the remote server
    let canonical_shards_url = channel_base_url
        .join(REPODATA_SHARDS_FILENAME)
        .expect("invalid shard base url");

    let cache_file_name = format!(
        "{}{}",
        url_to_cache_filename(&canonical_shards_url),
        SHARDS_CACHE_SUFFIX
    );
    let cache_path = cache_dir.join(cache_file_name);

    // Make sure the cache directory exists
    if let Some(parent) = cache_path.parent() {
        tokio_fs::create_dir_all(parent).await.map_err(|err| {
            GatewayError::IoError(format!("failed to create '{}'", parent.display()), err)
        })?;
    }

    // Open and lock the cache file
    let cache_file = tokio::fs::OpenOptions::new()
        .write(true)
        .read(true)
        .truncate(false)
        .create(true)
        .open(&cache_path)
        .await
        .map_err(|err| {
            GatewayError::IoError(format!("failed to open '{}'", cache_path.display()), err)
        })?;

    // Acquire a lock on the file.
    let cache_lock = cache_file.lock_write().await.map_err(|err| {
        GatewayError::IoError(
            format!("failed to lock '{}'", cache_path.display()),
            err.error,
        )
    })?;
    let mut cache_reader = BufReader::new(cache_lock);

    let canonical_request = SimpleRequest::get(&canonical_shards_url);

    // Try reading the cached file
    if cache_action != CacheAction::NoCache
        && let Ok(cache_header) = read_cached_index(&mut cache_reader).await
    {
        // If we are in cache-only mode we can't fetch the index from the server
        if cache_action == CacheAction::ForceCacheOnly {
            if cache_header.not_found {
                return Err(create_subdir_not_found_error(channel_base_url));
            }
            if let Ok(shard_index) = read_shard_index_from_reader(&mut cache_reader).await {
                tracing::debug!("using locally cached shard index for {channel_base_url}");
                return Ok(shard_index);
            }
        } else {
            let now = SystemTime::now();
            let override_is_fresh = match cache_freshness {
                // Measured from the last time the cache file was written (on a
                // download, a `304` or a 404) rather than from `CachePolicy::age`,
                // which also counts the server's `Age` header. A modification time
                // in the future is treated as stale.
                CacheFreshness::Override(max_age) => tokio_fs::metadata(&cache_path)
                    .await
                    .and_then(|metadata| metadata.modified())
                    .ok()
                    .and_then(|modified| now.duration_since(modified).ok())
                    .is_some_and(|age| age < max_age),
                CacheFreshness::AlwaysRevalidate | CacheFreshness::HttpCacheControl => false,
            };
            let mut revalidation_request = SimpleRequest::get(&canonical_shards_url);
            if matches!(
                cache_freshness,
                CacheFreshness::AlwaysRevalidate | CacheFreshness::Override(_)
            ) {
                revalidation_request.headers.insert(
                    http::header::CACHE_CONTROL,
                    http::HeaderValue::from_static("no-cache"),
                );
            }
            let before_request = if override_is_fresh {
                None
            } else {
                Some(
                    cache_header
                        .policy
                        .before_request(&revalidation_request, now),
                )
            };
            match before_request {
                None | Some(BeforeRequest::Fresh(_)) => {
                    if cache_header.not_found {
                        tracing::debug!(
                            "cached not-available response for sharded index at {channel_base_url}"
                        );
                        return Err(create_subdir_not_found_error(channel_base_url));
                    }
                    if let Ok(shard_index) = read_shard_index_from_reader(&mut cache_reader).await {
                        tracing::debug!("shard index cache hit");
                        return Ok(shard_index);
                    }
                }
                Some(BeforeRequest::Stale {
                    request: state_request,
                    ..
                }) => {
                    if cache_action == CacheAction::UseCacheOnly {
                        // Cache-only and what we have may not be used, so this
                        // subdir has no sharded index we can read. The caller
                        // falls back to `repodata.json`.
                        return Err(GatewayError::ShardedIndexNotCached(
                            channel_base_url.clone().redact(),
                        ));
                    }

                    // Determine the actual URL to use for the request
                    let shards_url = channel_base_url
                        .join(REPODATA_SHARDS_FILENAME)
                        .expect("invalid shard base url");

                    // Construct the actual request that we will send. The
                    // `no-cache` above only marks the cached index as stale; it
                    // is not sent, like for `repodata.json`.
                    let mut headers = state_request.headers().clone();
                    headers.remove(http::header::CACHE_CONTROL);
                    let request = client
                        .client()
                        .get(shards_url.clone())
                        .headers(headers)
                        .build()
                        .expect("failed to build request for shard index");

                    // Acquire a permit to do a request
                    let request_permit = OptionFuture::from(
                        concurrent_requests_semaphore
                            .as_deref()
                            .map(tokio::sync::Semaphore::acquire),
                    )
                    .await
                    .transpose()
                    .expect("failed to acquire semaphore permit");

                    // Send the request
                    let download = DownloadProgressGuard::start(
                        reporter.and_then(Reporter::download_reporter),
                        &shards_url,
                    );
                    let response = match client.client().execute(request).await {
                        Ok(response) => response,
                        Err(err) if cache_header.not_found => {
                            // The server can't be reached to check the cached
                            // not-available response again, so keep using it.
                            tracing::debug!(
                                "failed to check the cached not-available response for sharded index at {channel_base_url}: {err}"
                            );
                            return Err(create_subdir_not_found_error(channel_base_url));
                        }
                        Err(err) => return Err(err.into()),
                    };

                    // Check if the resource was not found (404) or not
                    // implemented (501). Treat 501 the same as 404 so we
                    // fall back to repodata.json when a server does not
                    // support sharded repodata.
                    if is_missing_sharded_repodata_status(response.status()) {
                        tracing::debug!(
                            "sharded index unavailable ({}) at {channel_base_url}, caching this result",
                            response.status()
                        );

                        // Cache the not-available response
                        let policy = CachePolicy::new(&canonical_request, &response);
                        write_not_found_cache(cache_reader.into_inner().inner_mut(), policy)
                            .await
                            .map_err(|e| {
                                GatewayError::IoError(
                                    format!(
                                        "failed to write not-found cache for shard index to {}",
                                        cache_path.display()
                                    ),
                                    e,
                                )
                            })?;

                        download.finish(response.url());

                        // Return SubdirNotFoundError to trigger fallback
                        return Err(create_subdir_not_found_error(channel_base_url));
                    }

                    match cache_header.policy.after_response(
                        &state_request,
                        &response,
                        SystemTime::now(),
                    ) {
                        AfterResponse::NotModified(policy, _) => {
                            download.finish(response.url());

                            if cache_header.not_found {
                                // Still unavailable. Store the refreshed caching headers so
                                // the marker stays fresh for as long as the server allows.
                                write_not_found_cache(cache_reader.get_mut().inner_mut(), policy)
                                    .await
                                    .map_err(|e| {
                                        GatewayError::IoError(
                                            format!(
                                                "failed to update not-found cache for shard index at {}",
                                                cache_path.display()
                                            ),
                                            e,
                                        )
                                    })?;
                                return Err(create_subdir_not_found_error(channel_base_url));
                            }

                            match read_shard_index_with_bytes(&mut cache_reader).await {
                                Ok((shard_index, bytes)) => {
                                    // The 304 carries refreshed caching headers. Store them
                                    // with the cached body so later loads treat the index as
                                    // fresh instead of revalidating it again.
                                    write_shard_index_cache(
                                        cache_reader.get_mut().inner_mut(),
                                        policy,
                                        bytes,
                                    )
                                    .await
                                    .map_err(|e| {
                                        GatewayError::IoError(
                                            format!(
                                                "failed to update shard index cache at {}",
                                                cache_path.display()
                                            ),
                                            e,
                                        )
                                    })?;
                                    tracing::debug!("shard index cache was not modified");
                                    return Ok(shard_index);
                                }
                                Err(error) => {
                                    tracing::warn!(
                                        %error,
                                        "the cached shard index is corrupted, fetching it again"
                                    );
                                }
                            }
                        }
                        AfterResponse::Modified(policy, _) => {
                            // Close the old file so we can create a new one.
                            tracing::debug!("shard index cache has become stale");
                            return from_response(
                                cache_reader.into_inner(),
                                &cache_path,
                                policy,
                                response,
                                download,
                                request_permit,
                            )
                            .await;
                        }
                    }
                }
            }
        }
    }

    if cache_action == CacheAction::ForceCacheOnly {
        return Err(GatewayError::ShardedIndexNotCached(
            channel_base_url.clone().redact(),
        ));
    }

    tracing::debug!("fetching fresh shard index");

    // Determine the actual URL to use for the request
    let shards_url = channel_base_url
        .join(REPODATA_SHARDS_FILENAME)
        .expect("invalid shard base url");

    // Construct the actual request that we will send
    let request = client
        .client()
        .get(shards_url.clone())
        .build()
        .expect("failed to build request for shard index");

    // Acquire a permit to do a request
    let request_permit = OptionFuture::from(
        concurrent_requests_semaphore
            .as_deref()
            .map(tokio::sync::Semaphore::acquire),
    )
    .await
    .transpose()
    .expect("failed to acquire semaphore permit");

    // Do a fresh requests
    let download =
        DownloadProgressGuard::start(reporter.and_then(Reporter::download_reporter), &shards_url);
    let response = client
        .client()
        .execute(
            request
                .try_clone()
                .expect("failed to clone initial request"),
        )
        .await?;

    // Check if the resource was not found (404) or not implemented (501).
    // Treat 501 the same as 404 so we fall back to repodata.json when a
    // server does not support sharded repodata.
    if is_missing_sharded_repodata_status(response.status()) {
        tracing::debug!(
            "sharded index unavailable ({}) at {channel_base_url}, caching this result",
            response.status()
        );

        // Cache the not-available response
        let policy = CachePolicy::new(&canonical_request, &response);
        write_not_found_cache(cache_reader.into_inner().inner_mut(), policy)
            .await
            .map_err(|e| {
                GatewayError::IoError(
                    format!(
                        "failed to write not-found cache for shard index to {}",
                        cache_path.display()
                    ),
                    e,
                )
            })?;

        // Return SubdirNotFoundError to trigger fallback
        return Err(create_subdir_not_found_error(channel_base_url));
    }

    let policy = CachePolicy::new(&canonical_request, &response);
    from_response(
        cache_reader.into_inner(),
        &cache_path,
        policy,
        response,
        download,
        request_permit,
    )
    .await
}

/// Magic number that identifies the cache file format.
const MAGIC_NUMBER: &[u8] = b"SHARD-CACHE-V1";

/// Writes cache data to disk with the given header and optional body.
///
/// Every write must update the modification time of the file: an overridden
/// TTL ([`CacheFreshness::Override`]) is measured from it.
async fn write_cache(
    cache_file: &mut File,
    cache_header: CacheHeader,
    body: Option<&[u8]>,
) -> std::io::Result<()> {
    let encoded_header =
        rmp_serde::encode::to_vec(&cache_header).expect("failed to encode cache header");

    // Move to the start of the file
    cache_file.rewind().await?;

    // Write the cache to disk
    let mut writer = BufWriter::new(cache_file);
    writer.write_all(MAGIC_NUMBER).await?;
    writer
        .write_all(&(encoded_header.len() as u32).to_le_bytes())
        .await?;
    writer.write_all(&encoded_header).await?;

    // Write body if present
    if let Some(body_bytes) = body {
        writer.write_all(body_bytes).await?;
    }

    writer.flush().await?;

    // Truncate the file to the correct size
    let cache_file = writer.into_inner();
    let len = cache_file.stream_position().await?;
    cache_file.set_len(len).await?;

    Ok(())
}

/// Writes the shard index cache to disk.
pub async fn write_shard_index_cache(
    cache_file: &mut File,
    policy: CachePolicy,
    decoded_bytes: Bytes,
) -> std::io::Result<()> {
    write_cache(
        cache_file,
        CacheHeader {
            policy,
            not_found: false,
        },
        Some(decoded_bytes.as_ref()),
    )
    .await
}

/// Writes a not-available marker (404 or 501) to the cache file.
async fn write_not_found_cache(cache_file: &mut File, policy: CachePolicy) -> std::io::Result<()> {
    write_cache(
        cache_file,
        CacheHeader {
            policy,
            not_found: true,
        },
        None,
    )
    .await
}

/// Read the shard index from a reader and deserialize it.
pub async fn read_shard_index_from_reader<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Result<ShardedRepodata, GatewayError> {
    Ok(read_shard_index_with_bytes(reader).await?.0)
}

/// Reads the shard index from a reader and deserializes it, also returning the
/// raw bytes so the caller can write them back to the cache.
async fn read_shard_index_with_bytes<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Result<(ShardedRepodata, Bytes), GatewayError> {
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| GatewayError::IoError("failed to read shard index buffer".to_string(), e))?;
    let bytes = Bytes::from(bytes);
    Ok((parse_shard_index(bytes.clone()).await?, bytes))
}

/// Deserializes a decoded (decompressed) shard index.
async fn parse_shard_index(bytes: Bytes) -> Result<ShardedRepodata, GatewayError> {
    run_blocking_task(move || {
        rmp_serde::from_slice(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
            .map_err(|e| GatewayError::IoError("failed to parse shard index".to_string(), e))
    })
    .await
}

/// Cache information stored at the start of the cache file.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct CacheHeader {
    pub policy: CachePolicy,
    /// Indicates whether the resource was reported as unavailable (404 Not
    /// Found or 501 Not Implemented) by the remote.
    #[serde(default)]
    pub not_found: bool,
}

/// Try reading the cache file from disk.
async fn read_cached_index<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> std::io::Result<CacheHeader> {
    // Read the magic from the file
    let mut magic_number = [0; MAGIC_NUMBER.len()];
    reader.read_exact(&mut magic_number).await?;
    if magic_number != MAGIC_NUMBER {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid magic number",
        ));
    }

    // Read the length of the header
    let header_length = reader.read_u32_le().await? as usize;

    // Read the header from the file
    let mut header_bytes = vec![0; header_length];
    reader.read_exact(&mut header_bytes).await?;

    // Deserialize the header
    let cache_header = rmp_serde::from_slice::<CacheHeader>(&header_bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;

    Ok(cache_header)
}

/// Sets the modification time of a cached shard index, which is when an
/// overridden TTL considers it last validated.
#[cfg(test)]
pub(crate) fn set_cached_index_modified(cache_path: &Path, modified: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(cache_path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
}

/// A helper struct to make it easier to construct something that implements
/// [`RequestLike`].
pub struct SimpleRequest {
    uri: Uri,
    method: Method,
    headers: HeaderMap,
}

impl SimpleRequest {
    pub fn get(url: &Url) -> Self {
        Self {
            uri: Uri::from_str(url.as_str()).expect("failed to convert Url to Uri"),
            method: Method::GET,
            headers: HeaderMap::default(),
        }
    }
}

impl RequestLike for SimpleRequest {
    fn method(&self) -> &Method {
        &self.method
    }

    fn uri(&self) -> Uri {
        self.uri.clone()
    }

    fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    fn is_same_uri(&self, other: &Uri) -> bool {
        &self.uri() == other
    }
}
