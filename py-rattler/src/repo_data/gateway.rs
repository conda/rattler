use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::pybacked::PyBackedStr;
use pyo3::types::PyAnyMethods;
use pyo3::{
    Borrowed, Bound, FromPyObject, Py, PyAny, PyErr, PyRef, PyResult, Python, pyclass, pymethods,
};
use pyo3_async_runtimes::tokio::future_into_py;
use rattler_repodata_gateway::fetch::{CacheAction, FetchRepoDataOptions, Variant};
use rattler_repodata_gateway::sparse::PackageFormatSelection;
use rattler_repodata_gateway::{
    CacheClearMode, ChannelConfig, ChannelNoticeResult, ChannelRelationsMode, Gateway,
    GatewayWarning, MultiSource, RemovedPackage, Source, SourceConfig, SubdirSelection,
};
use url::Url;

use crate::config::PyConfig;
use crate::error::PyRattlerError;
use crate::match_spec::PyMatchSpec;
use crate::networking::client::PyClientWithMiddleware;
use crate::package_name::PyPackageName;
use crate::record::PyRecord;
use crate::repo_data::PyChannelRelations;
use crate::repo_data::source::PyRepoDataSource;
use crate::repo_data::sparse::{PyPackageFormatSelection, PySparseRepoData};
use crate::subdir::PySubdir;
use crate::virtual_package_detectors::{PyDetectorRegistration, PyRejectedDetectorRegistration};
use crate::{PyChannel, Wrap};

#[pyclass(from_py_object)]
#[derive(Clone)]
pub struct PyGateway {
    pub(crate) inner: Gateway,
    show_progress: bool,
}

/// A CEP-6 channel notice returned by the repodata gateway.
#[pyclass(get_all, from_py_object)]
#[derive(Clone)]
pub struct PyChannelNotice {
    channel: String,
    id: String,
    message: String,
    level: String,
    created_at: Option<String>,
    expires_at: Option<String>,
    interval: Option<u64>,
}

impl From<ChannelNoticeResult> for PyChannelNotice {
    fn from(value: ChannelNoticeResult) -> Self {
        let notice = value.notice;
        Self {
            channel: value.channel.to_string(),
            id: notice.id,
            message: notice.message,
            level: match notice.level {
                rattler_conda_types::ChannelNoticeLevel::Info => "info",
                rattler_conda_types::ChannelNoticeLevel::Warning => "warning",
                rattler_conda_types::ChannelNoticeLevel::Critical => "critical",
            }
            .to_string(),
            created_at: notice.created_at.map(|timestamp| timestamp.to_string()),
            expires_at: notice.expires_at.map(|timestamp| timestamp.to_string()),
            interval: notice.interval,
        }
    }
}

/// A package that a channel lists as removed, see [`RemovedPackage`].
#[pyclass(get_all, from_py_object)]
#[derive(Clone)]
pub struct PyRemovedPackage {
    url: String,
    file_name: String,
    name: String,
    version: String,
    build: String,
    channel: Option<String>,
}

impl From<RemovedPackage> for PyRemovedPackage {
    fn from(value: RemovedPackage) -> Self {
        let file_name = value.identifier.to_file_name();
        let identifier = value.identifier.identifier;
        Self {
            url: value.url.to_string(),
            file_name,
            name: identifier.name,
            version: identifier.version,
            build: identifier.build_string,
            channel: value.channel,
        }
    }
}

impl From<PyGateway> for Gateway {
    fn from(value: PyGateway) -> Self {
        value.inner
    }
}

impl From<Gateway> for PyGateway {
    fn from(value: Gateway) -> Self {
        Self {
            inner: value,
            show_progress: false,
        }
    }
}

impl<'a, 'source> FromPyObject<'a, 'source> for Wrap<SubdirSelection> {
    type Error = PyErr;
    fn extract(ob: Borrowed<'a, 'source, PyAny>) -> PyResult<Self> {
        let parsed = match ob.extract::<Option<HashSet<PySubdir>>>()? {
            Some(platforms) => SubdirSelection::Some(
                platforms
                    .into_iter()
                    .map(|p| p.inner.as_str().to_owned())
                    .collect(),
            ),
            None => SubdirSelection::All,
        };
        Ok(Wrap(parsed))
    }
}

impl<'a, 'py> FromPyObject<'a, 'py> for Wrap<ChannelRelationsMode> {
    type Error = PyErr;
    fn extract(ob: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        let as_py_str: PyBackedStr = ob.extract()?;
        let parsed = match as_py_str.as_ref() {
            "disabled" => ChannelRelationsMode::Disabled,
            "warn" => ChannelRelationsMode::Warn,
            "strict" => ChannelRelationsMode::Strict,
            v => {
                return Err(PyValueError::new_err(format!(
                    "channel_relations must be one of {{'disabled', 'warn', 'strict'}}, got {v}",
                )));
            }
        };
        Ok(Wrap(parsed))
    }
}

/// Forward each [`GatewayWarning`] to Python's `warnings.warn` as a
/// `rattler.GatewayWarning` (a `UserWarning` subclass, so callers can
/// filter or escalate the category specifically). CEP-42's default
/// `Warn` mode produces non-fatal warnings that the Rust API surfaces
/// on the query output; the binding forwards them to the host's
/// standard warnings machinery so they cannot be silently lost.
pub(crate) fn emit_gateway_warnings(warnings: Vec<GatewayWarning>) -> PyResult<()> {
    if warnings.is_empty() {
        return Ok(());
    }
    Python::attach(|py| -> PyResult<()> {
        let warnings_mod = py.import("warnings")?;
        for w in warnings {
            // stacklevel=2 so the warning points at the caller of
            // `Gateway.query()` / `Gateway.names()` rather than at
            // our binding implementation.
            warnings_mod.call_method1(
                "warn",
                (
                    w.to_string(),
                    py.get_type::<crate::exceptions::GatewayWarning>(),
                    2,
                ),
            )?;
        }
        Ok(())
    })
}

/// A named group of Python sources that share a channel priority tier, see
/// [`MultiSource`].
///
/// The members are kept as the Python objects they were given as and are
/// converted with [`py_object_to_source`] whenever the group is used, so
/// closing a `SparseRepoData` member still releases its file.
#[pyclass]
pub struct PyMultiSource {
    name: String,
    sources: Vec<Py<PyAny>>,
}

impl PyMultiSource {
    /// Returns the group as a [`MultiSource`], or an error if it is invalid
    /// or one of its members cannot be used.
    pub(crate) fn as_source(&self, py: Python<'_>) -> PyResult<MultiSource> {
        let sources = self
            .sources
            .iter()
            .map(|source| py_object_to_source(source.bind(py).clone()))
            .collect::<PyResult<Vec<_>>>()?;
        MultiSource::new(self.name.as_str(), sources)
            .map_err(|err| PyValueError::new_err(err.to_string()))
    }
}

#[pymethods]
impl PyMultiSource {
    #[new]
    pub fn new(py: Python<'_>, name: String, sources: Vec<Py<PyAny>>) -> PyResult<Self> {
        let multi_source = Self { name, sources };
        // Validate the group right away so mistakes surface where it is created.
        multi_source.as_source(py)?;
        Ok(multi_source)
    }

    /// Returns the name of the group.
    #[getter]
    fn name(&self) -> String {
        self.name.clone()
    }
}

/// Convert a Python object to a Rust Source.
///
/// Accepts either:
/// - A `PyChannel` object (wrapped Channel)
/// - A `PyMultiSource` object
/// - A `PySparseRepoData` object
/// - Any object implementing the `RepoDataSource` protocol
///   (has `fetch_package_records` and `package_names` methods)
pub fn py_object_to_source(obj: Bound<'_, PyAny>) -> PyResult<Source> {
    // First try to extract as PyChannel
    if let Ok(channel) = obj.extract::<PyChannel>() {
        return Ok(Source::from(channel.inner));
    }

    if let Ok(multi_source) = obj.extract::<PyRef<'_, PyMultiSource>>() {
        return Ok(Source::from(multi_source.as_source(obj.py())?));
    }

    // Then try to extract as SparseRepoData
    if let Ok(sparse) = obj.extract::<PyRef<'_, PySparseRepoData>>() {
        return Ok(Source::from(sparse.as_source()?));
    }

    // Check if it implements the RepoDataSource protocol
    if obj.hasattr("fetch_package_records")? && obj.hasattr("package_names")? {
        let source = PyRepoDataSource::new(obj.unbind());
        return Ok(Source::from(
            Arc::new(source) as Arc<dyn rattler_repodata_gateway::RepoDataSource>
        ));
    }

    Err(PyTypeError::new_err(
        "Expected Channel, MultiSource, SparseRepoData, or object implementing RepoDataSource \
         protocol (with fetch_package_records and package_names methods)",
    ))
}

#[pymethods]
impl PyGateway {
    #[new]
    #[pyo3(signature = (max_concurrent_requests, default_config, per_channel_config, cache_dir=None, client=None, show_progress=false))]
    pub fn new(
        max_concurrent_requests: usize,
        default_config: PySourceConfig,
        per_channel_config: HashMap<String, PySourceConfig>,
        cache_dir: Option<PathBuf>,
        client: Option<PyClientWithMiddleware>,
        show_progress: bool,
    ) -> PyResult<Self> {
        let channel_config = ChannelConfig {
            default: default_config.into(),
            per_channel: per_channel_config
                .into_iter()
                .map(|(k, v)| {
                    let url = Url::parse(&k).map_err(PyRattlerError::from)?;
                    Ok((url, v.into()))
                })
                .collect::<Result<_, PyRattlerError>>()?,
        };

        let mut gateway = Gateway::builder()
            .with_max_concurrent_requests(max_concurrent_requests)
            .with_channel_config(channel_config);

        if let Some(cache_dir) = cache_dir {
            gateway.set_cache_dir(cache_dir);
        }

        if let Some(client) = client {
            gateway.set_client(client);
        } else {
            // Set a default client if no client is provided to
            // make sure a default user-agent is set.
            gateway.set_client(PyClientWithMiddleware::new(None, None, None, None)?);
        }

        Ok(Self {
            inner: gateway.finish(),
            show_progress,
        })
    }

    /// Build a gateway using repodata and concurrency settings from a shared
    /// rattler configuration. If no client is supplied, a config-aware
    /// standard client is constructed as well.
    #[staticmethod]
    #[pyo3(signature = (config, cache_dir=None, client=None, show_progress=false))]
    pub fn from_config(
        config: &PyConfig,
        cache_dir: Option<PathBuf>,
        client: Option<PyClientWithMiddleware>,
        show_progress: bool,
    ) -> PyResult<Self> {
        let client = match client {
            Some(client) => client,
            None => PyClientWithMiddleware::from_config(config, 3, None, None, None)?,
        };
        let mut gateway = Gateway::builder()
            .with_config(&config.inner)
            .with_client(client);

        if let Some(cache_dir) = cache_dir {
            gateway.set_cache_dir(cache_dir);
        }

        Ok(Self {
            inner: gateway.finish(),
            show_progress,
        })
    }

    /// Fetch CEP-6 notices for the given channels.
    pub fn channel_notices<'a>(
        &self,
        py: Python<'a>,
        channels: Vec<PyChannel>,
    ) -> PyResult<Bound<'a, PyAny>> {
        let gateway = self.inner.clone();
        future_into_py(py, async move {
            Ok(gateway
                .channel_notices(channels.iter().map(|channel| &channel.inner))
                .await
                .into_iter()
                .map(PyChannelNotice::from)
                .collect::<Vec<_>>())
        })
    }

    #[pyo3(signature = (channel, subdirs, clear_disk=false))]
    pub fn clear_repodata_cache(
        &self,
        channel: &PyChannel,
        subdirs: Wrap<SubdirSelection>,
        clear_disk: bool,
    ) -> PyResult<()> {
        let mode = if clear_disk {
            CacheClearMode::InMemoryAndDisk
        } else {
            CacheClearMode::InMemoryOnly
        };
        self.inner
            .clear_repodata_cache(&channel.inner, subdirs.0, mode)
            .map_err(PyRattlerError::from)?;
        Ok(())
    }

    /// Returns the CEP-42 `channel_relations` declared by the given
    /// `(channel, platform)` subdirectory, or `None` if absent.
    pub fn channel_relations<'a>(
        &self,
        py: Python<'a>,
        channel: PyChannel,
        platform: PySubdir,
    ) -> PyResult<Bound<'a, PyAny>> {
        let gateway = self.inner.clone();
        future_into_py(py, async move {
            let relations = gateway
                .channel_relations(&channel.inner, platform.inner)
                .await
                .map_err(PyRattlerError::from)?;
            Ok(relations.map(PyChannelRelations::from))
        })
    }

    #[pyo3(signature = (
        sources,
        platforms,
        specs,
        recursive,
        channel_relations=None,
        channel_relations_max_depth=None,
        channel_notices=false,
        detector_target=None,
        constraints=Vec::new(),
        package_format_selection=None,
    ))]
    #[allow(clippy::too_many_arguments)]
    pub fn query<'a>(
        &self,
        py: Python<'a>,
        sources: Vec<Bound<'a, PyAny>>,
        platforms: Vec<PySubdir>,
        specs: Vec<PyMatchSpec>,
        recursive: bool,
        channel_relations: Option<Wrap<ChannelRelationsMode>>,
        channel_relations_max_depth: Option<usize>,
        channel_notices: bool,
        detector_target: Option<PySubdir>,
        constraints: Vec<PyMatchSpec>,
        package_format_selection: Option<PyPackageFormatSelection>,
    ) -> PyResult<Bound<'a, PyAny>> {
        // Convert Python sources to Rust Source enum
        let rust_sources: Vec<Source> = sources
            .into_iter()
            .map(py_object_to_source)
            .collect::<PyResult<_>>()?;

        let gateway = self.inner.clone();
        let show_progress = self.show_progress;
        future_into_py(py, async move {
            let mut query = gateway
                .query(rust_sources, platforms.into_iter().map(|p| p.inner), specs)
                .recursive(recursive)
                .channel_notices(channel_notices);
            if let Some(target) = detector_target {
                query = query
                    .virtual_package_detectors(target.inner)
                    .constraints(constraints.into_iter().map(Into::into));
            }

            if let Some(package_format_selection) = package_format_selection {
                query = query.package_format_selection(package_format_selection.into());
            }

            if let Some(mode) = channel_relations {
                query = query.channel_relations(mode.0);
            }
            if let Some(depth) = channel_relations_max_depth {
                query = query.channel_relations_max_depth(depth);
            }

            if show_progress {
                query = query
                    .with_reporter(rattler_repodata_gateway::IndicatifReporter::builder().finish());
            }

            let output = query.execute().await.map_err(PyRattlerError::from)?;
            emit_gateway_warnings(output.warnings)?;

            // Convert the records into a list of lists (Arc clone, not deep copy)
            // and the removed packages into a parallel list of lists.
            let (records, removed): (Vec<Vec<PyRecord>>, Vec<Vec<PyRemovedPackage>>) = output
                .repodata
                .into_iter()
                .map(|r| {
                    let records = r
                        .iter_arc()
                        .map(|arc| PyRecord::from(arc.clone()))
                        .collect::<Vec<_>>();
                    let mut removed = r
                        .removed()
                        .iter()
                        .cloned()
                        .map(PyRemovedPackage::from)
                        .collect::<Vec<_>>();
                    removed.sort_by(|a, b| a.file_name.cmp(&b.file_name));
                    (records, removed)
                })
                .unzip();
            let notices = output
                .notices
                .into_iter()
                .map(PyChannelNotice::from)
                .collect::<Vec<_>>();
            let detectors = output.virtual_package_detectors.map(|detectors| {
                (
                    PySubdir::from(detectors.target_platform),
                    detectors
                        .wanted_names
                        .into_iter()
                        .map(PyPackageName::from)
                        .collect::<Vec<_>>(),
                    detectors
                        .registrations
                        .into_iter()
                        .map(PyDetectorRegistration::from)
                        .collect::<Vec<_>>(),
                    detectors
                        .rejected
                        .into_iter()
                        .map(PyRejectedDetectorRegistration::from)
                        .collect::<Vec<_>>(),
                )
            });
            Ok((records, removed, notices, detectors))
        })
    }

    /// Computes the reverse dependencies of `target` in the given sources
    /// and platforms entirely in Rust, converting only the matching records
    /// to Python. The scan streams over the repodata package by package:
    /// scanned records are neither materialized as Python objects nor
    /// inserted into the gateway's long-lived record cache, so peak memory
    /// is bounded by the in-flight scans instead of the complete repodata.
    pub fn who_needs<'a>(
        &self,
        py: Python<'a>,
        sources: Vec<Bound<'a, PyAny>>,
        platforms: Vec<PySubdir>,
        target: &Bound<'a, PyAny>,
    ) -> PyResult<Bound<'a, PyAny>> {
        let rust_sources: Vec<Source> = sources
            .into_iter()
            .map(py_object_to_source)
            .collect::<PyResult<_>>()?;
        let target = crate::who_needs::extract_who_needs_target(target)?;

        let mut query =
            self.inner
                .who_needs(rust_sources, platforms.into_iter().map(|p| p.inner), target);
        if self.show_progress {
            query = query
                .with_reporter(rattler_repodata_gateway::IndicatifReporter::builder().finish());
        }

        future_into_py(py, async move {
            let dependents = query.execute().await.map_err(PyRattlerError::from)?;
            Ok(dependents
                .into_iter()
                .map(crate::who_needs::PyDependent::from)
                .collect::<Vec<_>>())
        })
    }

    /// Collects the virtual package detectors registered by `channels` and
    /// their related channels for the supplied subdirs, in CEP 42 channel order.
    #[pyo3(signature = (
        channels,
        subdirs,
        channel_relations=None,
        channel_relations_max_depth=None,
    ))]
    pub fn virtual_package_detectors<'a>(
        &self,
        py: Python<'a>,
        channels: Vec<PyChannel>,
        subdirs: Vec<PySubdir>,
        channel_relations: Option<Wrap<ChannelRelationsMode>>,
        channel_relations_max_depth: Option<usize>,
    ) -> PyResult<Bound<'a, PyAny>> {
        let gateway = self.inner.clone();
        let channels: Vec<rattler_conda_types::Channel> =
            channels.into_iter().map(|channel| channel.inner).collect();
        let show_progress = self.show_progress;
        future_into_py(py, async move {
            let mut query = gateway.virtual_package_detectors(
                channels,
                subdirs.into_iter().map(|subdir| subdir.inner),
            );
            if let Some(mode) = channel_relations {
                query = query.channel_relations(mode.0);
            }
            if let Some(depth) = channel_relations_max_depth {
                query = query.channel_relations_max_depth(depth);
            }
            if show_progress {
                query = query
                    .with_reporter(rattler_repodata_gateway::IndicatifReporter::builder().finish());
            }
            let output = query.execute().await.map_err(PyRattlerError::from)?;
            emit_gateway_warnings(output.warnings)?;
            Ok((
                output
                    .registrations
                    .into_iter()
                    .map(PyDetectorRegistration::from)
                    .collect::<Vec<_>>(),
                output
                    .rejected
                    .into_iter()
                    .map(PyRejectedDetectorRegistration::from)
                    .collect::<Vec<_>>(),
            ))
        })
    }

    #[pyo3(signature = (
        sources,
        platforms,
        channel_relations=None,
        channel_relations_max_depth=None,
        channel_notices=false,
        package_format_selection=None,
    ))]
    #[expect(clippy::too_many_arguments)]
    pub fn names<'a>(
        &self,
        py: Python<'a>,
        sources: Vec<Bound<'a, PyAny>>,
        platforms: Vec<PySubdir>,
        channel_relations: Option<Wrap<ChannelRelationsMode>>,
        channel_relations_max_depth: Option<usize>,
        channel_notices: bool,
        package_format_selection: Option<PyPackageFormatSelection>,
    ) -> PyResult<Bound<'a, PyAny>> {
        // Convert Python sources to Rust Source enum
        let rust_sources: Vec<Source> = sources
            .into_iter()
            .map(py_object_to_source)
            .collect::<PyResult<_>>()?;

        // Separate channels and custom sources
        let mut channels: Vec<rattler_conda_types::Channel> = Vec::new();
        let mut custom_sources: Vec<Arc<dyn rattler_repodata_gateway::RepoDataSource>> = Vec::new();
        let mut sparse_sources: Vec<Arc<rattler_repodata_gateway::sparse::SparseRepoData>> =
            Vec::new();

        for source in rust_sources {
            split_source(
                source,
                &mut channels,
                &mut custom_sources,
                &mut sparse_sources,
            );
        }

        let platforms_vec: Vec<rattler_conda_types::Subdir> =
            platforms.into_iter().map(|p| p.inner).collect();
        let package_format_selection: PackageFormatSelection =
            package_format_selection.map_or_default(Into::into);

        let gateway = self.inner.clone();
        let show_progress = self.show_progress;
        future_into_py(py, async move {
            // Collect names from channels via the gateway
            let mut all_names: std::collections::HashSet<rattler_conda_types::PackageName> =
                std::collections::HashSet::new();

            let mut notices = Vec::new();
            if !channels.is_empty() {
                let mut query = gateway
                    .names(channels, platforms_vec.iter().copied())
                    .channel_notices(channel_notices)
                    .package_format_selection(package_format_selection);

                if let Some(mode) = channel_relations {
                    query = query.channel_relations(mode.0);
                }
                if let Some(depth) = channel_relations_max_depth {
                    query = query.channel_relations_max_depth(depth);
                }

                if show_progress {
                    query = query.with_reporter(
                        rattler_repodata_gateway::IndicatifReporter::builder().finish(),
                    );
                }

                let output = query.execute().await.map_err(PyRattlerError::from)?;
                emit_gateway_warnings(output.warnings)?;
                all_names.extend(output.names);
                notices.extend(output.notices.into_iter().map(PyChannelNotice::from));
            }

            // Collect names from custom sources directly
            for custom_source in custom_sources {
                for platform in &platforms_vec {
                    let names = custom_source.package_names(*platform);
                    for name_str in names {
                        if let Ok(name) = name_str.parse() {
                            all_names.insert(name);
                        }
                    }
                }
            }

            // Collect names from sparse repodata sources directly; each one
            // holds a single subdir.
            for sparse in &sparse_sources {
                if !platforms_vec
                    .iter()
                    .any(|platform| platform.as_str() == sparse.subdir())
                {
                    continue;
                }
                for name_str in sparse.package_names(package_format_selection) {
                    if let Ok(name) = name_str.parse() {
                        all_names.insert(name);
                    }
                }
            }

            // Convert to list of PyPackageName
            Ok((
                all_names
                    .into_iter()
                    .map(PyPackageName::from)
                    .collect::<Vec<_>>(),
                notices,
            ))
        })
    }
}

/// Splits `source` into channels, custom sources and sparse repodata. The
/// sources of a group are split like sources that are passed on their own.
fn split_source(
    source: Source,
    channels: &mut Vec<rattler_conda_types::Channel>,
    custom_sources: &mut Vec<Arc<dyn rattler_repodata_gateway::RepoDataSource>>,
    sparse_sources: &mut Vec<Arc<rattler_repodata_gateway::sparse::SparseRepoData>>,
) {
    match source {
        Source::Channel(channel) => channels.push(channel),
        Source::Custom(custom) => custom_sources.push(custom),
        Source::SparseRepoData(sparse) => sparse_sources.extend(sparse),
        Source::Multi(multi_source) => {
            for member in multi_source.sources() {
                split_source(member.clone(), channels, custom_sources, sparse_sources);
            }
        }
    }
}

#[pyclass(from_py_object)]
#[repr(transparent)]
#[derive(Clone)]
pub struct PySourceConfig {
    pub(crate) inner: SourceConfig,
}

impl From<PySourceConfig> for SourceConfig {
    fn from(value: PySourceConfig) -> Self {
        value.inner
    }
}

impl From<SourceConfig> for PySourceConfig {
    fn from(value: SourceConfig) -> Self {
        Self { inner: value }
    }
}

impl<'a, 'py> FromPyObject<'a, 'py> for Wrap<CacheAction> {
    type Error = PyErr;
    fn extract(ob: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        let as_py_str: PyBackedStr = ob.extract()?;
        let parsed = match as_py_str.as_ref() {
            "cache-or-fetch" => CacheAction::CacheOrFetch,
            "use-cache-only" => CacheAction::UseCacheOnly,
            "force-cache-only" => CacheAction::ForceCacheOnly,
            "no-cache" => CacheAction::NoCache,
            v => {
                return Err(PyValueError::new_err(format!(
                    "cache action must be one of {{'cache-or-fetch', 'use-cache-only', 'force-cache-only', 'no-cache'}}, got {v}",
                )));
            }
        };
        Ok(Wrap(parsed))
    }
}

#[pymethods]
impl PySourceConfig {
    #[new]
    #[allow(clippy::fn_params_excessive_bools)]
    pub fn new(
        zstd_enabled: bool,
        bz2_enabled: bool,
        sharded_enabled: bool,
        cache_action: Wrap<CacheAction>,
    ) -> Self {
        // Spread the rest, so a new `SourceConfig` field does not break this
        // binding; the ones not listed here are simply not exposed to Python.
        Self {
            inner: SourceConfig {
                zstd_enabled,
                bz2_enabled,
                sharded_enabled,
                cache_action: cache_action.0,
                ..SourceConfig::default()
            },
        }
    }
}

#[pyclass(from_py_object)]
#[repr(transparent)]
#[derive(Clone)]
pub struct PyFetchRepoDataOptions {
    pub(crate) inner: FetchRepoDataOptions,
}

impl From<PyFetchRepoDataOptions> for FetchRepoDataOptions {
    fn from(value: PyFetchRepoDataOptions) -> Self {
        value.inner
    }
}

impl From<FetchRepoDataOptions> for PyFetchRepoDataOptions {
    fn from(value: FetchRepoDataOptions) -> Self {
        Self { inner: value }
    }
}

impl<'a, 'py> FromPyObject<'a, 'py> for Wrap<Variant> {
    type Error = PyErr;
    fn extract(ob: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        let as_py_str: PyBackedStr = ob.extract()?;
        let parsed = match as_py_str.as_ref() {
            "after-patches" => Variant::AfterPatches,
            "from-packages" => Variant::FromPackages,
            "current" => Variant::Current,
            v => {
                return Err(PyValueError::new_err(format!(
                    "variant must be one of {{'after-patches', 'from-packages', 'current'}}, got {v}",
                )));
            }
        };
        Ok(Wrap(parsed))
    }
}

#[pymethods]
impl PyFetchRepoDataOptions {
    #[new]
    #[allow(clippy::fn_params_excessive_bools)]
    pub fn new(
        cache_action: Wrap<CacheAction>,
        variant: Wrap<Variant>,
        zstd_enabled: bool,
        bz2_enabled: bool,
    ) -> Self {
        Self {
            inner: FetchRepoDataOptions {
                cache_action: cache_action.0,
                variant: variant.0,
                zstd_enabled,
                bz2_enabled,
                retry_policy: None,
                ..FetchRepoDataOptions::default()
            },
        }
    }
}
