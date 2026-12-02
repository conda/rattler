use std::{
    borrow::Cow, collections::BTreeMap, marker::PhantomData, path::Path, str::FromStr as _,
    sync::Arc,
};

use ahash::HashMapExt;
use indexmap::IndexSet;
use pep440_rs::VersionSpecifiers;
use rattler_conda_types::{PackageName, VersionWithSource};
use serde::{Deserialize, Deserializer, de::Error};
use serde_with::{DeserializeAs, serde_as};
use serde_yaml::Value;

use crate::{
    Channel, CondaBinaryData, CondaPackageData, CondaSourceData, EnvironmentData, EnvironmentIndex,
    EnvironmentPackages, LockFile, LockFileInner, LockedPackage, PackageHandle, PackageHashes,
    PackageIndex, ParseCondaLockError, PlatformIndex, PypiDistributionData, PypiIndexes,
    PypiPackageData, PypiSourceData, SelectorId, SelectorKind, SolveOptions, SourceData,
    SourceIdentifier, UrlOrPath, Verbatim,
    file_format_version::FileFormatVersion,
    parse::{
        V5, V6, V7,
        models::{self, legacy::LegacyCondaPackageData, v6, v7, v7::PackageSelector},
    },
    platform::{ParsePlatformError, PlatformData, PlatformName},
};

#[serde_as]
#[derive(Deserialize)]
#[serde(bound(deserialize = "P: DeserializeAs<'de, PackageData>"))]
struct DeserializableLockFile<P> {
    #[serde(default)]
    platforms: Vec<DeserializablePlatformData>,
    /// Per platform, the conda packages that provide build variant
    /// configuration, in the order their configuration is applied.
    #[serde(default, rename = "build-variants")]
    build_variants: BTreeMap<String, Vec<DeserializableCondaSelector>>,
    environments: BTreeMap<String, DeserializableEnvironment>,
    #[serde_as(as = "Vec<P>")]
    packages: Vec<PackageData>,
    #[serde(skip)]
    _data: PhantomData<P>,
}

/// A selector of a conda package (build variant packages are only conda
/// packages).
#[derive(Deserialize)]
#[serde(untagged)]
enum DeserializableCondaSelector {
    Conda { conda: UrlOrPath },
    CondaSource { conda_source: SourceIdentifier },
}

impl From<DeserializableCondaSelector> for DeserializablePackageSelector {
    fn from(selector: DeserializableCondaSelector) -> Self {
        match selector {
            DeserializableCondaSelector::Conda { conda } => Self::Conda { conda },
            DeserializableCondaSelector::CondaSource { conda_source } => {
                Self::CondaSource { conda_source }
            }
        }
    }
}

/// Lock file struct for legacy (V4-V6) deserialization.
///
/// Uses `LegacyPackageData` instead of `PackageData` to preserve intermediate
/// types needed for package disambiguation before converting to final types.
#[serde_as]
#[derive(Deserialize)]
#[serde(bound(deserialize = "P: DeserializeAs<'de, LegacyPackageData>"))]
struct DeserializableLockFileLegacy<P> {
    environments: BTreeMap<String, LegacyEnvironment>,
    #[serde_as(as = "Vec<P>")]
    packages: Vec<LegacyPackageData>,
    #[serde(skip)]
    _data: PhantomData<P>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
struct DeserializablePlatformData {
    name: String,
    #[serde(default)]
    subdir: Option<String>,
    #[serde(default)]
    virtual_packages: Vec<String>,
}

impl TryFrom<&DeserializablePlatformData> for PlatformData {
    type Error = ParsePlatformError;

    fn try_from(value: &DeserializablePlatformData) -> Result<Self, Self::Error> {
        let subdir = value.subdir.as_ref().map_or_else(
            || rattler_conda_types::Subdir::from_str(&value.name),
            |s| rattler_conda_types::Subdir::from_str(s),
        )?;

        Ok(Self {
            name: PlatformName::try_from(value.name.clone())?,
            subdir,
            virtual_packages: value.virtual_packages.clone(),
        })
    }
}

/// A pinned Pypi package
#[derive(Eq, PartialEq, Clone, Debug, Hash)]
pub struct PypiPackageDataRaw {
    /// The name of the package.
    pub name: pep508_rs::PackageName,

    /// The version of the package.
    pub version: Option<pep440_rs::Version>,

    /// The location of the package. This can be a URL or a path.
    pub location: Verbatim<UrlOrPath>,

    /// Hashes of the file pointed to by `url`.
    pub hash: Option<PackageHashes>,

    /// The index url used to retrieve this package.
    pub index_url: Option<url::Url>,

    /// A list of (unparsed!) dependencies on other packages.
    pub requires_dist: Vec<String>,

    /// The python version that this package requires.
    pub requires_python: Option<VersionSpecifiers>,
}

impl From<PypiPackageData> for PypiPackageDataRaw {
    fn from(value: PypiPackageData) -> Self {
        match value {
            PypiPackageData::Distribution(w) => Self {
                name: w.name,
                version: Some(w.version),
                location: w.location,
                hash: w.hash,
                index_url: w.index_url,
                requires_dist: w.requires_dist.iter().map(ToString::to_string).collect(),
                requires_python: w.requires_python,
            },
            PypiPackageData::Source(s) => Self {
                name: s.name,
                version: None,
                location: s.location,
                hash: None,
                index_url: None,
                requires_dist: s.requires_dist.iter().map(ToString::to_string).collect(),
                requires_python: s.requires_python,
            },
        }
    }
}

/// Package data enum used during V7+ deserialization.
///
/// Source variants carry the raw `build_packages` / `host_packages` selector
/// entries as-read from the YAML; these are resolved to [`PackageIndex`]
/// values in a second pass after all packages have been indexed.
#[allow(clippy::large_enum_variant)]
enum PackageData {
    /// Binary conda package.
    Conda(CondaBinaryData),
    /// Source conda package.
    CondaSource {
        data: CondaSourceData,
        build_packages: Vec<PackageSelector>,
        host_packages: Vec<PackageSelector>,
    },
    Pypi {
        data: PypiPackageDataRaw,
        build_packages: Vec<PackageSelector>,
        host_packages: Vec<PackageSelector>,
    },
}

/// Package data enum used during legacy (V4-V6) deserialization.
///
/// This intermediate type preserves all fields needed for package disambiguation
/// before converting to the final `CondaPackageData` type.
#[allow(clippy::large_enum_variant)]
enum LegacyPackageData {
    Conda(LegacyCondaPackageData),
    Pypi(PypiPackageDataRaw),
}

/// Environment struct for V7+ deserialization.
#[derive(Deserialize)]
struct DeserializableEnvironment {
    channels: Vec<Channel>,
    #[serde(flatten)]
    indexes: Option<PypiIndexes>,
    #[serde(default)]
    options: SolveOptions,
    packages: BTreeMap<String, Vec<DeserializablePackageSelector>>,
}

/// Environment struct for legacy (V4-V6) deserialization.
///
/// Uses `LegacyPackageSelector` which only supports `conda` and `pypi` keys,
/// not the `source` key introduced in V7.
#[derive(Deserialize)]
struct LegacyEnvironment {
    channels: Vec<Channel>,
    #[serde(flatten)]
    indexes: Option<PypiIndexes>,
    #[serde(default)]
    options: SolveOptions,
    packages: BTreeMap<rattler_conda_types::Subdir, Vec<LegacyPackageSelector>>,
}

impl<'de> DeserializeAs<'de, LegacyPackageData> for V5 {
    fn deserialize_as<D>(deserializer: D) -> Result<LegacyPackageData, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        #[allow(clippy::large_enum_variant)]
        enum Inner<'d> {
            Conda(models::v5::CondaPackageDataModel<'d>),
            Pypi(models::v5::PypiPackageDataModel<'d>),
        }

        Ok(match Inner::deserialize(deserializer)? {
            Inner::Conda(c) => LegacyPackageData::Conda(c.into()),
            Inner::Pypi(p) => LegacyPackageData::Pypi(p.into()),
        })
    }
}

impl<'de> DeserializeAs<'de, LegacyPackageData> for V6 {
    fn deserialize_as<D>(deserializer: D) -> Result<LegacyPackageData, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Discriminant {
            Conda {
                #[serde(rename = "conda")]
                _conda: String,
            },
            Pypi {
                #[serde(rename = "pypi")]
                _pypi: String,
            },
        }

        let value = serde_value::Value::deserialize(deserializer)?;
        let Ok(discriminant) = Discriminant::deserialize(
            serde_value::ValueDeserializer::<D::Error>::new(value.clone()),
        ) else {
            return Err(D::Error::custom(
                "expected at least `conda` or `pypi` field",
            ));
        };

        let deserializer = serde_value::ValueDeserializer::<D::Error>::new(value);
        Ok(match discriminant {
            Discriminant::Conda { .. } => LegacyPackageData::Conda(
                v6::CondaPackageDataModel::deserialize(deserializer)?
                    .try_into()
                    .map_err(D::Error::custom)?,
            ),
            Discriminant::Pypi { .. } => {
                LegacyPackageData::Pypi(v6::PypiPackageDataModel::deserialize(deserializer)?.into())
            }
        })
    }
}

impl<'de> DeserializeAs<'de, PackageData> for V7 {
    fn deserialize_as<D>(deserializer: D) -> Result<PackageData, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Discriminant {
            Conda {
                #[serde(rename = "conda")]
                _conda: String,
            },
            Source {
                #[serde(rename = "conda_source")]
                _source: String,
            },
            Pypi {
                #[serde(rename = "pypi")]
                _pypi: String,
            },
        }

        let value = serde_value::Value::deserialize(deserializer)?;
        let Ok(discriminant) = Discriminant::deserialize(
            serde_value::ValueDeserializer::<D::Error>::new(value.clone()),
        ) else {
            return Err(D::Error::custom(
                "expected at least `conda`, `conda_source`, or `pypi` field",
            ));
        };

        let deserializer = serde_value::ValueDeserializer::<D::Error>::new(value);
        Ok(match discriminant {
            Discriminant::Conda { .. } => PackageData::Conda(
                v7::CondaPackageDataModel::deserialize(deserializer)?
                    .try_into()
                    .map_err(D::Error::custom)?,
            ),
            Discriminant::Source { .. } => {
                let mut model = v7::SourcePackageDataModel::deserialize(deserializer)?;
                let build_packages = std::mem::take(&mut model.build_packages);
                let host_packages = std::mem::take(&mut model.host_packages);
                let (_identifier, data) = model.into_parts().map_err(D::Error::custom)?;
                PackageData::CondaSource {
                    data,
                    build_packages,
                    host_packages,
                }
            }
            Discriminant::Pypi { .. } => {
                let mut model = v7::PypiPackageDataModel::deserialize(deserializer)?;
                let build_packages = std::mem::take(&mut model.build_packages);
                let host_packages = std::mem::take(&mut model.host_packages);
                PackageData::Pypi {
                    data: model.into(),
                    build_packages,
                    host_packages,
                }
            }
        })
    }
}

/// Package selector for V7+ environments.
///
/// Supports `conda`, `conda_source`, and `pypi` keys.
/// For V7+, binary conda packages are uniquely identified by their URL (which includes the
/// filename), and source packages use `SourceIdentifier` with an embedded hash.
#[derive(Deserialize)]
#[serde(untagged, rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
enum DeserializablePackageSelector {
    /// Binary conda packages are uniquely identified by their URL.
    Conda {
        conda: UrlOrPath,
    },
    /// Source packages use `SourceIdentifier` format: `name[hash] @ location`.
    /// The hash uniquely identifies the package, so no additional disambiguation fields needed.
    CondaSource {
        conda_source: SourceIdentifier,
    },
    Pypi {
        pypi: Verbatim<UrlOrPath>,
    },
}

/// Package selector for legacy (V4-V6) environments.
///
/// Only supports `conda` and `pypi` keys. The `conda_source` key was introduced in V7.
#[derive(Deserialize)]
#[serde(untagged, rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
enum LegacyPackageSelector {
    Conda {
        conda: UrlOrPath,
        name: Option<PackageName>,
        version: Option<VersionWithSource>,
        build: Option<String>,
        subdir: Option<String>,
    },
    Pypi {
        pypi: Verbatim<UrlOrPath>,
    },
}

/// Parses a [`LockFile`] from a [`serde_yaml::Value`] for V4/V5 format.
pub fn parse_from_document_v5(
    document: Value,
    version: FileFormatVersion,
) -> Result<LockFile, ParseCondaLockError> {
    let raw: DeserializableLockFileLegacy<V5> =
        serde_yaml::from_value(document).map_err(ParseCondaLockError::ParseError)?;
    parse_from_lock_legacy(version, raw, None)
}

/// Parses a [`LockFile`] from a [`serde_yaml::Value`] for V6 format.
pub fn parse_from_document_v6(
    document: Value,
    base_dir: Option<&Path>,
) -> Result<LockFile, ParseCondaLockError> {
    let raw: DeserializableLockFileLegacy<V6> =
        serde_yaml::from_value(document).map_err(ParseCondaLockError::ParseError)?;
    parse_from_lock_legacy(FileFormatVersion::V6, raw, base_dir)
}

pub fn parse_from_document_v7(
    document: Value,
    base_dir: Option<&Path>,
) -> Result<LockFile, ParseCondaLockError> {
    let raw: DeserializableLockFile<V7> =
        serde_yaml::from_value::<DeserializableLockFile<V7>>(document)
            .map_err(ParseCondaLockError::ParseError)?;
    parse_from_lock(FileFormatVersion::V7, raw, base_dir)
}

/// Returns `true` if the location refers to an immutable wheel artifact
/// rather than a mutable source directory.
fn is_wheel_or_archive_location(location: &UrlOrPath) -> bool {
    let archives = [
        ".whl", ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.Z", ".tgz", ".tbz", ".tar", ".zip",
    ];
    match location {
        UrlOrPath::Url(url) => {
            if url.scheme() == "file" {
                let path = url.path();
                archives.iter().any(|a| path.ends_with(a))
            } else {
                true
            }
        }
        UrlOrPath::Path(path) => archives.iter().any(|a| path.to_string().ends_with(a)),
    }
}

fn convert_raw_pypi_package(
    file_version: FileFormatVersion,
    raw_package: PypiPackageDataRaw,
    base_dir: Option<&Path>,
) -> Result<PypiPackageData, ParseCondaLockError> {
    let requires_dist = raw_package
        .requires_dist
        .iter()
        .map(|input| {
            if let Some(base_dir) = base_dir {
                pep508_rs::Requirement::parse(input, base_dir)
            } else {
                use std::str::FromStr as _;

                pep508_rs::Requirement::from_str(input)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;

    let location = if file_version < FileFormatVersion::V7 {
        Verbatim::new(raw_package.location.take())
    } else {
        raw_package.location
    };

    // In v7+ the version field is authoritative: present → Distribution,
    // absent → Source.  For older formats we fall back to the location
    // heuristic.
    let is_distribution = if file_version >= FileFormatVersion::V7 {
        raw_package.hash.is_some()
            || raw_package.version.is_some()
            || raw_package.index_url.is_some()
    } else {
        is_wheel_or_archive_location(location.inner())
    };

    if is_distribution {
        Ok(PypiPackageData::Distribution(Box::new(
            PypiDistributionData {
                name: raw_package.name,
                version: raw_package
                    .version
                    .unwrap_or_else(|| pep440_rs::MIN_VERSION.clone()),
                location,
                index_url: raw_package.index_url,
                hash: raw_package.hash,
                requires_dist,
                requires_python: raw_package.requires_python,
            },
        )))
    } else {
        Ok(PypiPackageData::Source(Box::new(PypiSourceData {
            name: raw_package.name,
            location,
            requires_dist,
            requires_python: raw_package.requires_python,
            source_data: SourceData::default(),
        })))
    }
}

/// Checks if a legacy conda package matches the given selector fields.
fn legacy_package_matches_selector(
    package: &LegacyPackageData,
    name: Option<&PackageName>,
    version: Option<&VersionWithSource>,
    build: Option<&str>,
    subdir: Option<&str>,
) -> bool {
    let LegacyPackageData::Conda(package) = package else {
        return false;
    };

    let record = package.record();
    name.is_none_or(|n| n == &record.name)
        && version.is_none_or(|v| v == &record.version)
        && build.is_none_or(|b| record.build == b)
        && subdir.is_none_or(|s| s == record.subdir)
}

/// Resolves a conda package index for legacy lock file formats (V1-V6).
///
/// For V6, uses exact field matching (name, version, build, subdir).
/// For V5 and earlier, matches by platform/subdir and merges duplicate packages
/// that share the same URL to combine optional fields like purls and hashes.
#[allow(clippy::too_many_arguments)]
fn resolve_legacy_conda_package(
    file_version: FileFormatVersion,
    platform_name: &str,
    name: Option<&PackageName>,
    version: Option<&VersionWithSource>,
    build: Option<&str>,
    subdir: Option<&str>,
    candidate_indices: &[PackageIndex],
    packages: &mut Vec<LegacyPackageData>,
) -> Option<PackageIndex> {
    if file_version >= FileFormatVersion::V6 {
        // V6+: Find the package that matches all selector fields exactly.
        return candidate_indices
            .iter()
            .find(|&&index| {
                legacy_package_matches_selector(&packages[index.0], name, version, build, subdir)
            })
            .copied();
    }

    // V5 and earlier: Match by platform subdir and merge duplicates.
    // This handles a historical quirk where multiple packages could share
    // the same URL but have different metadata.
    let packages_for_platform: Vec<_> = candidate_indices
        .iter()
        .filter(|&&index| {
            if let LegacyPackageData::Conda(p) = &packages[index.0] {
                p.record().subdir.as_str() == platform_name
            } else {
                false
            }
        })
        .copied()
        .collect();

    // Fall back to all candidates if none match the platform
    let matching_indices = if packages_for_platform.is_empty() {
        candidate_indices
    } else {
        &packages_for_platform
    };

    let mut iter = matching_indices.iter().copied();
    let first_index = iter.next()?;

    let acc = {
        let p = &packages[first_index.0];
        let LegacyPackageData::Conda(p) = &p else {
            panic!("Internal error: Conda package expected, but not found");
        };
        Cow::Borrowed(p)
    };

    // Merge all matching packages into one
    let merged = iter.fold(acc, |acc, next_idx| {
        if let LegacyPackageData::Conda(p) = &packages[next_idx.0] {
            match acc.merge(p) {
                Cow::Owned(merged) => Cow::Owned(merged),
                Cow::Borrowed(_) => acc,
            }
        } else {
            acc
        }
    });

    Some(match merged {
        Cow::Borrowed(_) => first_index,
        Cow::Owned(merged_package) => {
            let index = PackageIndex(packages.len());
            packages.push(LegacyPackageData::Conda(merged_package));
            index
        }
    })
}

/// Parses a legacy lock file (V4-V6) using `LegacyCondaPackageData` as the
/// intermediate type, then converts to `CondaPackageData` at the end.
///
/// This separation allows `CondaPackageData` to evolve for newer versions (V7+)
/// without breaking backward compatibility with older lock files.
fn parse_from_lock_legacy<P>(
    file_version: FileFormatVersion,
    mut raw: DeserializableLockFileLegacy<P>,
    base_dir: Option<&Path>,
) -> Result<LockFile, ParseCondaLockError> {
    let platforms = create_legacy_platforms(&raw)?;

    // Determine the indices of the packages by url
    let (conda_url_lookup, pypi_url_lookup) = {
        let mut tmp_conda: ahash::HashMap<UrlOrPath, Vec<_>> = ahash::HashMap::default();
        let mut tmp_pypi: ahash::HashMap<UrlOrPath, PackageIndex> = ahash::HashMap::default();
        for (index, package) in raw.packages.iter().enumerate() {
            match package {
                LegacyPackageData::Conda(p) => {
                    tmp_conda
                        .entry(p.location().clone())
                        .or_default()
                        .push(PackageIndex(index));
                }
                LegacyPackageData::Pypi(p) => {
                    tmp_pypi.insert((*p.location).clone(), PackageIndex(index));
                }
            }
        }
        (tmp_conda, tmp_pypi)
    };

    // First pass: resolve each environment's selectors to raw PackageIndex
    // sets. `resolve_legacy_conda_package` may mutate `raw.packages` (for
    // merging), so we can't build the final package vec until this is done.
    let environments_raw = raw
        .environments
        .into_iter()
        .map(|(env_name, env)| {
            Ok((
                env_name.clone(),
                env.channels,
                env.indexes,
                env.options,
                env.packages
                    .into_iter()
                    .map(|(platform, packages)| {
                        let platform_name = platform.to_string();
                        let Some((platform_index, _)) = platforms
                            .iter()
                            .enumerate()
                            .find(|(_, p)| p.name.as_str() == platform_name.as_str())
                        else {
                            return Err(ParseCondaLockError::UnknownPlatform {
                                environment: env_name.clone(),
                                platform: platform_name,
                            });
                        };

                        let platform_index = PlatformIndex(platform_index);

                        let indices = packages
                            .into_iter()
                            .map(|p| {
                                Ok::<PackageIndex, ParseCondaLockError>(match p {
                                    LegacyPackageSelector::Conda {
                                        conda,
                                        name,
                                        version,
                                        build,
                                        subdir,
                                    } => {
                                        let candidate_indices = conda_url_lookup
                                            .get(&conda)
                                            .map_or(&[] as &[PackageIndex], Vec::as_slice);

                                        let package_index = resolve_legacy_conda_package(
                                            file_version,
                                            platform.as_str(),
                                            name.as_ref(),
                                            version.as_ref(),
                                            build.as_deref(),
                                            subdir.as_deref(),
                                            candidate_indices,
                                            &mut raw.packages,
                                        );

                                        package_index.ok_or_else(|| {
                                            ParseCondaLockError::MissingPackage {
                                                environment: env_name.clone(),
                                                platform: platform_name.clone(),
                                                location: conda.to_string(),
                                            }
                                        })?
                                    }
                                    LegacyPackageSelector::Pypi { pypi } => *pypi_url_lookup
                                        .get(&pypi)
                                        .ok_or_else(|| ParseCondaLockError::MissingPackage {
                                            environment: env_name.clone(),
                                            platform: platform_name.clone(),
                                            location: pypi.inner().to_string(),
                                        })?,
                                })
                            })
                            .collect::<Result<IndexSet<PackageIndex>, ParseCondaLockError>>()?;

                        Ok((platform_index, indices))
                    })
                    .collect::<Result<Vec<_>, ParseCondaLockError>>()?,
            ))
        })
        .collect::<Result<Vec<_>, ParseCondaLockError>>()?;

    // Now that `raw.packages` is stable, build the final package vec.
    let built_packages = raw
        .packages
        .into_iter()
        .map(|p| match p {
            LegacyPackageData::Conda(p) => Ok(LockedPackage::Conda(p.into())),
            LegacyPackageData::Pypi(p) => {
                convert_raw_pypi_package(file_version, p, base_dir).map(LockedPackage::Pypi)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;

    // Second pass: wrap each environment's index sets into `EnvironmentPackages`
    // (which looks up selector ids from `built_packages`).
    let environments = environments_raw
        .into_iter()
        .map(
            |(env_name, channels, indexes, options, packages_per_platform)| {
                let packages = packages_per_platform
                    .into_iter()
                    .map(|(platform_index, indices)| {
                        Ok((
                            platform_index,
                            EnvironmentPackages::from_indices(indices, &built_packages)?,
                        ))
                    })
                    .collect::<Result<_, ParseCondaLockError>>()?;
                Ok::<_, ParseCondaLockError>((
                    env_name,
                    EnvironmentData {
                        channels,
                        indexes,
                        options,
                        packages,
                    },
                ))
            },
        )
        .collect::<Result<BTreeMap<_, _>, ParseCondaLockError>>()?;

    let (environment_lookup, environments) = environments
        .into_iter()
        .enumerate()
        .map(|(index, (name, env))| ((name, EnvironmentIndex(index)), env))
        .unzip();

    let packages = built_packages;

    Ok(LockFile {
        inner: Arc::new(LockFileInner {
            version: file_version,
            platforms,
            environments,
            environment_lookup,
            packages,
            build_variants: ahash::HashMap::default(),
        }),
    })
}

/// Create a new `Vec<Platform>` from a legacy lock file.
///
/// Iterate over the environments and take the `rattler_conda_types::Subdir`
/// listed there and turn those into `Platform`.
fn create_legacy_platforms<P>(
    raw: &DeserializableLockFileLegacy<P>,
) -> Result<Vec<PlatformData>, ParseCondaLockError> {
    let mut unique_platforms = ahash::HashSet::default();
    raw.environments
        .iter()
        .flat_map(|(env_name, env)| {
            env.packages
                .keys()
                .map(move |platform| (env_name, platform))
        })
        .filter(move |(_, platform)| unique_platforms.insert(*platform))
        .map(|(_, subdir)| -> Result<_, ParseCondaLockError> {
            let name = PlatformName::try_from(subdir.as_str())?;

            Ok(PlatformData {
                name,
                subdir: *subdir,
                virtual_packages: Vec::new(),
            })
        })
        .collect::<Result<Vec<_>, _>>()
}

/// Extract a `Vec<Platform>` from the lock file.
fn read_platforms<P>(
    raw: &DeserializableLockFile<P>,
) -> Result<Vec<PlatformData>, ParseCondaLockError> {
    let mut unique_platforms = ahash::HashSet::default();
    raw.platforms
        .iter()
        .map(PlatformData::try_from)
        .map(move |platform| match platform {
            Ok(platform) => {
                if unique_platforms.insert(platform.name.clone()) {
                    Ok(platform)
                } else {
                    Err(ParseCondaLockError::DuplicatePlatformName(
                        platform.name.to_string(),
                    ))
                }
            }
            Err(e) => Err(e.into()),
        })
        .collect::<Result<Vec<_>, _>>()
}

/// Parses a V7+ lock file directly to `CondaPackageData`.
fn parse_from_lock<P>(
    file_version: FileFormatVersion,
    raw: DeserializableLockFile<P>,
    base_dir: Option<&Path>,
) -> Result<LockFile, ParseCondaLockError> {
    let platforms = read_platforms(&raw)?;

    // Split the packages into conda and pypi packages.
    //
    // Source packages' `build_packages` / `host_packages` selector strings are
    // collected here and resolved to [`PackageIndex`] values in a second pass
    // after all packages have been indexed.
    let (mut packages, pending_source_data) = {
        let num_packages = raw.packages.len();
        let mut packages = Vec::with_capacity(num_packages);
        let mut pending_source_data: Vec<(
            PackageIndex,
            Vec<PackageSelector>,
            Vec<PackageSelector>,
        )> = Vec::new();

        for (index, package) in raw.packages.into_iter().enumerate() {
            let index = PackageIndex(index);
            let package = match package {
                PackageData::Conda(binary) => Ok(LockedPackage::Conda(CondaPackageData::Binary(
                    Box::new(binary),
                ))),
                PackageData::CondaSource {
                    data,
                    build_packages,
                    host_packages,
                } => {
                    if !build_packages.is_empty() || !host_packages.is_empty() {
                        pending_source_data.push((index, build_packages, host_packages));
                    }
                    Ok(LockedPackage::Conda(CondaPackageData::Source(Box::new(
                        data,
                    ))))
                }
                PackageData::Pypi {
                    data,
                    build_packages,
                    host_packages,
                } => {
                    if !build_packages.is_empty() || !host_packages.is_empty() {
                        pending_source_data.push((index, build_packages, host_packages));
                    }
                    convert_raw_pypi_package(file_version, data, base_dir).map(LockedPackage::Pypi)
                }
            }?;
            packages.push(package);
        }
        Ok::<_, ParseCondaLockError>((packages, pending_source_data))
    }?;

    // Build a sorted index of (SelectorId, PackageIndex) pairs. All lookups
    // (source-package build/host references and per-environment package
    // selectors) go through this via binary search on the full selector id.
    let mut selector_index: Vec<(SelectorId, PackageIndex)> = packages
        .iter()
        .enumerate()
        .map(|(i, pkg)| (SelectorId::new(pkg), PackageIndex(i)))
        .collect();
    selector_index.sort_by(|a, b| a.0.cmp(&b.0));

    // Resolve a `PackageSelector` (as read from the lockfile) to a
    // `PackageIndex` by rebuilding its full `SelectorId` and binary-searching
    // `selector_index`.
    let resolve_index = |selector: &PackageSelector| -> Result<PackageIndex, ParseCondaLockError> {
        let id = selector.to_selector_id();
        selector_index
            .binary_search_by(|(sel, _)| sel.cmp(&id))
            .map(|pos| selector_index[pos].1)
            .map_err(|_not_found| ParseCondaLockError::MissingPackage {
                environment: String::new(),
                platform: String::new(),
                location: selector.id().to_owned(),
            })
    };

    for (pkg_idx, build_selectors, host_selectors) in pending_source_data {
        // Resolve in a scoped block so the immutable borrow of `packages`
        // that the closure takes is dropped before we mutate `packages`.
        let (build_packages, host_packages) = {
            let resolve =
                |selector: &PackageSelector| -> Result<PackageHandle, ParseCondaLockError> {
                    let index = resolve_index(selector)?;
                    Ok(PackageHandle::new(index, &packages[index.0]))
                };
            let build = EnvironmentPackages::from_selector_ids(build_selectors, &resolve)?;
            let host = EnvironmentPackages::from_selector_ids(host_selectors, &resolve)?;
            (build, host)
        };

        let source_data = SourceData {
            build_packages,
            host_packages,
        };
        match &mut packages[pkg_idx.0] {
            LockedPackage::Conda(CondaPackageData::Source(data)) => {
                data.source_data = source_data;
            }
            LockedPackage::Pypi(PypiPackageData::Source(data)) => {
                data.source_data = source_data;
            }
            _ => {
                // Binary/wheel packages don't have source_data; silently ignore.
            }
        }
    }

    // Parse environments
    let num_environments = raw.environments.len();
    let mut environments = Vec::with_capacity(num_environments);
    let mut environment_lookup: ahash::HashMap<String, EnvironmentIndex> =
        ahash::HashMap::with_capacity(num_environments);

    for (env_name, env) in raw.environments {
        let mut env_packages: ahash::HashMap<PlatformIndex, EnvironmentPackages> =
            ahash::HashMap::with_capacity(env.packages.len());

        for (platform_name, selectors) in env.packages {
            let Some((platform_index, platform_data)) = platforms
                .iter()
                .enumerate()
                .find(|(_, p)| p.name.as_str() == platform_name)
            else {
                return Err(ParseCondaLockError::UnknownPlatform {
                    environment: env_name.clone(),
                    platform: platform_name,
                });
            };

            let platform_index = PlatformIndex(platform_index);

            let mut resolved = IndexSet::with_capacity(selectors.len());

            for selector in selectors {
                let package_data = resolve_package_selector(
                    selector,
                    &env_name,
                    platform_data.subdir,
                    &selector_index,
                )?;
                resolved.insert(package_data);
            }

            // For v7+ lockfiles, fill in the default index URL for pypi
            // distribution packages that don't have an explicit one. The
            // default is the first entry in the environment's `indexes`
            // list, falling back to https://pypi.org/simple.
            if file_version >= FileFormatVersion::V7 {
                let default_index = env
                    .indexes
                    .as_ref()
                    .and_then(|i| i.indexes.first())
                    .cloned()
                    .unwrap_or_else(|| {
                        url::Url::parse("https://pypi.org/simple").expect("valid hard-coded URL")
                    });
                for pkg in &resolved {
                    if let LockedPackage::Pypi(p) = &mut packages[pkg.0]
                        && let Some(w) = p.as_wheel_mut()
                        && w.index_url.is_none()
                    {
                        w.index_url = Some(default_index.clone());
                    }
                }
            }

            env_packages.insert(
                platform_index,
                EnvironmentPackages::from_indices(resolved, &packages)?,
            );
        }

        environment_lookup.insert(env_name, EnvironmentIndex(environments.len()));
        environments.push(EnvironmentData {
            channels: env.channels,
            indexes: env.indexes,
            options: env.options,
            packages: env_packages,
        });
    }

    // Parse the build variant packages
    let mut build_variants: ahash::HashMap<PlatformIndex, Vec<PackageIndex>> =
        ahash::HashMap::with_capacity(raw.build_variants.len());
    for (platform_name, selectors) in raw.build_variants {
        let Some((platform_index, platform_data)) = platforms
            .iter()
            .enumerate()
            .find(|(_, p)| p.name.as_str() == platform_name)
        else {
            return Err(ParseCondaLockError::UnknownPlatform {
                environment: String::from("build-variants"),
                platform: platform_name,
            });
        };
        let indices = selectors
            .into_iter()
            .map(|selector| {
                resolve_package_selector(
                    selector.into(),
                    "build-variants",
                    platform_data.subdir,
                    &selector_index,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        build_variants.insert(PlatformIndex(platform_index), indices);
    }

    Ok(LockFile {
        inner: Arc::new(LockFileInner {
            version: file_version,
            platforms,
            environments,
            environment_lookup,
            packages,
            build_variants,
        }),
    })
}

/// Resolves a package selector to an `EnvironmentPackageData`.
///
/// Builds the full (kind-prefixed) selector id from the YAML-tagged selector
/// variant and binary-searches `selector_index`. The pypi `given`-over-`inner`
/// preference must match [`SelectorId::new`] (see `crates/rattler_lock/src/lib.rs`).
fn resolve_package_selector(
    selector: DeserializablePackageSelector,
    env_name: &str,
    platform: rattler_conda_types::Subdir,
    selector_index: &[(SelectorId, PackageIndex)],
) -> Result<PackageIndex, ParseCondaLockError> {
    let (kind, id) = match selector {
        DeserializablePackageSelector::Conda { conda } => {
            (SelectorKind::CondaBinary, conda.as_str().to_owned())
        }
        DeserializablePackageSelector::CondaSource {
            conda_source: source,
        } => (SelectorKind::CondaSource, source.to_string()),
        DeserializablePackageSelector::Pypi { pypi } => {
            let id = pypi
                .given()
                .map_or_else(|| pypi.inner().as_str().to_owned(), str::to_owned);
            (SelectorKind::Pypi, id)
        }
    };
    let full_id = SelectorId::from_parts(kind, &id);

    selector_index
        .binary_search_by(|(sel, _)| sel.cmp(&full_id))
        .map(|pos| selector_index[pos].1)
        .map_err(|_not_found| ParseCondaLockError::MissingPackage {
            environment: env_name.to_owned(),
            platform: platform.to_string(),
            location: id,
        })
}
