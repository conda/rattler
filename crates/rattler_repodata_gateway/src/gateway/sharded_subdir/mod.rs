use std::borrow::Cow;
use std::fmt::{Display, Write};
use std::io;
use std::sync::Arc;

use cfg_if::cfg_if;
use http::StatusCode;
use rattler_conda_types::{
    ChannelUrl, PackageName, PackageRecord, RepoDataRecord, Shard, UrlOrPath, WhlPackageRecord,
    package::{CondaArchiveType, DistArchiveIdentifier, DistArchiveType, WheelArchiveType},
};
use rattler_digest::{HashingReader, Sha256, Sha256Hash};
use rattler_redaction::Redact;
use url::Url;

use crate::{
    GatewayError, ShardHashMismatchError, fetch::FetchRepoDataError,
    gateway::subdir::FetchedPackage, sparse::RemovedPackage,
};

/// Returns `true` if the HTTP status indicates that the server does not expose
/// sharded repodata. We treat 404 (Not Found) and 501 (Not Implemented) the
/// same: the resource is unavailable and we should fall back to repodata.json.
pub(super) fn is_missing_sharded_repodata_status(status: StatusCode) -> bool {
    status == StatusCode::NOT_FOUND || status == StatusCode::NOT_IMPLEMENTED
}

cfg_if! {
    if #[cfg(target_arch = "wasm32")] {
        mod wasm;
        pub use wasm::ShardedSubdir;
    } else {
        mod tokio;
        pub use tokio::{ShardCachePolicy, ShardedSubdir};
        // Re-exported for use in tests
        #[cfg(test)]
        pub(crate) use tokio::{REPODATA_SHARDS_FILENAME, SHARDS_CACHE_SUFFIX};
    }
}

/// Returns the URL with a trailing slash if it doesn't already have one.
fn add_trailing_slash(url: &Url) -> Cow<'_, Url> {
    let path = url.path();
    if path.ends_with('/') {
        Cow::Borrowed(url)
    } else {
        let mut url = url.clone();
        url.set_path(&format!("{path}/"));
        Cow::Owned(url)
    }
}

/// Decompresses the `len` zstd bytes `reader` yields, downloaded from `url`.
fn decode_zst_reader(
    reader: impl io::Read,
    len: usize,
    url: &Url,
) -> Result<Vec<u8>, GatewayError> {
    // Check for empty response which indicates a misconfigured server
    if len == 0 {
        return Err(GatewayError::IoError(
            format!(
                "failed to decode zstd shard from '{}': received empty response (0 bytes). \
                This usually indicates a misconfigured server.",
                url.clone().redact()
            ),
            io::Error::new(io::ErrorKind::UnexpectedEof, "empty response"),
        ));
    }

    zstd::decode_all(reader).map_err(|err| {
        GatewayError::IoError(
            format!(
                "failed to decode zstd shard from '{}' ({len} bytes received). \
                The server may have returned invalid or truncated data.",
                url.clone().redact(),
            ),
            err,
        )
    })
}

async fn decode_zst_bytes_async<R: AsRef<[u8]> + Send + 'static>(
    bytes: R,
    url: Url,
) -> Result<Vec<u8>, GatewayError> {
    let decode = move || {
        let bytes = bytes.as_ref();
        decode_zst_reader(bytes, bytes.len(), &url)
    };

    #[cfg(target_arch = "wasm32")]
    return decode();

    #[cfg(not(target_arch = "wasm32"))]
    simple_spawn_blocking::tokio::run_blocking_task(decode).await
}

/// Decompresses a shard downloaded from `url` and checks that its compressed
/// bytes hash to `expected_sha256`, the hash the shard index lists for it. The
/// hash is computed while decoding.
///
/// Shards are cached by that hash in a cache shared by all channels, so a
/// shard whose bytes do not match is rejected, whether or not it decodes,
/// before it can be parsed or cached.
async fn decode_verified_shard_async<R: AsRef<[u8]> + Send + 'static>(
    bytes: R,
    expected_sha256: Sha256Hash,
    url: Url,
) -> Result<Vec<u8>, GatewayError> {
    let decode = move || {
        let bytes = bytes.as_ref();
        let mut reader = HashingReader::<_, Sha256>::new(bytes);
        let decoded = decode_zst_reader(&mut reader, bytes.len(), &url);

        // The decoder may stop before the end of the input, after a failure or
        // a final frame; the hash covers every byte.
        io::copy(&mut reader, &mut io::sink()).map_err(|err| {
            GatewayError::IoError(
                format!("failed to hash shard from '{}'", url.clone().redact()),
                err,
            )
        })?;
        let (_, actual_sha256) = reader.finalize();
        if actual_sha256 != expected_sha256 {
            return Err(Box::new(ShardHashMismatchError {
                url: url.redact(),
                expected: expected_sha256,
                actual: actual_sha256,
            })
            .into());
        }

        decoded
    };

    #[cfg(target_arch = "wasm32")]
    return decode();

    #[cfg(not(target_arch = "wasm32"))]
    simple_spawn_blocking::tokio::run_blocking_task(decode).await
}

/// Parses the records of `package_name` from a shard. Removed packages are
/// dropped, and a file that is listed both in a legacy map and in `v3` is
/// described by its `v3` entry. The records of every bucket are returned.
///
/// A shard may list other packages than the one it is looked up by: the
/// `conda-pypi` shard for `tzdata` holds `python-tzdata` records. Only the
/// records of the requested package are returned, like a `repodata.json`
/// lookup does, so such records cannot duplicate those of their own shard.
async fn parse_records<R: AsRef<[u8]> + Send + 'static>(
    bytes: R,
    package_name: PackageName,
    channel_base_url: ChannelUrl,
    base_url: Url,
) -> Result<FetchedPackage, GatewayError> {
    let parse = move || {
        let Shard {
            packages,
            conda_packages,
            v3,
            removed,
        } = rmp_serde::from_slice::<Shard>(bytes.as_ref())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
            .map_err(FetchRepoDataError::IoError)?;

        let channel = channel_base_url.url().clone().redact().to_string();
        // Shards append paths literally. For HTTP directories we can reuse the
        // parsed base, but need `./` so a leading slash or a scheme-like name
        // cannot replace the directory or host. Keep concatenation otherwise.
        let join = matches!(base_url.scheme(), "http" | "https")
            && base_url.path().ends_with('/')
            && base_url.query().is_none()
            && base_url.fragment().is_none();
        let mut buffer = String::new();
        let mut package_url = |path: &dyn Display| {
            buffer.clear();
            buffer.push_str(if join { "./" } else { base_url.as_str() });
            write!(buffer, "{path}").expect("writing to a String cannot fail");
            let url = if join {
                base_url.join(&buffer)
            } else {
                Url::parse(&buffer)
            };
            url.map_err(|err| {
                GatewayError::IoError(
                    format!("invalid package url for '{path}' in shard"),
                    io::Error::new(io::ErrorKind::InvalidData, err),
                )
            })
        };
        let mut record = |identifier: DistArchiveIdentifier, package_record: PackageRecord| {
            Ok::<_, GatewayError>(Arc::new(RepoDataRecord {
                url: package_url(&identifier)?,
                channel: Some(channel.clone()),
                package_record,
                identifier,
            }))
        };

        let mut records = Vec::with_capacity(
            packages.len()
                + conda_packages.len()
                + v3.tar_bz2.len()
                + v3.conda.len()
                + v3.whl.len(),
        );

        // A file listed both in a legacy map and in `v3` is described by its
        // `v3` entry.
        let is_listed_in_v3 = |identifier: &DistArchiveIdentifier| match identifier.archive_type {
            DistArchiveType::Conda(CondaArchiveType::Conda) => {
                v3.conda.contains_key(&identifier.identifier)
            }
            DistArchiveType::Conda(CondaArchiveType::TarBz2) => {
                v3.tar_bz2.contains_key(&identifier.identifier)
            }
            DistArchiveType::Wheel(WheelArchiveType::Whl) => {
                v3.whl.contains_key(&identifier.identifier)
            }
        };
        for (identifier, package_record) in packages.into_iter().chain(conda_packages) {
            if !is_listed_in_v3(&identifier) && !removed.contains(&identifier) {
                records.push(record(identifier, package_record)?);
            }
        }

        let v3_conda = v3
            .tar_bz2
            .into_iter()
            .map(|(identifier, package_record)| {
                (
                    DistArchiveIdentifier::new(identifier, CondaArchiveType::TarBz2),
                    package_record,
                )
            })
            .chain(v3.conda.into_iter().map(|(identifier, package_record)| {
                (
                    DistArchiveIdentifier::new(identifier, CondaArchiveType::Conda),
                    package_record,
                )
            }));
        for (identifier, package_record) in v3_conda {
            if !removed.contains(&identifier) {
                records.push(record(identifier, package_record)?);
            }
        }

        // Wheels may point to an absolute URL instead of a file next to the
        // shard.
        for (
            identifier,
            WhlPackageRecord {
                url,
                package_record,
            },
        ) in v3.whl
        {
            let identifier = DistArchiveIdentifier::new(identifier, WheelArchiveType::Whl);
            if removed.contains(&identifier) {
                continue;
            }
            records.push(Arc::new(RepoDataRecord {
                url: match url {
                    UrlOrPath::Path(path) => package_url(&path)?,
                    UrlOrPath::Url(url) => url,
                },
                channel: Some(channel.clone()),
                package_record,
                identifier,
            }));
        }

        let requested = package_name.as_normalized();
        let foreign_records = records
            .iter()
            .filter(|record| record.package_record.name.as_normalized() != requested)
            .count();
        if foreign_records > 0 {
            tracing::debug!(
                package_name = requested,
                foreign_records,
                "ignoring records of other packages in the shard"
            );
        }
        records.retain(|record| record.package_record.name.as_normalized() == requested);

        // Sort the removed set so the result does not depend on hash order.
        let mut removed = removed
            .into_iter()
            .filter(|identifier| identifier.identifier.name.eq_ignore_ascii_case(requested))
            .map(|identifier| {
                Ok(RemovedPackage {
                    url: package_url(&identifier)?,
                    identifier,
                    channel: Some(channel.clone()),
                })
            })
            .collect::<Result<Vec<_>, GatewayError>>()?;
        removed.sort_by(|a, b| a.identifier.cmp(&b.identifier));

        Ok(FetchedPackage::from_records(records, removed))
    };

    #[cfg(target_arch = "wasm32")]
    return parse();

    #[cfg(not(target_arch = "wasm32"))]
    simple_spawn_blocking::tokio::run_blocking_task(parse).await
}

// Tests are only run on non-wasm targets since they use tokio and axum
#[cfg(test)]
mod tests {
    use crate::fetch::{CacheAction, CacheFreshness};
    use crate::gateway::error::GatewayError;
    use crate::gateway::subdir::SubdirClient;
    use crate::sparse::FormatBucketSet;
    use crate::utils::url_to_cache_filename;
    use crate::{DownloadReporter, Reporter};
    use axum::{
        Router,
        body::Body,
        http::{HeaderMap, Response, StatusCode},
        routing::get,
    };
    use itertools::Itertools;
    use rattler_conda_types::{
        Channel, PackageName, PackageRecord, RepodataRevisions, Shard, ShardedRepodata,
        ShardedSubdirInfo, UrlOrPath, Version, WhlPackageRecord,
        package::{BuildString, DistArchiveIdentifier},
    };
    use rattler_digest::{Sha256, Sha256Hash, compute_bytes_digest};
    use std::future::IntoFuture;
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};
    use std::str::FromStr;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::{Duration, SystemTime};
    use tokio::sync::oneshot;
    use url::Url;

    use super::{REPODATA_SHARDS_FILENAME, SHARDS_CACHE_SUFFIX, ShardCachePolicy, ShardedSubdir};

    /// A mock server that serves a sharded repodata index but returns
    /// configurable responses for shard requests. A revalidation of the index
    /// (`If-None-Match` with its current `ETag`) is answered with a `304` that
    /// keeps it fresh for an hour. The index can be made to answer `404`
    /// instead, with an `ETag` of its own.
    struct MockShardedServer {
        local_addr: SocketAddr,
        index_missing: Arc<AtomicBool>,
        index_requests: Arc<AtomicUsize>,
        index_revalidations: Arc<AtomicUsize>,
        index_cache_control_requests: Arc<AtomicUsize>,
        shard_requests: Arc<AtomicUsize>,
        _shutdown_sender: oneshot::Sender<()>,
    }

    impl MockShardedServer {
        /// Serves an index that stays fresh for an hour, so `UseCacheOnly`
        /// accepts the cached copy in the cold-shard tests.
        async fn new(shard_response: MockShardResponse) -> Self {
            Self::start(shard_response, "max-age=3600", "0").await
        }

        /// Serves an index that is stale as soon as it is cached, so the next
        /// load revalidates it.
        async fn with_stale_index(shard_response: MockShardResponse) -> Self {
            Self::start(shard_response, "max-age=0", "0").await
        }

        /// Like [`Self::with_stale_index`], with the index sent with
        /// `Age: 7200` as a caching CDN would.
        async fn with_stale_index_behind_cdn(shard_response: MockShardResponse) -> Self {
            Self::start(shard_response, "max-age=0", "7200").await
        }

        async fn start(
            shard_response: MockShardResponse,
            index_cache_control: &'static str,
            index_age: &'static str,
        ) -> Self {
            // Create a minimal sharded index with one package
            let mut shards = ahash::HashMap::default();
            shards.insert("test-package".to_string(), shard_response.advertised_hash());

            let sharded_index = ShardedRepodata {
                info: ShardedSubdirInfo {
                    subdir: "linux-64".to_string(),
                    base_url: "./".to_string(),
                    shards_base_url: "./shards/".to_string(),
                    created_at: Some(jiff::Timestamp::now()),
                    repodata_revisions: RepodataRevisions::default(),
                    channel_relations: None,
                    virtual_package_detectors: None,
                },
                shards,
            };

            // Encode the index as msgpack and compress with zstd
            let index_bytes = rmp_serde::to_vec_named(&sharded_index).unwrap();
            let compressed_index = zstd::encode_all(index_bytes.as_slice(), 3).unwrap();

            let index_missing = Arc::new(AtomicBool::new(false));
            let index_requests = Arc::new(AtomicUsize::new(0));
            let index_revalidations = Arc::new(AtomicUsize::new(0));
            let index_cache_control_requests = Arc::new(AtomicUsize::new(0));
            let shard_requests = Arc::new(AtomicUsize::new(0));
            let app = Router::new()
                .route(
                    "/linux-64/repodata_shards.msgpack.zst",
                    get({
                        let index_missing = Arc::clone(&index_missing);
                        let index_requests = Arc::clone(&index_requests);
                        let index_revalidations = Arc::clone(&index_revalidations);
                        let index_cache_control_requests =
                            Arc::clone(&index_cache_control_requests);
                        move |headers: HeaderMap| {
                            index_requests.fetch_add(1, Ordering::SeqCst);
                            if headers.contains_key("cache-control") {
                                index_cache_control_requests.fetch_add(1, Ordering::SeqCst);
                            }
                            let missing = index_missing.load(Ordering::SeqCst);
                            let etag = if missing {
                                "\"missing-index\""
                            } else {
                                "\"test-index\""
                            };
                            let response = if headers
                                .get("if-none-match")
                                .is_some_and(|value| value == etag)
                            {
                                index_revalidations.fetch_add(1, Ordering::SeqCst);
                                Response::builder()
                                    .status(StatusCode::NOT_MODIFIED)
                                    .header("Cache-Control", "max-age=3600")
                                    .header("ETag", etag)
                                    .body(Body::empty())
                                    .unwrap()
                            } else if missing {
                                Response::builder()
                                    .status(StatusCode::NOT_FOUND)
                                    .header("Cache-Control", index_cache_control)
                                    .header("ETag", etag)
                                    .body(Body::empty())
                                    .unwrap()
                            } else {
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("Content-Type", "application/octet-stream")
                                    .header("Cache-Control", index_cache_control)
                                    .header("ETag", etag)
                                    .header("Age", index_age)
                                    .body(Body::from(compressed_index.clone()))
                                    .unwrap()
                            };
                            std::future::ready(response)
                        }
                    }),
                )
                .route(
                    "/linux-64/shards/{shard_file}",
                    get({
                        let shard_requests = Arc::clone(&shard_requests);
                        move || async move {
                            shard_requests.fetch_add(1, Ordering::SeqCst);
                            match shard_response {
                                MockShardResponse::Empty
                                | MockShardResponse::Truncated
                                | MockShardResponse::Forged => Response::builder()
                                    .status(StatusCode::OK)
                                    .body(Body::from(shard_response.body()))
                                    .unwrap(),
                                MockShardResponse::Status(status) => Response::builder()
                                    .status(status)
                                    .body(Body::empty())
                                    .unwrap(),
                                MockShardResponse::Hang => std::future::pending().await,
                            }
                        }
                    }),
                );

            let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
            let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
            let local_addr = listener.local_addr().unwrap();

            let (tx, rx) = oneshot::channel();
            let server = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    rx.await.ok();
                })
                .into_future();

            tokio::spawn(server);

            Self {
                local_addr,
                index_missing,
                index_requests,
                index_revalidations,
                index_cache_control_requests,
                shard_requests,
                _shutdown_sender: tx,
            }
        }

        fn url(&self) -> Url {
            Url::parse(&format!("http://localhost:{}", self.local_addr.port())).unwrap()
        }

        fn channel(&self) -> Channel {
            Channel::from_url(self.url())
        }

        /// How many index requests the server has answered so far, including
        /// revalidations.
        fn index_request_count(&self) -> usize {
            self.index_requests.load(Ordering::SeqCst)
        }

        /// How many index requests were revalidations answered with a `304`.
        fn index_revalidation_count(&self) -> usize {
            self.index_revalidations.load(Ordering::SeqCst)
        }

        /// How many index requests carried a `Cache-Control` header.
        fn index_cache_control_request_count(&self) -> usize {
            self.index_cache_control_requests.load(Ordering::SeqCst)
        }

        /// Makes the index answer `404`, or serves it again.
        fn set_index_missing(&self, missing: bool) {
            self.index_missing.store(missing, Ordering::SeqCst);
        }

        /// Where the index served by this server is cached inside
        /// `cache_dir`.
        fn index_cache_path(&self, cache_dir: &Path) -> PathBuf {
            let index_url = self
                .url()
                .join("linux-64/")
                .unwrap()
                .join(REPODATA_SHARDS_FILENAME)
                .unwrap();
            cache_dir.join(format!(
                "{}{}",
                url_to_cache_filename(&index_url),
                SHARDS_CACHE_SUFFIX
            ))
        }

        /// How many shard downloads the server has answered so far. The index
        /// request is not counted.
        fn shard_request_count(&self) -> usize {
            self.shard_requests.load(Ordering::SeqCst)
        }
    }

    #[derive(Clone, Copy)]
    enum MockShardResponse {
        Empty,
        /// Bytes that look like zstd but are truncated.
        Truncated,
        /// A valid shard that does not match the hash the index lists for it.
        Forged,
        /// Answer with this status and an empty body.
        Status(StatusCode),
        /// Never answer.
        Hang,
    }

    impl MockShardResponse {
        /// The body of a successful shard response.
        fn body(self) -> Vec<u8> {
            match self {
                MockShardResponse::Truncated => vec![0x28, 0xb5, 0x2f, 0xfd],
                MockShardResponse::Forged => {
                    let shard = rmp_serde::to_vec_named(&Shard::default()).unwrap();
                    zstd::encode_all(shard.as_slice(), 3).unwrap()
                }
                MockShardResponse::Empty
                | MockShardResponse::Status(_)
                | MockShardResponse::Hang => Vec::new(),
            }
        }

        /// The hash the index lists for the shard: the hash of the served
        /// body, except for a forged shard.
        fn advertised_hash(self) -> Sha256Hash {
            match self {
                MockShardResponse::Forged => compute_bytes_digest::<Sha256>(b"the genuine shard"),
                MockShardResponse::Empty
                | MockShardResponse::Truncated
                | MockShardResponse::Status(_)
                | MockShardResponse::Hang => compute_bytes_digest::<Sha256>(self.body()),
            }
        }
    }

    /// A zero TTL revalidates an index the server keeps fresh for an hour,
    /// with a conditional request and no `Cache-Control` header.
    #[tokio::test]
    async fn shard_index_freshness_can_force_revalidation() {
        let server = MockShardedServer::new(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();

        for freshness in [
            CacheFreshness::HttpCacheControl,
            CacheFreshness::AlwaysRevalidate,
            CacheFreshness::Override(Duration::ZERO),
        ] {
            load_index_with_freshness(&server, cache_dir.path(), freshness)
                .await
                .unwrap();
        }

        assert_eq!(server.index_request_count(), 3);
        assert_eq!(server.index_revalidation_count(), 2);
        assert_eq!(server.index_cache_control_request_count(), 0);
    }

    /// An overridden TTL keeps the index fresh whatever the server says
    /// (`max-age=0`, `Age: 7200`), then revalidates it, which starts the TTL
    /// again.
    #[tokio::test]
    async fn shard_index_freshness_override_ignores_max_age() {
        let server = MockShardedServer::with_stale_index_behind_cdn(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();
        let ttl = CacheFreshness::Override(Duration::from_secs(3600));

        // Fresh by the override although the server sends `max-age=0`.
        load_index_with_freshness(&server, cache_dir.path(), ttl)
            .await
            .unwrap();
        load_index_with_freshness(&server, cache_dir.path(), ttl)
            .await
            .unwrap();
        assert_eq!(server.index_request_count(), 1);

        // Older than the override: revalidated, and the `304` refreshes it.
        super::tokio::set_cached_index_modified(
            &server.index_cache_path(cache_dir.path()),
            SystemTime::now() - Duration::from_secs(2 * 3600),
        );
        load_index_with_freshness(&server, cache_dir.path(), ttl)
            .await
            .unwrap();
        load_index_with_freshness(&server, cache_dir.path(), ttl)
            .await
            .unwrap();
        assert_eq!(server.index_request_count(), 2);
        assert_eq!(server.index_revalidation_count(), 1);
    }

    /// A cached index with a modification time in the future, for example
    /// after the clock was set back, is not fresh by an overridden TTL.
    #[tokio::test]
    async fn shard_index_freshness_override_rejects_future_mtime() {
        let server = MockShardedServer::with_stale_index(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();
        let ttl = CacheFreshness::Override(Duration::from_secs(3600));

        load_index_with_freshness(&server, cache_dir.path(), ttl)
            .await
            .unwrap();
        super::tokio::set_cached_index_modified(
            &server.index_cache_path(cache_dir.path()),
            SystemTime::now() + Duration::from_secs(2 * 3600),
        );
        load_index_with_freshness(&server, cache_dir.path(), ttl)
            .await
            .unwrap();
        assert_eq!(server.index_request_count(), 2);
        assert_eq!(server.index_revalidation_count(), 1);
    }

    /// A cached `404` that has gone stale is fetched again, so an index
    /// published since is found.
    #[tokio::test]
    async fn stale_missing_index_is_fetched_again() {
        let server = MockShardedServer::with_stale_index(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();

        server.set_index_missing(true);
        let err = load_index(&server, cache_dir.path()).await.err().unwrap();
        assert!(matches!(err, GatewayError::SubdirNotFoundError(_)), "{err}");

        server.set_index_missing(false);
        load_index(&server, cache_dir.path()).await.unwrap();
        assert_eq!(server.index_request_count(), 2);
    }

    /// A cached `404` with an `ETag` is revalidated, and a `304` keeps it with
    /// the caching headers sent with the `304`.
    #[tokio::test]
    async fn not_modified_missing_index_stays_missing() {
        let server = MockShardedServer::with_stale_index(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();

        server.set_index_missing(true);
        for _ in 0..3 {
            let err = load_index(&server, cache_dir.path()).await.err().unwrap();
            assert!(matches!(err, GatewayError::SubdirNotFoundError(_)), "{err}");
        }

        // A 404 that is stale on arrival, a 304 that refreshes it, then a
        // cache hit.
        assert_eq!(server.index_request_count(), 2);
        assert_eq!(server.index_revalidation_count(), 1);
    }

    /// A cached `404` that is still fresh is used without asking the server.
    #[tokio::test]
    async fn fresh_missing_index_is_not_fetched_again() {
        let server = MockShardedServer::new(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();

        server.set_index_missing(true);
        for _ in 0..2 {
            let err = load_index(&server, cache_dir.path()).await.err().unwrap();
            assert!(matches!(err, GatewayError::SubdirNotFoundError(_)), "{err}");
        }
        assert_eq!(server.index_request_count(), 1);
    }

    #[tokio::test]
    async fn test_empty_shard_response_error() {
        let server = MockShardedServer::new(MockShardResponse::Empty).await;
        let channel = server.channel();
        let cache_dir = tempfile::tempdir().unwrap();

        let client = rattler_networking::LazyClient::default();

        let subdir = ShardedSubdir::new(
            channel,
            "linux-64".to_string(),
            client,
            cache_dir.path().to_path_buf(),
            ShardCachePolicy {
                action: CacheAction::NoCache,
                freshness: CacheFreshness::default(),
                missing_shards_are_empty: false,
            },
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let package_name = "test-package".parse().unwrap();
        let result = subdir
            .fetch_package_records(&package_name, FormatBucketSet::ALL, None)
            .await;

        let err = result.expect_err("should fail with empty response");
        let err_string = err.to_string();

        // Redact the dynamic port number from the error message
        let err_string = regex::Regex::new(r"localhost:\d+")
            .unwrap()
            .replace_all(&err_string, "localhost:[PORT]")
            .to_string();

        insta::assert_snapshot!("empty_shard_response_error", err_string);
    }

    /// A mock server that returns a configurable HTTP status for the sharded
    /// repodata index URL. Used to exercise the fallback paths for servers
    /// that report the index as unavailable.
    async fn start_index_status_server(status: StatusCode) -> (SocketAddr, oneshot::Sender<()>) {
        let app = Router::new().route(
            "/linux-64/repodata_shards.msgpack.zst",
            get(move || async move {
                Response::builder()
                    .status(status)
                    .body(Body::empty())
                    .unwrap()
            }),
        );

        let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let local_addr = listener.local_addr().unwrap();

        let (tx, rx) = oneshot::channel();
        let server = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                rx.await.ok();
            })
            .into_future();

        tokio::spawn(server);

        (local_addr, tx)
    }

    async fn assert_index_status_triggers_subdir_not_found(status: StatusCode) {
        let (local_addr, _shutdown) = start_index_status_server(status).await;
        let channel = Channel::from_url(
            Url::parse(&format!("http://localhost:{}", local_addr.port())).unwrap(),
        );
        let cache_dir = tempfile::tempdir().unwrap();
        let client = rattler_networking::LazyClient::default();

        let err = ShardedSubdir::new(
            channel,
            "linux-64".to_string(),
            client,
            cache_dir.path().to_path_buf(),
            ShardCachePolicy {
                action: CacheAction::NoCache,
                freshness: CacheFreshness::default(),
                missing_shards_are_empty: false,
            },
            None,
            None,
            None,
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("expected an error for status {status}"));

        assert!(
            matches!(err, GatewayError::SubdirNotFoundError(_)),
            "expected SubdirNotFoundError for status {status}, got {err}"
        );
    }

    /// A cached `404` without caching headers is checked again on every load.
    /// When the server can't be reached, the cached `404` is used, so the
    /// caller still falls back to `repodata.json`.
    #[tokio::test]
    async fn missing_index_is_used_when_the_server_is_unreachable() {
        let app = Router::new().route(
            "/linux-64/repodata_shards.msgpack.zst",
            get(|| async { StatusCode::NOT_FOUND }),
        );
        let listener = tokio::net::TcpListener::bind(SocketAddr::new([127, 0, 0, 1].into(), 0))
            .await
            .unwrap();
        let channel = Channel::from_url(
            Url::parse(&format!(
                "http://localhost:{}",
                listener.local_addr().unwrap().port()
            ))
            .unwrap(),
        );
        let server = tokio::spawn(axum::serve(listener, app).into_future());
        let cache_dir = tempfile::tempdir().unwrap();

        let load_index = || {
            ShardedSubdir::new(
                channel.clone(),
                "linux-64".to_string(),
                rattler_networking::LazyClient::default(),
                cache_dir.path().to_path_buf(),
                ShardCachePolicy {
                    action: CacheAction::CacheOrFetch,
                    freshness: CacheFreshness::default(),
                    missing_shards_are_empty: false,
                },
                None,
                None,
                None,
            )
        };

        let err = load_index().await.err().unwrap();
        assert!(matches!(err, GatewayError::SubdirNotFoundError(_)), "{err}");

        // Stop the server, so checking the cached `404` again fails.
        server.abort();
        server.await.unwrap_err();
        let err = load_index().await.err().unwrap();
        assert!(matches!(err, GatewayError::SubdirNotFoundError(_)), "{err}");
    }

    #[tokio::test]
    async fn test_index_404_triggers_subdir_not_found() {
        assert_index_status_triggers_subdir_not_found(StatusCode::NOT_FOUND).await;
    }

    #[tokio::test]
    async fn test_index_501_triggers_subdir_not_found() {
        // JFrog Artifactory can produce 501s here
        assert_index_status_triggers_subdir_not_found(StatusCode::NOT_IMPLEMENTED).await;
    }

    #[tokio::test]
    async fn test_truncated_shard_response_error() {
        let server = MockShardedServer::new(MockShardResponse::Truncated).await;
        let channel = server.channel();
        let cache_dir = tempfile::tempdir().unwrap();

        let client = rattler_networking::LazyClient::default();

        let subdir = ShardedSubdir::new(
            channel,
            "linux-64".to_string(),
            client,
            cache_dir.path().to_path_buf(),
            ShardCachePolicy {
                action: CacheAction::NoCache,
                freshness: CacheFreshness::default(),
                missing_shards_are_empty: false,
            },
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let package_name = "test-package".parse().unwrap();
        let result = subdir
            .fetch_package_records(&package_name, FormatBucketSet::ALL, None)
            .await;

        let err = result.expect_err("should fail with truncated response");
        let err_string = err.to_string();

        // Redact the dynamic port number from the error message
        let err_string = regex::Regex::new(r"localhost:\d+")
            .unwrap()
            .replace_all(&err_string, "localhost:[PORT]")
            .to_string();

        insta::assert_snapshot!("truncated_shard_response_error", err_string);
    }

    /// The shard cache is keyed by the hash the index lists and is shared by
    /// all channels, so a shard whose bytes do not match that hash must be
    /// rejected instead of being cached for another channel to read.
    #[tokio::test]
    async fn shard_with_wrong_hash_is_rejected_and_not_cached() {
        let server = MockShardedServer::new(MockShardResponse::Forged).await;
        let cache_dir = tempfile::tempdir().unwrap();
        let subdir = load_index(&server, cache_dir.path()).await.unwrap();

        let package_name = "test-package".parse().unwrap();
        let err = subdir
            .fetch_package_records(&package_name, FormatBucketSet::ALL, None)
            .await
            .expect_err("the shard does not match its hash");
        let err_string = regex::Regex::new(r"localhost:\d+")
            .unwrap()
            .replace_all(&err.to_string(), "localhost:[PORT]")
            .to_string();
        // The served bytes come from the zstd encoder, whose output (and so
        // its hash) can change between zstd versions.
        let err_string = regex::Regex::new(r"has SHA-256 [0-9a-f]{64}")
            .unwrap()
            .replace_all(&err_string, "has SHA-256 [HASH]")
            .to_string();
        insta::assert_snapshot!(err_string, @"the shard downloaded from 'http://localhost:[PORT]/linux-64/shards/bf9312d9d5c4103571172767a45b860bd979716392c234c5b2557d774b153df6.msgpack.zst' has SHA-256 [HASH], but the shard index lists bf9312d9d5c4103571172767a45b860bd979716392c234c5b2557d774b153df6");

        let err = subdir
            .fetch_package_records(&package_name, FormatBucketSet::ALL, None)
            .await
            .expect_err("the rejected shard was not cached");
        assert!(
            matches!(err, GatewayError::ShardHashMismatch(_)),
            "expected ShardHashMismatch, got: {err}"
        );

        // The rejected shard was not cached, so it was downloaded twice.
        assert_eq!(server.shard_request_count(), 2);
    }

    /// Warms the shard *index* cache without ever fetching a shard, then hands
    /// back a subdir that may only read from the cache. That is the state a
    /// cache-only query lands in when it reaches a package no earlier query
    /// walked.
    async fn cache_only_subdir_with_cold_shard(
        cache_dir: &Path,
        server: &MockShardedServer,
        cache_only_action: CacheAction,
        missing_shards_are_empty: bool,
    ) -> ShardedSubdir {
        let client = rattler_networking::LazyClient::default();

        ShardedSubdir::new(
            server.channel(),
            "linux-64".to_string(),
            client.clone(),
            cache_dir.to_path_buf(),
            ShardCachePolicy {
                action: CacheAction::CacheOrFetch,
                freshness: CacheFreshness::default(),
                missing_shards_are_empty: false,
            },
            None,
            None,
            None,
        )
        .await
        .expect("the index is served, so it is cached now");

        ShardedSubdir::new(
            server.channel(),
            "linux-64".to_string(),
            client,
            cache_dir.to_path_buf(),
            ShardCachePolicy {
                action: cache_only_action,
                freshness: CacheFreshness::default(),
                missing_shards_are_empty,
            },
            None,
            None,
            None,
        )
        .await
        .expect("the index comes from the cache")
    }

    /// Loads the index the way a new process would: the cache may be used,
    /// and revalidated against the server once it is stale.
    async fn load_index(
        server: &MockShardedServer,
        cache_dir: &Path,
    ) -> Result<ShardedSubdir, GatewayError> {
        load_index_with_freshness(server, cache_dir, CacheFreshness::default()).await
    }

    /// Like [`load_index`], with the given freshness.
    async fn load_index_with_freshness(
        server: &MockShardedServer,
        cache_dir: &Path,
        freshness: CacheFreshness,
    ) -> Result<ShardedSubdir, GatewayError> {
        ShardedSubdir::new(
            server.channel(),
            "linux-64".to_string(),
            rattler_networking::LazyClient::default(),
            cache_dir.to_path_buf(),
            ShardCachePolicy {
                action: CacheAction::CacheOrFetch,
                freshness,
                missing_shards_are_empty: false,
            },
            None,
            None,
            None,
        )
        .await
    }

    /// A `304` refreshes the policy of the cached index, so the next load
    /// uses the cache without asking the server again.
    #[tokio::test]
    async fn not_modified_index_refreshes_its_cache_policy() {
        let server = MockShardedServer::with_stale_index(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();

        for _ in 0..3 {
            load_index(&server, cache_dir.path()).await.unwrap();
        }

        // A 200 that is stale on arrival, a 304 that refreshes it, then a
        // cache hit.
        assert_eq!(server.index_request_count(), 2);
    }

    /// When the server confirms the index is unchanged but the cached body
    /// can no longer be parsed, the index is downloaded again.
    #[tokio::test]
    async fn not_modified_index_with_corrupt_cache_is_downloaded_again() {
        let server = MockShardedServer::with_stale_index(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();
        load_index(&server, cache_dir.path()).await.unwrap();

        // Cut off the end of the cached index body; the header stays intact.
        let cache_file = std::fs::OpenOptions::new()
            .write(true)
            .open(server.index_cache_path(cache_dir.path()))
            .unwrap();
        let cache_len = cache_file.metadata().unwrap().len();
        cache_file.set_len(cache_len - 1).unwrap();

        load_index(&server, cache_dir.path()).await.unwrap();

        // The initial 200, a 304 for the corrupt cache, then a fresh 200.
        assert_eq!(server.index_request_count(), 3);
    }

    /// The cache-only modes a cold shard behaves the same under.
    const CACHE_ONLY_ACTIONS: [CacheAction; 2] =
        [CacheAction::UseCacheOnly, CacheAction::ForceCacheOnly];

    /// A cache-only build with no index cached must report
    /// [`GatewayError::ShardedIndexNotCached`] and nothing else: that is the
    /// variant `SubdirBuilder` matches on to fall back to `repodata.json`,
    /// which may well be cached even when the sharded index is not.
    #[tokio::test]
    async fn uncached_index_is_reported_as_such_in_cache_only_mode() {
        let server = MockShardedServer::new(MockShardResponse::Empty).await;
        let cache_dir = tempfile::tempdir().unwrap();

        let err = ShardedSubdir::new(
            server.channel(),
            "linux-64".to_string(),
            rattler_networking::LazyClient::default(),
            cache_dir.path().to_path_buf(),
            ShardCachePolicy {
                action: CacheAction::ForceCacheOnly,
                freshness: CacheFreshness::default(),
                missing_shards_are_empty: true,
            },
            None,
            None,
            None,
        )
        .await
        .err()
        .expect("nothing is cached, and the index may not be fetched");

        assert!(
            matches!(err, GatewayError::ShardedIndexNotCached(_)),
            "expected ShardedIndexNotCached, got: {err}"
        );
    }

    /// Without the opt-in, a cold shard fails a cache-only query with a
    /// distinct error: nothing is known about the package, which is not the
    /// same as the package having no records. Neither mode may touch the
    /// network to find out.
    #[tokio::test]
    async fn cold_shard_is_an_error_by_default() {
        for action in CACHE_ONLY_ACTIONS {
            let server = MockShardedServer::new(MockShardResponse::Empty).await;
            let cache_dir = tempfile::tempdir().unwrap();

            let subdir =
                cache_only_subdir_with_cold_shard(cache_dir.path(), &server, action, false).await;

            let err = subdir
                .fetch_package_records(&"test-package".parse().unwrap(), FormatBucketSet::ALL, None)
                .await
                .expect_err("a cold shard fails a cache-only query");

            assert!(
                matches!(err, GatewayError::ShardNotCached(name) if name == "test-package"),
                "the error names the package whose shard is missing"
            );
            assert_eq!(
                server.shard_request_count(),
                0,
                "{action:?} may not download a shard"
            );
        }
    }

    /// With `missing_shards_are_empty` the same query reports the package as
    /// having no records, which lets a caller that restricts a solve to
    /// locally available packages fail on the restriction instead of on the
    /// cache. Neither mode may touch the network to find out.
    #[tokio::test]
    async fn cold_shard_is_empty_when_opted_in() {
        for action in CACHE_ONLY_ACTIONS {
            let server = MockShardedServer::new(MockShardResponse::Empty).await;
            let cache_dir = tempfile::tempdir().unwrap();

            let subdir =
                cache_only_subdir_with_cold_shard(cache_dir.path(), &server, action, true).await;

            let records = subdir
                .fetch_package_records(&"test-package".parse().unwrap(), FormatBucketSet::ALL, None)
                .await
                .expect("a cold shard is not an error when opted in");

            assert_eq!(records.records().count(), 0);
            assert_eq!(
                server.shard_request_count(),
                0,
                "{action:?} may not download a shard"
            );
        }
    }

    /// Only absolute wheel URLs can change the host. All other wheel paths
    /// are appended to the package base, even if they look like URL references.
    #[tokio::test]
    async fn parse_records_appends_wheel_paths() -> Result<(), Box<dyn std::error::Error>> {
        let mut shard = Shard::default();
        for (version, path) in [
            ("1", "//other.org/a.whl"),
            ("2", "a:b.whl"),
            ("3", "https://other.org/b.whl"),
        ] {
            shard.v3.whl.insert(
                format!("foo-{version}-0").parse()?,
                WhlPackageRecord {
                    url: path.parse()?,
                    package_record: PackageRecord::new(
                        PackageName::new_unchecked("foo"),
                        Version::from_str(version)?,
                        "0".parse()?,
                    ),
                },
            );
        }
        let channel = Channel::from_url(Url::parse("https://example.com/channel/")?);
        let records = super::parse_records(
            rmp_serde::to_vec_named(&shard)?,
            PackageName::new_unchecked("foo"),
            channel.base_url,
            Url::parse("https://example.com/channel/noarch/")?,
        )
        .await?;

        let urls = records
            .records()
            .map(|(_, record)| &record.url)
            .sorted()
            .join("\n");
        insta::assert_snapshot!(urls, @r"
        https://example.com/channel/noarch///other.org/a.whl
        https://example.com/channel/noarch/a:b.whl
        https://other.org/b.whl
        ");
        Ok(())
    }

    /// A shard may keep the records of removed packages. Those records are
    /// dropped from the result and every removed entry is reported with the
    /// URL the package was served from, whether or not its record is present.
    #[tokio::test]
    async fn parse_records_reports_removed_packages() {
        let record = |version: &str| {
            PackageRecord::new(
                PackageName::new_unchecked("foo"),
                Version::from_str(version).unwrap(),
                "0".parse::<BuildString>().unwrap(),
            )
        };
        let identifier =
            |file_name: &str| DistArchiveIdentifier::try_from_filename(file_name).unwrap();

        let mut shard = Shard::default();
        shard
            .conda_packages
            .insert(identifier("foo-1.0-0.conda"), record("1.0"));
        shard
            .conda_packages
            .insert(identifier("foo-2.0-0.conda"), record("2.0"));
        shard.removed.insert(identifier("foo-2.0-0.conda"));
        shard.removed.insert(identifier("foo-0.1-0.tar.bz2"));

        let channel = Channel::from_url(Url::parse("https://example.com/channel/").unwrap());
        let base_url = Url::parse("https://example.com/channel/linux-64/").unwrap();
        let records = super::parse_records(
            rmp_serde::to_vec_named(&shard).unwrap(),
            PackageName::new_unchecked("foo"),
            channel.base_url.clone(),
            base_url,
        )
        .await
        .unwrap();

        let urls = records.records().map(|(_, record)| &record.url).join("\n");
        insta::assert_snapshot!(urls, @"https://example.com/channel/linux-64/foo-1.0-0.conda");

        let removed = records
            .removed()
            .iter()
            .map(|removed| {
                format!(
                    "{} {} {}",
                    removed.url,
                    removed.identifier,
                    removed.channel.as_deref().unwrap_or("-")
                )
            })
            .join("\n");
        insta::assert_snapshot!(removed, @r"
        https://example.com/channel/linux-64/foo-0.1-0.tar.bz2 foo-0.1-0.tar.bz2 https://example.com/channel/
        https://example.com/channel/linux-64/foo-2.0-0.conda foo-2.0-0.conda https://example.com/channel/
        ");
    }

    /// A shard may list packages other than the one it is looked up by, as
    /// the alias shards of conda-pypi do. Only the records and removed entries
    /// of the requested package are returned.
    #[tokio::test]
    async fn parse_records_keeps_only_the_requested_package() {
        let record = |name: &str, version: &str| {
            PackageRecord::new(
                PackageName::new_unchecked(name),
                Version::from_str(version).unwrap(),
                "0".parse::<BuildString>().unwrap(),
            )
        };
        let identifier =
            |file_name: &str| DistArchiveIdentifier::try_from_filename(file_name).unwrap();

        let mut shard = Shard::default();
        shard
            .conda_packages
            .insert(identifier("foo-1.0-0.conda"), record("foo", "1.0"));
        shard.conda_packages.insert(
            identifier("python-foo-1.0-0.conda"),
            record("python-foo", "1.0"),
        );
        shard.v3.whl.insert(
            identifier("python-foo-2.0-py3_none_any_0.whl").identifier,
            WhlPackageRecord {
                url: UrlOrPath::Path("foo-2.0-py3-none-any.whl".into()),
                package_record: record("python-foo", "2.0"),
            },
        );
        shard.removed.insert(identifier("foo-0.1-0.tar.bz2"));
        shard.removed.insert(identifier("python-foo-0.1-0.tar.bz2"));

        let channel = Channel::from_url(Url::parse("https://example.com/channel/").unwrap());
        let base_url = Url::parse("https://example.com/channel/noarch/").unwrap();
        let records = super::parse_records(
            rmp_serde::to_vec_named(&shard).unwrap(),
            PackageName::new_unchecked("foo"),
            channel.base_url.clone(),
            base_url,
        )
        .await
        .unwrap();

        let urls = records.records().map(|(_, record)| &record.url).join("\n");
        insta::assert_snapshot!(urls, @"https://example.com/channel/noarch/foo-1.0-0.conda");

        let removed = records
            .removed()
            .iter()
            .map(|removed| removed.identifier.to_string())
            .join("\n");
        insta::assert_snapshot!(removed, @"foo-0.1-0.tar.bz2");
    }

    /// Records which downloads were started and which of those were reported
    /// complete, so a test can find a download that was left dangling.
    #[derive(Default)]
    struct DownloadTracker {
        next_index: AtomicUsize,
        started: Mutex<Vec<(usize, Url)>>,
        completed: Mutex<Vec<usize>>,
    }

    impl DownloadTracker {
        /// The downloads that were started but never completed.
        fn unfinished(&self) -> Vec<Url> {
            let completed = self.completed.lock().unwrap();
            self.started
                .lock()
                .unwrap()
                .iter()
                .filter(|(index, _)| !completed.contains(index))
                .map(|(_, url)| url.clone())
                .collect()
        }
    }

    impl DownloadReporter for DownloadTracker {
        fn on_download_start(&self, url: &Url) -> usize {
            let index = self.next_index.fetch_add(1, Ordering::SeqCst);
            self.started.lock().unwrap().push((index, url.clone()));
            index
        }

        fn on_download_complete(&self, _url: &Url, index: usize) {
            self.completed.lock().unwrap().push(index);
        }
    }

    impl Reporter for DownloadTracker {
        fn download_reporter(&self) -> Option<&dyn DownloadReporter> {
            Some(self)
        }
    }

    async fn subdir_for(server: &MockShardedServer, cache_dir: &Path) -> ShardedSubdir {
        ShardedSubdir::new(
            server.channel(),
            "linux-64".to_string(),
            rattler_networking::LazyClient::default(),
            cache_dir.to_path_buf(),
            ShardCachePolicy {
                action: CacheAction::NoCache,
                freshness: CacheFreshness::default(),
                missing_shards_are_empty: false,
            },
            None,
            None,
            None,
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn failed_shard_download_is_reported_complete() {
        let server =
            MockShardedServer::new(MockShardResponse::Status(StatusCode::INTERNAL_SERVER_ERROR))
                .await;
        let cache_dir = tempfile::tempdir().unwrap();
        let subdir = subdir_for(&server, cache_dir.path()).await;

        let tracker = DownloadTracker::default();
        let package_name = "test-package".parse().unwrap();
        subdir
            .fetch_package_records(&package_name, FormatBucketSet::ALL, Some(&tracker))
            .await
            .expect_err("the shard request fails");

        assert_eq!(server.shard_request_count(), 1);
        assert_eq!(tracker.unfinished(), Vec::<Url>::new());
    }

    #[tokio::test]
    async fn cancelled_shard_download_is_reported_complete() {
        let server = MockShardedServer::new(MockShardResponse::Hang).await;
        let cache_dir = tempfile::tempdir().unwrap();
        let subdir = subdir_for(&server, cache_dir.path()).await;

        let tracker = DownloadTracker::default();
        let package_name = "test-package".parse().unwrap();
        let fetch =
            subdir.fetch_package_records(&package_name, FormatBucketSet::ALL, Some(&tracker));
        let request_arrived = async {
            while server.shard_request_count() == 0 {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            _ = fetch => panic!("the shard request never gets an answer"),
            () = request_arrived => {}
        }
        // Leaving the select dropped the fetch mid-request.

        assert_eq!(tracker.unfinished(), Vec::<Url>::new());
    }

    #[tokio::test]
    async fn failed_index_download_is_reported_complete() {
        let (local_addr, _shutdown) =
            start_index_status_server(StatusCode::INTERNAL_SERVER_ERROR).await;
        let channel = Channel::from_url(
            Url::parse(&format!("http://localhost:{}", local_addr.port())).unwrap(),
        );
        let cache_dir = tempfile::tempdir().unwrap();

        let tracker = DownloadTracker::default();
        let result = ShardedSubdir::new(
            channel,
            "linux-64".to_string(),
            rattler_networking::LazyClient::default(),
            cache_dir.path().to_path_buf(),
            ShardCachePolicy {
                action: CacheAction::NoCache,
                freshness: CacheFreshness::default(),
                missing_shards_are_empty: false,
            },
            None,
            None,
            Some(&tracker),
        )
        .await;

        assert!(result.is_err(), "the index request fails");
        assert_eq!(tracker.unfinished(), Vec::<Url>::new());
    }
}
