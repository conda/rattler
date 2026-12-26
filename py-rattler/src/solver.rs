use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

use jiff::Timestamp;
use pyo3::{
    Borrowed, Bound, FromPyObject, PyAny, PyErr, PyResult, Python, exceptions::PyValueError,
    pybacked::PyBackedStr, pyfunction,
};
use pyo3_async_runtimes::tokio::future_into_py;
use rattler_conda_types::{
    PackageRecord, ParseStrictness, RepoDataRecord, StringMatcher, VersionSpec,
};
use rattler_repodata_gateway::sparse::SparseRepoData;
use rattler_solve::{
    ChannelRepoData, ExcludeNewer, FlagPreference, SolveStrategy, SolverImpl, SolverTask,
    TimestampPolicy, resolvo::Solver,
};
use tokio::task::JoinError;

use crate::{
    PyPackageFormatSelection, PySparseRepoData, Wrap,
    channel::PyChannelPriority,
    error::PyRattlerError,
    generic_virtual_package::PyGenericVirtualPackage,
    match_spec::PyMatchSpec,
    record::PyRecord,
    repo_data::gateway::{PyGateway, emit_gateway_warnings, py_object_to_source},
    subdir::PySubdir,
};

impl<'a, 'py> FromPyObject<'a, 'py> for Wrap<SolveStrategy> {
    type Error = PyErr;
    fn extract(ob: Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
        let parsed: PyBackedStr = ob.extract()?;
        let parsed = match parsed.as_ref() {
            "highest" => SolveStrategy::Highest,
            "lowest" => SolveStrategy::LowestVersion,
            "lowest-direct" => SolveStrategy::LowestVersionDirect,
            v => {
                return Err(PyValueError::new_err(format!(
                    "cache action must be one of {{'highest', 'lowest', 'lowest-direct'}}, got {v}",
                )));
            }
        };
        Ok(Wrap(parsed))
    }
}

/// Builds the solver's flag preferences: every `prefer_flags` matcher first, then every
/// `avoid_flags` matcher, each in the order given.
fn parse_flag_preferences(
    prefer_flags: Option<Vec<String>>,
    avoid_flags: Option<Vec<String>>,
) -> PyResult<Vec<FlagPreference>> {
    let parse = |flag: &str| {
        flag.parse::<StringMatcher>()
            .map_err(|err| PyValueError::new_err(format!("invalid flag matcher '{flag}': {err}")))
    };
    let prefer = prefer_flags
        .unwrap_or_default()
        .into_iter()
        .map(|flag| parse(&flag).map(FlagPreference::Prefer));
    let avoid = avoid_flags
        .unwrap_or_default()
        .into_iter()
        .map(|flag| parse(&flag).map(FlagPreference::Avoid));
    prefer.chain(avoid).collect()
}

fn parse_exclude_newer(
    exclude_newer_timestamp_ms: Option<i64>,
    exclude_newer_duration_seconds: Option<u64>,
    timestamp_policy: &str,
) -> PyResult<Option<ExcludeNewer>> {
    let policy = match timestamp_policy {
        "allow-missing" => TimestampPolicy::AllowMissing,
        "require-timestamp" => TimestampPolicy::RequireTimestamp,
        "require-indexed-timestamp" => TimestampPolicy::RequireIndexedTimestamp,
        _ => return Err(PyValueError::new_err("invalid timestamp policy")),
    };
    let config = match (
        exclude_newer_timestamp_ms.and_then(|ts| Timestamp::from_millisecond(ts).ok()),
        exclude_newer_duration_seconds,
    ) {
        (Some(_), Some(_)) => Err(PyValueError::new_err(
            "exclude_newer timestamp and duration are mutually exclusive",
        )),
        (Some(timestamp), None) => Ok(Some(timestamp.into())),
        (None, Some(seconds)) => Ok(Some(ExcludeNewer::from_duration(
            std::time::Duration::from_secs(seconds),
        ))),
        (None, None) => Ok(None),
    }?;
    Ok(config.map(|config: ExcludeNewer| config.with_timestamp_policy(policy)))
}

fn is_python_2_or_3(record: &PackageRecord) -> bool {
    static PYTHON_VERSION: LazyLock<VersionSpec> = LazyLock::new(|| {
        VersionSpec::from_str("2.*|3.*", ParseStrictness::Strict)
            .expect("the Python version spec is valid")
    });

    record.name.as_normalized() == "python" && PYTHON_VERSION.matches(&record.version)
}

fn add_pip_to_python(record: &mut PackageRecord) {
    if is_python_2_or_3(record) {
        record.depends.push("pip".to_owned());
    }
}

fn patch_python_with_pip(record: &RepoDataRecord) -> Option<RepoDataRecord> {
    if !is_python_2_or_3(&record.package_record) {
        return None;
    }

    let mut patched = record.clone();
    add_pip_to_python(&mut patched.package_record);
    Some(patched)
}

#[allow(clippy::too_many_arguments)]
#[pyfunction]
#[pyo3(signature = (sources, platforms, specs, constraints, gateway, locked_packages, pinned_packages, additional_packages, virtual_packages, channel_priority, timeout=None, exclude_newer_timestamp_ms=None, exclude_newer_duration_seconds=None, strategy=None, channel_relations=None, channel_relations_max_depth=None, add_pip_as_python_dependency=false, timestamp_policy="require-timestamp", package_format_selection=None, prefer_flags=None, avoid_flags=None)
)]
pub fn py_solve<'a>(
    py: Python<'a>,
    sources: Vec<Bound<'a, PyAny>>,
    platforms: Vec<PySubdir>,
    specs: Vec<PyMatchSpec>,
    constraints: Vec<PyMatchSpec>,
    gateway: PyGateway,
    locked_packages: Vec<PyRecord>,
    pinned_packages: Vec<PyRecord>,
    additional_packages: Vec<PyRecord>,
    virtual_packages: Vec<PyGenericVirtualPackage>,
    channel_priority: PyChannelPriority,
    timeout: Option<u64>,
    exclude_newer_timestamp_ms: Option<i64>,
    exclude_newer_duration_seconds: Option<u64>,
    strategy: Option<Wrap<SolveStrategy>>,
    channel_relations: Option<Wrap<rattler_repodata_gateway::ChannelRelationsMode>>,
    channel_relations_max_depth: Option<usize>,
    add_pip_as_python_dependency: bool,
    timestamp_policy: &str,
    package_format_selection: Option<PyPackageFormatSelection>,
    prefer_flags: Option<Vec<String>>,
    avoid_flags: Option<Vec<String>>,
) -> PyResult<Bound<'a, PyAny>> {
    // Convert Python sources to Rust Source enum
    let rust_sources: Vec<rattler_repodata_gateway::Source> = sources
        .into_iter()
        .map(py_object_to_source)
        .collect::<PyResult<_>>()?;

    let exclude_newer = parse_exclude_newer(
        exclude_newer_timestamp_ms,
        exclude_newer_duration_seconds,
        timestamp_policy,
    )?;
    let flag_preferences = parse_flag_preferences(prefer_flags, avoid_flags)?;
    future_into_py(py, async move {
        let mut query = gateway
            .inner
            .query(
                rust_sources,
                platforms.into_iter().map(Into::into),
                specs.clone(),
            )
            .recursive(true);
        if let Some(mode) = channel_relations {
            query = query.channel_relations(mode.0);
        }
        if let Some(depth) = channel_relations_max_depth {
            query = query.channel_relations_max_depth(depth);
        }
        if add_pip_as_python_dependency {
            query = query.with_record_patch(patch_python_with_pip);
        }
        if let Some(package_format_selection) = package_format_selection {
            query = query.package_format_selection(package_format_selection.into());
        }
        let output = query.execute().await.map_err(PyRattlerError::from)?;
        emit_gateway_warnings(output.warnings)?;
        let available_packages = output.repodata;

        let solve_result = tokio::task::spawn_blocking(move || {
            // Keep the Arcs alive as locals; SolverTask only borrows.
            let locked_arcs: Vec<Arc<RepoDataRecord>> = locked_packages
                .into_iter()
                .map(<Arc<RepoDataRecord>>::try_from)
                .collect::<PyResult<_>>()?;
            let pinned_arcs: Vec<Arc<RepoDataRecord>> = pinned_packages
                .into_iter()
                .map(<Arc<RepoDataRecord>>::try_from)
                .collect::<PyResult<_>>()?;
            let additional_arcs: Vec<Arc<RepoDataRecord>> = additional_packages
                .into_iter()
                .map(<Arc<RepoDataRecord>>::try_from)
                .collect::<PyResult<_>>()?;
            let task = SolverTask {
                available_packages: available_packages
                    .iter()
                    .map(|repo_data| ChannelRepoData {
                        records: repo_data,
                        multi_channel: repo_data.multi_channel(),
                    })
                    .collect::<Vec<_>>(),
                locked_packages: locked_arcs.iter().map(AsRef::as_ref).collect(),
                pinned_packages: pinned_arcs.iter().map(AsRef::as_ref).collect(),
                additional_packages: additional_arcs.iter().map(AsRef::as_ref).collect(),
                virtual_packages: virtual_packages.into_iter().map(Into::into).collect(),
                specs: specs.into_iter().map(Into::into).collect(),
                constraints: constraints.into_iter().map(Into::into).collect(),
                timeout: timeout.map(std::time::Duration::from_micros),
                channel_priority: channel_priority.into(),
                exclude_newer,
                strategy: strategy.map_or_else(Default::default, |v| v.0),
                dependency_overrides: Vec::new(),
                excluded_candidates: HashMap::default(),
                flag_preferences,
                cancellation_token: None,
            };

            Ok::<_, PyErr>(
                Solver
                    .solve(task)
                    .map(|res| {
                        res.records
                            .into_iter()
                            .map(Into::into)
                            .collect::<Vec<PyRecord>>()
                    })
                    .map_err(PyRattlerError::from)?,
            )
        })
        .await;

        match solve_result.map_err(JoinError::try_into_panic) {
            Ok(solve_result) => Ok(solve_result?),
            Err(Ok(payload)) => std::panic::resume_unwind(payload),
            Err(Err(_err)) => Err(PyRattlerError::IoError(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "solver task was cancelled",
            )))?,
        }
    })
}

#[allow(clippy::too_many_arguments)]
#[pyfunction]
#[pyo3(signature = (specs, sparse_repodata, multi_sources, constraints, locked_packages, pinned_packages, additional_packages, virtual_packages, channel_priority, package_format_selection, timeout=None, exclude_newer_timestamp_ms=None, exclude_newer_duration_seconds=None, strategy=None, add_pip_as_python_dependency=false, timestamp_policy="require-timestamp", prefer_flags=None, avoid_flags=None)
)]
pub fn py_solve_with_sparse_repodata<'py>(
    py: Python<'py>,
    specs: Vec<PyMatchSpec>,
    sparse_repodata: Vec<Bound<'py, PySparseRepoData>>,
    multi_sources: Vec<Option<String>>,
    constraints: Vec<PyMatchSpec>,
    locked_packages: Vec<PyRecord>,
    pinned_packages: Vec<PyRecord>,
    additional_packages: Vec<PyRecord>,
    virtual_packages: Vec<PyGenericVirtualPackage>,
    channel_priority: PyChannelPriority,
    package_format_selection: PyPackageFormatSelection,
    timeout: Option<u64>,
    exclude_newer_timestamp_ms: Option<i64>,
    exclude_newer_duration_seconds: Option<u64>,
    strategy: Option<Wrap<SolveStrategy>>,
    add_pip_as_python_dependency: bool,
    timestamp_policy: &str,
    prefer_flags: Option<Vec<String>>,
    avoid_flags: Option<Vec<String>>,
) -> PyResult<Bound<'py, PyAny>> {
    // `multi_sources` names the group of every entry in `sparse_repodata`.
    if multi_sources.len() != sparse_repodata.len() {
        return Err(PyValueError::new_err(
            "expected a group entry for every sparse repodata",
        ));
    }

    // Acquire read locks on the SparseRepoData instances. This allows us to safely access the
    // object in another thread.
    let repo_data_locks = sparse_repodata
        .into_iter()
        .map(|s| s.borrow().inner.read_arc())
        .collect::<Vec<_>>();

    let exclude_newer = parse_exclude_newer(
        exclude_newer_timestamp_ms,
        exclude_newer_duration_seconds,
        timestamp_policy,
    )?;
    let flag_preferences = parse_flag_preferences(prefer_flags, avoid_flags)?;
    future_into_py(py, async move {
        let solve_result = tokio::task::spawn_blocking(move || {
            // Ensure that all the SparseRepoData instances are still valid, e.g. not closed.
            let repo_data_refs = repo_data_locks
                .iter()
                .map(|s| {
                    s.as_deref()
                        .ok_or_else(|| PyValueError::new_err("I/O operation on closed file."))
                })
                .collect::<Result<Vec<_>, _>>()?;

            let package_names = specs
                .iter()
                .filter_map(|match_spec| match_spec.inner.name.clone().into_exact());

            let available_packages = SparseRepoData::load_records_recursive(
                repo_data_refs,
                package_names,
                add_pip_as_python_dependency.then_some(add_pip_to_python),
                package_format_selection.into(),
            )?;

            // Force drop the locks to avoid holding them longer than necessary.
            drop(repo_data_locks);

            // Keep the Arcs alive as locals; SolverTask only borrows.
            let locked_arcs: Vec<Arc<RepoDataRecord>> = locked_packages
                .into_iter()
                .map(<Arc<RepoDataRecord>>::try_from)
                .collect::<PyResult<_>>()?;
            let pinned_arcs: Vec<Arc<RepoDataRecord>> = pinned_packages
                .into_iter()
                .map(<Arc<RepoDataRecord>>::try_from)
                .collect::<PyResult<_>>()?;
            let additional_arcs: Vec<Arc<RepoDataRecord>> = additional_packages
                .into_iter()
                .map(<Arc<RepoDataRecord>>::try_from)
                .collect::<PyResult<_>>()?;
            let task = SolverTask {
                available_packages: available_packages
                    .iter()
                    .zip(&multi_sources)
                    .map(|(records, multi_channel)| ChannelRepoData {
                        records,
                        multi_channel: multi_channel.as_deref(),
                    })
                    .collect::<Vec<_>>(),
                locked_packages: locked_arcs.iter().map(AsRef::as_ref).collect(),
                pinned_packages: pinned_arcs.iter().map(AsRef::as_ref).collect(),
                additional_packages: additional_arcs.iter().map(AsRef::as_ref).collect(),
                virtual_packages: virtual_packages.into_iter().map(Into::into).collect(),
                specs: specs.into_iter().map(Into::into).collect(),
                constraints: constraints.into_iter().map(Into::into).collect(),
                timeout: timeout.map(std::time::Duration::from_micros),
                channel_priority: channel_priority.into(),
                exclude_newer,
                strategy: strategy.map_or_else(Default::default, |v| v.0),
                dependency_overrides: Vec::new(),
                excluded_candidates: HashMap::default(),
                flag_preferences,
                cancellation_token: None,
            };

            Ok::<_, PyErr>(
                Solver
                    .solve(task)
                    .map(|res| {
                        res.records
                            .into_iter()
                            .map(Into::into)
                            .collect::<Vec<PyRecord>>()
                    })
                    .map_err(PyRattlerError::from)?,
            )
        })
        .await;

        match solve_result.map_err(JoinError::try_into_panic) {
            Ok(solve_result) => Ok(solve_result?),
            Err(Ok(payload)) => std::panic::resume_unwind(payload),
            Err(Err(_err)) => Err(PyRattlerError::IoError(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "solver task was cancelled",
            )))?,
        }
    })
}
