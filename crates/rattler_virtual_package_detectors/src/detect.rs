//! Detecting virtual packages with registered detectors, end to end.
//!
//! For every accepted registration, [`detect`] reads the override variables of
//! its names, decides whether the detector has to run at all, resolves it,
//! asks the consent policy, installs and runs it, checks the report, caches the
//! result and collects what the solve should see. A detector's failure never
//! aborts detection: all of that detector's results are discarded and the
//! failure is reported alongside the results of the others.

use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
    sync::Arc,
    time::Duration,
};

use futures::{StreamExt, stream::FuturesOrdered};
use indexmap::IndexMap;
use rattler_conda_types::{
    ChannelUrl, GenericVirtualPackage, PackageName, Subdir,
    virtual_package_detector::VirtualPackageName,
};
use rattler_digest::Sha256Hash;
use rattler_repodata_gateway::AcceptedDetectorRegistration;
use rattler_shell::environment::EnvironmentSnapshot;
use thiserror::Error;

use crate::{
    activation::{ActivationError, activated_environment},
    cache::{CacheClock, CacheError, CacheKey, ResultCache},
    consent::{Consent, ConsentRequest, DetectorConsent},
    environment::{DetectorEnvironmentProvider, EnvironmentError},
    limits::clamp_timeout,
    overrides::{OverrideError, OverrideValue, read_override},
    report::{DetectedVersion, ReportError, parse_report},
    runner::{RunError, RunLimits, run_detector},
};

/// Which of the registered names a detection has to provide.
#[derive(Clone, Debug)]
pub enum WantedNames {
    /// Every registered name; run every detector.
    All,
    /// Only these names; a detector none of whose names is listed is skipped.
    Only(BTreeSet<PackageName>),
}

impl WantedNames {
    fn wants(&self, name: &PackageName) -> bool {
        match self {
            Self::All => true,
            Self::Only(names) => names.contains(name),
        }
    }
}

/// What a detection needs from the client.
pub struct DetectOptions<'a> {
    /// Resolves and creates isolated detector environments.
    pub environment_provider: &'a dyn DetectorEnvironmentProvider,
    /// The complete inherited environment used for overrides, activation and
    /// result-cache watched variables.
    pub environment: &'a EnvironmentSnapshot,
    /// The directory that holds the result cache.
    pub root: &'a Path,
    /// The platform of the machine running the client.
    pub host_platform: Subdir,
    /// The platform being solved for. Detectors only run when it equals
    /// `host_platform`.
    pub target_platform: Subdir,
    /// How long a detector may run, and separately how long its activation
    /// may take. Clamped to the protocol's maximum.
    pub timeout: Duration,
    /// Decides whether a detector may run.
    pub consent: &'a dyn DetectorConsent,
    /// Which names the solve can reference.
    pub wanted: WantedNames,
    /// How many detectors may run at the same time.
    pub concurrency: usize,
    /// The clock the result cache is validated against.
    pub clock: CacheClock,
}

/// Where a result came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectionSource {
    /// A detector reported it.
    Detector {
        /// The registration's origin.
        origin: ChannelUrl,
        /// The detector.
        detector: PackageName,
        /// The environment digest of the detector that ran.
        digest: Sha256Hash,
        /// Whether the result was served from the cache.
        from_cache: bool,
    },
    /// An override variable set it.
    Override {
        /// The variable.
        variable: String,
    },
}

/// A result for one virtual package name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectedValue {
    /// The virtual package is absent.
    Absent,
    /// The virtual package is present with this version.
    Present(DetectedVersion),
}

/// One virtual package name and what was decided about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectorResult {
    /// The virtual package name.
    pub name: PackageName,
    /// Whether it is present, and with which version.
    pub value: DetectedValue,
    /// Where the value came from.
    pub source: DetectionSource,
}

impl DetectorResult {
    /// The virtual package record, if present.
    pub fn virtual_package(&self) -> Option<GenericVirtualPackage> {
        match &self.value {
            DetectedValue::Absent => None,
            DetectedValue::Present(version) => {
                Some(version.clone().into_virtual_package(self.name.clone()))
            }
        }
    }
}

/// Why a detector was not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// The target platform is not the host platform.
    TargetIsNotHost {
        /// The override variables that could still supply the names.
        override_variables: Vec<String>,
    },
    /// No wanted name remained after overrides.
    NoWantedName,
    /// The consent policy declined.
    ConsentDenied,
}

/// A registration whose detector was not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedRegistration {
    /// The registration's origin.
    pub origin: ChannelUrl,
    /// The detector.
    pub detector: PackageName,
    /// Why it was skipped.
    pub reason: SkipReason,
}

/// Why a detector failed. Every variant discards all of the detector's
/// results.
#[derive(Debug, Error)]
pub enum DetectError {
    /// The detector environment could not be prepared.
    #[error(transparent)]
    Environment(#[from] EnvironmentError),

    /// Activation failed or timed out.
    #[error(transparent)]
    Activation(#[from] ActivationError),

    /// The detector could not be run, exceeded a bound or exited unsuccessfully.
    #[error(transparent)]
    Run(#[from] RunError),

    /// The report is malformed or violates the registration.
    #[error("{source}")]
    Report {
        /// Why the report was rejected.
        #[source]
        source: ReportError,
        /// What the detector wrote to standard error.
        stderr: String,
    },

    /// The result could not be cached.
    #[error(transparent)]
    Cache(#[from] CacheError),
}

/// A failed detector and its diagnostics.
#[derive(Debug)]
pub struct DetectorFailure {
    /// The registration's origin.
    pub origin: ChannelUrl,
    /// The detector.
    pub detector: PackageName,
    /// What went wrong.
    pub error: DetectError,
    /// What the detector wrote to standard error, where it ran at all.
    pub stderr: Option<String>,
}

/// Diagnostics from one successful detector invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectorDiagnostics {
    /// The registration's origin.
    pub origin: ChannelUrl,
    /// The detector.
    pub detector: PackageName,
    /// The environment digest of the detector that ran.
    pub digest: Sha256Hash,
    /// Whether the diagnostics were served from the result cache.
    pub from_cache: bool,
    /// Nonempty, lossily decoded standard error.
    pub stderr: String,
}

/// Everything a detection produced.
#[derive(Debug, Default)]
pub struct DetectionOutcome {
    /// The results, in registration order, with overrides applied.
    pub results: Vec<DetectorResult>,
    /// Nonempty standard error, once per successful detector invocation.
    pub diagnostics: Vec<DetectorDiagnostics>,
    /// The detectors that failed. Their names are absent unless overridden.
    pub failures: Vec<DetectorFailure>,
    /// The detectors that did not run.
    pub skipped: Vec<SkippedRegistration>,
}

/// Runs the detectors of `registrations` and collects their results.
///
/// The only error is an invalid override variable, which the protocol
/// requires to be an error rather than a fallback to detection.
pub async fn detect(
    registrations: &[AcceptedDetectorRegistration],
    options: DetectOptions<'_>,
) -> Result<DetectionOutcome, OverrideError> {
    let mut outcome = DetectionOutcome::default();
    let mut to_run = Vec::new();
    for registration in registrations {
        let origin = registration.origin().clone();
        let detector = registration.registration.detector.clone();
        let mut overridden = HashSet::new();
        for name in &registration.registration.virtual_packages {
            if let Some(value) = read_override(name, options.environment)? {
                overridden.insert(name.as_package_name().clone());
                outcome.results.push(DetectorResult {
                    name: name.as_package_name().clone(),
                    value: match value {
                        OverrideValue::Absent => DetectedValue::Absent,
                        OverrideValue::Present(version) => DetectedValue::Present(version),
                    },
                    source: DetectionSource::Override {
                        variable: name.override_variable(),
                    },
                });
            }
        }

        let applicable: Vec<&VirtualPackageName> = registration
            .registration
            .virtual_packages
            .iter()
            .filter(|name| !overridden.contains(name.as_package_name()))
            .collect();
        if applicable.is_empty() {
            outcome.skipped.push(SkippedRegistration {
                origin,
                detector,
                reason: SkipReason::NoWantedName,
            });
            continue;
        }
        if options.target_platform != options.host_platform {
            outcome.skipped.push(SkippedRegistration {
                origin,
                detector,
                reason: SkipReason::TargetIsNotHost {
                    override_variables: applicable
                        .iter()
                        .map(|name| name.override_variable())
                        .collect(),
                },
            });
            continue;
        }
        if !applicable
            .iter()
            .any(|name| options.wanted.wants(name.as_package_name()))
        {
            outcome.skipped.push(SkippedRegistration {
                origin,
                detector,
                reason: SkipReason::NoWantedName,
            });
            continue;
        }
        if options
            .consent
            .decide_before_resolving(&registration.channel, &registration.registration)
            == Some(Consent::Deny)
        {
            outcome.skipped.push(SkippedRegistration {
                origin,
                detector,
                reason: SkipReason::ConsentDenied,
            });
            continue;
        }
        to_run.push((registration, overridden));
    }

    let timeout = clamp_timeout(options.timeout);
    let cache = ResultCache::new(options.root.join("results"));
    let semaphore = Arc::new(tokio::sync::Semaphore::new(options.concurrency.max(1)));

    let mut runs: FuturesOrdered<_> = to_run
        .into_iter()
        .map(|(registration, overridden)| {
            let semaphore = semaphore.clone();
            let options = &options;
            let cache = &cache;
            async move {
                let _permit = semaphore
                    .acquire()
                    .await
                    .expect("semaphore is never closed");
                run_one(registration, &overridden, options, cache, timeout).await
            }
        })
        .collect();

    while let Some(result) = runs.next().await {
        match result {
            RunOutcome::Results {
                results,
                diagnostics,
            } => {
                outcome.results.extend(results);
                outcome.diagnostics.extend(diagnostics);
            }
            RunOutcome::Skipped(skipped) => outcome.skipped.push(skipped),
            RunOutcome::Failed(failure) => outcome.failures.push(failure),
        }
    }
    Ok(outcome)
}

enum RunOutcome {
    Results {
        results: Vec<DetectorResult>,
        diagnostics: Option<DetectorDiagnostics>,
    },
    Skipped(SkippedRegistration),
    Failed(DetectorFailure),
}

async fn run_one(
    registration: &AcceptedDetectorRegistration,
    overridden: &HashSet<PackageName>,
    options: &DetectOptions<'_>,
    cache: &ResultCache,
    timeout: Duration,
) -> RunOutcome {
    let origin = registration.origin().clone();
    let detector = registration.registration.detector.clone();
    match run_detector_pipeline(registration, options, cache, timeout).await {
        Ok(Some(output)) => {
            let source = DetectionSource::Detector {
                origin: origin.clone(),
                detector: detector.clone(),
                digest: output.digest,
                from_cache: output.from_cache,
            };
            let diagnostics = output.stderr.map(|stderr| DetectorDiagnostics {
                origin,
                detector,
                digest: output.digest,
                from_cache: output.from_cache,
                stderr,
            });
            RunOutcome::Results {
                results: output
                    .virtual_packages
                    .into_iter()
                    .filter(|(name, _)| !overridden.contains(name))
                    .map(|(name, version)| DetectorResult {
                        name,
                        value: match version {
                            None => DetectedValue::Absent,
                            Some(version) => DetectedValue::Present(version),
                        },
                        source: source.clone(),
                    })
                    .collect(),
                diagnostics,
            }
        }
        Ok(None) => RunOutcome::Skipped(SkippedRegistration {
            origin,
            detector,
            reason: SkipReason::ConsentDenied,
        }),
        Err(error) => {
            let stderr = match &error {
                DetectError::Run(run) => run.stderr().map(ToString::to_string),
                DetectError::Activation(activation) => activation.stderr(),
                DetectError::Report { stderr, .. } => Some(stderr.clone()),
                _ => None,
            };
            RunOutcome::Failed(DetectorFailure {
                origin,
                detector,
                error,
                stderr,
            })
        }
    }
}

struct PipelineOutput {
    virtual_packages: IndexMap<PackageName, Option<DetectedVersion>>,
    digest: Sha256Hash,
    from_cache: bool,
    stderr: Option<String>,
}

type PipelineResult = Result<Option<PipelineOutput>, DetectError>;

/// Resolves, asks consent, installs, runs and caches. `Ok(None)` means
/// consent was denied.
async fn run_detector_pipeline(
    registration: &AcceptedDetectorRegistration,
    options: &DetectOptions<'_>,
    cache: &ResultCache,
    timeout: Duration,
) -> PipelineResult {
    let origin = registration.origin().clone();
    let detector = registration.registration.detector.clone();
    let resolved = options.environment_provider.resolve(registration).await?;
    let digest = resolved.digest;

    // A decision that needed nothing but the registration was taken before
    // resolving; only the policies that want to see the packages get here.
    let request = ConsentRequest {
        channel: &registration.channel,
        registration: &registration.registration,
        resolution_channels: &registration.resolution_channels,
        records: &resolved.records,
        digest: resolved.digest,
    };
    let decided = match options
        .consent
        .decide_before_resolving(&registration.channel, &registration.registration)
    {
        Some(consent) => consent,
        None => options.consent.decide(&request).await,
    };
    if decided == Consent::Deny {
        return Ok(None);
    }

    let key = CacheKey::new(
        origin.clone(),
        detector.clone(),
        registration
            .registration
            .virtual_packages
            .iter()
            .map(|name| name.as_package_name().clone()),
        &resolved.digest,
    );
    if let Some(cached) = cache.read(&key, &options.clock, options.environment).await {
        tracing::debug!(%origin, detector = detector.as_source(), "using cached detector result");
        return Ok(Some(PipelineOutput {
            virtual_packages: cached.virtual_packages,
            digest,
            from_cache: true,
            stderr: cached.stderr.filter(|stderr| !stderr.is_empty()),
        }));
    }

    let environment = options.environment_provider.install(resolved).await?;
    let env = activated_environment(
        &environment.prefix,
        options.host_platform,
        timeout,
        options.environment,
    )
    .await?;
    let run = run_detector(
        &environment.prefix,
        &detector,
        options.host_platform,
        &env,
        RunLimits {
            timeout,
            ..RunLimits::default()
        },
    )
    .await?;
    if !run.stderr.is_empty() {
        tracing::debug!(%origin, detector = detector.as_source(), stderr = %run.stderr, "detector diagnostics");
    }
    let report = match parse_report(&run.stdout, &registration.registration) {
        Ok(report) => report,
        Err(source) => {
            return Err(DetectError::Report {
                source,
                stderr: run.stderr,
            });
        }
    };
    let stderr = (!run.stderr.is_empty()).then_some(run.stderr);
    // Caching is a convenience; a report that could not be stored is still a
    // valid report.
    if let Err(error) = cache
        .write(
            &key,
            &report,
            stderr.as_deref(),
            &options.clock,
            options.environment,
        )
        .await
    {
        tracing::warn!(%origin, detector = detector.as_source(), "could not cache the detector result: {error}");
    }
    Ok(Some(PipelineOutput {
        virtual_packages: report.virtual_packages,
        digest,
        from_cache: false,
        stderr,
    }))
}

/// Applies detector results to the client's own virtual packages: a present
/// result replaces the record of the same name, an absent result removes it,
/// and names nobody decided about stay as they were.
pub fn merge_results(
    client_virtual_packages: impl IntoIterator<Item = GenericVirtualPackage>,
    results: &[DetectorResult],
) -> Vec<GenericVirtualPackage> {
    let decided: IndexMap<&str, &DetectorResult> = results
        .iter()
        .map(|result| (result.name.as_normalized(), result))
        .collect();
    let mut merged: Vec<GenericVirtualPackage> = client_virtual_packages
        .into_iter()
        .filter(|package| !decided.contains_key(package.name.as_normalized()))
        .collect();
    merged.extend(results.iter().filter_map(DetectorResult::virtual_package));
    merged
}

#[cfg(test)]
mod tests {

    use rattler_conda_types::{ParseStrictness, Version};

    use super::*;

    fn package(name: &str, version: &str) -> GenericVirtualPackage {
        GenericVirtualPackage {
            name: PackageName::try_from(name).unwrap(),
            version: Version::from_str(version, ParseStrictness::Strict).unwrap(),
            build_string: "0".parse().unwrap(),
        }
    }

    fn result(name: &str, version: Option<&str>) -> DetectorResult {
        DetectorResult {
            name: PackageName::try_from(name).unwrap(),
            value: match version {
                None => DetectedValue::Absent,
                Some(version) => DetectedValue::Present(DetectedVersion {
                    version: Version::from_str(version, ParseStrictness::Strict).unwrap(),
                    build_string: "0".parse().unwrap(),
                }),
            },
            source: DetectionSource::Override {
                variable: "X".to_string(),
            },
        }
    }

    #[test]
    fn merge_replaces_removes_and_keeps() {
        let merged = merge_results(
            [package("__cuda", "12.0"), package("__glibc", "2.28")],
            &[
                result("__cuda", Some("12.8")),
                result("__glibc", None),
                result("__mpi", Some("5")),
            ],
        );
        assert_eq!(merged, [package("__cuda", "12.8"), package("__mpi", "5")]);
    }
}
