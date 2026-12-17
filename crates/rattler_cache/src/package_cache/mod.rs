//! This module provides functionality to cache extracted Conda packages. See
//! [`PackageCache`].

use std::{
    collections::HashMap,
    error::Error,
    fmt::Debug,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::{Duration, SystemTime},
};

pub use cache_key::CacheKey;
use cache_lock::CacheMetadataFile;
pub use cache_lock::{CacheGlobalLock, CacheMetadata};
use dashmap::DashMap;
use fs_err::tokio as tokio_fs;
use futures::TryFutureExt;
use itertools::Itertools;
use parking_lot::Mutex;
use rattler_conda_types::{
    MatchSpec, PackageRecord, RepoDataRecord,
    package::{CondaArchiveIdentifier, DistArchiveType},
};
use rattler_digest::Sha256Hash;
use rattler_networking::{
    LazyClient,
    retry_policies::{DoNotRetryPolicy, RetryDecision, RetryPolicy},
};
use rattler_package_streaming::{DownloadReporter, ExtractError};
use rattler_redaction::Redact;
pub use reporter::CacheReporter;
use simple_spawn_blocking::Cancelled;
use tracing::instrument;
use url::Url;

use crate::validation::{ValidationMode, validate_package_directory_lazily};

mod cache_key;
mod cache_lock;
#[cfg(feature = "rattler_config")]
mod config;
mod reporter;

#[derive(Clone)]
enum UrlExtractor {
    Conda,
    Wheel(Arc<PackageRecord>),
}

/// A [`PackageCache`] manages a cache of extracted Conda packages on disk.
///
/// The store does not provide an implementation to get the data into the store.
/// Instead, this is left up to the user when the package is requested. If the
/// package is found in the cache it is returned immediately. However, if the
/// cache is stale a user defined function is called to populate the cache. This
/// separates the concerns between caching and fetching of the content.
///
/// Conda entries live directly under each layer root. Converted wheels live under
/// `wheels-v<CONVERSION_VERSION>/`, allowing different converters to coexist.
/// Legacy unversioned wheels and other conversion versions are left untouched;
/// a miss downloads/converts again (or re-extracts a local wheel) in a writable layer.
#[derive(Clone)]
pub struct PackageCache {
    inner: Arc<PackageCacheInner>,
    cache_origin: bool,
}

#[derive(Clone, Default)]
struct PackageCacheInner {
    layers: Vec<PackageCacheLayer>,
}

#[derive(Clone)]
pub struct PackageCacheLayer {
    path: PathBuf,
    packages: Arc<DashMap<BucketKey, Arc<tokio::sync::Mutex<Entry>>>>,
    validation_mode: ValidationMode,
    filter: PackageCacheLayerFilter,
    writable: Option<bool>,
}

/// Controls which packages may be read from or written to a package-cache layer.
///
/// Include and exclude specifications are matched using the package name,
/// version, build string, and hashes available in a [`CacheKey`]. A package is
/// accepted when it matches at least one include specification (or there are no
/// includes) and does not match any exclude specification. `MatchSpec` fields
/// that are not represented by a cache key never match.
#[derive(Clone, Debug, Default)]
pub struct PackageCacheLayerFilter {
    includes: Vec<MatchSpec>,
    excludes: Vec<MatchSpec>,
}

impl PackageCacheLayerFilter {
    /// Returns the inclusion specifications of this filter.
    ///
    /// An empty list means every package is included.
    pub fn includes(&self) -> &[MatchSpec] {
        &self.includes
    }

    /// Returns the exclusion specifications of this filter.
    pub fn excludes(&self) -> &[MatchSpec] {
        &self.excludes
    }

    fn accepts(&self, cache_key: &CacheKey) -> bool {
        let included = self.includes.is_empty()
            || self
                .includes
                .iter()
                .any(|spec| cache_key.matches_spec(spec));
        included
            && !self
                .excludes
                .iter()
                .any(|spec| cache_key.matches_spec(spec))
    }
}

/// A snapshot of the packages present in a [`PackageCache`] at the moment it
/// was created.
///
/// Building the snapshot reads each layer root and its current wheel namespace, which is far cheaper
/// than probing packages one by one. In exchange the snapshot is fixed: a
/// package added to the cache afterwards is not reported as present. Create a
/// new snapshot when a current view is needed.
///
/// Presence means the package directory exists, not that its contents are
/// complete or valid. An interrupted extraction leaves a directory behind that
/// is reported as present and is only rejected by validation on use.
#[derive(Debug, Clone)]
pub struct CacheIndex {
    /// Relative paths as produced by [`CacheKey::relative_path`], mapped to
    /// the sha256 and filter of each layer holding that entry. A sha256 is
    /// absent when the entry predates hash recording or its metadata could not
    /// be read; such an entry only matches requests without a sha256. Every
    /// layer holding the name contributes, in layer order: lookup walks past a
    /// filtered or hash-mismatching layer, so the index must too.
    entries: HashMap<PathBuf, Vec<CacheIndexEntry>>,
    cache_origin: bool,
}

#[derive(Debug, Clone)]
struct CacheIndexEntry {
    sha256: Option<Sha256Hash>,
    filter: PackageCacheLayerFilter,
}

impl CacheIndex {
    /// Returns whether the package a [`RepoDataRecord`] describes is present
    /// in the cache.
    ///
    /// Both halves of the query come from the record, so its hashes and its
    /// origin cannot disagree - which is the failure mode of assembling the
    /// two by hand with [`Self::contains_url`].
    ///
    /// A `file:` URL is looked up by its path, because that is how the
    /// installer stores it: local packages go through
    /// [`PackageCache::get_or_fetch_from_path`]; remote packages select their
    /// namespace using the record's archive type, not the URL extension.
    pub fn contains_record(&self, record: &RepoDataRecord) -> bool {
        let key = match record.identifier.archive_type {
            DistArchiveType::Conda(_) => CacheKey::from(&record.package_record),
            DistArchiveType::Wheel(_) => CacheKey::from_wheel_record(&record.package_record),
        };
        if record.url.scheme() == "file"
            && let Ok(path) = record.url.to_file_path()
        {
            return self.contains_path(key, &path);
        }
        self.contains_url(key, &record.url)
    }

    /// Returns whether a package fetched from `url` is present in the cache.
    ///
    /// The origin is applied here rather than by the caller so that the answer
    /// always matches the way
    /// [`PackageCache::get_or_fetch_from_url_with_retry`] stores packages. It
    /// only affects caches built with [`PackageCache::with_cached_origin`].
    /// For wheels, pass [`CacheKey::from_wheel_record`] or use [`Self::contains_record`];
    /// URLs, including extensionless download endpoints, do not determine the format.
    pub fn contains_url(&self, pkg: impl Into<CacheKey>, url: &Url) -> bool {
        let mut cache_key = pkg.into();
        if self.cache_origin {
            cache_key = cache_key.with_url(url.clone());
        }
        self.contains_key(&cache_key)
    }

    /// Returns whether a package fetched from `path` is present in the cache.
    ///
    /// The path counterpart of [`Self::contains_url`], matching the way
    /// [`PackageCache::get_or_fetch_from_path`] stores packages.
    pub fn contains_path(&self, pkg: impl Into<CacheKey>, path: &Path) -> bool {
        let mut cache_key = match DistArchiveType::try_from(path) {
            Some(DistArchiveType::Wheel(_)) => pkg.into().with_wheel_namespace(),
            Some(DistArchiveType::Conda(_)) | None => pkg.into(),
        };
        if self.cache_origin {
            cache_key = cache_key.with_path(path);
        }
        self.contains_key(&cache_key)
    }

    fn contains_key(&self, cache_key: &CacheKey) -> bool {
        let Ok(relative_path) = cache_key.relative_path() else {
            return false;
        };
        let Some(cached_sha256s) = self.entries.get(&relative_path) else {
            return false;
        };

        // The directory name does not include the hash, so a package rebuilt
        // under the same name, version and build string shares an entry with
        // the one on disk. `get_or_fetch` re-downloads on a hash mismatch, so
        // reporting such an entry as present would promise an install that
        // still needs the network. Apply the very same rule here, to every
        // layer: lookup continues past a mismatching layer, so a match
        // anywhere is a match.
        cached_sha256s.iter().any(|entry| {
            entry.filter.accepts(cache_key)
                && cache_lock::sha256_satisfies(cache_key.sha256().as_ref(), entry.sha256.as_ref())
        })
    }

    /// Returns the number of packages in the snapshot.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if the snapshot contains no packages.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// A key that defines the actual location of the package in the cache.
#[derive(Debug, Hash, Clone, Eq, PartialEq)]
pub struct BucketKey {
    namespace: cache_key::CacheNamespace,
    name: String,
    version: String,
    build_string: String,
    origin_hash: Option<String>,
}

impl From<CacheKey> for BucketKey {
    fn from(key: CacheKey) -> Self {
        Self {
            namespace: key.namespace,
            name: key.name,
            version: key.version,
            build_string: key.build_string,
            origin_hash: key.origin_hash,
        }
    }
}

#[derive(Default, Debug)]
struct Entry {
    last_revision: Option<u64>,
    last_sha256: Option<Sha256Hash>,
}

/// Errors specific to the `PackageCache` interface
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PackageCacheError {
    /// The operation was cancelled
    #[error("the operation was cancelled")]
    Cancelled,

    /// An error occurred in a cache layer
    #[error("failed to interact with the package cache layer.")]
    LayerError(#[source] Box<dyn std::error::Error + Send + Sync>), // Wraps layer-specific errors

    /// There are no eligible writable layers to cache the package to.
    #[error("no eligible writable layers to cache package to")]
    NoWritableLayers,

    /// Every attempted destination refused writes, in configuration order.
    #[error("no cache layer accepted the write:\n  {}", .0.iter().format("\n  "))]
    WritesDenied(Vec<LayerWriteError>),

    /// A selected layer failed without permitting fallback.
    #[error(transparent)]
    WriteFailed(#[from] LayerWriteError),

    /// Wheel conversion requires a package record to generate conda metadata.
    #[error("a package record is required to cache the wheel at {0}")]
    WheelRequiresRecord(PathBuf),

    /// The cache key contains metadata that could lead to path traversal.
    #[error(transparent)]
    UnsafeCacheKey(#[from] rattler_conda_types::utils::InvalidPathComponentError),
}

/// Errors specific to individual layers in the `PackageCache`
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PackageCacheLayerError {
    /// The package is invalid
    #[error("package is invalid")]
    InvalidPackage,

    /// The package was not found in this layer
    #[error("package not found in this layer")]
    PackageNotFound,

    /// A locking error occurred
    #[error("{0}")]
    LockError(String, #[source] std::io::Error),

    /// A filesystem operation that writes to the destination layer failed.
    #[error("{0}: {1}")]
    DestinationWrite(String, #[source] std::io::Error),

    /// The operation was cancelled
    #[error("the operation was cancelled")]
    Cancelled,

    /// An error occurred while fetching the package.
    #[error(transparent)]
    FetchError(#[from] Arc<dyn std::error::Error + Send + Sync + 'static>),

    #[error("package cache layer error: {0}")]
    OtherError(#[source] Box<dyn std::error::Error + Send + Sync>),

    /// The cache key contains metadata that could lead to path traversal.
    #[error(transparent)]
    UnsafeCacheKey(#[from] rattler_conda_types::utils::InvalidPathComponentError),
}

/// The cache layer and the operation that failed there.
#[derive(Debug, thiserror::Error)]
#[error("{}: {source}", path.display())]
pub struct LayerWriteError {
    path: PathBuf,
    source: PackageCacheLayerError,
}

#[derive(Default)]
struct WriteAttempts(Vec<LayerWriteError>);

impl WriteAttempts {
    fn failed(
        &mut self,
        layer: &PackageCacheLayer,
        error: PackageCacheLayerError,
    ) -> Result<(), PackageCacheError> {
        let PackageCacheLayerError::DestinationWrite(_, cause) = &error else {
            return Err(error.into());
        };
        let denied = matches!(
            cause.kind(),
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
        );
        let failure = LayerWriteError {
            path: layer.path.clone(),
            source: error,
        };
        if layer.writable.is_none() && denied {
            self.0.push(failure);
            Ok(())
        } else {
            Err(failure.into())
        }
    }

    fn exhausted(self) -> PackageCacheError {
        if self.0.is_empty() {
            PackageCacheError::NoWritableLayers
        } else {
            PackageCacheError::WritesDenied(self.0)
        }
    }
}

impl From<Cancelled> for PackageCacheError {
    fn from(_value: Cancelled) -> Self {
        Self::Cancelled
    }
}

impl From<Cancelled> for PackageCacheLayerError {
    fn from(_value: Cancelled) -> Self {
        Self::Cancelled
    }
}

impl From<PackageCacheLayerError> for PackageCacheError {
    fn from(err: PackageCacheLayerError) -> Self {
        // Convert the PackageCacheLayerError to a LayerError by boxing it
        PackageCacheError::LayerError(Box::new(err))
    }
}

/// Returns `true` if `path` lives on a filesystem that is *mounted* read-only.
///
/// Permission bits miss filesystems mounted read-only (CVMFS, squashfs,
/// read-only bind mounts): a mode-0755 directory still reports as writable, so
/// we additionally check the `ST_RDONLY` mount flag via `statvfs(3)`.
#[cfg(unix)]
fn is_mounted_readonly(path: &Path) -> bool {
    rustix::fs::statvfs(path)
        .is_ok_and(|s| s.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY))
}

#[cfg(not(unix))]
fn is_mounted_readonly(_path: &Path) -> bool {
    false
}

impl PackageCacheLayer {
    /// Creates an unfiltered package-cache layer with default validation.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            packages: Arc::new(DashMap::default()),
            validation_mode: ValidationMode::default(),
            filter: PackageCacheLayerFilter::default(),
            writable: None,
        }
    }

    fn default_cache(path: impl Into<PathBuf>) -> Self {
        Self::new(path).with_writable(Some(true))
    }

    /// Sets the write policy: detect (`None`), required, or forbidden.
    pub fn with_writable(mut self, writable: Option<bool>) -> Self {
        self.writable = writable;
        self
    }

    /// Sets the validation mode used by this layer.
    pub fn with_validation_mode(mut self, validation_mode: ValidationMode) -> Self {
        self.validation_mode = validation_mode;
        self
    }

    /// Adds an inclusion [`MatchSpec`] to this layer.
    ///
    /// Multiple inclusion specifications are combined with OR. If no
    /// inclusion specification is configured, all packages are included.
    pub fn with_filter(mut self, spec: MatchSpec) -> Self {
        self.filter.includes.push(spec);
        self
    }

    /// Excludes packages matching `spec` from this layer.
    ///
    /// Exclusions take precedence over inclusion specifications.
    pub fn excluding(mut self, spec: MatchSpec) -> Self {
        self.filter.excludes.push(spec);
        self
    }

    /// Returns the root directory of this layer.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the validation mode used by this layer.
    pub fn validation_mode(&self) -> ValidationMode {
        self.validation_mode
    }

    /// Returns the filter that controls which packages this layer accepts.
    pub fn filter(&self) -> &PackageCacheLayerFilter {
        &self.filter
    }

    /// Returns whether this layer accepts `cache_key`.
    pub fn accepts(&self, cache_key: &CacheKey) -> bool {
        self.filter.accepts(cache_key)
    }

    /// Only consult filesystem hints when no explicit write policy is set.
    /// Required layers must surface actual write failures rather than be skipped.
    pub fn is_readonly(&self) -> bool {
        if let Some(writable) = self.writable {
            return !writable;
        }
        self.path
            .metadata()
            .is_ok_and(|m| m.permissions().readonly())
            || is_mounted_readonly(&self.path)
    }

    /// Validate the packages.
    ///
    /// An entry this cache object has not touched before is validated from
    /// disk, just as [`Self::validate_or_fetch`] would: layers hold entries
    /// written by other processes or earlier runs, and a lookup that only
    /// believed its own in-memory bookkeeping would refetch all of those.
    pub async fn try_validate(
        &self,
        cache_key: &CacheKey,
    ) -> Result<CacheMetadata, PackageCacheLayerError> {
        let cache_entry = self
            .packages
            .entry(cache_key.clone().into())
            .or_default()
            .clone();
        let mut cache_entry = cache_entry.lock().await;
        let cache_path = self.path.join(cache_key.relative_path()?);

        match validate_package_common::<
            fn(PathBuf) -> _,
            Pin<Box<dyn Future<Output = Result<Option<Sha256Hash>, _>> + Send>>,
            std::io::Error,
        >(
            cache_path,
            cache_entry.last_revision,
            cache_key.sha256.as_ref(),
            None,
            None,
            self.validation_mode,
        )
        .await
        {
            Ok(cache_metadata) => {
                cache_entry.last_revision = Some(cache_metadata.revision);
                cache_entry.last_sha256 = cache_metadata.sha256;
                Ok(cache_metadata)
            }
            Err(err) => Err(err),
        }
    }

    /// Validate the package, and fetch it if invalid.
    ///
    /// `fetch` returns the sha256 of the archive it extracted, which is
    /// recorded for the entry, or `None` if it does not know it.
    ///
    /// A layer explicitly marked read-only only validates existing entries;
    /// missing or invalid entries return [`PackageCacheLayerError::InvalidPackage`]
    /// without calling `fetch` or writing metadata.
    pub async fn validate_or_fetch<F, Fut, E>(
        &self,
        fetch: F,
        cache_key: &CacheKey,
        reporter: Option<Arc<dyn CacheReporter>>,
    ) -> Result<CacheMetadata, PackageCacheLayerError>
    where
        F: FnOnce(PathBuf) -> Fut + Send,
        Fut: Future<Output = Result<Option<Sha256Hash>, E>> + Send + 'static,
        E: std::error::Error + Send + Sync + 'static,
    {
        let entry = self
            .packages
            .entry(cache_key.clone().into())
            .or_default()
            .clone();

        let mut cache_entry = entry.lock().await;
        let cache_path = self.path.join(cache_key.relative_path()?);

        match validate_package_common(
            cache_path,
            cache_entry.last_revision,
            cache_key.sha256.as_ref(),
            (self.writable != Some(false)).then_some(fetch),
            reporter,
            self.validation_mode,
        )
        .await
        {
            Ok(cache_metadata) => {
                cache_entry.last_revision = Some(cache_metadata.revision);
                cache_entry.last_sha256 = cache_metadata.sha256;
                Ok(cache_metadata)
            }
            Err(e) => Err(e),
        }
    }
}

impl PackageCache {
    /// Constructs a new [`PackageCache`] with one required writable layer.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::from_layers([PackageCacheLayer::default_cache(path)], false)
    }

    /// Adds the origin (url or path) to the cache key to avoid unwanted cache
    /// hits of packages with packages with similar properties.
    pub fn with_cached_origin(self) -> Self {
        Self {
            cache_origin: true,
            ..self
        }
    }

    /// Prepends a configured layer to this cache.
    ///
    /// Existing layers, filters, cached-origin behavior, and in-memory entry
    /// coordination are preserved. This is useful for adding a temporary
    /// overlay to an already configured cache.
    pub fn with_prepended_layer(mut self, layer: PackageCacheLayer) -> Self {
        Arc::make_mut(&mut self.inner).layers.insert(0, layer);
        self
    }

    /// Excludes packages matching `spec` from every existing layer.
    ///
    /// Combined with [`Self::with_prepended_layer`], this allows a package to
    /// be routed exclusively to a new layer without reconstructing the
    /// existing cache or losing custom cache directories.
    pub fn excluding_from_all_layers(mut self, spec: MatchSpec) -> Self {
        for layer in &mut Arc::make_mut(&mut self.inner).layers {
            layer.filter.excludes.push(spec.clone());
        }
        self
    }

    /// Acquires a global lock on the package cache.
    ///
    /// This lock can be used to coordinate multiple package operations,
    /// reducing the overhead of acquiring individual locks for each package.
    /// The lock is held until the returned `CacheGlobalLock` is dropped.
    ///
    /// This is particularly useful when installing many packages at once,
    /// as it significantly reduces the number of file locking syscalls.
    pub async fn acquire_global_lock(&self) -> Result<CacheGlobalLock, PackageCacheError> {
        // All packages share one lock regardless of their destination layer.
        let (_, writable_layers) = self.split_layers();
        let cache_layer = writable_layers
            .first()
            .ok_or(PackageCacheError::NoWritableLayers)?;

        let lock_file_path = cache_layer.path.join(".cache.lock");
        tokio_fs::create_dir_all(&cache_layer.path)
            .await
            .map_err(|e| {
                PackageCacheError::LayerError(Box::new(PackageCacheLayerError::LockError(
                    format!(
                        "failed to create cache directory: '{}'",
                        cache_layer.path.display()
                    ),
                    e,
                )))
            })?;

        CacheGlobalLock::acquire(&lock_file_path)
            .await
            .map_err(|e| PackageCacheError::LayerError(Box::new(e)))
    }

    /// Constructs a new [`PackageCache`] located at the specified paths.
    /// Layers are queried in the order they are provided.
    /// The first writable layer is written to.
    pub fn new_layered<I>(paths: I, cache_origin: bool, validation_mode: ValidationMode) -> Self
    where
        I: IntoIterator,
        I::Item: Into<PathBuf>,
    {
        let layers: Vec<_> = paths
            .into_iter()
            .map(|path| PackageCacheLayer::new(path).with_validation_mode(validation_mode))
            .collect();

        Self::from_layers(layers, cache_origin)
    }

    /// Constructs a cache from configured layers.
    ///
    /// This constructor enables per-layer routing through
    /// [`PackageCacheLayer::with_filter`] and [`PackageCacheLayer::excluding`].
    /// Unfiltered layers retain the behavior of [`PackageCache::new_layered`].
    pub fn from_layers<I>(layers: I, cache_origin: bool) -> Self
    where
        I: IntoIterator<Item = PackageCacheLayer>,
    {
        Self {
            inner: Arc::new(PackageCacheInner {
                layers: layers.into_iter().collect(),
            }),
            cache_origin,
        }
    }

    /// Returns a snapshot of the packages currently present in the cache.
    ///
    /// All layers are scanned and merged into a single view. Layers that do
    /// not exist on disk yet contribute nothing. See [`CacheIndex`] for what
    /// the snapshot does and does not guarantee.
    ///
    /// The scan touches every entry in every layer, so on a warm cache this is
    /// thousands of filesystem calls. It runs on a blocking thread to keep
    /// them off the async runtime.
    pub async fn index(&self) -> std::io::Result<CacheIndex> {
        let layers: Vec<(PathBuf, PackageCacheLayerFilter)> = self
            .inner
            .layers
            .iter()
            .map(|layer| (layer.path.clone(), layer.filter.clone()))
            .collect();
        let cache_origin = self.cache_origin;

        let scan = tokio::task::spawn_blocking(move || {
            let mut entries: HashMap<PathBuf, Vec<CacheIndexEntry>> = HashMap::new();
            for (layer_path, filter) in layers {
                for namespace in [
                    cache_key::CacheNamespace::Conda,
                    cache_key::CacheNamespace::Wheel(
                        rattler_package_streaming::wheel::CONVERSION_VERSION,
                    ),
                ] {
                    let directory = namespace.directory();
                    let dir = match fs_err::read_dir(layer_path.join(&directory)) {
                        Ok(dir) => dir,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => return Err(err),
                    };
                    for entry in dir {
                        let entry = entry?;
                        if entry.file_type()?.is_dir()
                            && let Some(name) = entry.file_name().to_str()
                        {
                            if namespace == cache_key::CacheNamespace::Conda
                                && cache_key::CacheNamespace::is_wheel_directory(name)
                            {
                                continue;
                            }
                            let sha256 = cache_lock::peek_sha256(&entry.path());
                            // Keep all layers: lookup can skip a filtered or hash-mismatching entry.
                            entries.entry(directory.join(name)).or_default().push(
                                CacheIndexEntry {
                                    sha256,
                                    filter: filter.clone(),
                                },
                            );
                        }
                    }
                }
            }
            Ok(entries)
        })
        .await;

        let entries = match scan {
            Ok(entries) => entries?,
            Err(err) => match err.try_into_panic() {
                Ok(panic) => std::panic::resume_unwind(panic),
                Err(err) => return Err(std::io::Error::other(err)),
            },
        };

        Ok(CacheIndex {
            entries,
            cache_origin,
        })
    }

    /// Returns the layers of this cache in the order they are queried.
    ///
    /// Unlike [`Self::split_layers`], this does not touch the filesystem.
    pub fn layers(&self) -> &[PackageCacheLayer] {
        &self.inner.layers
    }

    /// Returns whether the origin (url or path) of a package is part of its
    /// cache key. See [`Self::with_cached_origin`].
    pub fn cache_origin(&self) -> bool {
        self.cache_origin
    }

    /// Returns a tuple containing two sets of layers:
    /// - A collection of read-only layers.
    /// - A collection of writable layers.
    ///
    /// Layers without an explicit policy are checked at the time of the call.
    pub fn split_layers(&self) -> (Vec<&PackageCacheLayer>, Vec<&PackageCacheLayer>) {
        self.inner
            .layers
            .iter()
            .partition(|layer| layer.is_readonly())
    }

    /// Returns the directory that contains the specified package.
    ///
    /// If the package was previously successfully fetched and stored in the
    /// cache the directory containing the data is returned immediately. If
    /// the package was not previously fetch the filesystem is checked to
    /// see if a directory with valid package content exists. Otherwise, the
    /// user provided `fetch` function is called to populate the cache.
    ///
    /// ## Layer Priority
    ///
    /// Eligible layers are checked in configured order. If a valid package is
    /// found in any eligible layer, it is returned immediately. Otherwise the
    /// package is fetched and written to the first eligible writable layer.
    /// Unfiltered layers are eligible for every package.
    ///
    /// If the package is already being fetched by another task/thread the
    /// request is coalesced. No duplicate fetch is performed.
    ///
    /// `fetch` returns the sha256 of the archive it extracted, which is
    /// recorded for the entry, or `None` if it does not know it.
    pub async fn get_or_fetch<F, Fut, E>(
        &self,
        pkg: impl Into<CacheKey>,
        mut fetch: F,
        reporter: Option<Arc<dyn CacheReporter>>,
    ) -> Result<CacheMetadata, PackageCacheError>
    where
        F: (Fn(PathBuf) -> Fut) + Send + 'static,
        Fut: Future<Output = Result<Option<Sha256Hash>, E>> + Send + 'static,
        E: std::error::Error + Send + Sync + 'static,
    {
        let cache_key = pkg.into();

        // Reject keys that could escape the cache root (GHSA-h672-p7h7-97v9).
        let relative_path = cache_key.relative_path()?;

        for layer in self
            .inner
            .layers
            .iter()
            .filter(|layer| layer.accepts(&cache_key))
        {
            let cache_path = layer.path.join(&relative_path);

            if cache_path.exists() {
                match layer.try_validate(&cache_key).await {
                    Ok(lock) => {
                        return Ok(lock);
                    }
                    Err(PackageCacheLayerError::InvalidPackage) => {
                        // Log and continue to the next layer
                        tracing::warn!(
                            "Invalid package in layer at path {:?}, trying next layer.",
                            layer.path
                        );
                    }
                    Err(PackageCacheLayerError::PackageNotFound) => {
                        // Log and continue to the next layer
                        tracing::debug!(
                            "Package not found in layer at path {:?}, trying next layer.",
                            layer.path
                        );
                    }
                    Err(err) => return Err(err.into()),
                }
            }
        }

        tracing::debug!("cache miss; trying eligible layers in order");
        let mut attempts = WriteAttempts::default();
        for layer in self
            .inner
            .layers
            .iter()
            .filter(|layer| layer.accepts(&cache_key) && layer.writable != Some(false))
        {
            match layer
                .validate_or_fetch(&mut fetch, &cache_key, reporter.clone())
                .await
            {
                Ok(cache_metadata) => return Ok(cache_metadata),
                Err(e) => attempts.failed(layer, e)?,
            }
        }

        Err(attempts.exhausted())
    }

    /// Returns the directory that contains the specified package.
    ///
    /// This is a convenience wrapper around `get_or_fetch` which fetches the
    /// package from the given URL if the package could not be found in the
    /// cache.
    pub async fn get_or_fetch_from_url(
        &self,
        pkg: impl Into<CacheKey>,
        url: Url,
        client: LazyClient,
        reporter: Option<Arc<dyn CacheReporter>>,
        concurrent_requests_semaphore: Option<Arc<tokio::sync::Semaphore>>,
    ) -> Result<CacheMetadata, PackageCacheError> {
        self.get_or_fetch_from_url_with_retry(
            pkg,
            url,
            client,
            DoNotRetryPolicy,
            reporter,
            concurrent_requests_semaphore,
        )
        .await
    }

    /// Returns the directory that contains the specified package.
    ///
    /// This is a convenience wrapper around `get_or_fetch` which fetches the
    /// package from the given path if the package could not be found in the
    /// cache.
    ///
    /// If a [`PackageRecord`] is provided, the cache key is derived from the
    /// record, which includes its hashes. This ensures that packages that
    /// share the same name, version and build string but have different
    /// content do not collide in the cache. Otherwise, the cache key is
    /// derived from the package filename only.
    pub async fn get_or_fetch_from_path(
        &self,
        path: &Path,
        record: Option<&PackageRecord>,
        reporter: Option<Arc<dyn CacheReporter>>,
    ) -> Result<CacheMetadata, PackageCacheError> {
        let path_buf = path.to_path_buf();
        let wheel_record = match DistArchiveType::try_from(path) {
            Some(DistArchiveType::Wheel(_)) => Some(
                record
                    .ok_or_else(|| PackageCacheError::WheelRequiresRecord(path_buf.clone()))?
                    .clone(),
            ),
            Some(DistArchiveType::Conda(_)) | None => None,
        };
        let mut cache_key: CacheKey = match record {
            Some(record) if wheel_record.is_some() => CacheKey::from_wheel_record(record),
            Some(record) => record.into(),
            None => CondaArchiveIdentifier::try_from_path(&path_buf)
                .unwrap()
                .into(),
        };
        if self.cache_origin {
            cache_key = cache_key.with_path(path);
        }
        let sha256 = cache_key.sha256();

        self.get_or_fetch(
            cache_key,
            move |destination| {
                let path_buf = path_buf.clone();
                let wheel_record = wheel_record.clone();
                async move {
                    let result = match wheel_record {
                        Some(record) => {
                            rattler_package_streaming::tokio::fs::extract_wheel(
                                &path_buf,
                                &destination,
                                &record,
                            )
                            .await?
                        }
                        None => {
                            rattler_package_streaming::tokio::fs::extract(&path_buf, &destination)
                                .await?
                        }
                    };
                    // Recording the archive's hash for a record that claims a
                    // different one would make every later lookup re-extract.
                    if let Some(sha256) = sha256
                        && sha256 != result.sha256
                    {
                        return Err(ExtractError::HashMismatch {
                            url: path_buf.display().to_string(),
                            destination: destination.display().to_string(),
                            expected: hex::encode(sha256),
                            actual: hex::encode(result.sha256),
                            total_size: result.total_size,
                        });
                    }
                    Ok(Some(result.sha256))
                }
            },
            reporter,
        )
        .await
    }

    /// Returns the directory that contains the specified package.
    ///
    /// This is a convenience wrapper around `get_or_fetch` which fetches the
    /// package from the given URL if the package could not be found in the
    /// cache.
    ///
    /// This function assumes that the `client` is already configured with a
    /// retry middleware that will retry any request that fails. This function
    /// uses the passed in `retry_policy` if, after the request has been sent
    /// and the response is successful, streaming of the package data fails
    /// and the whole request must be retried.
    ///
    /// The optional `concurrent_requests_semaphore` limits the number of
    /// simultaneous downloads. A permit is acquired only when a download is
    /// actually started (i.e. the package is not already cached), and is held
    /// for the duration of the download and extraction.
    ///
    /// This method handles conda archives. For wheels, use
    /// [`Self::get_or_fetch_wheel_from_url_with_retry`].
    #[instrument(skip_all, fields(url=%url))]
    pub async fn get_or_fetch_from_url_with_retry(
        &self,
        pkg: impl Into<CacheKey>,
        url: Url,
        client: LazyClient,
        retry_policy: impl RetryPolicy + Send + 'static + Clone,
        reporter: Option<Arc<dyn CacheReporter>>,
        concurrent_requests_semaphore: Option<Arc<tokio::sync::Semaphore>>,
    ) -> Result<CacheMetadata, PackageCacheError> {
        self.fetch_from_url_with_retry(
            pkg.into(),
            url,
            client,
            retry_policy,
            reporter,
            concurrent_requests_semaphore,
            UrlExtractor::Conda,
        )
        .await
    }

    /// Fetch a wheel as a conda-layout cache entry, using `record` for its key,
    /// hashes, and metadata. Retry behavior matches [`Self::get_or_fetch_from_url_with_retry`].
    #[instrument(skip_all, fields(url=%url))]
    pub async fn get_or_fetch_wheel_from_url_with_retry(
        &self,
        record: &PackageRecord,
        url: Url,
        client: LazyClient,
        retry_policy: impl RetryPolicy + Send + 'static + Clone,
        reporter: Option<Arc<dyn CacheReporter>>,
        concurrent_requests_semaphore: Option<Arc<tokio::sync::Semaphore>>,
    ) -> Result<CacheMetadata, PackageCacheError> {
        self.fetch_from_url_with_retry(
            CacheKey::from_wheel_record(record),
            url,
            client,
            retry_policy,
            reporter,
            concurrent_requests_semaphore,
            UrlExtractor::Wheel(Arc::new(record.clone())),
        )
        .await
    }

    #[expect(clippy::too_many_arguments)]
    async fn fetch_from_url_with_retry(
        &self,
        mut cache_key: CacheKey,
        url: Url,
        client: LazyClient,
        retry_policy: impl RetryPolicy + Send + 'static + Clone,
        reporter: Option<Arc<dyn CacheReporter>>,
        concurrent_requests_semaphore: Option<Arc<tokio::sync::Semaphore>>,
        extractor: UrlExtractor,
    ) -> Result<CacheMetadata, PackageCacheError> {
        let request_start = SystemTime::now();
        if self.cache_origin {
            cache_key = cache_key.with_url(url.clone());
        }
        // Sha256 of the expected package
        let sha256 = cache_key.sha256();
        let md5 = cache_key.md5();
        let download_reporter = reporter.clone();
        // Get or fetch the package, using the specified fetch function
        self.get_or_fetch(cache_key, move |destination| {
            let url = url.clone();
            let client = client.clone();
            let retry_policy = retry_policy.clone();
            let download_reporter = download_reporter.clone();
            let concurrent_requests_semaphore = concurrent_requests_semaphore.clone();
            let extractor = extractor.clone();
            async move {
                // Acquire a permit to limit the number of concurrent download
                // and extraction operations. The permit is held until the
                // closure returns and is released automatically when dropped.
                let _permit = match concurrent_requests_semaphore {
                    Some(semaphore) => Some(
                        semaphore
                            .acquire_owned()
                            .await
                            .expect("semaphore should not be closed"),
                    ),
                    None => None,
                };

                let mut current_try = 0;
                // Retry until the retry policy says to stop
                loop {
                    current_try += 1;
                    // A failed attempt can leave files behind that are not part
                    // of the package that is eventually verified and cached.
                    // Start every retry from an empty destination.
                    if current_try > 1 {
                        tokio_fs::remove_dir_all(&destination).await?;
                        tokio_fs::create_dir_all(&destination).await?;
                    }
                    tracing::debug!("downloading {} to {}", &url, destination.display());
                    let reporter = download_reporter.clone().map(|reporter| Arc::new(PassthroughReporter {
                        reporter,
                        index: Mutex::new(None),
                    }) as Arc::<dyn DownloadReporter>);
                    // Extract the package
                    let result = match &extractor {
                        UrlExtractor::Wheel(record) => rattler_package_streaming::reqwest::tokio::extract_wheel(
                            client.client().clone(),
                            url.clone(),
                            &destination,
                            sha256,
                            reporter,
                            record,
                        )
                        .await,
                        UrlExtractor::Conda => rattler_package_streaming::reqwest::tokio::extract(
                            client.client().clone(),
                            url.clone(),
                            &destination,
                            sha256,
                            reporter,
                        )
                        .await,
                    };

                    let err = match result {
                        Ok(result) => {
                            // HACK: Only check one hash. Sometimes it occurs that the server
                            // reports the wrong md5 hash while the Sha256 hash is valid. We used to
                            // error on this case. However, the Sha256 hash is already secure enough
                            // that we can ignore this case.
                            //
                            // For context, conda itself only checks one hash.
                            if let Some(sha256) = sha256 {
                                if sha256 != result.sha256 {
                                    // Delete the package if the hash does not match.
                                    // Failure here is non-fatal: the TempDir guard will
                                    // clean up on drop; log and continue so the retry
                                    // loop can proceed rather than panicking.
                                    if let Err(e) = tokio_fs::remove_dir_all(&destination).await {
                                        tracing::warn!(
                                            "failed to remove destination on sha256 mismatch \
                                             (will be cleaned up on drop): {e}"
                                        );
                                    }
                                    return Err(ExtractError::HashMismatch {
                                        url: url.clone().redact().to_string(),
                                        destination: destination.display().to_string(),
                                        expected: hex::encode(sha256),
                                        actual: hex::encode(result.sha256),
                                        total_size: result.total_size,
                                    });
                                }
                            }  else if let Some(md5) = md5
                                && md5 != result.md5 {
                                    // Delete the package if the hash does not match.
                                    // Failure here is non-fatal: the TempDir guard will
                                    // clean up on drop; log and continue so the retry
                                    // loop can proceed rather than panicking.
                                    if let Err(e) = tokio_fs::remove_dir_all(&destination).await {
                                        tracing::warn!(
                                            "failed to remove destination on md5 mismatch \
                                             (will be cleaned up on drop): {e}"
                                        );
                                    }
                                    return Err(ExtractError::HashMismatch {
                                        url: url.clone().redact().to_string(),
                                        destination: destination.display().to_string(),
                                        expected: hex::encode(md5),
                                        actual: hex::encode(result.md5),
                                        total_size: result.total_size,
                                    });
                                }
                            return Ok(Some(result.sha256));
                        }
                        Err(err) => err,
                    };

                    // Check if we should retry this error. We assume that the
                    // user has middleware installed that handles connection
                    // retries, but we still need to handle streaming failures
                    // that occur after a successful response.

                    if !err.should_retry() {
                        return Err(err);
                    }

                    // Determine whether to retry based on the retry policy
                    let execute_after = match retry_policy.should_retry(request_start, current_try) {
                        RetryDecision::Retry { execute_after } => execute_after,
                        RetryDecision::DoNotRetry => return Err(err),
                    };
                    let duration = execute_after.duration_since(SystemTime::now()).unwrap_or(Duration::ZERO);

                    // Wait for a second to let the remote service restore itself. This increases the
                    // chance of success.
                    tracing::warn!(
                        "failed to download and extract {} to {}: {}. Retry #{}, Sleeping {:?} until the next attempt...",
                        &url,
                        destination.display(),
                        err,
                        current_try,
                        duration
                    );
                    tokio::time::sleep(duration).await;
                }
            }
        }, reporter)
            .await
    }
}

/// Renames `from` to `to`. Plain `rename` on non-Windows; retries transient
/// file-locking errors on Windows. See the Windows-only definition.
#[cfg(not(windows))]
async fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    tokio_fs::rename(from, to).await
}

/// Renames `from` to `to`, retrying transient Windows file-locking errors
/// (`ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION`) with exponential backoff.
/// Antivirus scanners and the search indexer hold short-lived handles to
/// freshly-extracted files, breaking `MoveFileEx`.
/// See <https://github.com/prefix-dev/pixi/issues/5660>.
///
/// This deliberately uses `tokio::fs::rename` instead of the `fs_err` wrapper:
/// `fs_err` wraps the OS error in a custom `io::Error` whose `raw_os_error()`
/// returns `None` (and which exposes no `source()`), so the transient-error
/// check below would never match and the rename would fail on the first
/// attempt. The caller adds both paths to the error message, so no context is
/// lost. See <https://github.com/prefix-dev/rattler-build/issues/2474>.
#[cfg(windows)]
async fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    use rattler_networking::retry_policies::ExponentialBackoff;

    // Roughly 25s of total wait: AV scans of large freshly-extracted packages
    // (e.g. python, openssl) can hold handles for well over the ~5s the
    // previous 5x100ms..2s policy allowed.
    let retry_policy = ExponentialBackoff::builder()
        .retry_bounds(Duration::from_millis(100), Duration::from_secs(5))
        .build_with_max_retries(10);
    retry_io_on_transient(
        || tokio::fs::rename(from, to),
        is_transient_rename_error,
        retry_policy,
    )
    .await
}

/// Calls `op` and retries on transient I/O errors using the given retry
/// policy. The op is invoked again each iteration to obtain a fresh future.
/// Non-transient errors and `RetryDecision::DoNotRetry` cause the loop to
/// return the last error.
#[cfg(any(windows, test))]
async fn retry_io_on_transient<F, Fut, P, R>(
    mut op: F,
    is_transient: P,
    retry_policy: R,
) -> std::io::Result<()>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = std::io::Result<()>>,
    P: Fn(&std::io::Error) -> bool,
    R: RetryPolicy,
{
    let request_start = SystemTime::now();
    let mut current_try: u32 = 0;
    loop {
        match op().await {
            Ok(()) => return Ok(()),
            Err(err) => {
                if !is_transient(&err) {
                    return Err(err);
                }
                let execute_after = match retry_policy.should_retry(request_start, current_try) {
                    RetryDecision::Retry { execute_after } => execute_after,
                    RetryDecision::DoNotRetry => return Err(err),
                };
                let duration = execute_after
                    .duration_since(SystemTime::now())
                    .unwrap_or(Duration::ZERO);
                tracing::warn!(
                    "transient I/O error '{}'; retry #{} in {:?}",
                    err,
                    current_try + 1,
                    duration,
                );
                tokio::time::sleep(duration).await;
                current_try += 1;
            }
        }
    }
}

/// True for transient Windows file-locking errors worth retrying on rename.
#[cfg(windows)]
fn is_transient_rename_error(err: &std::io::Error) -> bool {
    // 5 = ERROR_ACCESS_DENIED, 32 = ERROR_SHARING_VIOLATION.
    matches!(err.raw_os_error(), Some(5 | 32))
}

/// Shared logic for validating a package.
async fn validate_package_common<F, Fut, E>(
    path: PathBuf,
    known_valid_revision: Option<u64>,
    given_sha: Option<&Sha256Hash>,
    fetch: Option<F>,
    reporter: Option<Arc<dyn CacheReporter>>,
    validation_mode: ValidationMode,
) -> Result<CacheMetadata, PackageCacheLayerError>
where
    F: FnOnce(PathBuf) -> Fut + Send,
    Fut: Future<Output = Result<Option<Sha256Hash>, E>> + 'static,
    E: Error + Send + Sync + 'static,
{
    // Only population may create directories or open metadata for writing.
    // Concurrent access is coordinated via the global cache lock.
    let lock_file_path = cache_lock::metadata_path(&path);
    let mut metadata = if fetch.is_some() {
        if let Some(root_dir) = lock_file_path.parent() {
            tokio_fs::create_dir_all(root_dir)
                .map_err(|e| {
                    PackageCacheLayerError::DestinationWrite(
                        format!("failed to create cache directory: '{}'", root_dir.display()),
                        e,
                    )
                })
                .await?;
        }
        Some(CacheMetadataFile::acquire(&lock_file_path).await?)
    } else {
        CacheMetadataFile::open_existing(&lock_file_path).await?
    };
    let (cache_revision, locked_sha256) = match metadata.as_mut() {
        Some(metadata) => (metadata.read_revision()?, metadata.read_sha256()?),
        None => (0, None),
    };

    let hash_mismatch = !cache_lock::sha256_satisfies(given_sha, locked_sha256.as_ref());

    let cache_dir_exists = path.is_dir();
    if cache_dir_exists && !hash_mismatch {
        let path_inner = path.clone();

        let reporter = reporter.as_deref().map(|r| (r, r.on_validate_start()));

        // If we know the revision is already valid we can return immediately.
        if metadata.is_some() && known_valid_revision == Some(cache_revision) {
            if let Some((reporter, index)) = reporter {
                reporter.on_validate_complete(index);
            }
            return Ok(CacheMetadata {
                revision: cache_revision,
                sha256: locked_sha256,
                path: path_inner,
                index_json: None,
                paths_json: None,
            });
        }

        // Validate the package directory.
        let validation_result = tokio::task::spawn_blocking(move || {
            validate_package_directory_lazily(&path_inner, validation_mode)
        })
        .await;

        if let Some((reporter, index)) = reporter {
            reporter.on_validate_complete(index);
        }

        match validation_result {
            Ok(Ok((index_json, paths_json))) => {
                tracing::debug!("validation succeeded");
                return Ok(CacheMetadata {
                    revision: cache_revision,
                    sha256: locked_sha256,
                    path,
                    index_json: Some(index_json),
                    paths_json,
                });
            }
            Ok(Err(e)) => {
                tracing::warn!("validation for {path:?} failed: {e}");
                if let Some(cause) = e.source() {
                    tracing::debug!(
                        "  Caused by: {}",
                        std::iter::successors(Some(cause), |e| (*e).source())
                            .format("\n  Caused by: ")
                    );
                }
            }
            Err(e) => {
                if let Ok(panic) = e.try_into_panic() {
                    std::panic::resume_unwind(panic)
                }
            }
        }
    } else if !cache_dir_exists {
        tracing::debug!("cache directory does not exist");
    } else if hash_mismatch {
        tracing::warn!(
            "hash mismatch, wanted a package at location {} with hash {} but the cached package has hash {}, fetching package",
            path.display(),
            given_sha.map_or(String::from("<unknown>"), hex::encode),
            locked_sha256.map_or(String::from("<unknown>"), hex::encode)
        );
    }

    // If the cache is stale, we need to fetch the package again.
    // Since we hold the global cache lock, we can safely update the metadata
    // and fetch the package without worrying about concurrent modifications.
    if let Some(fetch_fn) = fetch {
        // Bump the revision and forget the old hash until the new package is
        // in place, so an interrupted fetch never leaves a hash behind that
        // vouches for content it did not produce.
        metadata
            .as_mut()
            .expect("fetching opens writable cache metadata")
            .write_revision_and_sha(cache_revision + 1, None)
            .await?;

        // Create a temporary directory in the same parent folder for atomic extraction.
        // Using the same parent ensures the rename operation is atomic (same filesystem).
        let parent_dir = path.parent().ok_or_else(|| {
            PackageCacheLayerError::OtherError(Box::new(std::io::Error::other(format!(
                "cache path '{}' has no parent directory",
                path.display()
            ))))
        })?;

        let prefix = path.file_name().and_then(|n| n.to_str()).unwrap_or("pkg");

        // Use tempfile::Builder to create a temp directory with automatic cleanup on failure
        let temp_dir = tempfile::Builder::new()
            .prefix(&format!(".{prefix}"))
            .tempdir_in(parent_dir)
            .map_err(|e| {
                PackageCacheLayerError::DestinationWrite(
                    format!(
                        "failed to create temp directory in '{}'",
                        parent_dir.display()
                    ),
                    e,
                )
            })?;

        match fetch_fn(temp_dir.path().to_path_buf()).await {
            Ok(fetched_sha) => {
                // Remove any existing (potentially corrupted) directory at the final path
                if path.is_dir() {
                    tokio_fs::remove_dir_all(&path).await.map_err(|e| {
                        PackageCacheLayerError::DestinationWrite(
                            format!(
                                "failed to remove existing cache directory '{}'",
                                path.display()
                            ),
                            e,
                        )
                    })?;
                }

                // Atomically rename the temp directory into the cache;
                // see `rename_with_retry` for the Windows retry rationale.
                rename_with_retry(temp_dir.path(), &path)
                    .await
                    .map_err(|e| {
                        PackageCacheLayerError::DestinationWrite(
                            format!(
                                "failed to rename temp directory '{}' to '{}'",
                                temp_dir.path().display(),
                                path.display()
                            ),
                            e,
                        )
                    })?;
                let _ = temp_dir.keep();

                // Record the hash of what was actually fetched, not the one
                // that was asked for. Bump the revision again: anyone who
                // validated the old package while it was being replaced must
                // not mistake the new one for it.
                let new_revision = cache_revision + 2;
                metadata
                    .as_mut()
                    .expect("fetching opens writable cache metadata")
                    .write_revision_and_sha(new_revision, fetched_sha.as_ref())
                    .await?;

                // After fetching, return the cache metadata with the new revision.
                // We don't need to re-validate since we just fetched it.
                Ok(CacheMetadata {
                    revision: new_revision,
                    sha256: fetched_sha,
                    path,
                    index_json: None,
                    paths_json: None,
                })
            }
            Err(e) => {
                // temp_dir is dropped here, automatically cleaning up the directory
                Err(PackageCacheLayerError::FetchError(Arc::new(e)))
            }
        }
    } else {
        Err(PackageCacheLayerError::InvalidPackage)
    }
}

struct PassthroughReporter {
    reporter: Arc<dyn CacheReporter>,
    index: Mutex<Option<usize>>,
}

impl DownloadReporter for PassthroughReporter {
    fn on_download_start(&self) {
        let index = self.reporter.on_download_start();
        assert!(
            self.index.lock().replace(index).is_none(),
            "on_download_start was called multiple times"
        );
    }

    fn on_download_progress(&self, bytes_downloaded: u64, total_bytes: Option<u64>) {
        let index = self.index.lock().expect("on_download_start was not called");
        self.reporter
            .on_download_progress(index, bytes_downloaded, total_bytes);
    }

    fn on_download_complete(&self) {
        let index = self
            .index
            .lock()
            .take()
            .expect("on_download_start was not called");
        self.reporter.on_download_completed(index);
    }
}

#[cfg(test)]
mod test {
    use std::{
        convert::Infallible,
        fs::File,
        future::IntoFuture,
        net::SocketAddr,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    use assert_matches::assert_matches;
    use axum::{
        Router,
        body::Body,
        extract::State,
        http::{Request, StatusCode},
        middleware,
        middleware::Next,
        response::{Redirect, Response},
        routing::get,
    };
    use bytes::Bytes;
    use futures::stream;
    use rattler_conda_types::package::{
        BuildString, CondaArchiveIdentifier, PackageFile, PathsJson,
    };
    use rattler_conda_types::{
        MatchSpec, PackageName, PackageRecord, RepoDataRecord, VersionWithSource,
    };
    use rattler_digest::{
        Md5, Sha256, compute_bytes_digest, compute_file_digest, parse_digest_from_hex,
    };
    use rattler_networking::retry_policies::{DoNotRetryPolicy, ExponentialBackoffBuilder};
    use reqwest::Client;
    use reqwest_middleware::ClientBuilder;
    use reqwest_retry::RetryTransientMiddleware;
    use tempfile::{TempDir, tempdir};
    use tokio::sync::Mutex;
    use tokio_stream::StreamExt;
    use url::Url;

    use super::{
        PackageCache, PackageCacheLayer, PackageCacheLayerError, cache_lock, rename_with_retry,
    };
    use crate::{
        package_cache::{CacheKey, PackageCacheError},
        validation::{ValidationMode, validate_package_directory},
    };
    use rattler_package_streaming::ExtractError;

    fn get_test_data_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data")
    }

    #[tokio::test]
    async fn test_rename_with_retry_succeeds() {
        // Multi-file + nested layout to exercise the atomic same-volume move:
        // either everything ends up at the destination or nothing does.
        let dir = tempdir().unwrap();
        let from = dir.path().join("src");
        let to = dir.path().join("dst");
        std::fs::create_dir(&from).unwrap();
        std::fs::create_dir(from.join("nested")).unwrap();
        std::fs::write(from.join("a.txt"), b"a").unwrap();
        std::fs::write(from.join("b.txt"), b"b").unwrap();
        std::fs::write(from.join("nested").join("c.txt"), b"c").unwrap();

        rename_with_retry(&from, &to).await.unwrap();

        assert!(!from.exists());
        assert!(to.is_dir());
        assert_eq!(std::fs::read(to.join("a.txt")).unwrap(), b"a");
        assert_eq!(std::fs::read(to.join("b.txt")).unwrap(), b"b");
        assert_eq!(
            std::fs::read(to.join("nested").join("c.txt")).unwrap(),
            b"c"
        );
    }

    #[tokio::test]
    async fn test_rename_with_retry_propagates_non_transient_errors() {
        // NotFound is not 5/32, so Windows must propagate it without retrying.
        let dir = tempdir().unwrap();
        let from = dir.path().join("does-not-exist");
        let to = dir.path().join("dst");

        let err = rename_with_retry(&from, &to).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    /// Canary for the constraint documented on `rename_with_retry`: `fs_err`
    /// wraps errors in a custom `io::Error` whose `raw_os_error()` is `None`,
    /// so `is_transient_rename_error` never matches it and no retry happens
    /// (see prefix-dev/rattler-build#2474). If this test starts failing,
    /// `fs_err` began propagating the OS error code and `rename_with_retry`
    /// could switch back to the wrapper for richer error messages.
    #[tokio::test]
    async fn test_fs_err_rename_error_loses_raw_os_error() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let to = dir.path().join("dst");

        let std_err = tokio::fs::rename(&missing, &to).await.unwrap_err();
        assert!(std_err.raw_os_error().is_some());

        let wrapped_err = super::tokio_fs::rename(&missing, &to).await.unwrap_err();
        assert_eq!(wrapped_err.raw_os_error(), None);
    }

    #[cfg(windows)]
    #[test]
    fn test_is_transient_rename_error() {
        use super::is_transient_rename_error;

        assert!(is_transient_rename_error(
            &std::io::Error::from_raw_os_error(5)
        ));
        assert!(is_transient_rename_error(
            &std::io::Error::from_raw_os_error(32)
        ));
        assert!(!is_transient_rename_error(
            &std::io::Error::from_raw_os_error(2)
        )); // not found
        assert!(!is_transient_rename_error(&std::io::Error::other("nope")));
    }

    // The next group tests `retry_io_on_transient` directly with mock closures
    // and a zero-duration retry policy, so the retry logic is exercised
    // without any real waiting.

    fn zero_backoff_policy(max_retries: u32) -> impl super::RetryPolicy {
        ExponentialBackoffBuilder::default()
            .retry_bounds(std::time::Duration::ZERO, std::time::Duration::ZERO)
            .build_with_max_retries(max_retries)
    }

    #[tokio::test]
    async fn test_retry_io_on_transient_succeeds_first_try() {
        let mut calls = 0u32;
        super::retry_io_on_transient(
            || {
                calls += 1;
                async { Ok(()) }
            },
            |_| true,
            zero_backoff_policy(5),
        )
        .await
        .unwrap();
        assert_eq!(calls, 1);
    }

    #[tokio::test]
    async fn test_retry_io_on_transient_retries_until_success() {
        // Fails transiently twice, then succeeds on the third try.
        let mut calls = 0u32;
        super::retry_io_on_transient(
            || {
                calls += 1;
                let attempt = calls;
                async move {
                    if attempt < 3 {
                        Err(std::io::Error::from_raw_os_error(5))
                    } else {
                        Ok(())
                    }
                }
            },
            |e| e.raw_os_error() == Some(5),
            zero_backoff_policy(5),
        )
        .await
        .unwrap();
        assert_eq!(calls, 3);
    }

    #[tokio::test]
    async fn test_retry_io_on_transient_propagates_non_transient_immediately() {
        let mut calls = 0u32;
        let err = super::retry_io_on_transient(
            || {
                calls += 1;
                async { Err(std::io::Error::from_raw_os_error(2)) }
            },
            |e| e.raw_os_error() == Some(5),
            zero_backoff_policy(5),
        )
        .await
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(2));
        assert_eq!(calls, 1);
    }

    #[tokio::test]
    async fn test_retry_io_on_transient_exhausts_policy() {
        // 3 retries means up to 4 total attempts; the policy then gives up
        // and returns the last error.
        let mut calls = 0u32;
        let err = super::retry_io_on_transient(
            || {
                calls += 1;
                async { Err(std::io::Error::from_raw_os_error(5)) }
            },
            |_| true,
            zero_backoff_policy(3),
        )
        .await
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(5));
        assert_eq!(calls, 4);
    }

    /// Drives `retry_io_on_transient` against a real `tokio_fs::rename` that
    /// fails because of an exclusive Win32 file-share lock, then succeeds once
    /// the op signals a background task to drop the handle. Synchronisation is
    /// done with `tokio::sync::Semaphore`, so the test does not depend on any
    /// wall-clock timing.
    ///
    /// POSIX `rename` ignores file-sharing flags, so the body is gated to
    /// Windows. The function itself always compiles; on non-Windows the
    /// `#[ignore]` attribute makes it surface as "skipped" in test reports.
    #[tokio::test]
    #[cfg_attr(
        not(windows),
        ignore = "Windows-specific: POSIX rename ignores file-sharing flags"
    )]
    async fn test_retry_io_on_transient_recovers_from_share_lock() {
        #[cfg(windows)]
        {
            use std::{
                os::windows::fs::OpenOptionsExt,
                sync::{
                    Arc,
                    atomic::{AtomicBool, Ordering},
                },
                time::Duration,
            };

            use tokio::sync::Semaphore;

            let dir = tempdir().unwrap();
            let from = dir.path().join("src");
            let to = dir.path().join("dst");
            std::fs::create_dir(&from).unwrap();
            let locked_path = from.join("locked.txt");
            std::fs::write(&locked_path, b"data").unwrap();

            let handle = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0) // exclusive: blocks MoveFileEx on the parent dir.
                .open(&locked_path)
                .expect("open with exclusive share mode");

            // Two semaphores choreograph the lock release without timing:
            // - `release_request` is granted by the op after the first failed
            //   rename, asking the background task to drop the handle.
            // - `release_done` is granted by the task once the handle is gone,
            //   so the op returns only after the file is actually unlocked.
            let release_request = Arc::new(Semaphore::new(0));
            let release_done = Arc::new(Semaphore::new(0));

            let release_request_for_task = release_request.clone();
            let release_done_for_task = release_done.clone();
            tokio::spawn(async move {
                let _ = release_request_for_task.acquire().await;
                drop(handle);
                release_done_for_task.add_permits(1);
            });

            let signaled = Arc::new(AtomicBool::new(false));
            let policy = ExponentialBackoffBuilder::default()
                .retry_bounds(Duration::ZERO, Duration::ZERO)
                .build_with_max_retries(5);

            super::retry_io_on_transient(
                || {
                    let from = &from;
                    let to = &to;
                    let signaled = signaled.clone();
                    let release_request = release_request.clone();
                    let release_done = release_done.clone();
                    async move {
                        // Use the same rename op as `rename_with_retry`; the
                        // fs_err wrapper would strip `raw_os_error()` and make
                        // the transient check below never match.
                        let result = tokio::fs::rename(from, to).await;
                        if result.is_err() && !signaled.swap(true, Ordering::SeqCst) {
                            release_request.add_permits(1);
                            let _ = release_done.acquire().await;
                        }
                        result
                    }
                },
                super::is_transient_rename_error,
                policy,
            )
            .await
            .expect("rename should succeed once the share lock is released");

            assert!(!from.exists());
            assert!(to.is_dir());
            assert_eq!(std::fs::read(to.join("locked.txt")).unwrap(), b"data");
        }
    }

    #[tokio::test]
    pub async fn test_package_cache() {
        let tar_archive_path = tools::download_and_cache_file_async("https://conda.anaconda.org/robostack/linux-64/ros-noetic-rosbridge-suite-0.11.14-py39h6fdeb60_14.tar.bz2".parse().unwrap(),
                                                                    "4dd9893f1eee45e1579d1a4f5533ef67a84b5e4b7515de7ed0db1dd47adc6bc8").await.unwrap();

        // Read the paths.json file straight from the tar file.
        let paths = {
            let tar_reader = File::open(&tar_archive_path).unwrap();
            let mut tar_archive = rattler_package_streaming::read::stream_tar_bz2(tar_reader);
            let tar_entries = tar_archive.entries().unwrap();
            let paths_entry = tar_entries
                .map(Result::unwrap)
                .find(|entry| entry.path().unwrap().as_ref() == Path::new("info/paths.json"))
                .unwrap();
            PathsJson::from_reader(paths_entry).unwrap()
        };

        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());

        // Get the package to the cache
        let cache_metadata = cache
            .get_or_fetch(
                CondaArchiveIdentifier::try_from_path(&tar_archive_path).unwrap(),
                move |destination| {
                    let tar_archive_path = tar_archive_path.clone();
                    async move {
                        rattler_package_streaming::tokio::fs::extract(
                            &tar_archive_path,
                            &destination,
                        )
                        .await
                        .map(|result| Some(result.sha256))
                    }
                },
                None,
            )
            .await
            .unwrap();

        // Validate the contents of the package
        let (_, current_paths) =
            validate_package_directory(cache_metadata.path(), ValidationMode::Full).unwrap();

        // Make sure that the paths are the same as what we would expect from the
        // original tar archive.
        assert_eq!(current_paths, paths);
    }

    #[tokio::test]
    async fn test_wheel_package_cache() {
        use rattler_networking::OfflineMiddleware;
        use rattler_package_streaming::wheel::{CONVERSION_VERSION, WheelJson};

        let sha256 = "274b1e6fc1b966d53976333eb90ac94cb07a450a700b455af9fbdf882244b30a";
        let wheel = tools::download_and_cache_file_async(
            "https://files.pythonhosted.org/packages/f1/13/63c0a02c44024ee16f664e0b36eefeb22d54e93531630bd99e237986f534/cowsay-6.1-py3-none-any.whl".parse().unwrap(),
            sha256,
        )
        .await
        .unwrap();
        let router =
            Router::new().route_service("/download", tower_http::services::ServeFile::new(wheel));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!(
            "http://{}/download",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let server = tokio::spawn(axum::serve(listener, router).into_future());
        let record = PackageRecord {
            subdir: "noarch".into(),
            noarch: rattler_conda_types::NoArchType::python(),
            depends: vec!["python >=3.8".into()],
            sha256: parse_digest_from_hex::<Sha256>(sha256),
            ..PackageRecord::new(
                PackageName::new_unchecked("cowsay"),
                "6.1".parse::<VersionWithSource>().unwrap(),
                "py3_none_any_0".parse::<BuildString>().unwrap(),
            )
        };
        let packages_dir = tempdir().unwrap();
        let cached = PackageCache::new(packages_dir.path())
            .get_or_fetch_wheel_from_url_with_retry(
                &record,
                url.clone(),
                ClientBuilder::new(Client::default()).build().into(),
                DoNotRetryPolicy,
                None,
                None,
            )
            .await
            .unwrap();
        server.abort();
        let _ = server.await;
        assert_eq!(
            cached.path(),
            packages_dir.path().join(format!(
                "wheels-v{CONVERSION_VERSION}/cowsay-6.1-py3_none_any_0"
            ))
        );
        let (index, _) = validate_package_directory(cached.path(), ValidationMode::Full).unwrap();
        assert_eq!(index.name, record.name);
        assert_eq!(index.depends, record.depends);
        assert!(
            cached
                .path()
                .join("site-packages/cowsay/__init__.py")
                .is_file()
        );
        assert_eq!(cached.sha256, record.sha256);
        assert_eq!(
            WheelJson::from_package_directory(cached.path())
                .unwrap()
                .conversion_version,
            CONVERSION_VERSION
        );

        // Reopen the cache with HTTP blocked to verify reuse across instances.
        let reused = PackageCache::new(packages_dir.path())
            .get_or_fetch_wheel_from_url_with_retry(
                &record,
                url,
                ClientBuilder::new(Client::default())
                    .with(OfflineMiddleware)
                    .build()
                    .into(),
                DoNotRetryPolicy,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(reused.path(), cached.path());
        assert_eq!(reused.revision(), cached.revision());
    }

    /// A helper middleware function that fails the first two requests.
    async fn fail_the_first_two_requests(
        State(count): State<Arc<Mutex<i32>>>,
        req: Request<Body>,
        next: Next,
    ) -> Result<Response, StatusCode> {
        let count = {
            let mut count = count.lock().await;
            *count += 1;
            *count
        };

        println!("Running middleware for request #{count} for {}", req.uri());
        if count <= 2 {
            println!("Discarding request!");
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }

        // requires the http crate to get the header name
        Ok(next.run(req).await)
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

        if count <= 2 {
            // println!("Cutting response body in half");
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
                Ok::<_, Infallible>(bytes.into_iter().collect::<Bytes>()),
                // The stream ends after sending partial data, simulating a premature close
            ]);
            let body = Body::from_stream(stream);
            return Ok(Response::new(body));
        }

        Ok(response)
    }

    /// A helper middleware function that simulates a broken pipe error
    /// by returning a stream that errors after sending partial data.
    #[allow(clippy::type_complexity)]
    async fn fail_with_broken_pipe(
        State((count, bytes)): State<(Arc<Mutex<i32>>, Arc<Mutex<usize>>)>,
        req: Request<Body>,
        next: Next,
    ) -> Result<Response, StatusCode> {
        let count = {
            let mut count = count.lock().await;
            *count += 1;
            *count
        };

        println!(
            "Running broken pipe middleware for request #{count} for {}",
            req.uri()
        );
        let response = next.run(req).await;

        if count <= 2 {
            // Get the full response body
            let body = response.into_body();
            let mut body = body.into_data_stream();
            let mut buffer = Vec::new();
            while let Some(Ok(chunk)) = body.next().await {
                buffer.extend(chunk);
            }

            let byte_count = *bytes.lock().await;
            // Create a stream that yields partial data then fails with broken pipe
            let partial_data: Bytes = buffer
                .into_iter()
                .take(byte_count)
                .collect::<Vec<u8>>()
                .into();

            let stream = stream::unfold((false, partial_data), |(has_sent, data)| async move {
                if has_sent {
                    // Return broken pipe error on second iteration
                    return Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::BrokenPipe,
                            "stream closed because of a broken pipe",
                        )),
                        (true, data),
                    ));
                }
                // Return the partial data first
                Some((Ok::<_, std::io::Error>(data.clone()), (true, data)))
            });

            let body = Body::from_stream(stream);
            return Ok(Response::new(body));
        }

        Ok(response)
    }

    #[allow(clippy::enum_variant_names)]
    enum Middleware {
        FailTheFirstTwoRequests,
        FailAfterBytes(usize),
        FailWithBrokenPipe(usize),
    }

    async fn redirect_to_prefix(
        axum::extract::Path((channel, subdir, file)): axum::extract::Path<(String, String, String)>,
    ) -> Redirect {
        Redirect::permanent(&format!("https://prefix.dev/{channel}/{subdir}/{file}"))
    }

    async fn test_flaky_package_cache(archive_name: &str, middleware: Middleware) {
        // Construct a service that serves raw files from the test directory
        // build our application with a route
        let router = Router::new()
            // `GET /` goes to `root`
            .route("/{channel}/{subdir}/{file}", get(redirect_to_prefix));

        // Construct a router that returns data from the static dir but fails the first
        // try.
        let request_count = Arc::new(Mutex::new(0));

        let router = match middleware {
            Middleware::FailTheFirstTwoRequests => router.layer(middleware::from_fn_with_state(
                request_count.clone(),
                fail_the_first_two_requests,
            )),
            Middleware::FailAfterBytes(size) => router.layer(middleware::from_fn_with_state(
                (request_count.clone(), Arc::new(Mutex::new(size))),
                fail_with_half_package,
            )),
            Middleware::FailWithBrokenPipe(size) => router.layer(middleware::from_fn_with_state(
                (request_count.clone(), Arc::new(Mutex::new(size))),
                fail_with_broken_pipe,
            )),
        };

        // Construct the server that will listen on localhost but with a *random port*.
        // The random port is very important because it enables creating
        // multiple instances at the same time. We need this to be able to run
        // tests in parallel.
        let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let service = router.into_make_service();
        tokio::spawn(axum::serve(listener, service).into_future());

        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());

        let server_url = Url::parse(&format!("http://localhost:{}", addr.port())).unwrap();
        let url = server_url.join(archive_name).unwrap();

        // Derive the key from the file name only; the path prefix would make an unsafe key.
        let identifier = CondaArchiveIdentifier::try_from_url(&url).unwrap();

        let client = ClientBuilder::new(Client::default()).build();

        // Do the first request without
        let result = cache
            .get_or_fetch_from_url_with_retry(
                identifier.clone(),
                url.clone(),
                client.clone().into(),
                DoNotRetryPolicy,
                None,
                None,
            )
            .await;

        // First request without retry policy should fail
        assert_matches!(result, Err(_));
        {
            let request_count_lock = request_count.lock().await;
            assert_eq!(*request_count_lock, 1, "Expected there to be 1 request");
        }

        let retry_policy = ExponentialBackoffBuilder::default().build_with_max_retries(3);
        let client = ClientBuilder::from_client(client)
            .with(RetryTransientMiddleware::new_with_policy(retry_policy))
            .build();

        // The second one should fail after the 2nd try
        let result = cache
            .get_or_fetch_from_url_with_retry(
                identifier,
                url,
                client.into(),
                retry_policy,
                None,
                None,
            )
            .await;

        assert!(result.is_ok());
        {
            let request_count_lock = request_count.lock().await;
            assert_eq!(*request_count_lock, 3, "Expected there to be 3 requests");
        }
    }

    #[tokio::test]
    async fn test_flaky() {
        let tar_bz2 = "conda-forge/win-64/conda-22.9.0-py310h5588dad_2.tar.bz2";
        let conda = "conda-forge/win-64/conda-22.11.1-py38haa244fe_1.conda";

        test_flaky_package_cache(tar_bz2, Middleware::FailTheFirstTwoRequests).await;
        test_flaky_package_cache(conda, Middleware::FailTheFirstTwoRequests).await;

        test_flaky_package_cache(tar_bz2, Middleware::FailAfterBytes(1000)).await;
        test_flaky_package_cache(conda, Middleware::FailAfterBytes(1000)).await;
        test_flaky_package_cache(conda, Middleware::FailAfterBytes(50)).await;

        test_flaky_package_cache(tar_bz2, Middleware::FailWithBrokenPipe(1000)).await;
        test_flaky_package_cache(conda, Middleware::FailWithBrokenPipe(1000)).await;
        test_flaky_package_cache(conda, Middleware::FailWithBrokenPipe(50)).await;
    }

    fn clobber_python_spec() -> MatchSpec {
        "clobber-python ==0.1.0 cpython".parse().unwrap()
    }

    #[tokio::test]
    async fn test_layer_filters_route_packages_to_different_layers() {
        let temp = tempdir().unwrap();
        let global = tempdir().unwrap();
        let spec = clobber_python_spec();
        let cache = PackageCache::new(global.path())
            .excluding_from_all_layers(spec.clone())
            .with_prepended_layer(PackageCacheLayer::new(temp.path()).with_filter(spec));

        let python = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let other = get_test_data_dir().join("clobber/clobber-pypy-0.1.0-h4616a5c_0.conda");

        let python_metadata = cache
            .get_or_fetch_from_path(&python, None, None)
            .await
            .unwrap();
        let other_metadata = cache
            .get_or_fetch_from_path(&other, None, None)
            .await
            .unwrap();

        assert!(python_metadata.path().starts_with(temp.path()));
        assert!(
            !global
                .path()
                .join(python_metadata.path().file_name().unwrap())
                .exists()
        );
        assert!(other_metadata.path().starts_with(global.path()));
        assert!(
            !temp
                .path()
                .join(other_metadata.path().file_name().unwrap())
                .exists()
        );
    }

    #[test]
    fn default_cache_does_not_infer_writability_from_permissions() {
        let dir = tempdir().unwrap();
        let original = dir.path().metadata().unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(dir.path(), readonly).unwrap();

        assert!(PackageCacheLayer::new(dir.path()).is_readonly());
        assert!(!PackageCache::new(dir.path()).layers()[0].is_readonly());

        std::fs::set_permissions(dir.path(), original).unwrap();
    }

    #[test]
    fn test_layer_accessors_preserve_configuration_and_order() {
        let readonly = tempdir().unwrap();
        let writable = tempdir().unwrap();
        let overlay = tempdir().unwrap();
        let spec = clobber_python_spec();

        // A read-only first layer is where `split_layers` reorders; `layers`
        // must keep the configured query order.
        let mut permissions = std::fs::metadata(readonly.path()).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(readonly.path(), permissions.clone()).unwrap();

        let cache = PackageCache::new_layered(
            [readonly.path(), writable.path()],
            false,
            ValidationMode::Full,
        )
        .with_cached_origin()
        .excluding_from_all_layers(spec.clone())
        .with_prepended_layer(
            PackageCacheLayer::new(overlay.path())
                .with_filter(spec.clone())
                .with_validation_mode(ValidationMode::Skip),
        );

        let paths: Vec<_> = cache.layers().iter().map(PackageCacheLayer::path).collect();
        assert_eq!(paths, [overlay.path(), readonly.path(), writable.path()]);
        assert!(cache.cache_origin());

        let [overlay_layer, readonly_layer, writable_layer] = cache.layers() else {
            panic!("expected three layers");
        };
        assert_eq!(overlay_layer.validation_mode(), ValidationMode::Skip);
        assert_eq!(
            overlay_layer.filter().includes(),
            std::slice::from_ref(&spec)
        );
        assert!(overlay_layer.filter().excludes().is_empty());
        for layer in [readonly_layer, writable_layer] {
            assert_eq!(layer.validation_mode(), ValidationMode::Full);
            assert!(layer.filter().includes().is_empty());
            assert_eq!(layer.filter().excludes(), std::slice::from_ref(&spec));
        }
        assert!(!PackageCache::new(writable.path()).cache_origin());

        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(readonly.path(), permissions).unwrap();
    }

    #[tokio::test]
    async fn test_layer_filters_apply_to_lookup_and_index() {
        let temp = tempdir().unwrap();
        let global = tempdir().unwrap();
        let package = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let identifier = CondaArchiveIdentifier::try_from_path(&package).unwrap();

        // Seed an entry that the subsequently routed cache must not use.
        PackageCache::new(global.path())
            .get_or_fetch_from_path(&package, None, None)
            .await
            .unwrap();

        let spec = clobber_python_spec();
        let cache = PackageCache::from_layers(
            [
                PackageCacheLayer::new(temp.path()).with_filter(spec.clone()),
                PackageCacheLayer::new(global.path()).excluding(spec),
            ],
            false,
        );

        assert!(
            !cache
                .index()
                .await
                .unwrap()
                .contains_path(identifier, &package)
        );
        let metadata = cache
            .get_or_fetch_from_path(&package, None, None)
            .await
            .unwrap();
        assert!(metadata.path().starts_with(temp.path()));
    }

    #[tokio::test]
    async fn test_first_eligible_layer_wins() {
        let first = tempdir().unwrap();
        let second = tempdir().unwrap();
        let package = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        for path in [first.path(), second.path()] {
            PackageCache::new(path)
                .get_or_fetch_from_path(&package, None, None)
                .await
                .unwrap();
        }

        let cache = PackageCache::from_layers(
            [
                PackageCacheLayer::new(first.path()),
                PackageCacheLayer::new(second.path()),
            ],
            false,
        );
        let metadata = cache
            .get_or_fetch_from_path(&package, None, None)
            .await
            .unwrap();
        assert!(metadata.path().starts_with(first.path()));
    }

    #[tokio::test]
    async fn test_layer_marked_read_only_is_read_but_never_written() {
        let shared = tempdir().unwrap();
        let local = tempdir().unwrap();
        let cached = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let missing = get_test_data_dir().join("clobber/clobber-pypy-0.1.0-h4616a5c_0.conda");
        PackageCache::new(shared.path())
            .get_or_fetch_from_path(&cached, None, None)
            .await
            .unwrap();

        // `shared` is writable on disk; only the flag keeps writes out of it.
        let cache = PackageCache::from_layers(
            [
                PackageCacheLayer::new(shared.path()).with_writable(Some(false)),
                PackageCacheLayer::new(local.path()).with_writable(Some(true)),
            ],
            false,
        );

        let hit = cache
            .get_or_fetch_from_path(&cached, None, None)
            .await
            .unwrap();
        assert!(hit.path().starts_with(shared.path()));

        let miss = cache
            .get_or_fetch_from_path(&missing, None, None)
            .await
            .unwrap();
        assert!(miss.path().starts_with(local.path()));
        assert!(
            !shared
                .path()
                .join(miss.path().file_name().unwrap())
                .exists()
        );
        let _lock = cache.acquire_global_lock().await.unwrap();
        assert!(local.path().join(".cache.lock").exists());
        assert!(!shared.path().join(".cache.lock").exists());
    }

    #[tokio::test]
    async fn test_read_only_layer_direct_validation_never_writes() {
        let shared = tempdir().unwrap();
        let source = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let key: CacheKey = CondaArchiveIdentifier::try_from_path(&source)
            .unwrap()
            .into();
        let populated = PackageCache::new(shared.path())
            .get_or_fetch_from_path(&source, None, None)
            .await
            .unwrap();
        let metadata = cache_lock::metadata_path(populated.path());
        std::fs::remove_file(&metadata).unwrap();
        let layer = PackageCacheLayer::new(shared.path()).with_writable(Some(false));
        let fetch = |_| async {
            Err::<Option<rattler_digest::Sha256Hash>, _>(std::io::Error::other(
                "read-only fetch must not run",
            ))
        };

        let hit = layer.validate_or_fetch(fetch, &key, None).await.unwrap();
        assert_eq!(hit.path(), populated.path());
        assert!(!metadata.exists());

        let index = populated.path().join("info/index.json");
        std::fs::write(&index, b"invalid").unwrap();
        assert_matches!(
            layer.validate_or_fetch(fetch, &key, None).await,
            Err(PackageCacheLayerError::InvalidPackage)
        );
        assert_eq!(std::fs::read(&index).unwrap(), b"invalid");
        assert!(!metadata.exists());

        let absent = shared.path().join("absent");
        let layer = PackageCacheLayer::new(&absent).with_writable(Some(false));
        assert_matches!(
            layer.validate_or_fetch(fetch, &key, None).await,
            Err(PackageCacheLayerError::InvalidPackage)
        );
        assert!(!absent.exists());
    }

    #[tokio::test]
    async fn required_layer_is_only_touched_on_a_miss() {
        let root = tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        let package = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        PackageCache::new(&second)
            .get_or_fetch_from_path(&package, None, None)
            .await
            .unwrap();
        let cache = PackageCache::from_layers(
            [
                PackageCacheLayer::new(&first).with_writable(Some(true)),
                PackageCacheLayer::new(&second),
            ],
            false,
        );
        assert!(
            cache
                .get_or_fetch_from_path(&package, None, None)
                .await
                .unwrap()
                .path()
                .starts_with(second)
        );
        assert!(!first.exists());
        let missing = get_test_data_dir().join("clobber/clobber-pypy-0.1.0-h4616a5c_0.conda");
        assert!(
            cache
                .get_or_fetch_from_path(&missing, None, None)
                .await
                .unwrap()
                .path()
                .starts_with(first)
        );
    }

    #[test]
    fn only_detect_retries_destination_write_denials() {
        use std::io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem, StorageFull};
        let detect = PackageCacheLayer::new("one");
        let required = detect.clone().with_writable(Some(true));
        let destination = |kind: std::io::ErrorKind| {
            PackageCacheLayerError::DestinationWrite("creating metadata".to_owned(), kind.into())
        };
        let mut attempts = super::WriteAttempts::default();
        for (path, kind) in [("one", PermissionDenied), ("two", ReadOnlyFilesystem)] {
            attempts
                .failed(&PackageCacheLayer::new(path), destination(kind))
                .unwrap();
            let err = attempts.failed(&required, destination(kind)).unwrap_err();
            assert_matches!(err, PackageCacheError::WriteFailed(_));
            assert!(err.to_string().contains("one: creating metadata"));
        }
        let message = attempts.exhausted().to_string();
        let mut lines = message.lines().skip(1);
        for (path, kind) in [("one", PermissionDenied), ("two", ReadOnlyFilesystem)] {
            let line = lines.next().unwrap();
            assert!(line.contains(path) && line.contains(&std::io::Error::from(kind).to_string()));
        }
        let mut attempts = super::WriteAttempts::default();
        assert!(attempts.failed(&detect, destination(StorageFull)).is_err());
        let fetch_error =
            PackageCacheLayerError::FetchError(Arc::new(std::io::Error::from(PermissionDenied)));
        assert_matches!(
            attempts.failed(&detect, fetch_error),
            Err(PackageCacheError::LayerError(_))
        );
    }

    #[tokio::test]
    async fn denied_wheel_metadata_respects_layer_policy() {
        let root = tempdir().unwrap();
        let team = root.path().join("team");
        let local = root.path().join("local");
        let archive = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let key = CacheKey::from(CondaArchiveIdentifier::try_from_path(&archive).unwrap())
            .with_wheel_namespace();
        let metadata = cache_lock::metadata_path(&team.join(key.relative_path().unwrap()));
        std::fs::create_dir_all(metadata.parent().unwrap()).unwrap();
        let file = std::fs::File::create(&metadata).unwrap();
        let original = file.metadata().unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        file.set_permissions(readonly).unwrap();
        // A privileged account can write even after setting the read-only bit.
        if std::fs::OpenOptions::new()
            .write(true)
            .open(&metadata)
            .is_err()
        {
            let cache = |writable| {
                PackageCache::from_layers(
                    [
                        PackageCacheLayer::new(&team).with_writable(writable),
                        PackageCacheLayer::new(&local),
                    ],
                    false,
                )
            };
            let fetch = |_| async { Ok::<_, std::io::Error>(None) };
            let err = cache(Some(true))
                .get_or_fetch(key.clone(), fetch, None)
                .await
                .unwrap_err();
            assert_matches!(err, PackageCacheError::WriteFailed(_));
            assert!(err.to_string().contains(&team.display().to_string()));
            assert!(!local.exists());
            let hit = cache(None).get_or_fetch(key, fetch, None).await.unwrap();
            assert!(hit.path().starts_with(local));
        }
        file.set_permissions(original).unwrap();
    }

    #[tokio::test]
    async fn test_no_eligible_writable_layer() {
        let layer = tempdir().unwrap();
        let cache = PackageCache::from_layers(
            [PackageCacheLayer::new(layer.path()).with_filter(clobber_python_spec())],
            false,
        );
        let package = get_test_data_dir().join("clobber/clobber-pypy-0.1.0-h4616a5c_0.conda");

        assert_matches!(
            cache.get_or_fetch_from_path(&package, None, None).await,
            Err(PackageCacheError::NoWritableLayers)
        );
    }

    /// An index over a cache directory that does not exist yet is empty rather
    /// than an error: a cache is allowed to be cold.
    #[tokio::test]
    async fn test_cache_index_of_missing_directory_is_empty() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path().join("does-not-exist"));

        assert!(cache.index().await.unwrap().is_empty());
    }

    /// Pins the agreement between the location the cache writes a package to
    /// and the location the index reads it back from, and the snapshot
    /// semantics of an index taken before the package arrived.
    #[tokio::test]
    async fn test_cache_index_reports_cached_packages() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());
        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let identifier = CondaArchiveIdentifier::try_from_path(&package_path).unwrap();

        let before = cache.index().await.unwrap();
        assert!(before.is_empty());
        assert!(!before.contains_path(identifier.clone(), &package_path));

        cache
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        let after = cache.index().await.unwrap();
        assert_eq!(after.len(), 1);
        assert!(after.contains_path(identifier.clone(), &package_path));

        // The earlier snapshot keeps describing the cache as it was.
        assert!(!before.contains_path(identifier, &package_path));
    }

    /// A package sharing a cached entry's name, version and build string but
    /// carrying a different hash is not the cached package. `get_or_fetch`
    /// re-downloads it, so the index must not report it as present.
    #[tokio::test]
    async fn test_cache_index_rejects_hash_mismatch() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());
        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        let mut record = PackageRecord::new(
            PackageName::new_unchecked("clobber-python"),
            "0.1.0".parse::<VersionWithSource>().unwrap(),
            "cpython".parse::<BuildString>().unwrap(),
        );
        record.sha256 = Some(compute_file_digest::<Sha256>(&package_path).unwrap());

        cache
            .get_or_fetch_from_path(&package_path, Some(&record), None)
            .await
            .unwrap();

        let index = cache.index().await.unwrap();

        // The record as cached is found.
        assert!(index.contains_path(&record, &package_path));

        // The same name-version-build with a different hash is not, because
        // installing it would still require a download.
        let mut rebuilt = record.clone();
        rebuilt.sha256 = Some(
            parse_digest_from_hex::<rattler_digest::Sha256>(
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            )
            .unwrap(),
        );
        assert_ne!(rebuilt.sha256, record.sha256);
        assert!(
            !index.contains_path(&rebuilt, &package_path),
            "a differing sha256 must not be reported as cached"
        );
    }

    /// A record cached from one place is reported as present for a record
    /// naming another, as long as the package itself matches: a plain cache
    /// does not key entries by origin, and `get_or_fetch` would serve exactly
    /// this entry. The sha256 still has to agree.
    #[tokio::test]
    async fn test_cache_index_contains_record() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());
        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        let mut package_record = PackageRecord::new(
            PackageName::new_unchecked("clobber-python"),
            "0.1.0".parse::<VersionWithSource>().unwrap(),
            "cpython".parse::<BuildString>().unwrap(),
        );
        package_record.sha256 = Some(compute_file_digest::<Sha256>(&package_path).unwrap());

        let record = RepoDataRecord {
            package_record: package_record.clone(),
            url: Url::parse("https://example.com/noarch/clobber-python-0.1.0-cpython.conda")
                .unwrap(),
            channel: None,
            identifier: CondaArchiveIdentifier::try_from_path(&package_path)
                .unwrap()
                .into(),
        };

        assert!(!cache.index().await.unwrap().contains_record(&record));

        cache
            .get_or_fetch_from_path(&package_path, Some(&package_record), None)
            .await
            .unwrap();

        assert!(cache.index().await.unwrap().contains_record(&record));
    }

    /// With origin caching enabled the same package coming from a different
    /// place is a different entry, and the index must agree with that.
    #[tokio::test]
    async fn test_cache_index_distinguishes_origins() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path()).with_cached_origin();
        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let identifier = CondaArchiveIdentifier::try_from_path(&package_path).unwrap();

        cache
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        let index = cache.index().await.unwrap();
        assert!(index.contains_path(identifier.clone(), &package_path));
        assert!(!index.contains_path(identifier, Path::new("/somewhere/else.conda")));
    }

    /// An entry whose hash is unreadable is not reported as present for a
    /// record that carries a sha256, because `get_or_fetch` would re-fetch it.
    /// It still counts for a record without a sha256.
    #[tokio::test]
    async fn test_cache_index_entries_with_unreadable_metadata() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());
        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        let mut record = PackageRecord::new(
            PackageName::new_unchecked("clobber-python"),
            "0.1.0".parse::<VersionWithSource>().unwrap(),
            "cpython".parse::<BuildString>().unwrap(),
        );
        record.sha256 = Some(compute_file_digest::<Sha256>(&package_path).unwrap());

        cache
            .get_or_fetch_from_path(&package_path, Some(&record), None)
            .await
            .unwrap();

        // Truncate the metadata of every entry, as an interrupted write or an
        // entry from before hash recording would leave it.
        for entry in fs_err::read_dir(packages_dir.path()).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                fs_err::write(cache_lock::metadata_path(&entry.path()), b"x").unwrap();
            }
        }

        let index = cache.index().await.unwrap();
        assert!(
            !index.contains_path(&record, &package_path),
            "an entry without a hash cannot vouch for a record with one"
        );
        record.sha256 = None;
        assert!(index.contains_path(&record, &package_path));
    }

    /// A `file:` record on an origin-keyed cache is stored through
    /// `get_or_fetch_from_path`, which hashes the path. The record lookup has
    /// to take that same branch or the origin hashes disagree and a cached
    /// local package is reported absent.
    ///
    /// The path is derived from the URL on both sides, as the installer does:
    /// the hash covers the literal path bytes, and only the URL round trip
    /// yields the same spelling on every platform.
    #[tokio::test]
    async fn test_cache_index_contains_record_with_file_url_origin() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path()).with_cached_origin();
        let record_url = Url::from_file_path(
            get_test_data_dir()
                .join("clobber/clobber-python-0.1.0-cpython.conda")
                .canonicalize()
                .unwrap(),
        )
        .unwrap();
        let package_path = record_url.to_file_path().unwrap();

        cache
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        let record = RepoDataRecord {
            package_record: PackageRecord::new(
                PackageName::new_unchecked("clobber-python"),
                "0.1.0".parse::<VersionWithSource>().unwrap(),
                "cpython".parse::<BuildString>().unwrap(),
            ),
            url: record_url,
            channel: None,
            identifier: CondaArchiveIdentifier::try_from_path(&package_path)
                .unwrap()
                .into(),
        };

        assert!(
            cache.index().await.unwrap().contains_record(&record),
            "a file: record must be looked up the way the installer stores it"
        );
    }

    /// The index must see past an earlier layer whose entry records a
    /// different hash: `get_or_fetch` walks on to a later layer and serves
    /// the matching entry from there, so the index has to report it present.
    #[tokio::test]
    async fn test_cache_index_sees_past_a_conflicting_layer() {
        let layer1_dir = tempdir().unwrap();
        let layer2_dir = tempdir().unwrap();
        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        let mut record = PackageRecord::new(
            PackageName::new_unchecked("clobber-python"),
            "0.1.0".parse::<VersionWithSource>().unwrap(),
            "cpython".parse::<BuildString>().unwrap(),
        );
        record.sha256 = Some(compute_file_digest::<Sha256>(&package_path).unwrap());

        // The later layer holds the real package with its real hash.
        PackageCache::new(layer2_dir.path())
            .get_or_fetch_from_path(&package_path, Some(&record), None)
            .await
            .unwrap();

        // The earlier layer holds an entry of the same name whose recorded
        // hash disagrees, as a rebuilt package under an unchanged version and
        // build string would leave behind.
        let segment = fs_err::read_dir(layer2_dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .expect("the populated layer holds the package directory")
            .file_name();
        let conflicting_path = layer1_dir.path().join(&segment);
        fs_err::create_dir(&conflicting_path).unwrap();
        let bogus_sha = parse_digest_from_hex::<Sha256>(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )
        .unwrap();
        cache_lock::CacheMetadataFile::acquire(&cache_lock::metadata_path(&conflicting_path))
            .await
            .unwrap()
            .write_revision_and_sha(1, Some(&bogus_sha))
            .await
            .unwrap();

        let cache = PackageCache::new_layered(
            [layer1_dir.path(), layer2_dir.path()],
            false,
            ValidationMode::default(),
        );
        let index = cache.index().await.unwrap();

        assert!(
            index.contains_path(&record, &package_path),
            "the matching hash in the later layer must be found"
        );

        // What the index promises, lookup has to deliver: this cache object
        // has never touched either entry, and still must serve the package
        // from the later layer instead of fetching.
        let key = CacheKey::from(CondaArchiveIdentifier::try_from_path(&package_path).unwrap())
            .with_sha256(record.sha256.unwrap());
        cache
            .get_or_fetch(
                key,
                |_destination| async move {
                    Err::<Option<_>, std::io::Error>(std::io::Error::other(
                        "an indexed package must be served without fetching",
                    ))
                },
                None,
            )
            .await
            .expect("the package is served from the later layer");
    }

    #[tokio::test]
    async fn test_multi_process() {
        let packages_dir = tempdir().unwrap();
        let cache_a = PackageCache::new(packages_dir.path());
        let cache_b = PackageCache::new(packages_dir.path());
        let cache_c = PackageCache::new(packages_dir.path());

        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        // Get the file to the cache
        let cache_a_lock = cache_a
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        assert_eq!(cache_a_lock.revision(), 2);

        // Get the file to the cache
        let cache_b_lock = cache_b
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        assert_eq!(cache_b_lock.revision(), 2);

        // Now delete the index.json from the cache entry, effectively
        // corrupting the cache.
        std::fs::remove_file(cache_a_lock.path().join("info/index.json")).unwrap();

        // Drop previous locks to ensure the package is not locked.
        drop(cache_a_lock);
        drop(cache_b_lock);

        // Get the file to the cache
        let cache_c_lock = cache_c
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        assert_eq!(cache_c_lock.revision(), 4);
    }

    fn get_file_name_from_path(path: &Path) -> &str {
        path.file_name().unwrap().to_str().unwrap()
    }

    #[tokio::test]
    async fn test_origin_hash_from_path() {
        let packages_dir = tempdir().unwrap();
        let package_cache_with_origin_hash = PackageCache::new(packages_dir.path());
        let package_cache_without_origin_hash =
            PackageCache::new(packages_dir.path()).with_cached_origin();

        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        let cache_metadata_with_origin_hash = package_cache_with_origin_hash
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        let file_name = get_file_name_from_path(cache_metadata_with_origin_hash.path());
        assert_eq!(file_name, "clobber-python-0.1.0-cpython");

        let cache_metadata_without_origin_hash = package_cache_without_origin_hash
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        let file_name = get_file_name_from_path(cache_metadata_without_origin_hash.path());
        let path_hash = compute_bytes_digest::<Sha256>(package_path.to_string_lossy().as_bytes());
        let expected_file_name = format!("clobber-python-0.1.0-cpython-{}", hex::encode(path_hash));
        assert_eq!(file_name, expected_file_name);
    }

    #[tokio::test]
    // A malicious channel can put path separators or parent-directory references
    // in the `build` (or `name`) of a repodata record. These must never be
    // interpreted as path components when materializing the package into the
    // cache, otherwise the package escapes the cache root
    // (GHSA-h672-p7h7-97v9).
    async fn test_get_or_fetch_rejects_path_traversal_build_string() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());

        let record = PackageRecord::new(
            PackageName::new_unchecked("demo"),
            "1.0".parse::<VersionWithSource>().unwrap(),
            BuildString::new_unchecked(r"x\..\..\..\escaped"),
        );
        let key = CacheKey::from(&record);

        // The fetch closure must never run: the malicious key has to be rejected
        // before any filesystem materialization happens.
        let fetch_called = Arc::new(AtomicBool::new(false));
        let fetch_called_inner = fetch_called.clone();
        let result = cache
            .get_or_fetch(
                key,
                move |destination: PathBuf| {
                    let fetch_called_inner = fetch_called_inner.clone();
                    async move {
                        fetch_called_inner.store(true, Ordering::Release);
                        std::fs::create_dir_all(&destination).unwrap();
                        std::fs::write(destination.join("payload.txt"), b"escaped").unwrap();
                        Ok::<_, Infallible>(None)
                    }
                },
                None,
            )
            .await;

        assert!(
            result.is_err(),
            "malicious build string must be rejected, got {result:?}"
        );
        assert!(
            !fetch_called.load(Ordering::Acquire),
            "fetch must not run for a rejected cache key"
        );
    }

    #[tokio::test]
    // Test if packages with different sha's are replaced even though they share the
    // same BucketKey.
    pub async fn test_package_cache_key_with_sha() {
        let tar_archive_path = tools::download_and_cache_file_async("https://conda.anaconda.org/robostack/linux-64/ros-noetic-rosbridge-suite-0.11.14-py39h6fdeb60_14.tar.bz2".parse().unwrap(), "4dd9893f1eee45e1579d1a4f5533ef67a84b5e4b7515de7ed0db1dd47adc6bc8").await.unwrap();

        // Create a temporary directory to store the packages
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());

        // Set the sha256 of the package
        let key: CacheKey = CondaArchiveIdentifier::try_from_path(&tar_archive_path)
            .unwrap()
            .into();
        let key = key.with_sha256(
            parse_digest_from_hex::<Sha256>(
                "4dd9893f1eee45e1579d1a4f5533ef67a84b5e4b7515de7ed0db1dd47adc6bc8",
            )
            .unwrap(),
        );

        // Get the package to the cache
        let cloned_archive_path = tar_archive_path.clone();
        let cache_metadata = cache
            .get_or_fetch(
                key.clone(),
                move |destination| {
                    let cloned_archive_path = cloned_archive_path.clone();
                    async move {
                        rattler_package_streaming::tokio::fs::extract(
                            &cloned_archive_path,
                            &destination,
                        )
                        .await
                        .map(|result| Some(result.sha256))
                    }
                },
                None,
            )
            .await
            .unwrap();

        let sha_1 = cache_metadata.sha256.expect("expected sha256 to be set");
        drop(cache_metadata);

        let new_sha = parse_digest_from_hex::<Sha256>(
            "5dd9893f1eee45e1579d1a4f5533ef67a84b5e4b7515de7ed0db1dd47adc6bc9",
        )
        .unwrap();
        let key = key.with_sha256(new_sha);
        // Change the sha256 of the package
        // And expect the package to be fetched again
        let should_run = Arc::new(AtomicBool::new(false));
        let cloned = should_run.clone();
        let cache_metadata = cache
            .get_or_fetch(
                key.clone(),
                move |destination| {
                    let tar_archive_path = tar_archive_path.clone();
                    cloned.store(true, Ordering::Release);
                    async move {
                        rattler_package_streaming::tokio::fs::extract(
                            &tar_archive_path,
                            &destination,
                        )
                        .await
                        .map(|result| Some(result.sha256))
                    }
                },
                None,
            )
            .await
            .unwrap();
        assert!(
            should_run.load(Ordering::Relaxed),
            "fetch function should run again"
        );
        assert_eq!(
            cache_metadata.sha256,
            Some(sha_1),
            "expected the sha256 of the fetched archive, not the requested one"
        );
    }

    #[derive(Debug)]
    pub struct PackageInstallInfo {
        pub url: Url,
        // is_readonly=true and layer_num=0 means this package will be installed to the first readonly cache layer
        pub is_readonly: bool,
        pub layer_num: usize,
        pub expected_sha: String,
    }

    /// A helper function to create a layered cache, and install packages to specific layers
    async fn create_layered_cache(
        readonly_layer_count: usize,
        writable_layer_count: usize,
        packages: Vec<PackageInstallInfo>, // Use the new struct
    ) -> (PackageCache, Vec<TempDir>) {
        let mut readonly_dirs = Vec::new();
        let mut writable_dirs = Vec::new();

        for _ in 0..readonly_layer_count {
            readonly_dirs.push(tempdir().unwrap());
        }

        for _ in 0..writable_layer_count {
            writable_dirs.push(tempdir().unwrap());
        }

        let all_layers_paths: Vec<TempDir> =
            readonly_dirs.into_iter().chain(writable_dirs).collect();

        let cache = PackageCache::new_layered(
            all_layers_paths.iter().map(|dir| dir.path().to_path_buf()),
            false,
            ValidationMode::default(),
        );

        let (readonly_layers, writable_layers) = cache.inner.layers.split_at(readonly_layer_count);

        // Install the packages to the appropriate layers
        for package in packages {
            let layer = if package.is_readonly {
                &readonly_layers[package.layer_num]
            } else {
                &writable_layers[package.layer_num]
            };
            let tar_archive_path =
                tools::download_and_cache_file_async(package.url, &package.expected_sha)
                    .await
                    .unwrap();

            let key: CacheKey = CondaArchiveIdentifier::try_from_path(&tar_archive_path)
                .unwrap()
                .into();
            let key =
                key.with_sha256(parse_digest_from_hex::<Sha256>(&package.expected_sha).unwrap());

            layer
                .validate_or_fetch(
                    move |destination| {
                        let tar_archive_path = tar_archive_path.clone();
                        async move {
                            rattler_package_streaming::tokio::fs::extract(
                                &tar_archive_path,
                                &destination,
                            )
                            .await
                            .map(|result| Some(result.sha256))
                        }
                    },
                    &key,
                    None,
                )
                .await
                .unwrap();
        }

        for layer in readonly_layers {
            #[cfg(unix)]
            std::fs::set_permissions(
                &layer.path,
                std::os::unix::fs::PermissionsExt::from_mode(0o555), // r_x r_x r_x
            )
            .unwrap();
            #[cfg(windows)]
            {
                let mut perms = std::fs::metadata(&layer.path).unwrap().permissions();
                perms.set_readonly(true); // Remove write permissions
                std::fs::set_permissions(&layer.path, perms).unwrap();
            }
        }
        (cache, all_layers_paths)
    }

    #[tokio::test]
    async fn test_package_only_in_readonly() {
        // Create one readonly layer and one writable layer, and install the package to the readonly layer
        let url: Url =  "https://conda.anaconda.org/robostack/linux-64/ros-noetic-rosbridge-suite-0.11.14-py39h6fdeb60_14.tar.bz2".parse().unwrap();
        let sha = "4dd9893f1eee45e1579d1a4f5533ef67a84b5e4b7515de7ed0db1dd47adc6bc8".to_string();
        let (cache, _dirs) = create_layered_cache(
            1,
            1,
            vec![PackageInstallInfo {
                url: url.clone(),
                is_readonly: true,
                layer_num: 0,
                expected_sha: sha.clone(),
            }],
        )
        .await;

        let cache_key = CacheKey::from(CondaArchiveIdentifier::try_from_url(&url).unwrap());
        let cache_key = cache_key.with_sha256(parse_digest_from_hex::<Sha256>(&sha).unwrap());

        let should_run = Arc::new(AtomicBool::new(false));
        let cloned = should_run.clone();

        // Fetch function shouldn't run
        cache
            .get_or_fetch(
                cache_key.clone(),
                move |_destination| {
                    cloned.store(true, Ordering::Relaxed);
                    async { Ok::<_, PackageCacheError>(None) }
                },
                None,
            )
            .await
            .unwrap();

        assert!(
            !should_run.load(Ordering::Relaxed),
            "fetch function should not be run"
        );
    }

    #[tokio::test]
    async fn test_package_only_in_writable() {
        // Create one readonly layer and one writable layer, and install the package to the readonly layer
        let url: Url =  "https://conda.anaconda.org/robostack/linux-64/ros-noetic-rosbridge-suite-0.11.14-py39h6fdeb60_14.tar.bz2".parse().unwrap();
        let sha = "4dd9893f1eee45e1579d1a4f5533ef67a84b5e4b7515de7ed0db1dd47adc6bc8".to_string();
        let (cache, _dirs) = create_layered_cache(
            1,
            1,
            vec![PackageInstallInfo {
                url: url.clone(),
                is_readonly: false,
                layer_num: 0,
                expected_sha: sha.clone(),
            }],
        )
        .await;

        let cache_key = CacheKey::from(CondaArchiveIdentifier::try_from_url(&url).unwrap());
        let cache_key = cache_key.with_sha256(parse_digest_from_hex::<Sha256>(&sha).unwrap());

        let should_run = Arc::new(AtomicBool::new(false));
        let cloned = should_run.clone();

        // Fetch function shouldn't run
        cache
            .get_or_fetch(
                cache_key.clone(),
                move |_destination| {
                    cloned.store(true, Ordering::Relaxed);
                    async { Ok::<_, PackageCacheError>(None) }
                },
                None,
            )
            .await
            .unwrap();

        assert!(
            !should_run.load(Ordering::Relaxed),
            "fetch function should not be run"
        );
    }

    #[tokio::test]
    async fn test_package_not_in_any_layer() {
        // Create one readonly layer and one writable layer, and install a package to the readonly layer
        let url: Url =  "https://conda.anaconda.org/robostack/linux-64/ros-noetic-rosbridge-suite-0.11.14-py39h6fdeb60_14.tar.bz2".parse().unwrap();
        let sha = "4dd9893f1eee45e1579d1a4f5533ef67a84b5e4b7515de7ed0db1dd47adc6bc8".to_string();
        let (cache, _dirs) = create_layered_cache(
            1,
            1,
            vec![PackageInstallInfo {
                url: url.clone(),
                is_readonly: true,
                layer_num: 0,
                expected_sha: sha.clone(),
            }],
        )
        .await;

        // Request a different package, not installed in any layer
        let other_url: Url =
            "https://conda.anaconda.org/conda-forge/win-64/mamba-1.1.0-py39hb3d9227_2.conda"
                .parse()
                .unwrap();
        let other_sha =
            "c172acdf9cb7655dd224879b30361a657b09bb084b65f151e36a2b51e51a080a".to_string();

        let cache_key = CacheKey::from(CondaArchiveIdentifier::try_from_url(&other_url).unwrap());
        let cache_key = cache_key.with_sha256(parse_digest_from_hex::<Sha256>(&other_sha).unwrap());

        let should_run = Arc::new(AtomicBool::new(false));
        let cloned = should_run.clone();

        let tar_archive_path = tools::download_and_cache_file_async(other_url, &other_sha)
            .await
            .unwrap();

        // The fetch function should run
        cache
            .get_or_fetch(
                cache_key.clone(),
                move |destination: PathBuf| {
                    let tar_archive_path = tar_archive_path.clone();
                    cloned.store(true, Ordering::Release);
                    async move {
                        rattler_package_streaming::tokio::fs::extract(
                            &tar_archive_path,
                            &destination,
                        )
                        .await
                        .map(|result| Some(result.sha256))
                    }
                },
                None,
            )
            .await
            .unwrap();

        assert!(
            should_run.load(Ordering::Relaxed),
            "fetch function should run again"
        );
    }

    #[tokio::test]
    // Two local packages that share the same name, version and build string
    // but have different content must not collide in the cache: the sha256
    // from the record is part of the cache key, so a stale entry is
    // re-extracted instead of being served for every later package.
    async fn test_get_or_fetch_from_path_record_replaces_stale_package() {
        let cpython_archive =
            get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let pypy_archive = get_test_data_dir().join("clobber/clobber-python-0.1.0-pypy.conda");

        // Both records claim the same name-version-build, so they map to the
        // same cache directory, but each carries the sha256 of its archive.
        let record_for = |archive: &Path| {
            let mut record = PackageRecord::new(
                PackageName::new_unchecked("clobber-python"),
                "0.1.0".parse::<VersionWithSource>().unwrap(),
                "cpython".parse::<BuildString>().unwrap(),
            );
            record.sha256 = Some(compute_file_digest::<Sha256>(archive).unwrap());
            record
        };

        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());

        let cache_metadata = cache
            .get_or_fetch_from_path(&cpython_archive, Some(&record_for(&cpython_archive)), None)
            .await
            .unwrap();
        assert_eq!(cache_metadata.revision(), 2);
        assert_eq!(
            std::fs::read(cache_metadata.path().join("bin/python")).unwrap(),
            b"cpython\n"
        );
        drop(cache_metadata);

        // Fetching a different package with the same name-version-build must
        // re-extract instead of serving the stale cpython content.
        let pypy_record = record_for(&pypy_archive);
        let cache_metadata = cache
            .get_or_fetch_from_path(&pypy_archive, Some(&pypy_record), None)
            .await
            .unwrap();
        assert_eq!(
            cache_metadata.revision(),
            4,
            "expected the stale cache entry to be re-extracted"
        );
        assert_eq!(cache_metadata.sha256, pypy_record.sha256);
        assert!(
            !cache_metadata.path().join("bin/python").exists(),
            "stale content from the previously cached package was served"
        );

        // The cache metadata stores the 8-byte revision plus the 32-byte
        // sha256; without the sha the stale-entry check can never fire.
        let lock_contents = std::fs::read(
            packages_dir
                .path()
                .join("clobber-python-0.1.0-cpython.lock"),
        )
        .unwrap();
        assert_eq!(lock_contents.len(), 40);
        assert_eq!(&lock_contents[8..], pypy_record.sha256.unwrap().as_slice());
    }

    #[tokio::test]
    // A package fetched without a known sha256 is recorded under the sha256
    // of the archive that was extracted. A later request for a different
    // package with the same name-version-build but a known sha256 must not be
    // served the cached one.
    async fn test_entry_without_wanted_sha_is_recorded_with_computed_sha() {
        let cpython_archive =
            get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        // A record without a sha256.
        let mut record = PackageRecord::new(
            PackageName::new_unchecked("clobber-python"),
            "0.1.0".parse::<VersionWithSource>().unwrap(),
            "cpython".parse::<BuildString>().unwrap(),
        );

        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());

        let cache_metadata = cache
            .get_or_fetch_from_path(&cpython_archive, Some(&record), None)
            .await
            .unwrap();
        let cpython_sha = compute_file_digest::<Sha256>(&cpython_archive).unwrap();
        assert_eq!(cache_metadata.sha256, Some(cpython_sha));

        let pypy_archive = get_test_data_dir().join("clobber/clobber-python-0.1.0-pypy.conda");
        record.sha256 = Some(compute_file_digest::<Sha256>(&pypy_archive).unwrap());
        let cache_metadata = cache
            .get_or_fetch_from_path(&pypy_archive, Some(&record), None)
            .await
            .unwrap();
        assert_eq!(cache_metadata.revision(), 4);
        assert_eq!(cache_metadata.sha256, record.sha256);
        assert!(
            !cache_metadata.path().join("bin/python").exists(),
            "content of the previously cached package was served"
        );
    }

    #[tokio::test]
    // A record whose sha256 does not match the local archive is rejected
    // instead of being cached under the archive's hash.
    async fn test_get_or_fetch_from_path_rejects_hash_mismatch() {
        let cpython_archive =
            get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
        let pypy_archive = get_test_data_dir().join("clobber/clobber-python-0.1.0-pypy.conda");

        let mut record = PackageRecord::new(
            PackageName::new_unchecked("clobber-python"),
            "0.1.0".parse::<VersionWithSource>().unwrap(),
            "cpython".parse::<BuildString>().unwrap(),
        );
        record.sha256 = Some(compute_file_digest::<Sha256>(&pypy_archive).unwrap());

        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());
        let err = cache
            .get_or_fetch_from_path(&cpython_archive, Some(&record), None)
            .await
            .unwrap_err();
        let PackageCacheError::LayerError(err) = err else {
            panic!("unexpected error: {err:?}");
        };
        assert_matches!(
            err.downcast_ref::<PackageCacheLayerError>(),
            Some(PackageCacheLayerError::FetchError(err))
                if matches!(
                    err.downcast_ref::<ExtractError>(),
                    Some(ExtractError::HashMismatch { .. })
                )
        );
        assert!(
            !packages_dir
                .path()
                .join("clobber-python-0.1.0-cpython")
                .exists()
        );
    }

    /// Serves `archive` from a local HTTP server and returns its URL.
    async fn serve_archive(archive: PathBuf) -> Url {
        let file_name = archive.file_name().unwrap().to_str().unwrap().to_owned();
        let router = Router::new().route(
            &format!("/{file_name}"),
            get(move || {
                let archive = archive.clone();
                async move { fs_err::read(archive).unwrap() }
            }),
        );

        let listener = tokio::net::TcpListener::bind(SocketAddr::new([127, 0, 0, 1].into(), 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(axum::serve(listener, router.into_make_service()).into_future());

        Url::parse(&format!("http://localhost:{port}/{file_name}")).unwrap()
    }

    /// The first response is an archive that writes a file and then fails to
    /// extract, the retry gets the genuine archive. The cache entry must hold
    /// only the genuine package, even though it is stored under its hash.
    #[tokio::test]
    async fn test_retry_discards_files_of_failed_attempt() {
        let archive = get_test_data_dir().join("clobber/clobber-1-0.1.0-h4616a5c_0.tar.bz2");
        let file_name = archive.file_name().unwrap().to_str().unwrap().to_owned();
        let genuine = fs_err::read(&archive).unwrap();

        let noise = |seed: u32, len: usize| {
            let mut state = seed;
            (0..len)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect::<Vec<u8>>()
        };
        let mut tar = tar::Builder::new(Vec::new());
        for (name, seed) in [("planted.txt", 1), ("zz_tail.bin", 2)] {
            let data = noise(seed, 300_000);
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, &data[..]).unwrap();
        }
        let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        std::io::Write::write_all(&mut encoder, &tar.into_inner().unwrap()).unwrap();
        let mut failing = encoder.finish().unwrap();
        failing.truncate(failing.len() - 100_000);

        let served_failing = Arc::new(AtomicBool::new(false));
        let router = Router::new().route(
            &format!("/{file_name}"),
            get(move || {
                let body = if served_failing.swap(true, Ordering::SeqCst) {
                    genuine.clone()
                } else {
                    failing.clone()
                };
                async move { body }
            }),
        );
        let listener = tokio::net::TcpListener::bind(SocketAddr::new([127, 0, 0, 1].into(), 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(axum::serve(listener, router.into_make_service()).into_future());
        let url = Url::parse(&format!("http://localhost:{port}/{file_name}")).unwrap();

        let key = CacheKey::from(CondaArchiveIdentifier::try_from_url(&url).unwrap())
            .with_sha256(compute_file_digest::<Sha256>(&archive).unwrap());
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());
        let metadata = cache
            .get_or_fetch_from_url_with_retry(
                key,
                url,
                ClientBuilder::new(Client::default()).build().into(),
                ExponentialBackoffBuilder::default()
                    .retry_bounds(
                        std::time::Duration::from_millis(1),
                        std::time::Duration::from_millis(1),
                    )
                    .build_with_max_retries(2),
                None,
                None,
            )
            .await
            .unwrap();

        assert!(metadata.path().join("another-clobber.txt").is_file());
        assert!(!metadata.path().join("planted.txt").exists());
    }

    /// Downloads the cpython archive while the cache key advertises the hash
    /// set by `with_hash`, and asserts that the download is rejected without
    /// caching anything.
    async fn assert_download_rejects_advertised_hash(with_hash: impl FnOnce(CacheKey) -> CacheKey) {
        let url =
            serve_archive(get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda"))
                .await;
        let key = with_hash(CondaArchiveIdentifier::try_from_url(&url).unwrap().into());

        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());
        let err = cache
            .get_or_fetch_from_url(
                key,
                url,
                ClientBuilder::new(Client::default()).build().into(),
                None,
                None,
            )
            .await
            .unwrap_err();

        let PackageCacheError::LayerError(err) = err else {
            panic!("unexpected error: {err:?}");
        };
        assert_matches!(
            err.downcast_ref::<PackageCacheLayerError>(),
            Some(PackageCacheLayerError::FetchError(err))
                if matches!(
                    err.downcast_ref::<ExtractError>(),
                    Some(ExtractError::HashMismatch { .. })
                )
        );
        assert!(
            !packages_dir
                .path()
                .join("clobber-python-0.1.0-cpython")
                .exists()
        );
    }

    #[tokio::test]
    // A channel advertising the wrong sha256 for a package must not get the
    // download cached.
    async fn test_get_or_fetch_from_url_rejects_sha256_mismatch() {
        let pypy_sha = compute_file_digest::<Sha256>(
            get_test_data_dir().join("clobber/clobber-python-0.1.0-pypy.conda"),
        )
        .unwrap();
        assert_download_rejects_advertised_hash(|key| key.with_sha256(pypy_sha)).await;
    }

    #[tokio::test]
    // Without a sha256, the advertised md5 is checked instead.
    async fn test_get_or_fetch_from_url_rejects_md5_mismatch() {
        let pypy_md5 = compute_file_digest::<Md5>(
            get_test_data_dir().join("clobber/clobber-python-0.1.0-pypy.conda"),
        )
        .unwrap();
        assert_download_rejects_advertised_hash(|key| key.with_md5(pypy_md5)).await;
    }

    #[tokio::test]
    // An entry recorded without a sha256 cannot vouch for any particular
    // package, so a request with a known sha256 re-fetches it.
    async fn test_entry_without_sha_is_refetched_when_sha_is_wanted() {
        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());
        let key: CacheKey =
            CondaArchiveIdentifier::try_from_filename("clobber-python-0.1.0-cpython.conda")
                .unwrap()
                .into();

        let extract = |destination: PathBuf| async move {
            let archive = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");
            rattler_package_streaming::tokio::fs::extract(&archive, &destination).await
        };

        // A fetch function that does not report the hash leaves the entry
        // without one.
        let cache_metadata = cache
            .get_or_fetch(
                key.clone(),
                move |destination| async move { extract(destination).await.map(|_| None) },
                None,
            )
            .await
            .unwrap();
        assert_eq!(cache_metadata.sha256, None);

        let sha = compute_file_digest::<Sha256>(
            get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda"),
        )
        .unwrap();
        let cache_metadata = cache
            .get_or_fetch(
                key.with_sha256(sha),
                move |destination| async move {
                    extract(destination).await.map(|result| Some(result.sha256))
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(cache_metadata.revision(), 4);
        assert_eq!(cache_metadata.sha256, Some(sha));
    }

    /// Verify that a fully-exhausted semaphore does not block a cache hit.
    ///
    /// The semaphore permit is only acquired inside the fetch closure, which is
    /// never called when the package is already cached. So even with zero
    /// available permits the call must return immediately.
    #[tokio::test]
    async fn test_semaphore_not_acquired_on_cache_hit() {
        let package_path = get_test_data_dir().join("clobber/clobber-python-0.1.0-cpython.conda");

        let packages_dir = tempdir().unwrap();
        let cache = PackageCache::new(packages_dir.path());

        // Populate the cache from disk first.
        cache
            .get_or_fetch_from_path(&package_path, None, None)
            .await
            .unwrap();

        // A semaphore with 0 permits — any attempt to acquire it would block
        // forever.
        let semaphore = Arc::new(tokio::sync::Semaphore::new(0));

        // A fake URL; it will never be contacted because the package is cached.
        let url = Url::parse("https://example.com/clobber-python-0.1.0-cpython.conda").unwrap();
        let identifier = CondaArchiveIdentifier::try_from_path(&package_path).unwrap();
        let client = rattler_networking::LazyClient::default();

        // This must complete without blocking even though the semaphore is empty.
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            cache.get_or_fetch_from_url_with_retry(
                identifier,
                url,
                client,
                rattler_networking::retry_policies::DoNotRetryPolicy,
                None,
                Some(semaphore.clone()),
            ),
        )
        .await
        .expect("timed out — semaphore was incorrectly acquired on a cache hit");

        assert!(result.is_ok(), "expected cache hit, got {result:?}");
        // The semaphore should still have 0 permits — nothing was acquired.
        assert_eq!(semaphore.available_permits(), 0);
    }
}
