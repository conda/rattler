use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use miette::{Context, IntoDiagnostic};
use rattler::{default_cache_dir, install::Installer, package_cache::PackageCache};
use rattler_conda_types::{
    MatchSpec, Matches, PackageName, PackageRecord, ParseStrictness, PrefixRecord, RepoDataRecord,
    Subdir, package::DistArchiveIdentifier,
};
use rattler_package_streaming::fs::repodata_record_from_package_archive;
use reqwest_middleware::ClientWithMiddleware;
use tokio::io::AsyncWriteExt;
use url::Url;

use super::{
    hyperlink,
    package_source::{PackageSource, client_for},
};

const PIXI_ENVIRONMENT_FINGERPRINT_FILE: &str = ".pixi-environment-fingerprint";

/// Add one or more conda package archives to a prefix without solving.
#[derive(Debug, clap::Parser)]
#[clap(after_help = r#"Examples:
  rattler inject-into-prefix -p ./env ./mypkg-1.0-h123_0.conda   # add a locally built package without solving
  rattler inject-into-prefix -p ./env https://conda.anaconda.org/conda-forge/noarch/tzdata-2024a-h0c530f3_0.conda
  rattler inject-into-prefix -p ./env ./pkg.conda --skip-compatibility-checks"#)]
pub struct InjectOpt {
    /// Paths or URLs of conda package archives (.conda or .tar.bz2)
    #[clap(required = true)]
    packages: Vec<String>,

    /// Target prefix to inject the package into
    #[clap(short = 'p', long = "prefix", default_value = ".prefix")]
    target_prefix: PathBuf,

    /// Skip platform and dependency compatibility checks
    #[clap(long)]
    skip_compatibility_checks: bool,
}

/// Remove one or more installed conda packages from a prefix without solving.
#[derive(Debug, clap::Parser)]
#[clap(after_help = r#"Examples:
  rattler remove-from-prefix -p ./env tzdata
  rattler remove-from-prefix -p ./env numpy --skip-compatibility-checks   # even if other packages depend on it"#)]
pub struct RemoveFromPrefixOpt {
    /// Exact package names of installed packages to remove
    #[clap(required = true)]
    packages: Vec<PackageName>,

    /// Target prefix to remove the package from
    #[clap(short = 'p', long = "prefix", default_value = ".prefix")]
    target_prefix: PathBuf,

    /// Skip dependency compatibility checks after removal
    #[clap(long)]
    skip_compatibility_checks: bool,
}

pub async fn inject(opt: InjectOpt, offline: bool) -> miette::Result<()> {
    let target_prefix = std::path::absolute(opt.target_prefix).into_diagnostic()?;
    let sources: Vec<PackageSource> = opt
        .packages
        .iter()
        .map(|package| PackageSource::parse(package))
        .collect();
    let client = client_for(&sources, offline)?;

    // Temporary directory that holds remote archives while they are being
    // injected. It must outlive the installer call below.
    let download_dir = tempfile::tempdir()
        .into_diagnostic()
        .context("failed to create temporary download directory")?;

    let mut resolved = Vec::with_capacity(sources.len());
    for source in &sources {
        let package = resolve_package(source, client.as_ref(), download_dir.path()).await?;
        if !opt.skip_compatibility_checks {
            validate_package_compatibility(&package.record.package_record)?;
        }
        resolved.push(package);
    }

    let installed_packages =
        PrefixRecord::collect_from_prefix::<PrefixRecord>(&target_prefix).into_diagnostic()?;

    for package in &resolved {
        reject_already_installed(&installed_packages, &package.record.package_record.name)?;
    }
    reject_duplicate_package_records(resolved.iter().map(|p| &p.record.package_record))?;

    if !opt.skip_compatibility_checks {
        let records = installed_packages
            .iter()
            .map(|record| &record.repodata_record.package_record)
            .chain(resolved.iter().map(|p| &p.record.package_record))
            .collect::<Vec<_>>();
        PackageRecord::validate(records)
            .into_diagnostic()
            .context("injecting these packages would make the prefix incompatible")?;
    }

    // Reuse the shared package cache so that archives downloaded for remote
    // packages are not fetched a second time during installation.
    let cache_dir = default_cache_dir()
        .map_err(|e| miette::miette!("could not determine default cache directory: {e}"))?;
    let package_cache = PackageCache::new(cache_dir.join(rattler_cache::PACKAGE_CACHE_DIR));
    for package in &resolved {
        if let Some(archive_path) = &package.cache_seed {
            package_cache
                .get_or_fetch_from_path(archive_path, Some(&package.record.package_record), None)
                .await
                .into_diagnostic()
                .context("failed to populate package cache from downloaded archive")?;
        }
    }

    let injected_package_records = resolved
        .iter()
        .map(|package| package.record.package_record.clone())
        .collect::<Vec<_>>();
    let mut desired_records = installed_packages
        .iter()
        .map(|record| record.repodata_record.clone())
        .collect::<Vec<_>>();
    desired_records.extend(resolved.into_iter().map(|package| package.record));

    Installer::new()
        .with_target_platform(crate::host_platform()?)
        .with_installed_packages(installed_packages)
        .with_package_cache(package_cache)
        .with_execute_link_scripts(true)
        .install(&target_prefix, desired_records)
        .await
        .into_diagnostic()
        .context("failed to inject packages into prefix")?;

    invalidate_pixi_environment_fingerprint(&target_prefix)?;

    let prefix_url = hyperlink::directory(&target_prefix);
    for package_record in injected_package_records {
        println!(
            "{} Injected {} into {}",
            console::style(console::Emoji("✔", "")).green(),
            package_record,
            hyperlink::maybe_link(prefix_url.clone(), target_prefix.display())
        );
    }

    Ok(())
}

/// A conda package archive resolved from a local path or a remote URL, ready to
/// be injected into a prefix.
struct ResolvedPackage {
    record: RepoDataRecord,
    /// Local archive used to pre-populate the package cache so the installer
    /// does not download a remote package a second time. `None` for local
    /// archives, which the installer reads directly from their `file://` URL.
    cache_seed: Option<PathBuf>,
}

/// Resolves a package source into a [`RepoDataRecord`]. Remote archives are
/// downloaded into `download_dir` first; the record keeps the remote URL as its
/// origin rather than the temporary download path.
async fn resolve_package(
    source: &PackageSource,
    client: Option<&ClientWithMiddleware>,
    download_dir: &Path,
) -> miette::Result<ResolvedPackage> {
    match source {
        PackageSource::Path(path) => {
            let record = repodata_record_from_package_archive(path)
                .await
                .into_diagnostic()
                .with_context(|| {
                    format!("failed to read package metadata from {}", path.display())
                })?;
            Ok(ResolvedPackage {
                record,
                cache_seed: None,
            })
        }
        PackageSource::Url(url) => {
            let client = client.expect("a client is created whenever a source is a URL");
            let file_name = DistArchiveIdentifier::try_from_url(url)
                .ok_or_else(|| miette::miette!("could not derive package identity from {url}"))?
                .to_file_name();
            let archive_path = download_dir.join(file_name);
            download_archive(client, url, &archive_path).await?;

            let mut record = repodata_record_from_package_archive(&archive_path)
                .await
                .into_diagnostic()
                .with_context(|| format!("failed to read package metadata from {url}"))?;
            record.url = url.clone();
            Ok(ResolvedPackage {
                record,
                cache_seed: Some(archive_path),
            })
        }
    }
}

/// Streams a remote archive to `destination`.
async fn download_archive(
    client: &ClientWithMiddleware,
    url: &Url,
    destination: &Path,
) -> miette::Result<()> {
    let response = client
        .get(url.clone())
        .send()
        .await
        .into_diagnostic()
        .with_context(|| format!("failed to download {url}"))?
        .error_for_status()
        .into_diagnostic()
        .with_context(|| format!("server returned an error for {url}"))?;

    let mut file = tokio::fs::File::create(destination)
        .await
        .into_diagnostic()
        .with_context(|| format!("failed to create {}", destination.display()))?;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .into_diagnostic()
            .with_context(|| format!("failed to read response body from {url}"))?;
        file.write_all(&chunk)
            .await
            .into_diagnostic()
            .with_context(|| format!("failed to write {}", destination.display()))?;
    }
    file.flush()
        .await
        .into_diagnostic()
        .with_context(|| format!("failed to flush {}", destination.display()))?;

    Ok(())
}

pub async fn remove_from_prefix(opt: RemoveFromPrefixOpt) -> miette::Result<()> {
    let target_prefix = std::path::absolute(opt.target_prefix).into_diagnostic()?;
    let installed_packages =
        PrefixRecord::collect_from_prefix::<PrefixRecord>(&target_prefix).into_diagnostic()?;
    reject_duplicate_package_names(&opt.packages)?;
    let remove_records = opt
        .packages
        .iter()
        .map(|package| select_installed_record(&installed_packages, package))
        .collect::<miette::Result<Vec<_>>>()?;
    let removed_package_records = remove_records
        .iter()
        .map(|record| record.repodata_record.package_record.clone())
        .collect::<Vec<_>>();
    let remaining_packages = installed_packages
        .iter()
        .filter(|record| !remove_records.contains(record))
        .cloned()
        .collect::<Vec<_>>();

    if !opt.skip_compatibility_checks {
        let records = remaining_packages
            .iter()
            .map(|record| &record.repodata_record.package_record)
            .collect::<Vec<_>>();
        PackageRecord::validate(records)
            .into_diagnostic()
            .context("removing these packages would make the prefix incompatible")?;
    }

    let desired_records = remaining_packages
        .iter()
        .map(|record| record.repodata_record.clone())
        .collect::<Vec<_>>();

    Installer::new()
        .with_target_platform(crate::host_platform()?)
        .with_installed_packages(installed_packages)
        .with_execute_link_scripts(true)
        .install(&target_prefix, desired_records)
        .await
        .into_diagnostic()
        .context("failed to remove packages from prefix")?;

    invalidate_pixi_environment_fingerprint(&target_prefix)?;

    for package_record in removed_package_records {
        println!(
            "{} Removed {} from {}",
            console::style(console::Emoji("✔", "")).green(),
            package_record,
            target_prefix.display()
        );
    }

    Ok(())
}

fn validate_package_compatibility(package_record: &PackageRecord) -> miette::Result<()> {
    validate_package_compatibility_for_platform(package_record, crate::host_platform()?)
}

fn validate_package_compatibility_for_platform(
    package_record: &PackageRecord,
    platform: Subdir,
) -> miette::Result<()> {
    let package_subdir = &package_record.subdir;
    if package_subdir != &Subdir::NoArch.to_string() && package_subdir != &platform.to_string() {
        return Err(miette::miette!(
            "package {} is for platform {}, but the current platform is {}",
            package_record,
            package_subdir,
            platform
        ));
    }

    validate_virtual_package_dependencies(package_record, platform)?;

    Ok(())
}

fn validate_virtual_package_dependencies(
    package_record: &PackageRecord,
    platform: Subdir,
) -> miette::Result<()> {
    let virtual_packages = rattler_virtual_packages::VirtualPackages::detect_for_platform(
        platform,
        &rattler_virtual_packages::VirtualPackageOverrides::from_env(),
        rattler::default_cache_dir().ok().as_deref(),
    )
    .into_diagnostic()
    .with_context(|| format!("failed to determine virtual packages for {platform}"))?
    .into_generic_virtual_packages()
    .collect::<Vec<_>>();

    for dependency in &package_record.depends {
        let dependency_spec = MatchSpec::from_str(dependency, ParseStrictness::Lenient)
            .into_diagnostic()
            .with_context(|| format!("failed to parse dependency '{dependency}'"))?;
        if dependency_spec.is_virtual()
            && !virtual_packages
                .iter()
                .any(|virtual_package| dependency_spec.matches(virtual_package))
        {
            return Err(miette::miette!(
                "package {} has virtual dependency '{}', which is not satisfied by platform {}",
                package_record,
                dependency,
                platform
            ));
        }
    }

    Ok(())
}

fn reject_already_installed(
    installed_packages: &[PrefixRecord],
    package_name: &PackageName,
) -> miette::Result<()> {
    if installed_packages.iter().any(|record| {
        record.repodata_record.package_record.name.as_normalized() == package_name.as_normalized()
    }) {
        return Err(miette::miette!(
            "package {} is already installed",
            package_name.as_normalized()
        ));
    }

    Ok(())
}

fn reject_duplicate_package_records<'a>(
    package_records: impl IntoIterator<Item = &'a PackageRecord>,
) -> miette::Result<()> {
    let mut seen_package_names = Vec::<&PackageName>::new();

    for package_record in package_records {
        if seen_package_names
            .iter()
            .any(|package_name| package_name.as_normalized() == package_record.name.as_normalized())
        {
            return Err(miette::miette!(
                "package {} was specified multiple times",
                package_record.name.as_normalized()
            ));
        }

        seen_package_names.push(&package_record.name);
    }

    Ok(())
}

fn reject_duplicate_package_names(package_names: &[PackageName]) -> miette::Result<()> {
    let mut seen_package_names = Vec::<&PackageName>::new();

    for package_name in package_names {
        if seen_package_names.iter().any(|seen_package_name| {
            seen_package_name.as_normalized() == package_name.as_normalized()
        }) {
            return Err(miette::miette!(
                "package {} was specified multiple times",
                package_name.as_normalized()
            ));
        }

        seen_package_names.push(package_name);
    }

    Ok(())
}

fn invalidate_pixi_environment_fingerprint(target_prefix: &Path) -> miette::Result<()> {
    let fingerprint_path = target_prefix
        .join("conda-meta")
        .join(PIXI_ENVIRONMENT_FINGERPRINT_FILE);
    if fingerprint_path
        .try_exists()
        .into_diagnostic()
        .with_context(|| format!("failed to check {}", fingerprint_path.display()))?
    {
        std::fs::remove_file(&fingerprint_path)
            .into_diagnostic()
            .with_context(|| format!("failed to remove {}", fingerprint_path.display()))?;
    }

    Ok(())
}

fn select_installed_record<'a>(
    installed_packages: &'a [PrefixRecord],
    package_name: &PackageName,
) -> miette::Result<&'a PrefixRecord> {
    let matches = installed_packages
        .iter()
        .filter(|record| record.repodata_record.package_record.name == *package_name)
        .collect::<Vec<_>>();

    match matches.as_slice() {
        [] => Err(miette::miette!(
            "no installed package matched '{}'",
            package_name.as_normalized()
        )),
        [record] => Ok(*record),
        records => Err(miette::miette!(
            "package name '{}' matched multiple installed packages: {}",
            package_name.as_normalized(),
            records
                .iter()
                .map(|record| record.repodata_record.package_record.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    use rattler_conda_types::{Version, compression_level::CompressionLevel, package::BuildString};
    use rattler_package_streaming::write::write_tar_bz2_package;

    #[tokio::test]
    async fn test_inject_and_remove_local_packages() {
        let prefix = tempfile::tempdir().unwrap();
        let fingerprint_path = prefix
            .path()
            .join("conda-meta")
            .join(PIXI_ENVIRONMENT_FINGERPRINT_FILE);
        std::fs::create_dir_all(fingerprint_path.parent().unwrap()).unwrap();
        std::fs::write(&fingerprint_path, "stale").unwrap();
        let package = workspace_root()
            .join("test-data")
            .join("packages")
            .join("empty-0.1.0-h4616a5c_0.conda");
        let other_package = write_empty_package(prefix.path(), "other-empty");

        inject(
            InjectOpt {
                packages: vec![path_string(&package), path_string(&other_package)],
                target_prefix: prefix.path().to_path_buf(),
                skip_compatibility_checks: false,
            },
            false,
        )
        .await
        .unwrap();

        let records = PrefixRecord::collect_from_prefix::<PrefixRecord>(prefix.path()).unwrap();
        assert_eq!(records.len(), 2);
        let package_names = records
            .iter()
            .map(|record| {
                record
                    .repodata_record
                    .package_record
                    .name
                    .as_normalized()
                    .to_string()
            })
            .collect::<Vec<_>>();
        assert!(package_names.iter().any(|name| name == "empty"));
        assert!(package_names.iter().any(|name| name == "other-empty"));
        assert!(!fingerprint_path.exists());

        std::fs::write(&fingerprint_path, "stale").unwrap();

        remove_from_prefix(RemoveFromPrefixOpt {
            packages: vec![
                PackageName::new_unchecked("empty"),
                PackageName::new_unchecked("other-empty"),
            ],
            target_prefix: prefix.path().to_path_buf(),
            skip_compatibility_checks: false,
        })
        .await
        .unwrap();

        let records = PrefixRecord::collect_from_prefix::<PrefixRecord>(prefix.path()).unwrap();
        assert!(records.is_empty());
        assert!(!fingerprint_path.exists());
    }

    #[tokio::test]
    async fn test_inject_same_name_twice_errors() {
        let prefix = tempfile::tempdir().unwrap();
        let package = workspace_root()
            .join("test-data")
            .join("packages")
            .join("empty-0.1.0-h4616a5c_0.conda");

        inject(
            InjectOpt {
                packages: vec![path_string(&package)],
                target_prefix: prefix.path().to_path_buf(),
                skip_compatibility_checks: false,
            },
            false,
        )
        .await
        .unwrap();

        let result = inject(
            InjectOpt {
                packages: vec![path_string(&package)],
                target_prefix: prefix.path().to_path_buf(),
                skip_compatibility_checks: false,
            },
            false,
        )
        .await;

        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("already installed")
        );
    }

    #[tokio::test]
    async fn test_inject_duplicate_requested_package_errors() {
        let prefix = tempfile::tempdir().unwrap();
        let package = workspace_root()
            .join("test-data")
            .join("packages")
            .join("empty-0.1.0-h4616a5c_0.conda");

        let result = inject(
            InjectOpt {
                packages: vec![path_string(&package), path_string(&package)],
                target_prefix: prefix.path().to_path_buf(),
                skip_compatibility_checks: false,
            },
            false,
        )
        .await;

        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("specified multiple times")
        );
    }

    #[tokio::test]
    async fn test_remove_duplicate_requested_package_errors() {
        let prefix = tempfile::tempdir().unwrap();
        let package = workspace_root()
            .join("test-data")
            .join("packages")
            .join("empty-0.1.0-h4616a5c_0.conda");

        inject(
            InjectOpt {
                packages: vec![path_string(&package)],
                target_prefix: prefix.path().to_path_buf(),
                skip_compatibility_checks: false,
            },
            false,
        )
        .await
        .unwrap();

        let result = remove_from_prefix(RemoveFromPrefixOpt {
            packages: vec![
                PackageName::new_unchecked("empty"),
                PackageName::new_unchecked("empty"),
            ],
            target_prefix: prefix.path().to_path_buf(),
            skip_compatibility_checks: false,
        })
        .await;

        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("specified multiple times")
        );
    }

    #[test]
    fn test_virtual_package_dependencies_are_validated_for_target_platform() {
        let mut record = PackageRecord::new(
            PackageName::new_unchecked("win-only-noarch-package"),
            Version::from_str("0.0.1", ParseStrictness::Strict).unwrap(),
            "h123456".parse::<BuildString>().unwrap(),
        );
        record.subdir = Subdir::NoArch.to_string();
        record.depends = vec!["__win".to_string()];

        let err =
            validate_package_compatibility_for_platform(&record, Subdir::OsxArm64).unwrap_err();
        assert!(err.to_string().contains("virtual dependency '__win'"));

        validate_package_compatibility_for_platform(&record, Subdir::Win64).unwrap();
    }

    #[test]
    fn test_remove_selector_exact_name() {
        let record = PrefixRecord::from_repodata_record(
            RepoDataRecord {
                package_record: PackageRecord::new(
                    PackageName::new_unchecked("my-package"),
                    Version::from_str("0.0.1", ParseStrictness::Strict).unwrap(),
                    "h123456".parse::<BuildString>().unwrap(),
                ),
                identifier: "my-package-0.0.1-h123456.conda".parse().unwrap(),
                url: Url::parse("https://example.com/my-package-0.0.1-h123456.conda").unwrap(),
                channel: None,
            },
            Vec::new(),
        );
        let installed = vec![record];

        assert!(
            select_installed_record(&installed, &PackageName::new_unchecked("my-package")).is_ok()
        );
        assert!(
            select_installed_record(&installed, &PackageName::new_unchecked("other-package"))
                .is_err()
        );
    }

    fn write_empty_package(root: &Path, package_name: &str) -> PathBuf {
        let package_build_dir = root.join(package_name);
        let package_info_dir = package_build_dir.join("info");
        std::fs::create_dir(&package_build_dir).unwrap();
        std::fs::create_dir(&package_info_dir).unwrap();
        std::fs::write(
            package_info_dir.join("index.json"),
            format!(
                r#"{{
                    "build": "h123456_0",
                    "build_number": 0,
                    "name": "{package_name}",
                    "noarch": "generic",
                    "subdir": "noarch",
                    "version": "0.1.0"
                }}"#
            ),
        )
        .unwrap();
        std::fs::write(
            package_info_dir.join("paths.json"),
            r#"{"paths":[],"paths_version":1}"#,
        )
        .unwrap();

        let target_package = root.join(format!("{package_name}-0.1.0-h123456_0.tar.bz2"));
        let writer = File::create(&target_package).unwrap();
        write_tar_bz2_package(
            writer,
            &package_build_dir,
            &[
                package_info_dir.join("index.json"),
                package_info_dir.join("paths.json"),
            ],
            CompressionLevel::Default,
            None,
            None,
        )
        .unwrap();

        target_package
    }

    fn path_string(path: &Path) -> String {
        path.to_str().unwrap().to_string()
    }

    fn workspace_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }
}
