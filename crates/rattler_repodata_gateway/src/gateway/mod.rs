mod barrier_cell;
mod boxed;
mod builder;
mod channel_config;
mod channel_expander;
mod channel_expansion;
mod channel_notices;
mod channel_relations;
#[cfg(not(target_arch = "wasm32"))]
mod direct_url_query;
mod error;
#[cfg(feature = "indicatif")]
mod indicatif;
mod local_subdir;
mod query;
mod remote_subdir;
mod repo_data;
mod run_exports_extractor;
mod sharded_subdir;
mod source;
mod subdir;
mod subdir_builder;
mod virtual_package_detectors_query;
mod warning;
mod who_needs_query;

use std::{collections::HashSet, sync::Arc};

#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use wasmtimer::std::Instant;

use crate::reporter::report_unsupported_repodata_revisions;
use crate::{
    Reporter, fetch::CacheFreshness, gateway::subdir_builder::SubdirBuilder,
    who_needs::WhoNeedsTarget,
};
pub use barrier_cell::BarrierCell;
pub use builder::{GatewayBuilder, MaxConcurrency};
pub use channel_config::{ChannelConfig, SourceConfig};
pub use channel_expander::{ChannelRelationsMode, ChannelRelationsWarning};
use channel_notices::CachedChannelNotices;
pub use channel_notices::ChannelNoticeResult;
pub use channel_relations::DEFAULT_CHANNEL_RELATIONS_MAX_DEPTH;
use coalesced_map::{CoalescedGetError, CoalescedMap, PendingOrFetched};
pub use error::{GatewayError, ShardHashMismatchError};
#[cfg(feature = "indicatif")]
pub use indicatif::{IndicatifReporter, IndicatifReporterBuilder};
pub use query::{
    NamesQuery, NamesQueryOutput, QueryVirtualPackageDetectors, RepoDataQuery, RepoDataQueryOutput,
};
#[cfg(not(target_arch = "wasm32"))]
use rattler_cache::package_cache::PackageCache;
use rattler_conda_types::{Channel, ChannelRelations, MatchSpec, RepoDataRecord, Subdir};
use rattler_networking::LazyClient;
pub use repo_data::{RemovedPackages, RepoData};
use run_exports_extractor::{RunExportExtractor, SubdirRunExportsCache};
pub use run_exports_extractor::{RunExportExtractorError, RunExportsReporter};
pub use source::{MultiSource, MultiSourceError, RepoDataSource, Source};
use subdir::SubdirState;
use tracing::{Level, instrument};
pub use virtual_package_detectors_query::{
    AcceptedDetectorRegistration, RegistrationConflict, RegistrationConflictKind,
    RejectedDetectorRegistration, VirtualPackageDetectorWarning, VirtualPackageDetectorsOutput,
    VirtualPackageDetectorsQuery,
};
pub use warning::GatewayWarning;
pub use who_needs_query::WhoNeedsQuery;

/// Central access point for high level queries about
/// [`rattler_conda_types::RepoDataRecord`]s from different channels.
///
/// The gateway is responsible for fetching and caching repodata. Requests are
/// deduplicated which means that if multiple requests are made for the same
/// repodata only the first request will actually fetch the data. All other
/// requests will wait for the first request to complete and then return the
/// same data.
///
/// The gateway is thread-safe and can be shared between multiple threads. The
/// gateway struct itself uses internal reference counting and is cheaply
/// cloneable. There is no need to wrap the gateway in an `Arc`.
#[derive(Clone)]
pub struct Gateway {
    inner: Arc<GatewayInner>,
}

impl Default for Gateway {
    fn default() -> Self {
        Gateway::new()
    }
}

/// A selection of subdirectories.
#[derive(Default, Clone, Debug)]
pub enum SubdirSelection {
    /// Select all subdirectories
    #[default]
    All,

    /// Select these specific subdirectories
    Some(HashSet<String>),
}

impl SubdirSelection {
    /// Returns `true` if the given subdirectory is part of the selection.
    pub fn contains(&self, subdir: &str) -> bool {
        match self {
            SubdirSelection::All => true,
            SubdirSelection::Some(subdirs) => subdirs.contains(&subdir.to_string()),
        }
    }
}

/// Specifies what caches to clear.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheClearMode {
    /// Only clear in-memory caches.
    #[default]
    InMemoryOnly,

    /// Clear both in-memory and on-disk caches.
    InMemoryAndDisk,
}

impl Gateway {
    /// Constructs a simple gateway with the default configuration. Use
    /// [`Gateway::builder`] if you want more control over how the gateway
    /// is constructed.
    pub fn new() -> Self {
        Gateway::builder().finish()
    }

    /// Constructs a new gateway with the given client and channel
    /// configuration.
    pub fn builder() -> GatewayBuilder {
        GatewayBuilder::default()
    }

    /// Constructs a new `GatewayQuery` which can be used to query repodata
    /// records.
    ///
    /// # Sources
    ///
    /// The `sources` parameter accepts any type that implements `Into<Source>`.
    /// This includes:
    /// - `Channel` - traditional conda channels
    /// - `MultiSource` - a named group of sources, each queried as if it was
    ///   passed on its own; see [`RepoData::multi_channel`]
    /// - `Arc<dyn RepoDataSource>` - custom repodata sources
    /// - `Source` - the enum itself
    ///
    /// Existing code using channels continues to work unchanged:
    ///
    /// ```ignore
    /// gateway.query(
    ///     vec![channel1, channel2],
    ///     vec![Subdir::Linux64],
    ///     vec![spec],
    /// ).await
    /// ```
    ///
    /// You can also mix channels and custom sources:
    ///
    /// ```ignore
    /// gateway.query(
    ///     vec![
    ///         Source::Channel(channel),
    ///         Source::Custom(my_custom_source),
    ///     ],
    ///     vec![Subdir::Linux64],
    ///     vec![spec],
    /// ).await
    /// ```
    pub fn query<AsSource, SourceIter, PlatformIter, PackageNameIter, IntoMatchSpec>(
        &self,
        sources: SourceIter,
        platforms: PlatformIter,
        specs: PackageNameIter,
    ) -> RepoDataQuery
    where
        AsSource: Into<Source>,
        SourceIter: IntoIterator<Item = AsSource>,
        PlatformIter: IntoIterator<Item = Subdir>,
        <PlatformIter as IntoIterator>::IntoIter: Clone,
        PackageNameIter: IntoIterator<Item = IntoMatchSpec>,
        IntoMatchSpec: Into<MatchSpec>,
    {
        RepoDataQuery::new(
            self.inner.clone(),
            sources.into_iter().map(Into::into).collect(),
            platforms.into_iter().collect(),
            specs.into_iter().map(Into::into).collect(),
        )
    }

    /// Return all names from repodata
    pub fn names<AsChannel, ChannelIter, PlatformIter>(
        &self,
        channels: ChannelIter,
        platforms: PlatformIter,
    ) -> NamesQuery
    where
        AsChannel: Into<Channel>,
        ChannelIter: IntoIterator<Item = AsChannel>,
        PlatformIter: IntoIterator<Item = Subdir>,
        <PlatformIter as IntoIterator>::IntoIter: Clone,
    {
        NamesQuery::new(
            self.inner.clone(),
            channels.into_iter().map(Into::into).collect(),
            platforms.into_iter().collect(),
        )
    }

    /// The package cache this gateway shares with the installers it feeds.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn package_cache(&self) -> &PackageCache {
        &self.inner.package_cache
    }

    /// Collects the virtual package detectors that `channels` and the
    /// channels they relate to register for the supplied `subdirs`.
    ///
    /// Registrations of these subdirs are combined per channel and accepted
    /// or rejected in CEP 42 channel order. Duplicate subdirs are ignored,
    /// and no subdirs are added implicitly. To include platform-independent
    /// registrations, pass `Subdir::NoArch` explicitly alongside the target.
    /// See [`VirtualPackageDetectorsQuery`] for the options and output.
    pub fn virtual_package_detectors<AsChannel, ChannelIter, SubdirIter>(
        &self,
        channels: ChannelIter,
        subdirs: SubdirIter,
    ) -> VirtualPackageDetectorsQuery
    where
        AsChannel: Into<Channel>,
        ChannelIter: IntoIterator<Item = AsChannel>,
        SubdirIter: IntoIterator<Item = Subdir>,
    {
        VirtualPackageDetectorsQuery::new(
            self.inner.clone(),
            channels.into_iter().map(Into::into).collect(),
            subdirs.into_iter().collect(),
            None,
        )
    }

    /// Finds the packages that depend on `target` — its reverse
    /// dependencies — in the given sources and platforms.
    ///
    /// A package is reported when one of its `depends`, `constrains`,
    /// `extra_depends`, or run export entries references the target; each
    /// result records which of those it was. What counts as a reference
    /// depends on the target: a [`PackageName`] matches every dependency on
    /// that name, while a concrete [`PackageRecord`] or
    /// [`GenericVirtualPackage`] only matches dependencies whose match spec
    /// accepts it. See [`WhoNeedsTarget`].
    ///
    /// Answering this needs every record of the queried platforms, not just
    /// the records of one package name, so this query reads far more
    /// repodata than [`Gateway::query`] does. It is built to keep that
    /// affordable: records are scanned in batches and dropped again right
    /// away instead of being kept in the gateway's cache, so only the
    /// matches are retained. Prefer [`WhoNeedsQuery::stream`] over awaiting
    /// the query if you can reduce the matches as they arrive, since for a
    /// widely used package the results are the larger cost.
    ///
    /// Channel sources always use full repodata, regardless of the gateway's
    /// sharding configuration, to avoid fetching a shard for every package.
    ///
    /// ```no_run
    /// # use rattler_conda_types::{Channel, PackageName, Subdir};
    /// # use rattler_repodata_gateway::Gateway;
    /// # async fn example(gateway: Gateway, channel: Channel) -> anyhow::Result<()> {
    /// // Which packages of the channel depend on `polars`?
    /// let dependents = gateway
    ///     .who_needs(
    ///         vec![channel],
    ///         vec![Subdir::Linux64, Subdir::NoArch],
    ///         PackageName::new_unchecked("polars"),
    ///     )
    ///     .await?;
    ///
    /// for dependent in dependents {
    ///     println!(
    ///         "{} references polars through the {} entry '{}'",
    ///         dependent.record.package_record.name.as_normalized(),
    ///         dependent.kind,
    ///         dependent.dependency,
    ///     );
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`PackageName`]: rattler_conda_types::PackageName
    /// [`PackageRecord`]: rattler_conda_types::PackageRecord
    /// [`GenericVirtualPackage`]: rattler_conda_types::GenericVirtualPackage
    pub fn who_needs<AsSource, SourceIter, PlatformIter>(
        &self,
        sources: SourceIter,
        platforms: PlatformIter,
        target: impl Into<WhoNeedsTarget>,
    ) -> WhoNeedsQuery
    where
        AsSource: Into<Source>,
        SourceIter: IntoIterator<Item = AsSource>,
        PlatformIter: IntoIterator<Item = Subdir>,
    {
        WhoNeedsQuery::new(
            self.inner.clone(),
            sources.into_iter().map(Into::into).collect(),
            platforms.into_iter().collect(),
            target.into(),
        )
    }

    /// Return the cached or freshly fetched CEP-6 notices for the given
    /// channels.
    ///
    /// Fetch and parse failures are non-fatal and are retried after a short
    /// cache interval.
    pub async fn channel_notices<'a>(
        &self,
        channels: impl IntoIterator<Item = &'a Channel>,
    ) -> Vec<ChannelNoticeResult> {
        self.inner.get_channel_notices(channels, None).await
    }

    /// Returns the [CEP-42] `channel_relations` declared by the given
    /// `(channel, platform)` subdirectory, or `None` if none were
    /// declared or the subdirectory doesn't exist.
    ///
    /// Reuses the internal subdir cache: if the pair has already been
    /// fetched by a [`Gateway::query`] this is free.
    ///
    /// [CEP-42]: https://github.com/conda/ceps/blob/main/cep-0042.md
    pub async fn channel_relations(
        &self,
        channel: &Channel,
        platform: Subdir,
    ) -> Result<Option<ChannelRelations>, GatewayError> {
        match self
            .inner
            .get_or_create_subdir(channel, platform, None, true)
            .await
        {
            Ok(subdir) => Ok(subdir.channel_relations().cloned()),
            // The subdir builder maps a missing subdir to `NotFound`
            // for every platform except noarch; catch the noarch
            // error so `None` holds for all platforms.
            Err(GatewayError::SubdirNotFoundError(_)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Ensure that given repodata records contain `RunExportsJson`.
    pub async fn ensure_run_exports(
        &self,
        records: impl Iterator<Item = &mut RepoDataRecord>,
        // We can avoid Arc by cloning, but this requires helper method in the trait definition.
        progress_reporter: Option<Arc<dyn RunExportsReporter>>,
    ) -> Result<(), RunExportExtractorError> {
        let futures = records
            .filter_map(|record| {
                if record.package_record.run_exports.is_some() {
                    // If the package already has run exports, we don't need to do anything.
                    return None;
                }

                let extractor = RunExportExtractor::default()
                    .with_opt_max_concurrent_requests(
                        self.inner.concurrent_requests_semaphore.clone(),
                    )
                    .with_client(self.inner.client.clone())
                    .with_global_run_exports_cache(self.inner.subdir_run_exports_cache.clone());

                #[cfg(not(target_arch = "wasm32"))]
                let extractor = extractor.with_package_cache(self.inner.package_cache.clone());

                let progress_reporter = progress_reporter.clone();
                Some(async move {
                    extractor
                        .extract(record, progress_reporter)
                        .await
                        .map(|rexp| (record, rexp))
                })
            })
            .collect::<Vec<_>>();

        let results = futures::future::try_join_all(futures).await?;

        for (record, result) in results {
            record.package_record.run_exports = result;
        }

        Ok(())
    }

    /// Clears any in-memory cache for the given channel.
    ///
    /// Any subsequent query will re-fetch any required data from the source.
    ///
    /// When `mode` is [`CacheClearMode::InMemoryAndDisk`], this method also
    /// clears on-disk caches for the specified channel and subdirectories.
    pub fn clear_repodata_cache(
        &self,
        channel: &Channel,
        subdirs: SubdirSelection,
        mode: CacheClearMode,
    ) -> Result<(), std::io::Error> {
        self.inner.subdirs.retain(|key, _| {
            key.0.base_url != channel.base_url || !subdirs.contains(key.1.as_str())
        });
        self.inner.notices.remove(&channel.base_url);
        self.inner.notice_fetch_locks.remove(&channel.base_url);

        #[cfg(not(target_arch = "wasm32"))]
        if mode == CacheClearMode::InMemoryAndDisk {
            use std::str::FromStr;

            let platforms_to_clear: Vec<Subdir> = match &subdirs {
                SubdirSelection::All => Subdir::all().collect(),
                SubdirSelection::Some(subdirs) => subdirs
                    .iter()
                    .filter_map(|s| Subdir::from_str(s).ok())
                    .collect(),
            };

            let mut errors = Vec::new();
            for platform in platforms_to_clear {
                if let Err(e) = remote_subdir::RemoteSubdirClient::clear_cache(
                    &self.inner.cache,
                    channel,
                    platform,
                ) {
                    errors.push(e);
                }
                if let Err(e) =
                    sharded_subdir::ShardedSubdir::clear_cache(&self.inner.cache, channel, platform)
                {
                    errors.push(e);
                }
            }
            if let Some(first_error) = errors.into_iter().next() {
                return Err(first_error);
            }
        }

        #[cfg(target_arch = "wasm32")]
        let _ = mode;

        Ok(())
    }
}

/// A subdirectory held in memory, with when it was loaded.
#[derive(Clone)]
struct CachedSubdir {
    state: Arc<SubdirState>,
    loaded_at: Instant,
}

impl CachedSubdir {
    /// Whether the subdirectory may still be used under `freshness`. By default
    /// it is kept for the lifetime of the gateway.
    fn is_fresh(&self, freshness: CacheFreshness) -> bool {
        match freshness {
            CacheFreshness::HttpCacheControl => true,
            CacheFreshness::AlwaysRevalidate => false,
            CacheFreshness::Override(max_age) => self.loaded_at.elapsed() < max_age,
        }
    }
}

struct GatewayInner {
    /// Subdirectories keyed by channel, platform and whether sharding is enabled.
    /// Full repodata scans must not reuse a sharded subdir from an ordinary query.
    subdirs: CoalescedMap<(Channel, Subdir, bool), CachedSubdir>,

    /// The client to use to fetch repodata.
    client: LazyClient,

    /// A fetch implementation provided by the host JavaScript environment.
    /// When set, it is used for all requests instead of the client.
    #[cfg(target_arch = "wasm32")]
    js_fetch: Option<crate::utils::js_fetch::JsFetcher>,

    /// The channel configuration
    channel_config: ChannelConfig,

    /// In-memory notices cache, keyed by channel URL.
    notices: dashmap::DashMap<rattler_conda_types::ChannelUrl, Arc<CachedChannelNotices>>,

    /// Per-channel locks used to coalesce notice refreshes.
    notice_fetch_locks:
        dashmap::DashMap<rattler_conda_types::ChannelUrl, Arc<tokio::sync::Mutex<()>>>,

    /// The directory to store any cache
    #[cfg(not(target_arch = "wasm32"))]
    cache: std::path::PathBuf,

    /// The package cache, stored to reuse memory cache
    #[cfg(not(target_arch = "wasm32"))]
    package_cache: PackageCache,

    /// A cache for global run exports.
    subdir_run_exports_cache: Arc<SubdirRunExportsCache>,

    /// A semaphore to limit the number of concurrent HTTP requests.
    concurrent_requests_semaphore: Option<Arc<tokio::sync::Semaphore>>,

    /// A semaphore to limit the number of concurrent IO operations (e.g.
    /// reading shard files from the on-disk cache).
    #[cfg(not(target_arch = "wasm32"))]
    io_concurrency_semaphore: Option<Arc<tokio::sync::Semaphore>>,
}

impl GatewayInner {
    /// Returns the [`Subdir`] for the given channel and platform. This
    /// function will create the [`Subdir`] if it does not exist yet, otherwise
    /// it will return the previously created subdir.
    ///
    /// If multiple threads request the same subdir their requests will be
    /// coalesced, and they will all receive the same subdir. If an error
    /// occurs while creating the subdir all waiting tasks will also return an
    /// error.
    ///
    /// Set `allow_sharded` to false to force full repodata scans.
    #[instrument(skip(self, reporter, channel), fields(channel = %channel.base_url), err(level = Level::INFO))]
    async fn get_or_create_subdir(
        &self,
        channel: &Channel,
        platform: Subdir,
        reporter: Option<Arc<dyn Reporter>>,
        allow_sharded: bool,
    ) -> Result<Arc<SubdirState>, GatewayError> {
        let url = channel.platform_url(platform);
        let sharded_enabled = allow_sharded
            && url.scheme() != "file"
            && self.channel_config.get(&channel.base_url).sharded_enabled;
        let key = (channel.clone(), platform, sharded_enabled);

        // Drop a subdirectory held in memory once the configured freshness
        // says it should be checked again, so it is loaded through the cache
        // (and revalidated) below. Only that entry is removed, not one that
        // replaced it in the meantime.
        let freshness = self.channel_config.get(&channel.base_url).cache_freshness;
        if let Some(cached) = self.subdirs.get(&key)
            && !cached.is_fresh(freshness)
        {
            self.subdirs.retain(|k, v| {
                k != &key
                    || !matches!(v, PendingOrFetched::Fetched(v) if v.loaded_at == cached.loaded_at)
            });
        }

        let channel_for_create = channel.clone();
        let reporter_for_create = reporter.clone();

        let subdir = self
            .subdirs
            .get_or_try_init(key, || async move {
                let subdir = SubdirBuilder::new(
                    self,
                    channel_for_create,
                    platform,
                    reporter_for_create,
                    sharded_enabled,
                )
                .build()
                .await?;
                Ok(CachedSubdir {
                    state: Arc::new(subdir),
                    loaded_at: Instant::now(),
                })
            })
            .await
            .map_err(|e| match e {
                CoalescedGetError::Init(gateway_err) => gateway_err,
                CoalescedGetError::CoalescedRequestFailed => GatewayError::IoError(
                    "a coalesced request failed".to_string(),
                    std::io::ErrorKind::Other.into(),
                ),
            })?
            .state;

        report_unsupported_repodata_revisions(
            reporter.as_deref(),
            channel,
            platform.as_str(),
            subdir.repodata_revisions(),
        );

        Ok(subdir)
    }
}

#[cfg(test)]
mod test {
    use std::{
        collections::{BTreeMap, HashMap},
        future::IntoFuture,
        path::{Path, PathBuf},
        str::FromStr,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Instant,
    };

    use assert_matches::assert_matches;
    use dashmap::DashSet;
    use itertools::Itertools;
    use rattler_cache::{default_cache_dir, package_cache::PackageCache};
    use rattler_conda_types::{
        Channel, ChannelConfig, MatchSpec, PackageName,
        ParseStrictness::{Lenient, Strict},
        ParseStrictnessWithNameMatcher, RepoDataRecord, RepodataRevisions, Shard, ShardedRepodata,
        ShardedSubdirInfo, Subdir,
    };
    use rstest::rstest;
    use url::Url;

    use super::Source;
    use crate::{
        DownloadReporter, GatewayError, RepoData, Reporter, SourceConfig, SubdirSelection,
        UnsupportedRepodataRevision,
        fetch::CacheAction,
        gateway::Gateway,
        sparse::{PackageFormatSelection, SparseRepoData},
        utils::simple_channel_server::SimpleChannelServer,
    };
    use rattler_conda_types::RepodataRevision;

    async fn local_conda_forge() -> Channel {
        tokio::try_join!(
            tools::fetch_test_conda_forge_repodata_async("noarch"),
            tools::fetch_test_conda_forge_repodata_async("linux-64")
        )
        .unwrap();
        Channel::try_from_directory(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/channels/conda-forge"),
        )
        .unwrap()
    }

    async fn remote_conda_forge() -> SimpleChannelServer {
        tokio::try_join!(
            tools::fetch_test_conda_forge_repodata_async("noarch"),
            tools::fetch_test_conda_forge_repodata_async("linux-64")
        )
        .unwrap();
        SimpleChannelServer::new(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/channels/conda-forge"),
        )
        .await
    }

    #[tokio::test]
    async fn test_local_gateway() {
        let gateway = Gateway::new();

        let records = gateway
            .query(
                vec![local_conda_forge().await],
                vec![Subdir::Linux64, Subdir::NoArch],
                vec![PackageName::from_str("rubin-env").unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert_eq!(total_records, 45060);
    }

    #[tokio::test]
    async fn test_remote_gateway() {
        let gateway = Gateway::new();

        let index = remote_conda_forge().await;

        let records = gateway
            .query(
                vec![index.channel()],
                vec![Subdir::Linux64, Subdir::Win32, Subdir::NoArch],
                vec![PackageName::from_str("rubin-env").unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert_eq!(total_records, 45060);
    }

    #[tokio::test]
    async fn test_unsupported_repodata_revision_reporter() {
        #[derive(Default)]
        struct RevisionReporter {
            messages: Mutex<Vec<UnsupportedRepodataRevision>>,
        }

        impl Reporter for Arc<RevisionReporter> {
            fn download_reporter(&self) -> Option<&dyn DownloadReporter> {
                None
            }

            fn on_unsupported_repodata_revision(&self, message: &UnsupportedRepodataRevision) {
                self.messages.lock().unwrap().push(message.clone());
            }
        }

        let tempdir = tempfile::tempdir().unwrap();
        let noarch = tempdir.path().join("noarch");
        fs_err::create_dir_all(&noarch).unwrap();
        fs_err::write(
            noarch.join("repodata.json"),
            r#"{
                "repodata_version": 1,
                "info": {
                    "subdir": "noarch",
                    "repodata_revisions": {
                        "v1": {
                            "message": "v1 layout is not modeled",
                            "n_packages": 1
                        },
                        "v4": {
                            "message": "newer artifacts are available",
                            "n_packages": 2,
                            "oldest": 1768249989851,
                            "newest": 1773851561010
                        }
                    }
                },
                "v1": {
                    "demo-2.0-0.conda": {}
                },
                "packages": {},
                "packages.conda": {
                    "demo-1.0-0.conda": {
                        "build": "0",
                        "build_number": 0,
                        "depends": [],
                        "md5": "82ecc40f09b9c44483e6b70cad2545d7",
                        "name": "demo",
                        "noarch": "generic",
                        "sha256": "eb65e866067865793b981c2ba74485f75bef441842b5998badc4ec66717685c7",
                        "size": 1234,
                        "subdir": "noarch",
                        "timestamp": 1689209309623,
                        "version": "1.0"
                    }
                }
            }"#,
        )
        .unwrap();

        let reporter = Arc::new(RevisionReporter::default());
        let gateway = Gateway::new();
        let channel = Channel::try_from_directory(tempdir.path()).unwrap();
        let records = gateway
            .query(
                vec![channel.clone()],
                vec![Subdir::NoArch],
                vec![PackageName::from_str("demo").unwrap()],
            )
            .with_reporter(reporter.clone())
            .await
            .unwrap();

        assert_eq!(records.iter().map(RepoData::len).sum::<usize>(), 1);

        // The message is reported from cached subdirs too, so callers can
        // attach a reporter per query and still surface the warning.
        let records = gateway
            .query(
                vec![channel],
                vec![Subdir::NoArch],
                vec![PackageName::from_str("demo").unwrap()],
            )
            .with_reporter(reporter.clone())
            .await
            .unwrap();

        assert_eq!(records.iter().map(RepoData::len).sum::<usize>(), 1);
        let messages = reporter.messages.lock().unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].subdir, "noarch");
        assert_eq!(messages[0].supported_revision, RepodataRevision::V3);
        assert_eq!(messages[0].revision, RepodataRevision::Unknown(1));
        assert_eq!(messages[0].metadata.n_packages, Some(1));
        assert_eq!(messages[1].revision, RepodataRevision::from(4));
        assert_eq!(
            serde_json::to_value(&messages[1].metadata).unwrap(),
            serde_json::json!({
                "message": "newer artifacts are available",
                "n_packages": 2,
                "oldest": 1768249989851i64,
                "newest": 1773851561010i64
            })
        );
        assert_eq!(messages[2], messages[0]);
        assert_eq!(messages[3], messages[1]);
    }

    #[tokio::test]
    async fn test_supported_repodata_revision_reporter_ignored() {
        #[derive(Default)]
        struct RevisionReporter {
            messages: Mutex<Vec<UnsupportedRepodataRevision>>,
        }

        impl Reporter for Arc<RevisionReporter> {
            fn download_reporter(&self) -> Option<&dyn DownloadReporter> {
                None
            }

            fn on_unsupported_repodata_revision(&self, message: &UnsupportedRepodataRevision) {
                self.messages.lock().unwrap().push(message.clone());
            }
        }

        let tempdir = tempfile::tempdir().unwrap();
        let noarch = tempdir.path().join("noarch");
        fs_err::create_dir_all(&noarch).unwrap();
        fs_err::write(
            noarch.join("repodata.json"),
            r#"{
                "repodata_version": 1,
                "info": {
                    "subdir": "noarch",
                    "repodata_revisions": {
                        "v3": {
                            "n_packages": 1
                        }
                    }
                },
                "packages": {},
                "packages.conda": {
                    "demo-1.0-0.conda": {
                        "build": "0",
                        "build_number": 0,
                        "depends": [],
                        "md5": "82ecc40f09b9c44483e6b70cad2545d7",
                        "name": "demo",
                        "noarch": "generic",
                        "sha256": "eb65e866067865793b981c2ba74485f75bef441842b5998badc4ec66717685c7",
                        "size": 1234,
                        "subdir": "noarch",
                        "timestamp": 1689209309623,
                        "version": "1.0"
                    }
                }
            }"#,
        )
        .unwrap();

        let reporter = Arc::new(RevisionReporter::default());
        let records = Gateway::new()
            .query(
                vec![Channel::try_from_directory(tempdir.path()).unwrap()],
                vec![Subdir::NoArch],
                vec![PackageName::from_str("demo").unwrap()],
            )
            .with_reporter(reporter.clone())
            .await
            .unwrap();

        assert_eq!(records.iter().map(RepoData::len).sum::<usize>(), 1);
        let messages = reporter.messages.lock().unwrap();
        assert!(messages.is_empty());
    }

    #[tokio::test]
    async fn test_channel_notices_are_returned_and_reported() {
        #[derive(Default)]
        struct NoticeReporter(Mutex<Vec<String>>);

        impl Reporter for Arc<NoticeReporter> {
            fn download_reporter(&self) -> Option<&dyn DownloadReporter> {
                None
            }

            fn on_channel_notice(&self, notice: &crate::ChannelNoticeResult) {
                self.0.lock().unwrap().push(notice.notice.id.clone());
            }
        }

        let tempdir = tempfile::tempdir().unwrap();
        let noarch = tempdir.path().join("noarch");
        fs_err::create_dir_all(&noarch).unwrap();
        fs_err::write(noarch.join("repodata.json"), make_repodata("demo", "1.0")).unwrap();
        fs_err::write(
            tempdir.path().join("notices.json"),
            r#"{"notices":[
                {"id":"security-1","message":"Update demo","level":"critical","expires_at":"2099-01-01T00:00:00Z"},
                {"id":42,"message":"malformed notice"}
            ]}"#,
        )
        .unwrap();

        let channel = Channel::try_from_directory(tempdir.path()).unwrap();
        let reporter = Arc::new(NoticeReporter::default());
        let output = Gateway::new()
            .query(
                vec![channel.clone()],
                vec![Subdir::NoArch],
                vec![PackageName::from_str("demo").unwrap()],
            )
            .channel_notices(true)
            .with_reporter(reporter.clone())
            .await
            .unwrap();

        assert_eq!(output.notices.len(), 1);
        assert_eq!(output.notices[0].notice.id, "security-1");
        assert_eq!(reporter.0.lock().unwrap().as_slice(), ["security-1"]);

        let output = Gateway::new()
            .query(
                vec![channel],
                vec![Subdir::NoArch],
                vec![PackageName::from_str("demo").unwrap()],
            )
            .await
            .unwrap();
        assert!(output.notices.is_empty());
    }

    #[tokio::test]
    async fn test_channel_notices_refresh_at_expiration() {
        let tempdir = tempfile::tempdir().unwrap();
        let channel = Channel::try_from_directory(tempdir.path()).unwrap();
        let expiry = jiff::Timestamp::now() + jiff::SignedDuration::from_millis(500);
        fs_err::write(
            tempdir.path().join("notices.json"),
            format!(r#"{{"notices":[{{"id":"old","message":"Old","expires_at":"{expiry}"}}]}}"#),
        )
        .unwrap();

        let gateway = Gateway::new();
        assert_eq!(
            gateway.channel_notices([&channel]).await[0].notice.id,
            "old"
        );

        tokio::time::sleep(std::time::Duration::from_millis(550)).await;
        fs_err::write(
            tempdir.path().join("notices.json"),
            r#"{"notices":[{"id":"new","message":"New","expires_at":"2099-01-01T00:00:00Z"}]}"#,
        )
        .unwrap();
        assert_eq!(
            gateway.channel_notices([&channel]).await[0].notice.id,
            "new"
        );
    }

    /// The freshness setting also decides when a subdirectory held in memory is
    /// checked again: by default never, with `AlwaysRevalidate` on every query
    /// (with a conditional request), and with `Override` once it is older.
    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_cache_freshness_expires_subdirs_in_memory() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::fetch::CacheFreshness;

        for (freshness, expected) in [
            (CacheFreshness::HttpCacheControl, (1, 0)),
            (CacheFreshness::AlwaysRevalidate, (2, 1)),
            (
                CacheFreshness::Override(std::time::Duration::from_secs(3600)),
                (1, 0),
            ),
            (CacheFreshness::Override(std::time::Duration::ZERO), (2, 1)),
        ] {
            let requests = Arc::new(AtomicUsize::new(0));
            let revalidations = Arc::new(AtomicUsize::new(0));
            let app = axum::Router::new()
                .route(
                    "/linux-64/repodata.json",
                    axum::routing::get({
                        let requests = requests.clone();
                        let revalidations = revalidations.clone();
                        move |headers: axum::http::HeaderMap| {
                            requests.fetch_add(1, Ordering::SeqCst);
                            let response = if headers.contains_key("if-none-match") {
                                revalidations.fetch_add(1, Ordering::SeqCst);
                                axum::http::Response::builder()
                                    .status(axum::http::StatusCode::NOT_MODIFIED)
                                    .body(axum::body::Body::empty())
                                    .unwrap()
                            } else {
                                axum::http::Response::builder()
                                    .header("ETag", "\"v1\"")
                                    .header("Cache-Control", "max-age=3600")
                                    .body(axum::body::Body::from(
                                        r#"{"info":{"subdir":"linux-64"},"packages":{},"packages.conda":{}}"#,
                                    ))
                                    .unwrap()
                            };
                            std::future::ready(response)
                        }
                    }),
                )
                .route(
                    "/noarch/repodata.json",
                    axum::routing::get(|| async {
                        r#"{"info":{"subdir":"noarch"},"packages":{},"packages.conda":{}}"#
                    }),
                );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let channel = Channel::from_url(Url::parse(&format!("http://{address}/")).unwrap());
            let cache_dir = tempfile::tempdir().unwrap();
            let gateway = Gateway::builder()
                .with_cache_dir(cache_dir.path().to_path_buf())
                .with_channel_config(super::ChannelConfig {
                    default: SourceConfig {
                        sharded_enabled: false,
                        cache_freshness: freshness,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .finish();
            let query = gateway.query(
                vec![channel],
                vec![Subdir::Linux64],
                vec![PackageName::from_str("foo").unwrap()].into_iter(),
            );

            query.clone().execute().await.unwrap();
            query.clone().execute().await.unwrap();

            let counts = (
                requests.load(Ordering::SeqCst),
                revalidations.load(Ordering::SeqCst),
            );
            assert_eq!(counts, expected, "{freshness:?}");
            server.abort();
        }
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_channel_notice_requests_are_coalesced_and_size_limited() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_route = calls.clone();
        let app = axum::Router::new().route(
            "/notices.json",
            axum::routing::get(move || {
                let calls = calls_for_route.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    r#"{"notices":[{"id":"one","message":"One","expires_at":"2099-01-01T00:00:00Z"}]}"#
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let channel = Channel::from_url(Url::parse(&format!("http://{address}/")).unwrap());
        let gateway = Gateway::new();

        let results = futures::future::join_all(
            (0..8).map(|_| gateway.channel_notices(std::iter::once(&channel))),
        )
        .await;
        assert!(results.iter().all(|notices| notices.len() == 1));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        server.abort();

        let app = axum::Router::new().route(
            "/notices.json",
            axum::routing::get(|| async { "x".repeat(1024 * 1024 + 1) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let channel = Channel::from_url(Url::parse(&format!("http://{address}/")).unwrap());
        let gateway = Gateway::new();
        assert!(gateway.channel_notices([&channel]).await.is_empty());
        server.abort();
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_channel_notices_respect_max_concurrent_requests() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let active = Arc::new(AtomicUsize::new(0));
        let maximum = Arc::new(AtomicUsize::new(0));
        let handler = {
            let active = active.clone();
            let maximum = maximum.clone();
            move || {
                let active = active.clone();
                let maximum = maximum.clone();
                async move {
                    let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                    maximum.fetch_max(current, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    r#"{"notices":[]}"#
                }
            }
        };
        let app = axum::Router::new()
            .route("/a/notices.json", axum::routing::get(handler.clone()))
            .route("/b/notices.json", axum::routing::get(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = Url::parse(&format!("http://{address}/")).unwrap();
        let channels = [
            Channel::from_url(root.join("a/").unwrap()),
            Channel::from_url(root.join("b/").unwrap()),
        ];
        let gateway = Gateway::builder()
            .with_max_concurrent_requests(1_usize)
            .finish();

        gateway.channel_notices(channels.iter()).await;
        assert_eq!(maximum.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn test_direct_url_spec_from_gateway() {
        let gateway = Gateway::builder()
            .with_package_cache(PackageCache::new(
                default_cache_dir()
                    .unwrap()
                    .join(rattler_cache::PACKAGE_CACHE_DIR),
            ))
            .with_cache_dir(
                default_cache_dir()
                    .unwrap()
                    .join(rattler_cache::REPODATA_CACHE_DIR),
            )
            .finish();

        let index = local_conda_forge().await;

        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Win64],
                vec![MatchSpec::from_str(
                    "https://conda.anaconda.org/conda-forge/win-64/openssl-3.3.1-h2466b09_1.conda",
                    Strict,
                )
                .unwrap()]
                .into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let non_openssl_direct_records = records
            .iter()
            .flat_map(RepoData::iter)
            .filter(|record| record.package_record.name.as_normalized() != "openssl")
            .collect::<Vec<_>>()
            .len();

        let records = gateway
            .query(
                vec![index],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("openssl ==3.3.1 h2466b09_1", Strict).unwrap()]
                    .into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let non_openssl_total_records = records
            .iter()
            .flat_map(RepoData::iter)
            .filter(|record| record.package_record.name.as_normalized() != "openssl")
            .collect::<Vec<_>>()
            .len();

        // The total records without the matchspec should be the same.
        assert_eq!(non_openssl_total_records, non_openssl_direct_records);
    }

    // Make sure that the direct url version of openssl is used instead of the one
    // from the normal channel.
    #[tokio::test]
    async fn test_select_forced_url_instead_of_deps() {
        let gateway = Gateway::builder()
            .with_package_cache(PackageCache::new(
                default_cache_dir()
                    .unwrap()
                    .join(rattler_cache::PACKAGE_CACHE_DIR),
            ))
            .with_cache_dir(
                default_cache_dir()
                    .unwrap()
                    .join(rattler_cache::REPODATA_CACHE_DIR),
            )
            .finish();

        let index = local_conda_forge().await;

        let openssl_url =
            "https://conda.anaconda.org/conda-forge/win-64/openssl-3.3.1-h2466b09_1.conda";
        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![
                    MatchSpec::from_str("mamba ==0.9.2 py39h951de11_0", Strict).unwrap(),
                    MatchSpec::from_str(openssl_url, Strict).unwrap(),
                ]
                .into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let total_records_single_openssl: usize = records.iter().map(RepoData::len).sum();
        assert_eq!(total_records_single_openssl, 4219);

        // There should be only one record for the openssl package.
        let openssl_records: Vec<&RepoDataRecord> = records
            .iter()
            .flat_map(RepoData::iter)
            .filter(|record| record.package_record.name.as_normalized() == "openssl")
            .collect();
        assert_eq!(openssl_records.len(), 1);

        // Test if the first repodata subdir contains only the direct url package.
        let first_subdir = records.first().unwrap();
        assert_eq!(first_subdir.len(), 1);
        let openssl_record = first_subdir
            .iter()
            .find(|record| record.package_record.name.as_normalized() == "openssl")
            .unwrap();
        assert_eq!(openssl_record.url.as_str(), openssl_url);

        // ------------------------------------------------------------
        // Now we query for the openssl package without the direct url.
        // ------------------------------------------------------------
        let gateway = Gateway::new();
        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("mamba ==0.9.2 py39h951de11_0", Strict).unwrap()]
                    .into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();

        // The total number of records should be greater than the number of records
        // fetched when selecting the openssl with a direct url.
        assert!(total_records > total_records_single_openssl);
        assert_eq!(total_records, 4267);

        let openssl_records: Vec<&RepoDataRecord> = records
            .iter()
            .flat_map(RepoData::iter)
            .filter(|record| record.package_record.name.as_normalized() == "openssl")
            .collect();
        assert!(openssl_records.len() > 1);
    }

    #[tokio::test]
    async fn test_filter_with_specs() {
        let gateway = Gateway::new();

        let index = local_conda_forge().await;

        // Try a complex spec
        let matchspec = MatchSpec::from_str("openssl=3.*=*_1", Lenient).unwrap();

        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![matchspec].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert!(total_records == 3);

        let _repodata_records = records
            .iter()
            .flat_map(|r| r.iter().cloned())
            .collect::<Vec<_>>();

        // Try another spec
        let matchspec = MatchSpec::from_str("openssl=3", Lenient).unwrap();

        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![matchspec].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert!(total_records == 9);

        // Try with multiple specs
        let matchspec1 = MatchSpec::from_str("openssl=3", Lenient).unwrap();
        let matchspec2 = MatchSpec::from_str("openssl=1", Lenient).unwrap();

        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![matchspec1, matchspec2].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert!(total_records == 49);
    }

    #[tokio::test]
    async fn test_nameless_matchspec_error() {
        let gateway = Gateway::new();

        let index = local_conda_forge().await;

        let mut matchspec = MatchSpec::from_str(
            "https://conda.anaconda.org/conda-forge/linux-64/openssl-3.0.4-h166bdaf_2.tar.bz2",
            Strict,
        )
        .unwrap();
        matchspec.name = "*".parse().expect("wildcard always parses");

        let gateway_error = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![matchspec].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap_err();

        assert_matches!(gateway_error, GatewayError::MatchSpecWithoutExactName(_));
    }

    #[rstest]
    #[case::named("non-existing-channel")]
    #[case::url("https://conda.anaconda.org/does-not-exist")]
    #[case::file_url("file:///does/not/exist")]
    #[case::win_path("c:/does-not-exist")]
    #[case::unix_path("/does-not-exist")]
    #[tokio::test]
    async fn test_doesnt_exist(#[case] channel: &str) {
        let gateway = Gateway::new();

        let default_channel_config = ChannelConfig::default_with_root_dir(PathBuf::new());
        let err = gateway
            .query(
                vec![Channel::from_str(channel, &default_channel_config).unwrap()],
                vec![Subdir::Linux64, Subdir::NoArch],
                vec![PackageName::from_str("some-package").unwrap()].into_iter(),
            )
            .await;

        assert_matches::assert_matches!(err, Err(GatewayError::SubdirNotFoundError(_)));
    }

    #[ignore]
    #[tokio::test(flavor = "multi_thread")]
    async fn test_sharded_gateway() {
        let gateway = Gateway::new();

        let start = Instant::now();
        let records = gateway
            .query(
                vec![Channel::from_url(
                    Url::parse("https://conda.anaconda.org/conda-forge").unwrap(),
                )],
                vec![Subdir::Linux64, Subdir::NoArch],
                vec![
                    // PackageName::from_str("rubin-env").unwrap(),
                    // PackageName::from_str("jupyterlab").unwrap(),
                    // PackageName::from_str("detectron2").unwrap(),
                    PackageName::from_str("python").unwrap(),
                    PackageName::from_str("boto3").unwrap(),
                    PackageName::from_str("requests").unwrap(),
                ]
                .into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();
        let end = Instant::now();
        println!("{} records in {:?}", records.len(), end - start);

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert_eq!(total_records, 84242);
    }

    #[tokio::test]
    async fn test_clear_cache() {
        #[derive(Default)]
        struct Downloads {
            urls: DashSet<Url>,
        }
        impl DownloadReporter for Arc<Downloads> {
            fn on_download_complete(&self, url: &Url, _index: usize) {
                self.urls.insert(url.clone());
            }
        }
        impl Reporter for Arc<Downloads> {
            fn download_reporter(&self) -> Option<&dyn DownloadReporter> {
                Some(self)
            }
        }

        let local_channel = remote_conda_forge().await;

        // Create a gateway with a custom channel configuration that disables caching.
        let gateway = Gateway::builder()
            .with_channel_config(super::ChannelConfig {
                default: SourceConfig {
                    cache_action: CacheAction::NoCache,
                    ..Default::default()
                },
                ..Default::default()
            })
            .finish();

        let downloads = Arc::new(Downloads::default());

        // Construct a simple query
        let query = gateway
            .query(
                vec![local_channel.channel()],
                vec![Subdir::Linux64, Subdir::NoArch],
                vec![PackageName::from_str("python").unwrap()].into_iter(),
            )
            .with_reporter(downloads.clone());

        // Run the query once. We expect some activity.
        query.clone().execute().await.unwrap();
        assert!(!downloads.urls.is_empty(), "there should be some urls");
        downloads.urls.clear();

        // Run the query a second time.
        query.clone().execute().await.unwrap();
        assert!(
            downloads.urls.is_empty(),
            "there should be NO new url fetches"
        );

        // Now clear the cache and run the query again.
        gateway
            .clear_repodata_cache(
                &local_channel.channel(),
                SubdirSelection::default(),
                super::CacheClearMode::InMemoryOnly,
            )
            .unwrap();
        query.clone().execute().await.unwrap();
        assert!(
            !downloads.urls.is_empty(),
            "after clearing the cache there should be new urls fetched"
        );
    }

    #[test]
    fn test_clear_disk_cache() {
        use crate::gateway::remote_subdir::RemoteSubdirClient;

        let cache_dir = tempfile::tempdir().unwrap();

        // Create a test channel
        let channel_config = ChannelConfig::default_with_root_dir(PathBuf::new());
        let channel = Channel::from_str("conda-forge", &channel_config).unwrap();

        // Create mock cache files for linux-64 platform
        let subdir_url = channel.platform_url(Subdir::Linux64);
        let cache_key = crate::utils::url_to_cache_filename(
            &subdir_url.join("repodata.json").expect("valid filename"),
        );

        // Create mock cache files
        let json_path = cache_dir.path().join(format!("{cache_key}.json"));
        let info_path = cache_dir.path().join(format!("{cache_key}.info.json"));
        let lock_path = cache_dir.path().join(format!("{cache_key}.lock"));

        std::fs::write(&json_path, b"{}").unwrap();
        std::fs::write(&info_path, b"{}").unwrap();
        std::fs::write(&lock_path, b"").unwrap();

        // Verify files exist
        assert!(json_path.exists(), "json file should exist before clear");
        assert!(info_path.exists(), "info file should exist before clear");
        assert!(lock_path.exists(), "lock file should exist before clear");

        // Clear the disk cache
        RemoteSubdirClient::clear_cache(cache_dir.path(), &channel, Subdir::Linux64).unwrap();

        // Verify json and info files are removed but lock file remains
        assert!(
            !json_path.exists(),
            "json file should be removed after clear"
        );
        assert!(
            !info_path.exists(),
            "info file should be removed after clear"
        );
        assert!(
            lock_path.exists(),
            "lock file should remain after clear to avoid ABA problem"
        );
    }

    #[test]
    fn test_clear_sharded_disk_cache() {
        use crate::gateway::sharded_subdir::{
            REPODATA_SHARDS_FILENAME, SHARDS_CACHE_SUFFIX, ShardedSubdir,
        };

        let cache_dir = tempfile::tempdir().unwrap();

        // Create a test channel
        let channel_config = ChannelConfig::default_with_root_dir(PathBuf::new());
        let channel = Channel::from_str("conda-forge", &channel_config).unwrap();

        // Create mock sharded cache file for linux-64 platform
        let index_base_url = channel
            .base_url
            .url()
            .join(&format!("{}/", Subdir::Linux64.as_str()))
            .expect("invalid subdir url");
        let canonical_shards_url = index_base_url
            .join(REPODATA_SHARDS_FILENAME)
            .expect("invalid shard base url");
        let cache_path = cache_dir.path().join(format!(
            "{}{}",
            crate::utils::url_to_cache_filename(&canonical_shards_url),
            SHARDS_CACHE_SUFFIX
        ));

        // Create mock cache file
        std::fs::write(&cache_path, b"mock shard data").unwrap();

        // Verify file exists
        assert!(
            cache_path.exists(),
            "sharded cache file should exist before clear"
        );

        // Clear the disk cache
        ShardedSubdir::clear_cache(cache_dir.path(), &channel, Subdir::Linux64).unwrap();

        // Verify cache file is removed
        assert!(
            !cache_path.exists(),
            "sharded cache file should be removed after clear"
        );
    }

    #[test]
    fn test_clear_disk_cache_no_cache() {
        use crate::gateway::remote_subdir::RemoteSubdirClient;

        let cache_dir = tempfile::tempdir().unwrap();

        // Create a test channel
        let channel_config = ChannelConfig::default_with_root_dir(PathBuf::new());
        let channel = Channel::from_str("conda-forge", &channel_config).unwrap();

        // Clear should succeed even when there's no cache (empty directory)
        RemoteSubdirClient::clear_cache(cache_dir.path(), &channel, Subdir::Linux64).unwrap();

        // Clear should also succeed when the cache directory doesn't exist at all
        let non_existent_dir = cache_dir.path().join("does-not-exist");
        RemoteSubdirClient::clear_cache(&non_existent_dir, &channel, Subdir::Linux64).unwrap();
    }

    #[test]
    fn test_clear_sharded_disk_cache_no_cache() {
        use crate::gateway::sharded_subdir::ShardedSubdir;

        let cache_dir = tempfile::tempdir().unwrap();

        // Create a test channel
        let channel_config = ChannelConfig::default_with_root_dir(PathBuf::new());
        let channel = Channel::from_str("conda-forge", &channel_config).unwrap();

        // Clear should succeed even when there's no cache (empty directory)
        ShardedSubdir::clear_cache(cache_dir.path(), &channel, Subdir::Linux64).unwrap();

        // Clear should also succeed when the cache directory doesn't exist at all
        let non_existent_dir = cache_dir.path().join("does-not-exist");
        ShardedSubdir::clear_cache(&non_existent_dir, &channel, Subdir::Linux64).unwrap();
    }

    #[test]
    fn test_gateway_clear_repodata_cache() {
        let cache_dir = tempfile::tempdir().unwrap();

        // Create a test channel
        let channel_config = ChannelConfig::default_with_root_dir(PathBuf::new());
        let channel = Channel::from_str("conda-forge", &channel_config).unwrap();

        // Create a gateway with the custom cache directory
        let gateway = Gateway::builder()
            .with_cache_dir(cache_dir.path().to_path_buf())
            .finish();

        // Clear should succeed even when there's no cache
        gateway
            .clear_repodata_cache(
                &channel,
                SubdirSelection::default(),
                super::CacheClearMode::InMemoryAndDisk,
            )
            .unwrap();

        // Clear with specific subdirs should also succeed
        gateway
            .clear_repodata_cache(
                &channel,
                SubdirSelection::Some(
                    ["linux-64", "noarch"]
                        .into_iter()
                        .map(String::from)
                        .collect(),
                ),
                super::CacheClearMode::InMemoryAndDisk,
            )
            .unwrap();

        // Clear in-memory only should also succeed
        gateway
            .clear_repodata_cache(
                &channel,
                SubdirSelection::default(),
                super::CacheClearMode::InMemoryOnly,
            )
            .unwrap();
    }

    /// Helper function to generate minimal repodata JSON for a single package.
    fn make_repodata(name: &str, version: &str) -> String {
        format!(
            r#"{{
    "packages.conda": {{
        "{name}-{version}-0.conda": {{
            "build": "0",
            "build_number": 0,
            "depends": [],
            "md5": "00000000000000000000000000000000",
            "name": "{name}",
            "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
            "size": 1000,
            "subdir": "linux-64",
            "timestamp": 1700000000000,
            "version": "{version}"
        }}
    }}
}}"#
        )
    }

    #[tokio::test]
    async fn test_record_patch_is_query_local() {
        fn names(output: &crate::RepoDataQueryOutput) -> std::collections::BTreeSet<String> {
            output
                .iter()
                .flat_map(RepoData::iter)
                .map(|record| record.package_record.name.as_normalized().to_string())
                .collect()
        }

        let channel_dir = tempfile::tempdir().unwrap();
        let subdir = channel_dir.path().join("linux-64");
        fs_err::create_dir_all(&subdir).unwrap();
        fs_err::write(
            subdir.join("repodata.json"),
            serde_json::json!({
                "info": {"subdir": "linux-64"},
                "packages": {
                    "application-1.0-0.tar.bz2": {
                        "name": "application",
                        "version": "1.0",
                        "build": "0",
                        "build_number": 0,
                        "depends": ["python"],
                        "subdir": "linux-64"
                    },
                    "python-3.12.0-0.tar.bz2": {
                        "name": "python",
                        "version": "3.12.0",
                        "build": "0",
                        "build_number": 0,
                        "depends": [],
                        "subdir": "linux-64"
                    },
                    "pip-25.0-0.tar.bz2": {
                        "name": "pip",
                        "version": "25.0",
                        "build": "0",
                        "build_number": 0,
                        "depends": [],
                        "subdir": "linux-64"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let gateway = Gateway::new();
        let channel = Channel::try_from_directory(channel_dir.path()).unwrap();
        let application = || MatchSpec::from_str("application", Lenient).unwrap();

        let unpatched = gateway
            .query(
                vec![channel.clone()],
                vec![Subdir::Linux64],
                vec![application()],
            )
            .recursive(true)
            .await
            .unwrap();
        assert_eq!(
            names(&unpatched),
            ["application", "python"]
                .into_iter()
                .map(String::from)
                .collect()
        );

        let patched = gateway
            .query(
                vec![channel.clone()],
                vec![Subdir::Linux64],
                vec![application()],
            )
            .recursive(true)
            .with_record_patch(|record| {
                if record.package_record.name.as_normalized() != "python" {
                    return None;
                }
                let mut record = record.clone();
                record.package_record.depends.push("pip".to_string());
                Some(record)
            })
            .await
            .unwrap();
        assert_eq!(
            names(&patched),
            ["application", "pip", "python"]
                .into_iter()
                .map(String::from)
                .collect()
        );

        let unpatched_again = gateway
            .query(vec![channel], vec![Subdir::Linux64], vec![application()])
            .recursive(true)
            .await
            .unwrap();
        assert_eq!(
            names(&unpatched_again),
            ["application", "python"]
                .into_iter()
                .map(String::from)
                .collect()
        );
        let python = unpatched_again
            .iter()
            .flat_map(RepoData::iter)
            .find(|record| record.package_record.name.as_normalized() == "python")
            .unwrap();
        assert!(python.package_record.depends.is_empty());
    }

    /// Packages listed under `removed` are hidden from the records of a query
    /// and reported through `RepoData::removed` for every fetched name.
    #[tokio::test]
    async fn test_removed_packages_are_reported() {
        let channel_dir = tempfile::tempdir().unwrap();
        let subdir = channel_dir.path().join("linux-64");
        fs_err::create_dir_all(&subdir).unwrap();
        fs_err::write(
            subdir.join("repodata.json"),
            serde_json::json!({
                "info": {"subdir": "linux-64"},
                "packages.conda": {
                    "foo-1.0-0.conda": {
                        "name": "foo",
                        "version": "1.0",
                        "build": "0",
                        "build_number": 0,
                        "depends": [],
                        "subdir": "linux-64"
                    },
                    "foo-2.0-0.conda": {
                        "name": "foo",
                        "version": "2.0",
                        "build": "0",
                        "build_number": 0,
                        "depends": [],
                        "subdir": "linux-64"
                    }
                },
                "removed": ["foo-2.0-0.conda", "foo-0.1-0.tar.bz2", "bar-1.0-0.conda"]
            })
            .to_string(),
        )
        .unwrap();

        let gateway = Gateway::new();
        let channel = Channel::try_from_directory(channel_dir.path()).unwrap();
        let output = gateway
            .query(
                vec![channel.clone()],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("foo", Lenient).unwrap()],
            )
            .await
            .unwrap();
        let repodata = &output[0];

        let records: Vec<_> = repodata
            .iter()
            .map(|record| record.identifier.to_file_name())
            .collect();
        assert_eq!(records, ["foo-1.0-0.conda"]);

        let removed_url = channel
            .base_url
            .url()
            .join("linux-64/foo-2.0-0.conda")
            .unwrap();
        assert!(repodata.removed().contains(&removed_url));
        assert_eq!(
            repodata.removed().get(&removed_url).unwrap().identifier,
            "foo-2.0-0.conda".parse().unwrap()
        );

        // Only names touched by the query are reported, so `bar` is absent.
        let mut removed: Vec<_> = repodata
            .removed()
            .iter()
            .map(|removed| removed.identifier.to_file_name())
            .collect();
        removed.sort();
        assert_eq!(removed, ["foo-0.1-0.tar.bz2", "foo-2.0-0.conda"]);
    }

    /// Integration test that verifies cache clearing actually works end-to-end.
    /// Creates a simple channel with a single package, queries it, modifies
    /// the source data, and verifies that memory-only cache clearing still
    /// returns cached data while disk cache clearing forces a re-fetch.
    #[tokio::test]
    async fn test_gateway_clear_disk_cache_integration() {
        // Create a temporary directory for the channel subdir
        let channel_dir = tempfile::tempdir().unwrap();
        let subdir_path = channel_dir.path().join("linux-64");
        std::fs::create_dir_all(&subdir_path).unwrap();

        // Write initial repodata with version 1.0.0
        let repodata_v1 = make_repodata("testpkg", "1.0.0");
        std::fs::write(subdir_path.join("repodata.json"), &repodata_v1).unwrap();

        // Start the SimpleChannelServer
        let server = SimpleChannelServer::new(channel_dir.path()).await;
        let channel = server.channel();

        // Create a temporary cache directory
        let cache_dir = tempfile::tempdir().unwrap();

        // Create a gateway with the custom cache directory
        let gateway = Gateway::builder()
            .with_cache_dir(cache_dir.path().to_path_buf())
            .finish();

        // Query to populate the cache - should get version 1.0.0
        let records = gateway
            .query(
                vec![channel.clone()],
                vec![Subdir::Linux64],
                vec![PackageName::from_str("testpkg").unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        // Verify we got exactly one record with version 1.0.0
        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert_eq!(all_records.len(), 1, "should have exactly one record");
        assert_eq!(
            all_records[0].package_record.version.as_str(),
            "1.0.0",
            "initial version should be 1.0.0"
        );

        // Sleep to ensure filesystem timestamp changes (server uses mtime for caching)
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

        // Modify the repodata on disk - change to version 2.0.0
        let repodata_v2 = make_repodata("testpkg", "2.0.0");
        std::fs::write(subdir_path.join("repodata.json"), &repodata_v2).unwrap();

        // Query again without any cache clearing - should still get 1.0.0 (memory cache)
        let records = gateway
            .query(
                vec![channel.clone()],
                vec![Subdir::Linux64],
                vec![PackageName::from_str("testpkg").unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert_eq!(
            all_records[0].package_record.version.as_str(),
            "1.0.0",
            "should still be 1.0.0 due to memory cache"
        );

        // Clear memory cache only (not disk)
        gateway
            .clear_repodata_cache(
                &channel,
                SubdirSelection::Some(["linux-64"].into_iter().map(String::from).collect()),
                super::CacheClearMode::InMemoryOnly,
            )
            .unwrap();

        // Create a new gateway with ForceCacheOnly to verify disk cache has v1
        // (Using ForceCacheOnly ensures we read from disk cache without checking server)
        let gateway_cache_only = Gateway::builder()
            .with_cache_dir(cache_dir.path().to_path_buf())
            .with_channel_config(crate::ChannelConfig {
                default: SourceConfig {
                    cache_action: CacheAction::ForceCacheOnly,
                    ..Default::default()
                },
                ..Default::default()
            })
            .finish();

        // Query with ForceCacheOnly - should get 1.0.0 from disk cache
        let records = gateway_cache_only
            .query(
                vec![channel.clone()],
                vec![Subdir::Linux64],
                vec![PackageName::from_str("testpkg").unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert_eq!(
            all_records[0].package_record.version.as_str(),
            "1.0.0",
            "should still be 1.0.0 from disk cache when using ForceCacheOnly"
        );

        // Clear both memory and disk cache on the original gateway
        gateway
            .clear_repodata_cache(
                &channel,
                SubdirSelection::Some(["linux-64"].into_iter().map(String::from).collect()),
                super::CacheClearMode::InMemoryAndDisk,
            )
            .unwrap();

        // Query again (fresh gateway to avoid memory cache)
        // should now get 2.0.0 (fresh fetch from server since disk cache was cleared)
        let gateway_fresh = Gateway::builder()
            .with_cache_dir(cache_dir.path().to_path_buf())
            .finish();

        let records = gateway_fresh
            .query(
                vec![channel.clone()],
                vec![Subdir::Linux64],
                vec![PackageName::from_str("testpkg").unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert_eq!(
            all_records[0].package_record.version.as_str(),
            "2.0.0",
            "should now be 2.0.0 after clearing disk cache"
        );
    }

    fn run_exports_missing(records: &[RepoDataRecord]) -> bool {
        records
            .iter()
            .any(|rr| rr.package_record.run_exports.is_none())
    }

    fn run_exports_in_place(records: &[RepoDataRecord]) -> bool {
        records.iter().all(|rr| {
            let Some(run_exports) = &rr.package_record.run_exports else {
                return false;
            };
            !run_exports.is_empty()
        })
    }

    #[tokio::test]
    async fn test_ensure_run_exports_local_conda_forge() {
        let gateway = Gateway::new();

        let index = local_conda_forge().await;

        // Try a complex spec
        let matchspec = MatchSpec::from_str("openssl=3.*=*_1", Lenient).unwrap();

        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![matchspec].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert_eq!(total_records, 3);

        let mut repodata_records = records
            .iter()
            .flat_map(|r| r.iter().cloned())
            .collect::<Vec<_>>();

        assert!(run_exports_missing(&repodata_records));

        gateway
            .ensure_run_exports(repodata_records.iter_mut(), None)
            .await
            .unwrap();

        assert!(run_exports_in_place(&repodata_records));
    }

    #[tokio::test]
    async fn test_ensure_run_exports_remote_conda_forge() {
        // Serve a copy of the pinned conda-forge snapshot over HTTP so this test
        // exercises the remote code path of `ensure_run_exports` without
        // depending on live conda-forge data (which drifts and previously broke
        // the record count assertion).
        let channel_dir = tempfile::tempdir().unwrap();
        for subdir in ["linux-64", "noarch"] {
            let repodata = tools::fetch_test_conda_forge_repodata_async(subdir)
                .await
                .unwrap();
            let subdir_dir = channel_dir.path().join(subdir);
            std::fs::create_dir_all(&subdir_dir).unwrap();

            // Remove the `base_url` so that the record urls (and with that the
            // `run_exports.json` lookups) resolve relative to the local server
            // instead of conda.anaconda.org.
            let mut repodata: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(repodata).unwrap()).unwrap();
            repodata["info"].as_object_mut().unwrap().remove("base_url");
            std::fs::write(
                subdir_dir.join("repodata.json"),
                serde_json::to_string(&repodata).unwrap(),
            )
            .unwrap();
        }

        let server = SimpleChannelServer::new(channel_dir.path()).await;
        let gateway = Gateway::new();

        let records = gateway
            .query(
                vec![server.channel()],
                vec![Subdir::Linux64, Subdir::NoArch],
                vec![MatchSpec::from_str("openssl=3.*=*_1", Lenient).unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert_eq!(total_records, 3);

        let mut repodata_records = records
            .iter()
            .flat_map(|r| r.iter().cloned())
            .collect::<Vec<_>>();

        assert!(run_exports_missing(&repodata_records));

        // Serve a `run_exports.json` that covers the matched records. The run
        // exports carry a marker value that the real packages do not contain, so
        // we can verify below that they were fetched from the served file rather
        // than extracted from the packages themselves.
        for subdir in ["linux-64", "noarch"] {
            let mut packages = serde_json::Map::new();
            let mut conda_packages = serde_json::Map::new();
            for record in repodata_records
                .iter()
                .filter(|record| record.package_record.subdir == subdir)
            {
                let file_name = record.identifier.to_file_name();
                let entry = serde_json::json!({
                    "run_exports": { "weak": ["from-run-exports-json"] }
                });
                if file_name.ends_with(".conda") {
                    conda_packages.insert(file_name, entry);
                } else {
                    packages.insert(file_name, entry);
                }
            }
            let run_exports = serde_json::json!({
                "packages": packages,
                "packages.conda": conda_packages,
            });
            std::fs::write(
                channel_dir.path().join(subdir).join("run_exports.json"),
                serde_json::to_string(&run_exports).unwrap(),
            )
            .unwrap();
        }

        gateway
            .ensure_run_exports(repodata_records.iter_mut(), None)
            .await
            .unwrap();

        assert!(run_exports_in_place(&repodata_records));

        // The run exports must originate from the served `run_exports.json`, not
        // from the package download fallback.
        for record in &repodata_records {
            assert_eq!(
                record.package_record.run_exports.as_ref().unwrap().weak,
                vec!["from-run-exports-json".to_string()],
                "run_exports of {} should come from the served run_exports.json",
                record.identifier
            );
        }
    }

    /// A mock `RepoDataSource` for testing custom source functionality.
    struct MockRepoDataSource {
        records: std::collections::HashMap<(Subdir, PackageName), Vec<RepoDataRecord>>,
    }

    impl MockRepoDataSource {
        fn new() -> Self {
            Self {
                records: std::collections::HashMap::new(),
            }
        }

        fn add_record(&mut self, platform: Subdir, record: RepoDataRecord) {
            let name = record.package_record.name.clone();
            self.records
                .entry((platform, name))
                .or_default()
                .push(record);
        }
    }

    #[async_trait::async_trait]
    impl super::RepoDataSource for MockRepoDataSource {
        async fn fetch_package_records(
            &self,
            platform: Subdir,
            name: &PackageName,
        ) -> Result<Vec<Arc<RepoDataRecord>>, GatewayError> {
            let records = self
                .records
                .get(&(platform, name.clone()))
                .cloned()
                .unwrap_or_default();
            Ok(records.into_iter().map(Arc::new).collect())
        }

        fn package_names(&self, platform: Subdir) -> Vec<String> {
            self.records
                .keys()
                .filter(|(p, _)| *p == platform)
                .map(|(_, n)| n.as_source().to_string())
                .collect()
        }
    }

    fn make_test_record(name: &str, version: &str, subdir: &str) -> RepoDataRecord {
        make_test_record_full(name, version, subdir, &[], &[])
    }

    fn make_test_record_full(
        name: &str,
        version: &str,
        subdir: &str,
        depends: &[&str],
        extra_depends: &[(&str, &[&str])],
    ) -> RepoDataRecord {
        use rattler_conda_types::{
            PackageRecord, VersionWithSource,
            package::{BuildString, DistArchiveIdentifier},
        };

        let mut extra_depends_map: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::default();
        for (extra, items) in extra_depends {
            extra_depends_map.insert(
                (*extra).to_string(),
                items.iter().map(|s| (*s).to_string()).collect(),
            );
        }

        let package_record = PackageRecord {
            attestations_sha256: None,
            name: PackageName::from_str(name).unwrap(),
            version: VersionWithSource::from_str(version).unwrap(),
            build: "0".parse::<BuildString>().unwrap(),
            build_number: 0,
            subdir: subdir.to_string(),
            md5: None,
            sha256: None,
            size: Some(1000),
            arch: None,
            platform: None,
            depends: depends.iter().map(|s| (*s).to_string()).collect(),
            constrains: vec![],
            track_features: vec![],
            features: None,
            flags: vec![],
            noarch: rattler_conda_types::NoArchType::default(),
            license: None,
            license_family: None,
            timestamp: None,
            indexed_timestamp: None,
            legacy_bz2_size: None,
            legacy_bz2_md5: None,
            purls: None,
            run_exports: None,
            python_site_packages_path: None,
            extra_depends: extra_depends_map,
        };

        RepoDataRecord {
            package_record,
            identifier: format!("{name}-{version}-0.conda")
                .parse::<DistArchiveIdentifier>()
                .unwrap(),
            url: Url::parse(&format!(
                "https://example.com/{subdir}/{name}-{version}-0.conda"
            ))
            .unwrap(),
            channel: Some("example".to_string()),
        }
    }

    #[tokio::test]
    async fn test_custom_source() {
        let gateway = Gateway::new();

        // Create a mock source with some records
        let mut mock_source = MockRepoDataSource::new();
        mock_source.add_record(
            Subdir::Linux64,
            make_test_record("testpkg", "1.0.0", "linux-64"),
        );
        mock_source.add_record(
            Subdir::Linux64,
            make_test_record("testpkg", "2.0.0", "linux-64"),
        );
        mock_source.add_record(
            Subdir::NoArch,
            make_test_record("otherpkg", "1.0.0", "noarch"),
        );

        let source: Arc<dyn super::RepoDataSource> = Arc::new(mock_source);

        // Query using the custom source
        let records = gateway
            .query(
                vec![super::Source::Custom(source.clone())],
                vec![Subdir::Linux64],
                vec![PackageName::from_str("testpkg").unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert_eq!(all_records.len(), 2, "should have two testpkg records");

        // Check versions
        let versions: std::collections::HashSet<_> = all_records
            .iter()
            .map(|r| r.package_record.version.as_str())
            .collect();
        assert!(versions.contains("1.0.0"));
        assert!(versions.contains("2.0.0"));

        // Query for noarch platform
        let records = gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::NoArch],
                vec![PackageName::from_str("otherpkg").unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert_eq!(all_records.len(), 1, "should have one otherpkg record");
        assert_eq!(
            all_records[0].package_record.name.as_normalized(),
            "otherpkg"
        );
    }

    /// Loads the `dummy` test channel's `linux-64` subdir as a `SparseRepoData`.
    /// `foobar` depends on `bors`, which is used to exercise recursive queries.
    fn dummy_sparse_repo_data() -> crate::sparse::SparseRepoData {
        let channel_config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());
        let channel = Channel::from_str("dummy", &channel_config).unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-data/channels/dummy/linux-64/repodata.json");
        crate::sparse::SparseRepoData::from_file(channel, "linux-64", path, None).unwrap()
    }

    #[tokio::test]
    async fn test_sparse_repodata_source() {
        let gateway = Gateway::new();
        let source = Arc::new(dummy_sparse_repo_data());

        // Query the sparse repodata directly for `foobar`.
        let records = gateway
            .query(
                vec![super::Source::SparseRepoData(vec![source.clone()])],
                vec![Subdir::Linux64],
                vec![PackageName::from_str("foobar").unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert!(!all_records.is_empty(), "should have foobar records");
        assert!(
            all_records
                .iter()
                .all(|r| r.package_record.name.as_normalized() == "foobar"),
            "non-recursive query should only return foobar records"
        );

        // A recursive query should also pull in `bors`, `foobar`'s dependency.
        let records = gateway
            .query(
                vec![super::Source::SparseRepoData(vec![source.clone()])],
                vec![Subdir::Linux64],
                vec![PackageName::from_str("foobar").unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert!(
            all_records
                .iter()
                .any(|r| r.package_record.name.as_normalized() == "bors"),
            "recursive query should also fetch foobar's dependency bors"
        );

        // A `SparseRepoData` only ever represents the one channel/subdir pair it was
        // loaded from; other platforms should yield no records.
        let records = gateway
            .query(
                vec![super::Source::SparseRepoData(vec![source])],
                vec![Subdir::Win64],
                vec![PackageName::from_str("foobar").unwrap()].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        assert!(
            all_records.is_empty(),
            "querying a platform other than the sparse repodata's own subdir should be empty"
        );
    }

    #[tokio::test]
    async fn test_mixed_channel_and_custom_source() {
        let gateway = Gateway::new();

        // Create a mock source with a custom package
        let mut mock_source = MockRepoDataSource::new();
        mock_source.add_record(
            Subdir::Linux64,
            make_test_record("custom-pkg", "1.0.0", "linux-64"),
        );

        let custom_source: Arc<dyn super::RepoDataSource> = Arc::new(mock_source);

        // Get the local conda-forge channel
        let channel = local_conda_forge().await;

        // Query both the channel and custom source
        let records = gateway
            .query(
                vec![
                    super::Source::Channel(channel),
                    super::Source::Custom(custom_source),
                ],
                vec![Subdir::Linux64],
                vec![
                    PackageName::from_str("python").unwrap(),
                    PackageName::from_str("custom-pkg").unwrap(),
                ]
                .into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        // We should have results from both sources
        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();

        // Check we got python from the channel
        let python_records: Vec<_> = all_records
            .iter()
            .filter(|r| r.package_record.name.as_normalized() == "python")
            .collect();
        assert!(
            !python_records.is_empty(),
            "should have python from channel"
        );

        // Check we got custom-pkg from our mock source
        let custom_records: Vec<_> = all_records
            .iter()
            .filter(|r| r.package_record.name.as_normalized() == "custom-pkg")
            .collect();
        assert_eq!(
            custom_records.len(),
            1,
            "should have custom-pkg from mock source"
        );
        assert_eq!(custom_records[0].package_record.version.as_str(), "1.0.0");
    }

    fn multichannel_test_channel(name: &str) -> Channel {
        Channel::try_from_directory(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../test-data/channels/{name}")),
        )
        .unwrap()
    }

    fn multichannel_test_sparse_repo_data(name: &str) -> Arc<crate::sparse::SparseRepoData> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../test-data/channels/{name}/noarch/repodata.json"
        ));
        Arc::new(
            crate::sparse::SparseRepoData::from_file(
                multichannel_test_channel(name),
                "noarch",
                path,
                None,
            )
            .unwrap(),
        )
    }

    /// One line per bucket: the multichannel it is marked with and the
    /// channel its records refer to.
    fn render_multichannel_buckets(output: &[RepoData]) -> String {
        output
            .iter()
            .map(|repo_data| {
                let channels = repo_data
                    .iter()
                    .filter_map(|record| record.channel.as_deref())
                    .map(|channel| channel.trim_end_matches('/').rsplit('/').next().unwrap())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{} | {channels}", repo_data.multi_channel().unwrap_or("-"))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Every source of a group is queried as if it was passed on its own, and
    /// its records end up in their own bucket, in the order of the group,
    /// marked with the name of the group.
    #[rstest]
    #[case::channels(false)]
    #[case::sparse_repo_data(true)]
    #[tokio::test]
    async fn test_multi_source(#[case] sparse: bool) {
        let source = |name: &str| {
            if sparse {
                super::Source::from(multichannel_test_sparse_repo_data(name))
            } else {
                super::Source::from(multichannel_test_channel(name))
            }
        };
        let multi_source = super::MultiSource::new(
            "grp",
            vec![source("multichannel-b"), source("multichannel-a")],
        )
        .unwrap();

        let output = Gateway::new()
            .query(
                vec![super::Source::from(multi_source), source("multichannel-c")],
                vec![Subdir::NoArch],
                vec![PackageName::from_str("pkg").unwrap()],
            )
            .recursive(false)
            .await
            .unwrap();

        insta::allow_duplicates! {
            insta::assert_snapshot!(render_multichannel_buckets(&output), @r"
            grp | multichannel-b
            grp | multichannel-a
            - | multichannel-c
            ");
        }
    }

    #[test]
    fn test_invalid_multi_source() {
        let channel = || super::Source::from(multichannel_test_channel("multichannel-a"));
        let sparse = || super::Source::from(multichannel_test_sparse_repo_data("multichannel-a"));
        let nested = super::MultiSource::new("inner", vec![channel()]).unwrap();

        let errors = [
            super::MultiSource::new("grp", Vec::new()),
            super::MultiSource::new("grp", vec![channel(), super::Source::from(nested)]),
            super::MultiSource::new("grp", vec![channel(), channel()]),
            super::MultiSource::new("grp", vec![sparse(), sparse()]),
        ]
        .into_iter()
        .map(|result| {
            result.err().unwrap().to_string().replace(
                &multichannel_test_channel("multichannel-a")
                    .base_url
                    .to_string(),
                "[CHANNEL]",
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
        insta::assert_snapshot!(errors, @r"
        multichannel 'grp' does not contain any sources
        multichannel 'grp' cannot contain another multichannel ('inner')
        multichannel 'grp' contains '[CHANNEL]' more than once
        multichannel 'grp' contains 'noarch' of '[CHANNEL]' more than once
        ");
    }

    /// Test that ensures `run_exports` fallback works when `run_exports.json` exists
    /// but doesn't contain all packages (out-of-sync scenario).
    ///
    /// This test creates a channel that has an empty `run_exports.json` file,
    /// simulating the case where the `run_exports.json` file is out of sync with
    /// the actual packages. The test verifies that the system correctly falls
    /// back to extracting `run_exports` from the actual package files.
    #[tokio::test]
    async fn test_ensure_run_exports_fallback_when_out_of_sync() {
        // Use a minimal repodata with just one openssl package, and add a base_url
        // pointing to conda.anaconda.org so fallback downloads work.
        let channel_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-data/channels/openssl-run-exports-test");

        // Set up the test server
        let server = SimpleChannelServer::new(channel_dir).await;
        let gateway = Gateway::new();

        // Query for openssl packages (which have run_exports)
        let matchspec = MatchSpec::from_str("openssl=3.3.1", Lenient).unwrap();

        let records = gateway
            .query(
                vec![server.channel()],
                vec![Subdir::Linux64],
                vec![matchspec].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert!(total_records > 0, "should find some openssl packages");

        let mut repodata_records = records
            .iter()
            .flat_map(|r| r.iter().cloned())
            .collect::<Vec<_>>();

        // Run exports should be missing initially since we just queried repodata
        assert!(run_exports_missing(&repodata_records));

        // Now ensure run_exports - this should:
        // 1. Fetch the empty run_exports.json from our test server
        // 2. Not find the packages in run_exports.json (it's empty)
        // 3. Fall back to downloading the actual packages and extracting run_exports
        gateway
            .ensure_run_exports(repodata_records.iter_mut(), None)
            .await
            .unwrap();

        // Verify that run_exports were successfully extracted via fallback
        assert!(
            run_exports_in_place(&repodata_records),
            "run_exports should be populated via package extraction fallback when run_exports.json is out of sync"
        );
    }

    #[tokio::test]
    async fn test_glob_pattern_query() {
        use rattler_conda_types::ParseStrictnessWithNameMatcher;

        let gateway = Gateway::new();

        let index = local_conda_forge().await;

        // Query with glob pattern "openssl*" - should match packages starting with
        // "openssl"
        let matchspec = MatchSpec::from_str(
            "openssl*",
            ParseStrictnessWithNameMatcher {
                parse_strictness: Strict,
                exact_names_only: false,
            },
        )
        .unwrap();

        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![matchspec].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();

        // Verify we got some results
        assert!(
            !all_records.is_empty(),
            "glob pattern should match some packages"
        );

        // Verify all results start with "openssl"
        for record in &all_records {
            assert!(
                record
                    .package_record
                    .name
                    .as_normalized()
                    .starts_with("openssl"),
                "all matched packages should start with 'openssl', got: {}",
                record.package_record.name.as_normalized()
            );
        }
    }

    #[tokio::test]
    async fn test_regex_pattern_query() {
        use rattler_conda_types::ParseStrictnessWithNameMatcher;

        let gateway = Gateway::new();

        let index = local_conda_forge().await;

        // Query with regex pattern - match packages starting with "python-"
        // Regex patterns are enclosed in ^...$ or use regex syntax
        let matchspec = MatchSpec::from_str(
            "^python-.*$",
            ParseStrictnessWithNameMatcher {
                parse_strictness: Strict,
                exact_names_only: false,
            },
        )
        .unwrap();

        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![matchspec].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();

        // Verify we got some results
        assert!(
            !all_records.is_empty(),
            "regex pattern should match some packages"
        );

        // Verify all results match the pattern (start with "python-")
        for record in &all_records {
            assert!(
                record
                    .package_record
                    .name
                    .as_normalized()
                    .starts_with("python-"),
                "all matched packages should start with 'python-', got: {}",
                record.package_record.name.as_normalized()
            );
        }
    }

    #[tokio::test]
    async fn test_glob_pattern_query_no_matches() {
        use rattler_conda_types::ParseStrictnessWithNameMatcher;

        let gateway = Gateway::new();

        let index = local_conda_forge().await;

        // Query with glob pattern that matches nothing
        let matchspec = MatchSpec::from_str(
            "zzznonexistent*",
            ParseStrictnessWithNameMatcher {
                parse_strictness: Strict,
                exact_names_only: false,
            },
        )
        .unwrap();

        let records = gateway
            .query(
                vec![index.clone()],
                vec![Subdir::Linux64],
                vec![matchspec].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let total_records: usize = records.iter().map(RepoData::len).sum();
        assert_eq!(
            total_records, 0,
            "glob pattern with no matches should return empty results"
        );
    }

    /// Verify that glob pattern queries discover matching packages across
    /// multiple channels *and* multiple subdirs, even when each source
    /// carries a disjoint set of package names.
    #[tokio::test]
    async fn test_glob_pattern_across_multiple_channels_and_subdirs() {
        use rattler_conda_types::ParseStrictnessWithNameMatcher;

        let gateway = Gateway::new();

        // --- Source A: has lib-foo on linux-64 and lib-bar on noarch ----------
        let mut source_a = MockRepoDataSource::new();
        source_a.add_record(
            Subdir::Linux64,
            make_test_record("lib-foo", "1.0.0", "linux-64"),
        );
        source_a.add_record(
            Subdir::NoArch,
            make_test_record("lib-bar", "2.0.0", "noarch"),
        );
        // A non-matching package that should be excluded.
        source_a.add_record(
            Subdir::Linux64,
            make_test_record("unrelated", "1.0.0", "linux-64"),
        );

        // --- Source B: has lib-baz on linux-64 and lib-qux on noarch ---------
        let mut source_b = MockRepoDataSource::new();
        source_b.add_record(
            Subdir::Linux64,
            make_test_record("lib-baz", "3.0.0", "linux-64"),
        );
        source_b.add_record(
            Subdir::NoArch,
            make_test_record("lib-qux", "4.0.0", "noarch"),
        );
        // Another non-matching package.
        source_b.add_record(
            Subdir::NoArch,
            make_test_record("other-pkg", "1.0.0", "noarch"),
        );

        let src_a: Arc<dyn super::RepoDataSource> = Arc::new(source_a);
        let src_b: Arc<dyn super::RepoDataSource> = Arc::new(source_b);

        // Glob that matches every "lib-*" package.
        let matchspec = MatchSpec::from_str(
            "lib-*",
            ParseStrictnessWithNameMatcher {
                parse_strictness: Strict,
                exact_names_only: false,
            },
        )
        .unwrap();

        let records = gateway
            .query(
                vec![super::Source::Custom(src_a), super::Source::Custom(src_b)],
                vec![Subdir::Linux64, Subdir::NoArch],
                vec![matchspec].into_iter(),
            )
            .recursive(false)
            .await
            .unwrap();

        let mut all_records: Vec<_> = records.iter().flat_map(RepoData::iter).collect();
        all_records.sort();

        // Collect matched names.
        let matched_names: std::collections::BTreeSet<_> = all_records
            .iter()
            .map(|r| r.package_record.name.as_normalized().to_string())
            .collect();

        assert_eq!(
            matched_names,
            ["lib-bar", "lib-baz", "lib-foo", "lib-qux"]
                .into_iter()
                .map(String::from)
                .collect::<std::collections::BTreeSet<_>>(),
            "glob should find all lib-* packages across both sources and both subdirs"
        );
    }

    /// When several pattern specs match the same package name, a record that
    /// satisfies any one of them must be returned, not only records that
    /// satisfy the first matching pattern.
    #[tokio::test]
    async fn test_multiple_patterns_matching_same_name() {
        use rattler_conda_types::ParseStrictnessWithNameMatcher;

        let gateway = Gateway::new();

        let mut source = MockRepoDataSource::new();
        for version in ["2.7.18", "3.8.20", "3.10.14"] {
            source.add_record(
                Subdir::Linux64,
                make_test_record("python", version, "linux-64"),
            );
        }
        let source: Arc<dyn super::RepoDataSource> = Arc::new(source);

        let specs = ["py* >=3.9", "python* <3", "pyth* 3.8.*"].map(|spec| {
            MatchSpec::from_str(
                spec,
                ParseStrictnessWithNameMatcher {
                    parse_strictness: Strict,
                    exact_names_only: false,
                },
            )
            .unwrap()
        });

        let records = gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                specs,
            )
            .recursive(false)
            .await
            .unwrap();

        let mut versions: Vec<_> = records
            .iter()
            .flat_map(RepoData::iter)
            .map(|record| record.package_record.version.to_string())
            .collect();
        versions.sort();

        assert_eq!(versions, ["2.7.18", "3.10.14", "3.8.20"]);
    }

    /// Mock source that records every name it has been asked to fetch.
    struct RecordingSource {
        inner: MockRepoDataSource,
        fetched: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl RecordingSource {
        fn new() -> (Self, Arc<std::sync::Mutex<Vec<String>>>) {
            let fetched = Arc::new(std::sync::Mutex::new(Vec::new()));
            (
                Self {
                    inner: MockRepoDataSource::new(),
                    fetched: fetched.clone(),
                },
                fetched,
            )
        }

        fn add(&mut self, platform: Subdir, rec: RepoDataRecord) {
            self.inner.add_record(platform, rec);
        }
    }

    #[async_trait::async_trait]
    impl super::RepoDataSource for RecordingSource {
        async fn fetch_package_records(
            &self,
            platform: Subdir,
            name: &PackageName,
        ) -> Result<Vec<Arc<RepoDataRecord>>, GatewayError> {
            self.fetched
                .lock()
                .unwrap()
                .push(name.as_normalized().to_string());
            self.inner.fetch_package_records(platform, name).await
        }

        fn package_names(&self, platform: Subdir) -> Vec<String> {
            self.inner.package_names(platform)
        }
    }

    /// A channel-qualified dependency (`channel::name`) must be fetched by its
    /// package name. If the qualifier leaked into the fetched name, the solver
    /// would never see the dependency at all.
    #[tokio::test]
    async fn channel_qualified_dependency_is_fetched_by_name() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full("outer", "1.0.0", "linux-64", &["conda-forge::zlib"], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("zlib", "1.3.1", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("outer", Lenient).unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(names.contains(&"outer".to_string()));
        assert!(
            names.contains(&"zlib".to_string()),
            "channel-qualified dependency must be fetched by name; got {names:?}"
        );
        assert!(
            !names.contains(&"conda-forge::zlib".to_string()),
            "the channel qualifier must not leak into the fetched name; got {names:?}"
        );
    }

    /// `outer` depends on `black` (no extras). Black is reached via the
    /// transitive walk; aiohttp lives in black's [d] extra. Since [d] was
    /// never activated, aiohttp must not be fetched.
    #[tokio::test]
    async fn extras_skipped_when_inactive_transitive() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full("outer", "1.0.0", "linux-64", &["black"], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "black",
                "25.0.0",
                "linux-64",
                &["click >=8"],
                &[("d", &["aiohttp >=3"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("click", "8.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("aiohttp", "3.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("outer", Lenient).unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(names.contains(&"outer".to_string()));
        assert!(names.contains(&"black".to_string()));
        assert!(names.contains(&"click".to_string()));
        assert!(
            !names.contains(&"aiohttp".to_string()),
            "aiohttp should not be fetched when black's [d] extra is inactive; got {names:?}",
        );
    }

    /// A transitive package can introduce an extra on another package. Here
    /// `helper` has a base dep `black[extras=[d]]`. Asking for `helper`
    /// should pull both black and aiohttp.
    #[tokio::test]
    async fn extras_walk_followed_when_active_via_transitive() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full("helper", "1.0.0", "linux-64", &["black[extras=[d]]"], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "black",
                "25.0.0",
                "linux-64",
                &[],
                &[("d", &["aiohttp >=3"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("aiohttp", "3.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("helper", Lenient).unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(names.contains(&"helper".to_string()));
        assert!(names.contains(&"black".to_string()));
        assert!(
            names.contains(&"aiohttp".to_string()),
            "aiohttp should be fetched via the transitive [d] activation; got {names:?}",
        );
    }

    /// `helper` depends on `aiohttp` (base) and on `tornado`, and `tornado`
    /// in turn depends on `aiohttp[extras=[speedups]]`. The [speedups] extra
    /// may activate after aiohttp's records have already arrived; when that
    /// happens we must still walk it. `speedups_helper` is gated by the
    /// speedups extra and must end up fetched.
    #[tokio::test]
    async fn extras_late_activation_walks_cached_records() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full("helper", "1.0.0", "linux-64", &["aiohttp", "tornado"], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "aiohttp",
                "3.0.0",
                "linux-64",
                &[],
                &[("speedups", &["speedups_helper >=1"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "tornado",
                "6.0.0",
                "linux-64",
                &["aiohttp[extras=[speedups]]"],
                &[],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("speedups_helper", "1.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("helper", Lenient).unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(names.contains(&"helper".to_string()));
        assert!(names.contains(&"aiohttp".to_string()));
        assert!(names.contains(&"tornado".to_string()));
        assert!(
            names.contains(&"speedups_helper".to_string()),
            "late activation of aiohttp[speedups] should walk the extra's deps; got {names:?}",
        );
    }

    /// `pkg[full]` activates `pkg[a]` and `pkg[b]`, both of which add their
    /// own deps. Chained activation on the same package must terminate and
    /// fetch all of the involved deps.
    #[tokio::test]
    async fn extras_chained_activation_same_package() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full("driver", "1.0.0", "linux-64", &["pkg[extras=[full]]"], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "pkg",
                "1.0.0",
                "linux-64",
                &[],
                &[
                    ("full", &["pkg[extras=[a]]", "pkg[extras=[b]]"]),
                    ("a", &["dep_a >=1"]),
                    ("b", &["dep_b >=1"]),
                ],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("dep_a", "1.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("dep_b", "1.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("driver", Lenient).unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(
            names.contains(&"dep_a".to_string()),
            "[full] should chain to [a]; got {names:?}",
        );
        assert!(
            names.contains(&"dep_b".to_string()),
            "[full] should chain to [b]; got {names:?}",
        );
    }

    fn extras_options() -> rattler_conda_types::ParseMatchSpecOptions {
        rattler_conda_types::ParseMatchSpecOptions::default().with_extras(true)
    }

    /// User asks for `black` directly (Input). Black has extras `d` and
    /// `jupyter`, neither requested. Neither aiohttp nor ipython must be
    /// fetched.
    #[tokio::test]
    async fn extras_input_skipped_when_none_active() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "black",
                "25.0.0",
                "linux-64",
                &["click >=8"],
                &[("d", &["aiohttp >=3"]), ("jupyter", &["ipython >=8"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("click", "8.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("aiohttp", "3.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("ipython", "8.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("black", Lenient).unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(names.contains(&"black".to_string()));
        assert!(names.contains(&"click".to_string()));
        assert!(
            !names.contains(&"aiohttp".to_string()),
            "aiohttp must not be fetched when black has no active extras; got {names:?}",
        );
        assert!(
            !names.contains(&"ipython".to_string()),
            "ipython must not be fetched when black has no active extras; got {names:?}",
        );
    }

    /// User asks for `black[extras=[d]]`. aiohttp must be fetched; the other
    /// extra's deps must not.
    #[tokio::test]
    async fn extras_input_walks_only_requested() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "black",
                "25.0.0",
                "linux-64",
                &[],
                &[("d", &["aiohttp >=3"]), ("jupyter", &["ipython >=8"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("aiohttp", "3.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("ipython", "8.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("black[extras=[d]]", extras_options()).unwrap()]
                    .into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(names.contains(&"aiohttp".to_string()));
        assert!(
            !names.contains(&"ipython".to_string()),
            "ipython must not be fetched when only [d] is active; got {names:?}",
        );
    }

    /// Pattern-expanded specs must still merge extras when another input spec
    /// already queued the same exact package name.
    #[tokio::test]
    async fn extras_pattern_merges_with_existing_input() {
        use rattler_conda_types::ParseMatchSpecOptions;

        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "black",
                "25.0.0",
                "linux-64",
                &["click >=8"],
                &[("d", &["aiohttp >=3"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("click", "8.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("aiohttp", "3.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        let pattern = MatchSpec::from_str(
            "bla*[extras=[d]]",
            ParseMatchSpecOptions::strict()
                .with_exact_names_only(false)
                .with_extras(true),
        )
        .unwrap();

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("black", Lenient).unwrap(), pattern].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(
            names.contains(&"aiohttp".to_string()),
            "pattern extras should activate [d] even when black was already queued; got {names:?}",
        );
    }

    /// Pattern-expanded specs should activate extras even when the pattern is
    /// the only user input.
    #[tokio::test]
    async fn extras_pattern_only_walks_requested_extra() {
        use rattler_conda_types::ParseMatchSpecOptions;

        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "black",
                "25.0.0",
                "linux-64",
                &["click >=8"],
                &[("d", &["aiohttp >=3"]), ("jupyter", &["ipython >=8"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("click", "8.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("aiohttp", "3.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("ipython", "8.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        let pattern = MatchSpec::from_str(
            "bla*[extras=[d]]",
            ParseMatchSpecOptions::strict()
                .with_exact_names_only(false)
                .with_extras(true),
        )
        .unwrap();

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![pattern].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(
            names.contains(&"aiohttp".to_string()),
            "pattern extras should fetch deps from the requested [d] extra; got {names:?}",
        );
        assert!(
            !names.contains(&"ipython".to_string()),
            "pattern extras should not fetch inactive [jupyter] deps; got {names:?}",
        );
    }

    /// User asks for `pkg >=2` (Input with version constraint). A transitive
    /// dep later activates `pkg[extras=[d]]`. The extra's deps must only be
    /// walked from records that match the original version constraint.
    #[tokio::test]
    async fn extras_input_late_activation_respects_spec_filter() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        // Two versions of pkg with different deps in the [d] extra.
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "pkg",
                "1.0.0",
                "linux-64",
                &[],
                &[("d", &["dep_for_v1 >=1"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "pkg",
                "2.0.0",
                "linux-64",
                &[],
                &[("d", &["dep_for_v2 >=1"])],
            ),
        );
        // Transitive activator: introduced via a separate top-level package.
        src.add(
            Subdir::Linux64,
            make_test_record_full("activator", "1.0.0", "linux-64", &["pkg[extras=[d]]"], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("dep_for_v1", "1.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("dep_for_v2", "1.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![
                    MatchSpec::from_str("pkg >=2", Lenient).unwrap(),
                    MatchSpec::from_str("activator", Lenient).unwrap(),
                ]
                .into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(
            names.contains(&"dep_for_v2".to_string()),
            "dep from matching pkg record must be fetched; got {names:?}",
        );
        assert!(
            !names.contains(&"dep_for_v1".to_string()),
            "dep from non-matching pkg record must not be fetched; got {names:?}",
        );
    }

    /// Black has two extras `d` and `jupyter`. A transitive activation of [d]
    /// must fetch aiohttp but not ipython.
    #[tokio::test]
    async fn extras_walk_only_requested_extra_transitive() {
        let gateway = Gateway::new();
        let (mut src, fetched) = RecordingSource::new();
        src.add(
            Subdir::Linux64,
            make_test_record_full("helper", "1.0.0", "linux-64", &["black[extras=[d]]"], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full(
                "black",
                "25.0.0",
                "linux-64",
                &[],
                &[("d", &["aiohttp >=3"]), ("jupyter", &["ipython >=8"])],
            ),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("aiohttp", "3.0.0", "linux-64", &[], &[]),
        );
        src.add(
            Subdir::Linux64,
            make_test_record_full("ipython", "8.0.0", "linux-64", &[], &[]),
        );
        let source: Arc<dyn super::RepoDataSource> = Arc::new(src);

        gateway
            .query(
                vec![super::Source::Custom(source)],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("helper", Lenient).unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let names = fetched.lock().unwrap().clone();
        assert!(names.contains(&"aiohttp".to_string()));
        assert!(
            !names.contains(&"ipython".to_string()),
            "ipython must not be fetched when only [d] is active; got {names:?}",
        );
    }

    /// Late activation must walk cached records for a package across every
    /// source/subdir that already returned records for that package.
    #[tokio::test]
    async fn extras_late_activation_walks_cached_records_across_sources() {
        let gateway = Gateway::new();
        let (mut source_a, fetched_a) = RecordingSource::new();
        let (mut source_b, fetched_b) = RecordingSource::new();

        source_a.add(
            Subdir::Linux64,
            make_test_record_full("driver", "1.0.0", "linux-64", &["pkg", "activator"], &[]),
        );
        source_a.add(
            Subdir::Linux64,
            make_test_record_full(
                "pkg",
                "1.0.0",
                "linux-64",
                &[],
                &[("d", &["dep_from_source_a >=1"])],
            ),
        );
        source_a.add(
            Subdir::Linux64,
            make_test_record_full("dep_from_source_a", "1.0.0", "linux-64", &[], &[]),
        );

        source_b.add(
            Subdir::Linux64,
            make_test_record_full("activator", "1.0.0", "linux-64", &["pkg[extras=[d]]"], &[]),
        );
        source_b.add(
            Subdir::Linux64,
            make_test_record_full(
                "pkg",
                "2.0.0",
                "linux-64",
                &[],
                &[("d", &["dep_from_source_b >=1"])],
            ),
        );
        source_b.add(
            Subdir::Linux64,
            make_test_record_full("dep_from_source_b", "1.0.0", "linux-64", &[], &[]),
        );

        gateway
            .query(
                vec![
                    super::Source::Custom(Arc::new(source_a)),
                    super::Source::Custom(Arc::new(source_b)),
                ],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("driver", Lenient).unwrap()].into_iter(),
            )
            .recursive(true)
            .await
            .unwrap();

        let mut names = fetched_a.lock().unwrap().clone();
        names.extend(fetched_b.lock().unwrap().clone());
        assert!(
            names.contains(&"dep_from_source_a".to_string()),
            "late activation should walk cached pkg records from source A; got {names:?}",
        );
        assert!(
            names.contains(&"dep_from_source_b".to_string()),
            "late activation should walk cached pkg records from source B; got {names:?}",
        );
    }

    /// Repodata with CEP-42 `channel_relations` in `info`.
    fn make_repodata_with_relations(
        name: &str,
        version: &str,
        base: Option<&str>,
        overrides: Option<&str>,
    ) -> String {
        let mut relations = String::from("{");
        let mut first = true;
        if let Some(b) = base {
            relations.push_str(&format!("\"base\": \"{b}\""));
            first = false;
        }
        if let Some(o) = overrides {
            if !first {
                relations.push_str(", ");
            }
            relations.push_str(&format!("\"overrides\": \"{o}\""));
        }
        relations.push('}');
        format!(
            r#"{{
    "info": {{
        "subdir": "linux-64",
        "channel_relations": {relations}
    }},
    "packages.conda": {{
        "{name}-{version}-0.conda": {{
            "build": "0",
            "build_number": 0,
            "depends": [],
            "md5": "00000000000000000000000000000000",
            "name": "{name}",
            "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
            "size": 1000,
            "subdir": "linux-64",
            "timestamp": 1700000000000,
            "version": "{version}"
        }}
    }}
}}"#
        )
    }

    /// `Gateway::channel_relations` round-trips declared relations.
    #[tokio::test]
    async fn test_gateway_channel_relations_roundtrip() {
        let channel_dir = tempfile::tempdir().unwrap();
        let subdir_path = channel_dir.path().join("linux-64");
        std::fs::create_dir_all(&subdir_path).unwrap();

        let repodata = make_repodata_with_relations(
            "testpkg",
            "1.0.0",
            Some("../conda-forge"),
            Some("../legacy"),
        );
        std::fs::write(subdir_path.join("repodata.json"), &repodata).unwrap();

        let server = SimpleChannelServer::new(channel_dir.path()).await;
        let channel = server.channel();

        let gateway = Gateway::new();

        let relations = gateway
            .channel_relations(&channel, Subdir::Linux64)
            .await
            .unwrap()
            .expect("repodata declares channel_relations");
        assert_eq!(relations.base.as_deref(), Some("../conda-forge"));
        assert_eq!(relations.overrides.as_deref(), Some("../legacy"));
    }

    /// No declared relations returns `None`, not an error.
    #[tokio::test]
    async fn test_gateway_channel_relations_absent() {
        let channel_dir = tempfile::tempdir().unwrap();
        let subdir_path = channel_dir.path().join("linux-64");
        std::fs::create_dir_all(&subdir_path).unwrap();
        std::fs::write(
            subdir_path.join("repodata.json"),
            make_repodata("testpkg", "1.0.0"),
        )
        .unwrap();

        let server = SimpleChannelServer::new(channel_dir.path()).await;
        let channel = server.channel();

        let gateway = Gateway::new();
        let relations = gateway
            .channel_relations(&channel, Subdir::Linux64)
            .await
            .unwrap();
        assert!(relations.is_none());
    }

    /// A subdir the channel doesn't publish returns `None`, not an
    /// error. noarch matters: the subdir builder propagates its
    /// absence as an error instead of `NotFound`.
    #[tokio::test]
    async fn test_gateway_channel_relations_missing_subdir() {
        let channel_dir = tempfile::tempdir().unwrap();
        let subdir_path = channel_dir.path().join("linux-64");
        std::fs::create_dir_all(&subdir_path).unwrap();
        std::fs::write(
            subdir_path.join("repodata.json"),
            make_repodata("testpkg", "1.0.0"),
        )
        .unwrap();

        let server = SimpleChannelServer::new(channel_dir.path()).await;
        let channel = server.channel();

        let gateway = Gateway::new();
        for platform in [Subdir::Osx64, Subdir::NoArch] {
            let relations = gateway
                .channel_relations(&channel, platform)
                .await
                .unwrap_or_else(|e| panic!("{platform} must return None, not error: {e}"));
            assert!(relations.is_none());
        }
    }

    // ----------------------------------------------------------------------
    // CEP-42 integration tests
    // ----------------------------------------------------------------------

    /// Write a linux-64 subdir with one package and optional relations.
    fn write_test_subdir(
        root: &std::path::Path,
        pkg: &str,
        version: &str,
        base: Option<&str>,
        overrides: Option<&str>,
    ) {
        let subdir = root.join("linux-64");
        std::fs::create_dir_all(&subdir).unwrap();
        let json = make_repodata_with_relations(pkg, version, base, overrides);
        std::fs::write(subdir.join("repodata.json"), json).unwrap();
    }

    /// Run a linux-64 query for `pkg` and return per-bucket package names.
    async fn query_channels(
        gateway: &Gateway,
        channels: Vec<Channel>,
        pkg: &str,
        mode: Option<crate::ChannelRelationsMode>,
        max_depth: Option<usize>,
    ) -> Result<Vec<Vec<String>>, crate::GatewayError> {
        let mut q = gateway
            .query(
                channels,
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str(pkg, Strict).unwrap()],
            )
            .recursive(false);
        if let Some(m) = mode {
            q = q.channel_relations(m);
        }
        if let Some(d) = max_depth {
            q = q.channel_relations_max_depth(d);
        }
        let result = q.execute().await?;
        Ok(result
            .repodata
            .into_iter()
            .map(|rd| {
                rd.iter()
                    .map(|r| r.package_record.name.as_normalized().to_string())
                    .collect()
            })
            .collect())
    }

    /// A declared `base` puts the referenced channel ahead of the
    /// declaring one in the final order.
    #[tokio::test]
    async fn test_cep42_base_expands_and_orders() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let server_url = server.url();
        let bioconda_url = server_url.join("bioconda/").unwrap();
        let bioconda = Channel::from_url(bioconda_url);

        let gateway = Gateway::new();
        let results = query_channels(&gateway, vec![bioconda], "shared", None, None)
            .await
            .unwrap();

        assert_eq!(results.len(), 2);
        assert!(!results[0].is_empty(), "conda-forge bucket non-empty");
        assert!(!results[1].is_empty(), "bioconda bucket non-empty");
    }

    /// Notices include channels discovered through CEP-42 relations.
    #[tokio::test]
    async fn test_cep42_discovered_channel_notices_are_returned() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);
        std::fs::write(
            cf_root.join("notices.json"),
            r#"{"notices":[{"id":"base","message":"Base notice"}]}"#,
        )
        .unwrap();
        std::fs::write(
            bc_root.join("notices.json"),
            r#"{"notices":[{"id":"declaring","message":"Declaring notice"}]}"#,
        )
        .unwrap();

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());
        let output = Gateway::new()
            .query(
                [bioconda],
                [Subdir::Linux64],
                [MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .channel_notices(true)
            .execute()
            .await
            .unwrap();

        let ids: std::collections::HashSet<_> = output
            .notices
            .iter()
            .map(|notice| notice.notice.id.as_str())
            .collect();
        assert_eq!(ids, std::collections::HashSet::from(["base", "declaring"]));
    }

    /// `Disabled` ignores declared relations.
    #[tokio::test]
    async fn test_cep42_disabled_mode_ignores_relations() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let gateway = Gateway::new();
        let results = query_channels(
            &gateway,
            vec![bioconda],
            "shared",
            Some(crate::ChannelRelationsMode::Disabled),
            None,
        )
        .await
        .unwrap();

        assert_eq!(results.len(), 1, "no expansion in Disabled mode");
    }

    /// Regression: the Strict-mode cycle error must include the
    /// offending edges, not just a count. The check runs incrementally
    /// during `observe`, so this also asserts the message survives the
    /// early-exit path.
    #[tokio::test]
    async fn test_cep42_strict_mode_cycle_error_includes_edges() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        write_test_subdir(&a, "shared", "1.0.0", Some("../b"), None);
        write_test_subdir(&b, "shared", "2.0.0", Some("../a"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();
        let err = query_channels(
            &gateway,
            vec![a_ch],
            "shared",
            Some(crate::ChannelRelationsMode::Strict),
            None,
        )
        .await
        .expect_err("cycle must error in Strict mode");
        let crate::GatewayError::ChannelRelationsError(msg) = err else {
            panic!("expected ChannelRelationsError, got {err:?}");
        };
        assert!(msg.contains("cycle"), "message missing 'cycle': {msg}");
        assert!(
            msg.contains("/a/") && msg.contains("/b/"),
            "cycle error must name the offending channels; got: {msg}"
        );
    }

    /// An absent discovered subdir produces an empty bucket, not an
    /// error (same as for user-supplied channels).
    #[tokio::test]
    async fn test_cep42_missing_discovered_channel_is_an_empty_bucket() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        write_test_subdir(&a, "shared", "1.0.0", Some("../b"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();
        let results = query_channels(&gateway, vec![a_ch.clone()], "shared", None, None)
            .await
            .expect("absent subdir must not fail the query");
        assert_eq!(results.len(), 2);
        let empty_count = results.iter().filter(|r| r.is_empty()).count();
        assert_eq!(empty_count, 1);
    }

    /// CEP-42 only reorders channels; custom sources stay last.
    #[tokio::test]
    async fn test_cep42_custom_source_stays_at_the_end_after_reorder() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let mut mock = MockRepoDataSource::new();
        mock.add_record(
            Subdir::Linux64,
            make_test_record("shared", "9.9.9", "linux-64"),
        );
        let custom: Arc<dyn super::RepoDataSource> = Arc::new(mock);

        let gateway = Gateway::new();
        let result = gateway
            .query(
                vec![
                    super::Source::Channel(bioconda),
                    super::Source::Custom(custom),
                ],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap()
            .repodata;

        assert_eq!(result.len(), 3);
        assert!(
            result[2]
                .iter()
                .any(|r| r.package_record.version.as_str() == "9.9.9")
        );
    }

    /// Regression: when no channel declares relations, the default
    /// `Warn` mode must NOT silently push custom sources behind
    /// channels. Caller-supplied order must be preserved.
    #[tokio::test]
    async fn test_cep42_no_relations_preserves_caller_source_order() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        // No relations declared.
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let conda_forge = Channel::from_url(server.url().join("conda-forge/").unwrap());

        // Custom source FIRST, then channel.
        let mut mock = MockRepoDataSource::new();
        mock.add_record(
            Subdir::Linux64,
            make_test_record("shared", "9.9.9", "linux-64"),
        );
        let custom: Arc<dyn super::RepoDataSource> = Arc::new(mock);

        let gateway = Gateway::new();
        let result = gateway
            .query(
                vec![
                    super::Source::Custom(custom),
                    super::Source::Channel(conda_forge),
                ],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap()
            .repodata;

        assert_eq!(result.len(), 2);
        // First bucket should be the custom source (version 9.9.9), not the channel.
        assert!(
            result[0]
                .iter()
                .any(|r| r.package_record.version.as_str() == "9.9.9"),
            "custom source must remain at its caller-supplied position when no \
             relations are declared; got buckets {:?}",
            result
                .iter()
                .map(|b| b
                    .iter()
                    .map(|r| r.package_record.version.as_str())
                    .collect::<Vec<_>>())
                .collect::<Vec<_>>()
        );
    }

    /// In `Strict` mode any reference that isn't a valid CEP-42
    /// relative path (must start with `../`) must abort the query.
    /// Covers absolute URLs, `./foo`, plain names, leading-slash
    /// paths, and `http://`-style scheme-only strings.
    #[tokio::test]
    async fn test_cep42_strict_mode_errors_on_invalid_reference() {
        for bad in [
            "http://evil.example/channel",
            "conda-forge",
            "./foo",
            "/foo",
            "http://",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let a = dir.path().join("a");
            write_test_subdir(&a, "shared", "1.0.0", Some(bad), None);
            let server = SimpleChannelServer::new(dir.path()).await;
            let a_ch = Channel::from_url(server.url().join("a/").unwrap());

            let gateway = Gateway::new();
            let err = query_channels(
                &gateway,
                vec![a_ch],
                "shared",
                Some(crate::ChannelRelationsMode::Strict),
                None,
            )
            .await
            .expect_err(&format!(
                "invalid reference `{bad}` must error in Strict mode"
            ));
            assert!(
                matches!(err, crate::GatewayError::ChannelRelationsError(_)),
                "wrong error variant for `{bad}`: {err:?}"
            );
        }
    }

    /// `Gateway::names` follows CEP-42 relations: a query against
    /// `bioconda` (which declares `conda-forge` as base) returns names
    /// from both channels.
    #[tokio::test]
    async fn test_cep42_names_query_follows_relations() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "from-cf", "1.0.0", None, None);
        write_test_subdir(&bc_root, "from-bc", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .names(vec![bioconda], vec![Subdir::Linux64])
            .execute()
            .await
            .unwrap();
        let name_strs: std::collections::HashSet<_> = output
            .names
            .iter()
            .map(|n| n.as_normalized().to_string())
            .collect();
        assert!(name_strs.contains("from-bc"), "bioconda's package present");
        assert!(
            name_strs.contains("from-cf"),
            "conda-forge's package surfaced via CEP-42 expansion"
        );
    }

    /// In `Disabled` mode, `Gateway::names` does NOT follow relations.
    #[tokio::test]
    async fn test_cep42_names_query_disabled_mode_ignores_relations() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "from-cf", "1.0.0", None, None);
        write_test_subdir(&bc_root, "from-bc", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .names(vec![bioconda], vec![Subdir::Linux64])
            .channel_relations(crate::ChannelRelationsMode::Disabled)
            .execute()
            .await
            .unwrap();
        let name_strs: std::collections::HashSet<_> = output
            .names
            .iter()
            .map(|n| n.as_normalized().to_string())
            .collect();
        assert!(name_strs.contains("from-bc"));
        assert!(!name_strs.contains("from-cf"));
    }

    /// `Strict` mode on `NamesQuery` surfaces a cycle as a
    /// `GatewayError::ChannelRelationsError`.
    #[tokio::test]
    async fn test_cep42_names_query_strict_mode_errors_on_cycle() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        write_test_subdir(&a, "pkg-a", "1.0.0", Some("../b"), None);
        write_test_subdir(&b, "pkg-b", "2.0.0", Some("../a"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();
        let err = gateway
            .names(vec![a_ch], vec![Subdir::Linux64])
            .channel_relations(crate::ChannelRelationsMode::Strict)
            .execute()
            .await
            .expect_err("cycle must error in Strict mode");
        assert!(matches!(err, crate::GatewayError::ChannelRelationsError(_)));
    }

    /// In `Warn` mode a cycle in the declared relations surfaces as a
    /// `ChannelRelationsWarning::CycleBroken` on the query output and
    /// is streamed to `Reporter::on_gateway_warning` as it happens.
    #[tokio::test]
    async fn test_cep42_warn_mode_cycle_surfaces_as_warning() {
        #[derive(Default)]
        struct WarningReporter {
            messages: Mutex<Vec<String>>,
        }

        impl Reporter for Arc<WarningReporter> {
            fn download_reporter(&self) -> Option<&dyn DownloadReporter> {
                None
            }

            fn on_gateway_warning(&self, warning: &crate::GatewayWarning) {
                self.messages.lock().unwrap().push(warning.to_string());
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        write_test_subdir(&a, "shared", "1.0.0", Some("../b"), None);
        write_test_subdir(&b, "shared", "2.0.0", Some("../a"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let reporter = Arc::new(WarningReporter::default());
        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![a_ch],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .with_reporter(reporter.clone())
            .execute()
            .await
            .expect("Warn mode must not error on cycle");

        // Both channels of the cycle still produce buckets.
        assert_eq!(output.repodata.len(), 2);
        assert!(
            output.warnings.iter().any(|w| matches!(
                w,
                crate::GatewayWarning::ChannelRelations(
                    crate::ChannelRelationsWarning::CycleBroken { .. }
                )
            )),
            "expected a CycleBroken warning; got {:?}",
            output.warnings,
        );

        // The reporter saw exactly the warnings on the output.
        let streamed = reporter.messages.lock().unwrap();
        let collected: Vec<String> = output.warnings.iter().map(ToString::to_string).collect();
        assert_eq!(*streamed, collected);
    }

    /// In `Warn` mode an invalid `base`/`overrides` reference (a
    /// reference that isn't a `../`-prefixed relative path) surfaces
    /// as a `ChannelRelationsWarning::InvalidReferenceSyntax`. The
    /// query still completes.
    #[tokio::test]
    async fn test_cep42_warn_mode_invalid_reference_surfaces_as_warning() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        // Absolute URL: exactly the case the CEP forbids and a
        // common attack shape (malicious metadata pointing at an
        // attacker-controlled URL).
        write_test_subdir(
            &a,
            "shared",
            "1.0.0",
            Some("https://evil.example/channel"),
            None,
        );

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![a_ch],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .expect("Warn mode must not error on a bad reference");

        assert!(
            output.warnings.iter().any(|w| matches!(
                w,
                crate::GatewayWarning::ChannelRelations(
                    crate::ChannelRelationsWarning::InvalidReferenceSyntax { .. }
                )
            )),
            "expected an InvalidReferenceSyntax warning; got {:?}",
            output.warnings,
        );
        // The query result must not contain a bucket for the
        // attacker URL; the reference is dropped, not followed.
        assert_eq!(
            output.repodata.len(),
            1,
            "invalid reference must not introduce a discovered bucket; got {:?}",
            output
                .repodata
                .iter()
                .map(RepoData::len)
                .collect::<Vec<_>>()
        );
    }

    /// In `Warn` mode a transitively discovered channel whose subdir
    /// fetch fails outright (e.g. a malformed repodata response)
    /// surfaces as a `ChannelRelationsWarning::DiscoveryFetchFailed`.
    /// A `404` for the discovered channel does NOT exercise this
    /// path: the gateway maps "subdir not present" to an empty
    /// bucket, not an error. To force a real failure we make the
    /// server return non-JSON content for the discovered subdir's
    /// `repodata.json`, which triggers a parse error in the fetch
    /// layer.
    #[tokio::test]
    async fn test_cep42_warn_mode_failed_discovery_fetch_surfaces_as_warning() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        write_test_subdir(&a, "shared", "1.0.0", Some("../b"), None);
        // Create a `b/linux-64` directory but write a corrupted
        // `repodata.json` so the fetch + parse fails.
        let b_subdir = b.join("linux-64");
        std::fs::create_dir_all(&b_subdir).unwrap();
        std::fs::write(b_subdir.join("repodata.json"), "{ not valid json").unwrap();

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![a_ch],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .expect("Warn mode must tolerate a discovery fetch failure");

        assert!(
            output.warnings.iter().any(|w| matches!(
                w,
                crate::GatewayWarning::ChannelRelations(
                    crate::ChannelRelationsWarning::DiscoveryFetchFailed { .. }
                )
            )),
            "expected a DiscoveryFetchFailed warning; got {:?}",
            output.warnings,
        );
    }

    /// When a query succeeds with no CEP-42 issues the `warnings`
    /// field is empty.
    #[tokio::test]
    async fn test_cep42_warn_mode_clean_query_produces_no_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![bioconda],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap();

        assert!(
            output.warnings.is_empty(),
            "clean query must not produce warnings; got {:?}",
            output.warnings,
        );
    }

    // ---------------------------------------------------------------
    // Review-driven coverage: max_depth, custom-source preservation,
    // self-relations, base==overrides, file:// channels.
    // ---------------------------------------------------------------

    /// `channel_relations_max_depth(0)` must behave exactly like
    /// `ChannelRelationsMode::Disabled`: no relation observation, no
    /// CEP-42 reordering.
    #[tokio::test]
    async fn test_cep42_max_depth_zero_equals_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let gateway = Gateway::new();
        let results = query_channels(&gateway, vec![bioconda], "shared", None, Some(0))
            .await
            .unwrap();
        assert_eq!(results.len(), 1, "max_depth=0 must not expand relations");
    }

    /// `max_depth=0` with `[Custom, Channel]` must preserve the
    /// caller's order; the custom must stay first.
    #[tokio::test]
    async fn test_cep42_max_depth_zero_preserves_custom_first() {
        let dir = tempfile::tempdir().unwrap();
        let bc_root = dir.path().join("bioconda");
        let cf_root = dir.path().join("conda-forge");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let mut mock = MockRepoDataSource::new();
        mock.add_record(
            Subdir::Linux64,
            make_test_record("shared", "9.9.9", "linux-64"),
        );
        let custom: Arc<dyn super::RepoDataSource> = Arc::new(mock);

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![
                    super::Source::Custom(custom),
                    super::Source::Channel(bioconda),
                ],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .channel_relations_max_depth(0)
            .execute()
            .await
            .unwrap();

        assert_eq!(output.repodata.len(), 2);
        assert!(
            output.repodata[0]
                .iter()
                .any(|r| r.package_record.version.as_str() == "9.9.9"),
            "custom must stay first when max_depth=0"
        );
    }

    /// A chain `a -> b -> c` with `max_depth=1` must surface a
    /// `MaxDepthExceeded` warning instead of silently dropping `c`.
    /// `Strict` mode must error.
    #[tokio::test]
    async fn test_cep42_max_depth_exceeded_warns_and_errors() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        let c = dir.path().join("c");
        write_test_subdir(&a, "shared", "1.0.0", Some("../b"), None);
        write_test_subdir(&b, "shared", "2.0.0", Some("../c"), None);
        write_test_subdir(&c, "shared", "3.0.0", None, None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();

        // Warn: surfaces as a warning; query still completes.
        let output = gateway
            .query(
                vec![a_ch.clone()],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .channel_relations_max_depth(1)
            .execute()
            .await
            .expect("Warn must tolerate depth-exceeded");
        // Expansion stops after `b`: buckets for `a` and `b` only.
        assert_eq!(output.repodata.len(), 2);
        assert!(
            output.warnings.iter().any(|w| matches!(
                w,
                crate::GatewayWarning::ChannelRelations(
                    crate::ChannelRelationsWarning::MaxDepthExceeded { .. }
                )
            )),
            "expected a MaxDepthExceeded warning; got {:?}",
            output.warnings,
        );

        // Strict: errors.
        let err = gateway
            .query(
                vec![a_ch],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .channel_relations(crate::ChannelRelationsMode::Strict)
            .channel_relations_max_depth(1)
            .execute()
            .await
            .expect_err("Strict must error on depth-exceeded");
        assert!(matches!(err, crate::GatewayError::ChannelRelationsError(_)));
    }

    /// `[Custom, Channel(bioconda)]` where bioconda has base
    /// conda-forge: custom stays at position 0; the discovered
    /// conda-forge slots next to bioconda.
    #[tokio::test]
    async fn test_cep42_custom_first_channel_with_relation_keeps_custom_first() {
        let dir = tempfile::tempdir().unwrap();
        let bc_root = dir.path().join("bioconda");
        let cf_root = dir.path().join("conda-forge");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let mut mock = MockRepoDataSource::new();
        mock.add_record(
            Subdir::Linux64,
            make_test_record("shared", "9.9.9", "linux-64"),
        );
        let custom: Arc<dyn super::RepoDataSource> = Arc::new(mock);

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![
                    super::Source::Custom(custom),
                    super::Source::Channel(bioconda),
                ],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap();

        assert_eq!(output.repodata.len(), 3);
        // Custom is the caller's first source and must stay at index 0.
        assert!(
            output.repodata[0]
                .iter()
                .any(|r| r.package_record.version.as_str() == "9.9.9"),
            "custom must stay first; got versions: {:?}",
            output
                .repodata
                .iter()
                .map(|b| b
                    .iter()
                    .map(|r| r.package_record.version.as_str())
                    .collect::<Vec<_>>())
                .collect::<Vec<_>>(),
        );
        // The conda-forge bucket (base of bioconda) must come before
        // the bioconda bucket.
        let pos_cf = output
            .repodata
            .iter()
            .position(|b| {
                b.iter()
                    .any(|r| r.package_record.version.as_str() == "1.0.0")
            })
            .expect("conda-forge bucket present");
        let pos_bc = output
            .repodata
            .iter()
            .position(|b| {
                b.iter()
                    .any(|r| r.package_record.version.as_str() == "2.0.0")
            })
            .expect("bioconda bucket present");
        assert!(pos_cf < pos_bc, "base must come before declaring channel");
    }

    /// `[Channel(other), Custom, Channel(bioconda)]` where bioconda
    /// has base conda-forge: the custom stays at its caller-specified
    /// position (index 1 among caller sources). conda-forge slots
    /// next to bioconda.
    #[tokio::test]
    async fn test_cep42_custom_in_middle_keeps_position() {
        let dir = tempfile::tempdir().unwrap();
        let other_root = dir.path().join("other");
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&other_root, "shared", "0.1.0", None, None);
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let other = Channel::from_url(server.url().join("other/").unwrap());
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let mut mock = MockRepoDataSource::new();
        mock.add_record(
            Subdir::Linux64,
            make_test_record("shared", "9.9.9", "linux-64"),
        );
        let custom: Arc<dyn super::RepoDataSource> = Arc::new(mock);

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![
                    super::Source::Channel(other),
                    super::Source::Custom(custom),
                    super::Source::Channel(bioconda),
                ],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap();

        assert_eq!(output.repodata.len(), 4);
        // Find the index of each known bucket.
        let pos_of = |v: &str| -> usize {
            output
                .repodata
                .iter()
                .position(|b| b.iter().any(|r| r.package_record.version.as_str() == v))
                .unwrap_or_else(|| panic!("bucket `{v}` missing"))
        };
        let pos_other = pos_of("0.1.0");
        let pos_custom = pos_of("9.9.9");
        let pos_cf = pos_of("1.0.0");
        let pos_bc = pos_of("2.0.0");
        // Caller order must be preserved across caller-supplied sources.
        assert!(pos_other < pos_custom, "other before custom");
        assert!(pos_custom < pos_bc, "custom before bioconda");
        // conda-forge is a base of bioconda, must come immediately
        // before it within bioconda's slot.
        assert!(pos_cf < pos_bc, "conda-forge before bioconda");
        // conda-forge is in bioconda's slot, after the custom.
        assert!(
            pos_custom < pos_cf,
            "custom must remain ahead of bioconda's slot"
        );
    }

    /// A channel declaring `base` and `overrides` resolving to the
    /// same channel is malformed per CEP-42. Warn surfaces it as a
    /// warning; Strict errors.
    #[tokio::test]
    async fn test_cep42_base_and_overrides_same_target() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let x = dir.path().join("x");
        write_test_subdir(&x, "shared", "1.0.0", None, None);
        write_test_subdir(&a, "shared", "2.0.0", Some("../x"), Some("../x"));

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![a_ch.clone()],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .expect("Warn must tolerate base==overrides");
        assert!(
            output.warnings.iter().any(|w| matches!(
                w,
                crate::GatewayWarning::ChannelRelations(
                    crate::ChannelRelationsWarning::BaseAndOverridesSameTarget { .. }
                )
            )),
            "expected BaseAndOverridesSameTarget warning; got {:?}",
            output.warnings,
        );
        // Both contradictory references are dropped: the target is
        // not fetched and no cycle is fabricated from the pair.
        assert_eq!(
            output.repodata.len(),
            1,
            "the malformed declaration must not discover `x`"
        );
        assert!(
            !output.warnings.iter().any(|w| matches!(
                w,
                crate::GatewayWarning::ChannelRelations(
                    crate::ChannelRelationsWarning::CycleBroken { .. }
                )
            )),
            "no spurious CycleBroken warning; got {:?}",
            output.warnings,
        );

        let err = gateway
            .query(
                vec![a_ch],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .channel_relations(crate::ChannelRelationsMode::Strict)
            .execute()
            .await
            .expect_err("Strict must error on base==overrides");
        assert!(matches!(err, crate::GatewayError::ChannelRelationsError(_)));
    }

    /// A channel declaring itself as `base` is malformed per CEP-42.
    /// Warn surfaces it as a warning; Strict errors. The user
    /// listing the channel must NOT silence the warning.
    #[tokio::test]
    async fn test_cep42_self_relation_on_user_channel() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        write_test_subdir(&a, "shared", "1.0.0", Some("../a"), None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![a_ch.clone()],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .expect("Warn must tolerate self-relation");
        assert!(
            output.warnings.iter().any(|w| matches!(
                w,
                crate::GatewayWarning::ChannelRelations(
                    crate::ChannelRelationsWarning::SelfRelation { .. }
                )
            )),
            "expected SelfRelation warning; got {:?}",
            output.warnings,
        );

        let err = gateway
            .query(
                vec![a_ch],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .channel_relations(crate::ChannelRelationsMode::Strict)
            .execute()
            .await
            .expect_err("Strict must error on self-relation");
        assert!(matches!(err, crate::GatewayError::ChannelRelationsError(_)));
    }

    /// CEP-42 references resolve against `file://` channel URLs too.
    #[tokio::test]
    async fn test_cep42_file_url_relation_expands() {
        let dir = tempfile::tempdir().unwrap();
        let cf_root = dir.path().join("conda-forge");
        let bc_root = dir.path().join("bioconda");
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);

        // Use a file:// channel URL.
        let bc_url = Url::from_file_path(&bc_root).unwrap();
        let bioconda = Channel::from_url(bc_url);

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![bioconda],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap();
        assert_eq!(
            output.repodata.len(),
            2,
            "conda-forge should be discovered via the relative reference"
        );
    }

    /// A discovered channel publishing only some platforms is valid:
    /// a missing subdir (even noarch) yields an empty bucket instead
    /// of failing the query, even in Strict mode.
    #[tokio::test]
    async fn test_cep42_strict_mode_tolerates_missing_noarch_on_discovered_channel() {
        let dir = tempfile::tempdir().unwrap();
        let bc_root = dir.path().join("bioconda");
        let partner_root = dir.path().join("partner");
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../partner"), None);
        // partner publishes linux-64 only; bioconda needs noarch too
        // so the user channel itself doesn't fail the query.
        write_test_subdir(&partner_root, "shared", "1.0.0", None, None);
        let bc_noarch = bc_root.join("noarch");
        std::fs::create_dir_all(&bc_noarch).unwrap();
        std::fs::write(
            bc_noarch.join("repodata.json"),
            make_repodata("noarch-pkg", "1.0.0"),
        )
        .unwrap();

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![bioconda],
                vec![Subdir::Linux64, Subdir::NoArch],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .channel_relations(crate::ChannelRelationsMode::Strict)
            .execute()
            .await
            .expect("partner lacking a noarch subdir must not fail a Strict query");
        // bioconda linux-64 + noarch, partner linux-64 + (empty) noarch.
        assert_eq!(output.repodata.len(), 4);
        assert!(output.warnings.is_empty(), "got {:?}", output.warnings);
    }

    /// A channel referenced by several user channels anchors to the
    /// earliest one in the caller's source order, independent of
    /// which fetch wins the network race.
    #[tokio::test]
    async fn test_cep42_shared_base_anchors_to_earliest_user_channel() {
        let dir = tempfile::tempdir().unwrap();
        let a_root = dir.path().join("a");
        let b_root = dir.path().join("b");
        let cf_root = dir.path().join("conda-forge");
        write_test_subdir(&a_root, "shared", "1.0.0", Some("../conda-forge"), None);
        write_test_subdir(&b_root, "shared", "2.0.0", Some("../conda-forge"), None);
        write_test_subdir(&cf_root, "shared", "3.0.0", None, None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());
        let b_ch = Channel::from_url(server.url().join("b/").unwrap());

        // Repeat to catch fetch-completion-order dependence: every
        // run must produce the identical bucket order.
        for _ in 0..4 {
            let gateway = Gateway::new();
            let output = gateway
                .query(
                    vec![a_ch.clone(), b_ch.clone()],
                    vec![Subdir::Linux64],
                    vec![MatchSpec::from_str("shared", Strict).unwrap()],
                )
                .recursive(false)
                .execute()
                .await
                .unwrap();
            let versions: Vec<String> = output
                .repodata
                .iter()
                .map(|b| {
                    b.iter()
                        .map(|r| r.package_record.version.as_str().to_string())
                        .next()
                        .unwrap_or_default()
                })
                .collect();
            // conda-forge (base of both) anchors to `a` and outranks
            // it; b keeps its caller slot.
            assert_eq!(
                versions,
                ["3.0.0", "1.0.0", "2.0.0"],
                "bucket order must be deterministic and respect the base edge"
            );
        }
    }

    /// The channels of a multichannel share one priority tier, so a channel
    /// that a member relates to must outrank or be outranked by the whole
    /// multichannel: a `base` of any member comes before the first member and
    /// an `overrides` target comes after the last one. The related channels
    /// do not join the multichannel.
    #[tokio::test]
    async fn test_cep42_relations_of_multichannel_members_surround_the_multichannel() {
        let dir = tempfile::tempdir().unwrap();
        write_test_subdir(&dir.path().join("a"), "shared", "1.0.0", None, Some("../y"));
        write_test_subdir(&dir.path().join("b"), "shared", "2.0.0", Some("../x"), None);
        write_test_subdir(&dir.path().join("x"), "shared", "3.0.0", None, None);
        write_test_subdir(&dir.path().join("y"), "shared", "4.0.0", None, None);
        write_test_subdir(&dir.path().join("c"), "shared", "5.0.0", None, None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let channel = |name: &str| {
            super::Source::from(Channel::from_url(
                server.url().join(&format!("{name}/")).unwrap(),
            ))
        };
        let multi_source =
            super::MultiSource::new("grp", vec![channel("a"), channel("b")]).unwrap();

        let output = Gateway::new()
            .query(
                vec![super::Source::from(multi_source), channel("c")],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap();

        insta::assert_snapshot!(render_multichannel_buckets(&output.repodata), @r"
        - | x
        grp | a
        grp | b
        - | y
        - | c
        ");
    }

    /// One malformed declaration must produce ONE warning, not one
    /// per queried platform.
    #[tokio::test]
    async fn test_cep42_warnings_not_duplicated_per_platform() {
        let dir = tempfile::tempdir().unwrap();
        let a_root = dir.path().join("a");
        write_test_subdir(&a_root, "shared", "1.0.0", Some("bad-ref"), None);
        let a_noarch = a_root.join("noarch");
        std::fs::create_dir_all(&a_noarch).unwrap();
        std::fs::write(
            a_noarch.join("repodata.json"),
            make_repodata_with_relations("noarch-pkg", "1.0.0", Some("bad-ref"), None),
        )
        .unwrap();

        let server = SimpleChannelServer::new(dir.path()).await;
        let a_ch = Channel::from_url(server.url().join("a/").unwrap());

        let gateway = Gateway::new();
        let output = gateway
            .query(
                vec![a_ch],
                vec![Subdir::Linux64, Subdir::NoArch],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap();
        let invalid_ref_warnings = output
            .warnings
            .iter()
            .filter(|w| {
                matches!(
                    w,
                    crate::GatewayWarning::ChannelRelations(
                        crate::ChannelRelationsWarning::InvalidReferenceSyntax { .. }
                    )
                )
            })
            .count();
        assert_eq!(
            invalid_ref_warnings, 1,
            "identical warning must be deduplicated across platforms; got {:?}",
            output.warnings,
        );
    }

    /// A relation the explicit user order overrides surfaces as a
    /// `UserOrderConflict` warning instead of being silently dropped.
    #[tokio::test]
    async fn test_cep42_user_order_conflict_surfaces_as_warning() {
        let dir = tempfile::tempdir().unwrap();
        let bc_root = dir.path().join("bioconda");
        let cf_root = dir.path().join("conda-forge");
        write_test_subdir(&bc_root, "shared", "2.0.0", Some("../conda-forge"), None);
        write_test_subdir(&cf_root, "shared", "1.0.0", None, None);

        let server = SimpleChannelServer::new(dir.path()).await;
        let bioconda = Channel::from_url(server.url().join("bioconda/").unwrap());
        let conda_forge = Channel::from_url(server.url().join("conda-forge/").unwrap());

        let gateway = Gateway::new();
        // The user puts bioconda FIRST, contradicting bioconda's own
        // `base: conda-forge` declaration. The user wins; the dropped
        // relation is reported.
        let output = gateway
            .query(
                vec![bioconda, conda_forge],
                vec![Subdir::Linux64],
                vec![MatchSpec::from_str("shared", Strict).unwrap()],
            )
            .recursive(false)
            .execute()
            .await
            .unwrap();

        let versions: Vec<String> = output
            .repodata
            .iter()
            .map(|b| {
                b.iter()
                    .map(|r| r.package_record.version.as_str().to_string())
                    .next()
                    .unwrap_or_default()
            })
            .collect();
        assert_eq!(versions, ["2.0.0", "1.0.0"], "user order wins");
        assert!(
            output.warnings.iter().any(|w| matches!(
                w,
                crate::GatewayWarning::ChannelRelations(
                    crate::ChannelRelationsWarning::UserOrderConflict { .. }
                )
            )),
            "expected UserOrderConflict warning; got {:?}",
            output.warnings,
        );
    }

    /// The `format-selection` test channel. It has builds of `foo` in every
    /// combination of archive formats, with removed files and with a file
    /// listed both in a legacy map and in `v3`. `foo-10-0.whl.conda` has a
    /// build string that ends in `.whl`; it must not be mistaken for the
    /// removed `foo-10-0.conda`. It also has `bar`, a dependency of
    /// `foo-2-0.tar.bz2` only, and `wheelonly`, a package that only has a
    /// wheel.
    fn format_selection_channel_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/channels/format-selection")
    }

    fn format_selection_channel() -> Channel {
        Channel::try_from_directory(&format_selection_channel_dir()).unwrap()
    }

    /// Renders records as their sorted file names. A record with a license is
    /// annotated with it, which tells the legacy and `v3` entries of the same
    /// file in the `format-selection` channel apart.
    fn render_file_names<'r>(records: impl IntoIterator<Item = &'r RepoDataRecord>) -> String {
        records
            .into_iter()
            .map(|record| match &record.package_record.license {
                Some(license) => format!("{} ({license})", record.identifier.to_file_name()),
                None => record.identifier.to_file_name(),
            })
            .sorted()
            .join("\n")
    }

    /// Returns the shard of the package with the given name.
    fn shard_of<'s>(shards: &'s mut BTreeMap<String, Shard>, name: &PackageName) -> &'s mut Shard {
        shards.entry(name.as_normalized().to_owned()).or_default()
    }

    /// Serves the records of a `noarch` repodata.json as sharded repodata and
    /// counts how many shards are downloaded.
    struct ShardedChannelServer {
        url: Url,
        shard_requests: Arc<AtomicUsize>,
        _shutdown: tokio::sync::oneshot::Sender<()>,
    }

    impl ShardedChannelServer {
        async fn new(repodata_path: &Path) -> Self {
            let repodata: rattler_conda_types::RepoData =
                serde_json::from_str(&fs_err::read_to_string(repodata_path).unwrap()).unwrap();

            let mut shards: BTreeMap<String, Shard> = BTreeMap::new();
            for (identifier, record) in repodata.packages {
                shard_of(&mut shards, &record.name)
                    .packages
                    .insert(identifier, record);
            }
            for (identifier, record) in repodata.conda_packages {
                shard_of(&mut shards, &record.name)
                    .conda_packages
                    .insert(identifier, record);
            }
            for (identifier, record) in repodata.v3.tar_bz2 {
                shard_of(&mut shards, &record.name)
                    .v3
                    .tar_bz2
                    .insert(identifier, record);
            }
            for (identifier, record) in repodata.v3.conda {
                shard_of(&mut shards, &record.name)
                    .v3
                    .conda
                    .insert(identifier, record);
            }
            for (identifier, record) in repodata.v3.whl {
                shard_of(&mut shards, &record.package_record.name)
                    .v3
                    .whl
                    .insert(identifier, record);
            }
            for identifier in repodata.removed {
                let name = PackageName::new_unchecked(identifier.identifier.name.as_str());
                shard_of(&mut shards, &name).removed.insert(identifier);
            }

            let mut shard_hashes = ahash::HashMap::default();
            let mut shard_files = HashMap::new();
            for (name, shard) in shards {
                let bytes =
                    zstd::encode_all(rmp_serde::to_vec_named(&shard).unwrap().as_slice(), 0)
                        .unwrap();
                let hash = rattler_digest::compute_bytes_digest::<rattler_digest::Sha256>(&bytes);
                shard_files.insert(format!("{}.msgpack.zst", hex::encode(hash)), bytes);
                shard_hashes.insert(name, hash);
            }
            let index = ShardedRepodata {
                info: ShardedSubdirInfo {
                    subdir: "noarch".into(),
                    base_url: "./".into(),
                    shards_base_url: "./shards/".into(),
                    created_at: None,
                    repodata_revisions: RepodataRevisions::default(),
                    channel_relations: None,
                    virtual_package_detectors: None,
                },
                shards: shard_hashes,
            };
            let index_bytes =
                zstd::encode_all(rmp_serde::to_vec_named(&index).unwrap().as_slice(), 0).unwrap();

            let shard_requests = Arc::new(AtomicUsize::new(0));
            let app = axum::Router::new()
                .route(
                    "/noarch/repodata_shards.msgpack.zst",
                    axum::routing::get(move || std::future::ready(index_bytes.clone())),
                )
                .route(
                    "/noarch/shards/{file}",
                    axum::routing::get({
                        let shard_requests = shard_requests.clone();
                        move |axum::extract::Path(file): axum::extract::Path<String>| {
                            shard_requests.fetch_add(1, Ordering::SeqCst);
                            std::future::ready(
                                shard_files
                                    .get(&file)
                                    .cloned()
                                    .ok_or(axum::http::StatusCode::NOT_FOUND),
                            )
                        }
                    }),
                );

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (shutdown, shutdown_received) = tokio::sync::oneshot::channel();
            tokio::spawn(
                axum::serve(listener, app)
                    .with_graceful_shutdown(async {
                        shutdown_received.await.ok();
                    })
                    .into_future(),
            );

            Self {
                url: Url::parse(&format!("http://localhost:{port}")).unwrap(),
                shard_requests,
                _shutdown: shutdown,
            }
        }

        fn channel(&self) -> Channel {
            Channel::from_url(self.url.clone())
        }

        fn shard_request_count(&self) -> usize {
            self.shard_requests.load(Ordering::SeqCst)
        }
    }

    /// A gateway that never caches shards on disk, so every shard it parses
    /// is downloaded from the server.
    fn gateway_without_disk_cache(cache_dir: &Path) -> Gateway {
        Gateway::builder()
            .with_client(reqwest::Client::builder().no_proxy().build().unwrap())
            .with_cache_dir(cache_dir)
            .with_channel_config(super::ChannelConfig {
                default: SourceConfig {
                    cache_action: CacheAction::NoCache,
                    ..SourceConfig::default()
                },
                per_channel: std::collections::HashMap::default(),
            })
            .finish()
    }

    /// Every kind of source returns the same records of `foo` for the same
    /// package format selection.
    #[rstest]
    #[tokio::test]
    async fn package_format_selection_is_the_same_for_every_source(
        #[values(
            PackageFormatSelection::OnlyTarBz2,
            PackageFormatSelection::OnlyConda,
            PackageFormatSelection::PreferConda,
            PackageFormatSelection::PreferCondaWithWhl,
            PackageFormatSelection::Both,
            PackageFormatSelection::All
        )]
        selection: PackageFormatSelection,
    ) {
        let foo = PackageName::new_unchecked("foo");
        let sparse = Arc::new(
            SparseRepoData::from_file(
                format_selection_channel(),
                "noarch",
                format_selection_channel_dir().join("noarch/repodata.json"),
                None,
            )
            .unwrap(),
        );
        let expected = render_file_names(&sparse.load_records(&foo, selection).unwrap());

        // A custom source has no notion of removed files or of legacy and
        // `v3` entries, so it serves the files that remain after both are
        // applied.
        let mut custom_source = MockRepoDataSource::new();
        for record in sparse
            .load_records(&foo, PackageFormatSelection::All)
            .unwrap()
        {
            custom_source.add_record(Subdir::NoArch, record);
        }

        let server =
            ShardedChannelServer::new(&format_selection_channel_dir().join("noarch/repodata.json"))
                .await;
        let cache_dir = tempfile::tempdir().unwrap();
        let gateway = gateway_without_disk_cache(cache_dir.path());

        let sources: [(&str, Source); 4] = [
            ("local channel", format_selection_channel().into()),
            (
                "sparse repodata",
                Source::SparseRepoData(vec![sparse.clone()]),
            ),
            ("sharded channel", server.channel().into()),
            ("custom source", Source::Custom(Arc::new(custom_source))),
        ];
        for (description, source) in sources {
            let output = gateway
                .query([source], [Subdir::NoArch], [foo.clone()])
                .recursive(false)
                .package_format_selection(selection)
                .await
                .unwrap();
            assert_eq!(
                render_file_names(output.iter().flat_map(RepoData::iter)),
                expected,
                "{description} disagrees on {selection}"
            );
        }

        insta::with_settings!({snapshot_suffix => selection.to_string()}, {
            insta::assert_snapshot!(expected);
        });
    }

    /// Requesting several selections of the same package through one gateway
    /// reuses the records the selections share, and fetches a shard only
    /// once.
    #[tokio::test]
    async fn package_format_selections_share_cached_records() {
        let foo = PackageName::new_unchecked("foo");
        let server =
            ShardedChannelServer::new(&format_selection_channel_dir().join("noarch/repodata.json"))
                .await;
        let cache_dir = tempfile::tempdir().unwrap();
        let gateway = gateway_without_disk_cache(cache_dir.path());

        for channel in [format_selection_channel(), server.channel()] {
            let mut first_seen: HashMap<String, Arc<RepoDataRecord>> = HashMap::new();
            for selection in [
                PackageFormatSelection::PreferConda,
                PackageFormatSelection::Both,
                PackageFormatSelection::All,
            ] {
                let output = gateway
                    .query([channel.clone()], [Subdir::NoArch], [foo.clone()])
                    .recursive(false)
                    .package_format_selection(selection)
                    .await
                    .unwrap();
                for record in output.iter().flat_map(RepoData::iter_arc) {
                    let file_name = record.identifier.to_file_name();
                    let first = first_seen
                        .entry(file_name.clone())
                        .or_insert_with(|| record.clone());
                    assert!(
                        Arc::ptr_eq(first, record),
                        "{file_name} of {} was parsed again for {selection}",
                        channel.base_url
                    );
                }
            }
        }

        assert_eq!(server.shard_request_count(), 1);
    }

    /// A recursive query only follows the dependencies of selected records:
    /// `bar` is only a dependency of `foo-2-0.tar.bz2`, which `PreferConda`
    /// drops in favor of `foo-2-0.conda`.
    #[rstest]
    #[case::prefer_conda(PackageFormatSelection::PreferConda, &["foo"])]
    #[case::both(PackageFormatSelection::Both, &["bar", "foo"])]
    #[tokio::test]
    async fn recursive_query_follows_only_selected_records(
        #[case] selection: PackageFormatSelection,
        #[case] expected_names: &[&str],
    ) {
        let output = Gateway::new()
            .query(
                [format_selection_channel()],
                [Subdir::NoArch],
                [PackageName::new_unchecked("foo")],
            )
            .recursive(true)
            .package_format_selection(selection)
            .await
            .unwrap();

        let names: Vec<&str> = output
            .iter()
            .flat_map(RepoData::iter)
            .map(|record| record.package_record.name.as_normalized())
            .sorted()
            .dedup()
            .collect();
        assert_eq!(names, expected_names);
    }

    /// A pattern query expands to the names of the packages that have records
    /// in the selection, so a package that only has a wheel is found once the
    /// selection uses wheels.
    #[rstest]
    #[case::prefer_conda(PackageFormatSelection::PreferConda, "")]
    #[case::all(PackageFormatSelection::All, "wheelonly-1-0.whl")]
    #[tokio::test]
    async fn pattern_query_finds_wheel_only_packages(
        #[case] selection: PackageFormatSelection,
        #[case] expected: &str,
    ) {
        let spec = MatchSpec::from_str(
            "wheel*",
            ParseStrictnessWithNameMatcher {
                parse_strictness: Strict,
                exact_names_only: false,
            },
        )
        .unwrap();

        let output = Gateway::new()
            .query([format_selection_channel()], [Subdir::NoArch], [spec])
            .recursive(false)
            .package_format_selection(selection)
            .await
            .unwrap();

        assert_eq!(
            render_file_names(output.iter().flat_map(RepoData::iter)),
            expected
        );
    }

    /// A names query on a `repodata.json` channel only lists the packages
    /// with records in the selection. `bar` only has a `.conda` file and
    /// `wheelonly` only a wheel.
    #[rstest]
    #[case::prefer_conda(PackageFormatSelection::PreferConda, &["bar", "foo"])]
    #[case::only_tar_bz2(PackageFormatSelection::OnlyTarBz2, &["foo"])]
    #[case::all(PackageFormatSelection::All, &["bar", "foo", "wheelonly"])]
    #[tokio::test]
    async fn names_query_lists_packages_in_the_selection(
        #[case] selection: PackageFormatSelection,
        #[case] expected: &[&str],
    ) {
        let output = Gateway::new()
            .names([format_selection_channel()], [Subdir::NoArch])
            .package_format_selection(selection)
            .await
            .unwrap();

        let names: Vec<&str> = output
            .names
            .iter()
            .map(PackageName::as_normalized)
            .sorted()
            .collect();
        assert_eq!(names, expected);
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn package_fetches_run_while_channel_discovery_is_pending() {
        use axum::{Router, routing::get};
        use std::time::Duration;
        use tokio::{net::TcpListener, sync::Notify, time::timeout};

        struct UnblockingSource(Arc<Notify>);

        #[async_trait::async_trait]
        impl super::RepoDataSource for UnblockingSource {
            async fn fetch_package_records(
                &self,
                _platform: Subdir,
                _name: &PackageName,
            ) -> Result<Vec<Arc<RepoDataRecord>>, GatewayError> {
                self.0.notify_one();
                Ok(vec![Arc::new(make_test_record(
                    "shared", "9.0.0", "linux-64",
                ))])
            }

            fn package_names(&self, _platform: Subdir) -> Vec<String> {
                vec!["shared".to_string()]
            }
        }

        // Discovery cannot finish until an independent package fetch runs.
        let package_fetched = Arc::new(Notify::new());
        let wait_for_package = package_fetched.clone();
        let app = Router::new().route(
            "/linux-64/repodata.json",
            get(move || {
                let wait_for_package = wait_for_package.clone();
                async move {
                    wait_for_package.notified().await;
                    r#"{"info":{"subdir":"linux-64"},"packages":{},"packages.conda":{}}"#
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let channel = Channel::from_url(Url::parse(&format!("http://{address}/")).unwrap());
        let source: Arc<dyn super::RepoDataSource> = Arc::new(UnblockingSource(package_fetched));
        let gateway = Gateway::new();
        let result = timeout(
            Duration::from_secs(5),
            gateway
                .query(
                    [
                        super::Source::Channel(channel),
                        super::Source::Custom(source),
                    ],
                    [Subdir::Linux64],
                    [PackageName::try_from("shared").unwrap()],
                )
                .execute(),
        )
        .await;
        server.abort();
        let output = result
            .expect("discovery blocked independent package fetching")
            .unwrap();
        assert!(output[0].is_empty());
        assert_eq!(
            output[1]
                .iter()
                .map(|record| record.package_record.version.as_str())
                .collect::<Vec<_>>(),
            ["9.0.0"],
        );
    }

    #[tokio::test]
    async fn custom_source_records_contribute_detector_demand_without_registration_origins() {
        let dir = tempfile::tempdir().unwrap();
        for platform in [Subdir::Linux64, Subdir::NoArch] {
            let subdir = dir.path().join(platform.as_str());
            std::fs::create_dir_all(&subdir).unwrap();
            let registrations = if platform == Subdir::NoArch {
                serde_json::json!({"custom-detect": ["__custom"], "extra-detect": ["__extra"]})
            } else {
                serde_json::json!({})
            };
            std::fs::write(subdir.join("repodata.json"), serde_json::to_vec(&serde_json::json!({
                "info": {"subdir": platform.as_str(), "virtual_package_detectors": registrations},
                "packages": {}, "packages.conda": {},
            })).unwrap()).unwrap();
        }
        let channel = Channel::from_url(Url::from_directory_path(dir.path()).unwrap());
        let mut source = MockRepoDataSource::new();
        let mut record = make_test_record("consumer", "1", "linux-64");
        record.package_record.depends = vec!["__custom >=1".to_string()];
        source.add_record(Subdir::Linux64, record);
        let output = Gateway::new()
            .query(
                [
                    super::Source::Custom(Arc::new(source)),
                    super::Source::Channel(channel.clone()),
                ],
                [Subdir::Linux64],
                [PackageName::new_unchecked("consumer")],
            )
            .virtual_package_detectors(Subdir::Linux64)
            .constraints([MatchSpec::from_str("__extra >=1", Lenient).unwrap()])
            .await
            .unwrap();
        assert_eq!(
            output.repodata[0]
                .iter()
                .map(|r| r.package_record.name.as_normalized())
                .collect::<Vec<_>>(),
            ["consumer"]
        );
        assert!(output.repodata[1].is_empty());
        let detectors = output.virtual_package_detectors.unwrap();
        assert_eq!(
            detectors
                .wanted_names
                .iter()
                .map(PackageName::as_normalized)
                .collect::<Vec<_>>(),
            ["__custom", "__extra"]
        );
        assert!(
            detectors
                .registrations
                .iter()
                .all(|r| r.origin() == &channel.base_url)
        );
        assert_eq!(
            detectors
                .registrations
                .iter()
                .map(|r| r.registration.detector.as_normalized())
                .collect::<Vec<_>>(),
            ["custom-detect", "extra-detect"]
        );
    }
}
