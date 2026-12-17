//! This module contains the logic to install a package into a prefix. The main
//! entry point is the [`link_package`] function.
//!
//! The [`link_package`] function takes a package directory and a target
//! directory. The package directory is the directory that contains the
//! extracted package archive. The target directory is the directory into which
//! the package should be installed. The target directory is also called
//! the "prefix".
//!
//! The [`link_package`] function will read the `paths.json` file from the
//! package directory and link all files specified in that file into the target
//! directory. The `paths.json` file contains a list of files that should be
//! installed and how they should be installed. For example, the `paths.json`
//! file might contain a file that should be copied into the target directory.
//! Or it might contain a file that should be linked into the target directory.
//! The `paths.json` file also contains a SHA256 hash for each file. This hash
//! is used to verify that the file was not tampered with.
pub mod apple_codesign;
mod clobber_registry;
mod driver;
mod entry_point;
pub mod link;
pub mod link_script;
mod prefix_boundary;
mod prefix_replacement;
mod python;
mod transaction;
pub mod unlink;

mod installer;
#[cfg(test)]
mod test_utils;

#[cfg(unix)]
use std::sync::OnceLock;
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashMap, HashSet, binary_heap::PeekMut},
    fs,
    future::ready,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

pub use apple_codesign::AppleCodeSignBehavior;
pub use clobber_registry::ClobberMode;
pub use driver::InstallDriver;
use fs_err::tokio as tokio_fs;
use futures::{FutureExt, StreamExt, stream::FuturesUnordered};
#[cfg(feature = "indicatif")]
pub use installer::{
    DefaultProgressFormatter, IndicatifReporter, IndicatifReporterBuilder, Placement,
    ProgressFormatter,
};
pub use installer::{
    Installer, InstallerError, LinkOptions, Reporter, result_record::InstallationResultRecord,
};
use itertools::Itertools;
pub use link::{LinkFileError, LinkMethod, link_file};
pub use python::PythonInfo;
use rattler_conda_types::{
    Subdir,
    package::{
        AboutJson, IndexJson, LinkJson, NoArchLinks, PackageFile, PathType, PathsEntry, PathsJson,
    },
    prefix::Prefix,
    prefix_record::{self, LinkType},
};
use rayon::{
    iter::Either,
    prelude::{IndexedParallelIterator, IntoParallelIterator, ParallelIterator},
};
use simple_spawn_blocking::Cancelled;
use tokio::task::JoinError;
use tracing::instrument;
pub use transaction::{Transaction, TransactionError, TransactionOperation};
pub use unlink::{empty_trash, unlink_package};

pub use crate::install::entry_point::{get_windows_launcher, python_entry_point_template};
use crate::install::{
    clobber_registry::{CLOBBERS_DIR_NAME, ClobberRegistry},
    entry_point::{create_unix_python_entry_point, create_windows_python_entry_point},
    prefix_boundary::PrefixBoundary,
};

/// An error that might occur when installing a package.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// The operation was cancelled.
    #[error("the operation was cancelled")]
    Cancelled,

    /// No target platform was specified and the host has no conda platform.
    #[error("no target platform was specified and the current host is not a known conda platform")]
    UnknownHostPlatform,

    /// The paths.json file could not be read.
    #[error("failed to read 'paths.json'")]
    FailedToReadPathsJson(#[source] std::io::Error),

    /// The index.json file could not be read.
    #[error("failed to read 'index.json'")]
    FailedToReadIndexJson(#[source] std::io::Error),

    /// The link.json file could not be read.
    #[error("failed to read 'link.json'")]
    FailedToReadLinkJson(#[source] std::io::Error),

    /// A file could not be linked.
    #[error("failed to link '{0}'")]
    FailedToLink(PathBuf, #[source] LinkFileError),

    /// A directory could not be created.
    #[error("failed to create directory '{0}'")]
    FailedToCreateDirectory(PathBuf, #[source] std::io::Error),

    /// The target prefix is not UTF-8.
    #[error("target prefix is not UTF-8")]
    TargetPrefixIsNotUtf8,

    /// Failed to create the target directory.
    #[error("failed to create target directory")]
    FailedToCreateTargetDirectory(#[source] std::io::Error),

    /// A noarch package could not be installed because no python version was
    /// specified.
    #[error("cannot install noarch python package because there is no python version specified")]
    MissingPythonInfo,

    /// Failed to create a python entry point for a noarch package.
    #[error("failed to create Python entry point")]
    FailedToCreatePythonEntryPoint(#[source] std::io::Error),

    /// When post-processing of the environment fails.
    /// Post-processing involves removing clobbered paths.
    #[error("failed to post process the environment (unclobbering)")]
    PostProcessFailed(#[source] std::io::Error),
}

impl From<Cancelled> for InstallError {
    fn from(_: Cancelled) -> Self {
        InstallError::Cancelled
    }
}

impl From<JoinError> for InstallError {
    fn from(err: JoinError) -> Self {
        if let Ok(panic) = err.try_into_panic() {
            std::panic::resume_unwind(panic)
        } else {
            InstallError::Cancelled
        }
    }
}

/// Additional options to pass to [`link_package`] to modify the installation
/// process. Using [`InstallOptions::default`] works in most cases unless you
/// want specific control over the installation process.
#[derive(Default, Clone)]
pub struct InstallOptions {
    /// When files are copied/linked to the target directory hardcoded paths in
    /// these files are "patched". The hardcoded paths are replaced with the
    /// full path of the target directory, also called the "prefix".
    ///
    /// However, in exceptional cases you might want to use a different prefix
    /// than the one that is being installed to. This field allows you to do
    /// that. When its set this is used instead of the target directory.
    pub target_prefix: Option<PathBuf>,

    /// Instead of reading the `paths.json` file from the package directory
    /// itself, use the data specified here.
    ///
    /// This is sometimes useful to avoid reading the file twice or when you
    /// want to modify installation process externally.
    pub paths_json: Option<PathsJson>,

    /// Instead of reading the `index.json` file from the package directory
    /// itself, use the data specified here.
    ///
    /// This is sometimes useful to avoid reading the file twice or when you
    /// want to modify installation process externally.
    pub index_json: Option<IndexJson>,

    /// Instead of reading the `link.json` file from the package directory
    /// itself, use the data specified here.
    ///
    /// This is sometimes useful to avoid reading the file twice or when you
    /// want to modify installation process externally.
    ///
    /// Because the the `link.json` file is optional this fields is using a
    /// doubly wrapped Option. The first `Option` is to indicate whether or
    /// not this value is set. The second Option is the [`LinkJson`] to use
    /// or `None` if you want to force that there is no [`LinkJson`].
    ///
    /// This struct is only used if the package to be linked is a noarch Python
    /// package.
    pub link_json: Option<Option<LinkJson>>,

    /// Whether or not to use symbolic links where possible. If this is set to
    /// `Some(false)` symlinks are disabled, if set to `Some(true)` symbolic
    /// links are always used when specified in the `info/paths.json` file
    /// even if this is not supported. If the value is set to `None`
    /// symbolic links are only used if they are supported.
    ///
    /// Windows only supports symbolic links in specific cases.
    pub allow_symbolic_links: Option<bool>,

    /// Whether or not to use hard links where possible. If this is set to
    /// `Some(false)` the use of hard links is disabled, if set to
    /// `Some(true)` hard links are always used when specified
    /// in the `info/paths.json` file even if this is not supported. If the
    /// value is set to `None` hard links are only used if they are
    /// supported. A dummy hardlink is created to determine support.
    ///
    /// Hard links are supported by most OSes but often require that the hard
    /// link and its content are on the same filesystem.
    pub allow_hard_links: Option<bool>,

    /// Whether or not to use ref links where possible. If this is set to
    /// `Some(false)` the use of hard links is disabled, if set to
    /// `Some(true)` ref links are always used when hard links are specified
    /// in the `info/paths.json` file even if this is not supported. If the
    /// value is set to `None` ref links are only used if they are
    /// supported.
    ///
    /// Ref links are only support by a small number of OSes and filesystems. If
    /// reflinking fails for whatever reason the files are hardlinked
    /// instead (if allowed).
    pub allow_ref_links: Option<bool>,

    /// The platform for which the package is installed. Some operations like
    /// signing require different behavior depending on the platform. If the
    /// field is set to `None` the current platform is used.
    pub platform: Option<Subdir>,

    /// Python version information of the python distribution installed within
    /// the environment. This is only used when installing noarch Python
    /// packages. Noarch python packages are python packages that contain
    /// python source code that has to be installed in the correct
    /// site-packages directory based on the version of python. This
    /// site-packages directory depends on the version of python, therefor
    /// it must be provided when linking.
    ///
    /// If you're installing a noarch python package and do not provide this
    /// field, the [`link_package`] function will return
    /// [`InstallError::MissingPythonInfo`].
    pub python_info: Option<PythonInfo>,

    /// For binaries on macOS (both Intel and Apple Silicon), binaries need to be signed
    /// with an ad-hoc certificate to properly work when their signature has been invalidated
    /// by prefix replacement (modifying binary content). This field controls whether or not to do that.
    /// Code signing is executed when the target platform is macOS. By default, code signing
    /// will fail the installation if it fails. This behavior can be changed by setting
    /// this field to `AppleCodeSignBehavior::Ignore` or
    /// `AppleCodeSignBehavior::DoNothing`.
    ///
    /// To sign the binaries, the `/usr/bin/codesign` executable is called with
    /// `--force`, `--sign -`, and `--preserve-metadata=entitlements` arguments.
    /// The `--force` argument is used to overwrite existing signatures, the `--sign -`
    /// argument is used to sign with an ad-hoc certificate (which does not use an identity
    /// at all), and `--preserve-metadata=entitlements` preserves the original entitlements
    /// from the binary (required for programs that need specific permissions like virtualization).
    pub apple_codesign_behavior: AppleCodeSignBehavior,

    /// Controls how symlinks that point outside the target prefix are handled.
    /// Some packages (e.g. driver packages) legitimately ship symlinks to paths
    /// outside the environment.
    pub external_symlink_policy: ExternalSymlinkPolicy,
}

/// Controls the behavior when a symlink target escapes the target prefix.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ExternalSymlinkPolicy {
    /// Allow external symlinks without any warning.
    Allow,
    /// Allow external symlinks but emit a `tracing::warn` log (the default).
    #[default]
    Warn,
    /// Deny external symlinks and return an error.
    Deny,
}

#[derive(Debug)]
struct LinkPath {
    entry: PathsEntry,
    computed_path: PathBuf,
    clobber_path: Option<PathBuf>,
}

/// Find a timestamp to put on all files we modify. Use `info/about.json`, as a base. This
/// file is always written after all the packaged data is already stored.
///
/// We add 1s to make sure our modification time is strictly bigger than any timestamp
/// seen in the package data, even on systems that do not have nanosecond timestamps.
///
/// Fall back to `now()` if we can not detect a file time.
fn modification_time(package_dir: &Path) -> filetime::FileTime {
    if let Ok(info_time) = fs_err::symlink_metadata(package_dir.join(AboutJson::package_path()))
        .and_then(|metadata| metadata.modified())
    {
        filetime::FileTime::from_system_time(info_time + std::time::Duration::from_secs(1))
    } else {
        filetime::FileTime::now()
    }
}

/// Given an extracted package archive (`package_dir`), installs its files to
/// the `target_dir`.
///
/// Returns a [`PathsEntry`] for every file that was linked into the target
/// directory. The entries are ordered in the same order as they appear in the
/// `paths.json` file of the package.
#[instrument(skip_all, fields(package_dir = % package_dir.display()))]
pub async fn link_package(
    package_dir: &Path,
    target_dir: &Prefix,
    driver: &InstallDriver,
    options: InstallOptions,
) -> Result<Vec<prefix_record::PathsEntry>, InstallError> {
    // Determine the target prefix for linking
    let target_prefix = options
        .target_prefix
        .as_deref()
        .unwrap_or(target_dir)
        .to_str()
        .ok_or(InstallError::TargetPrefixIsNotUtf8)?
        .to_owned();

    // Reuse or read the `paths.json` and `index.json` files from the package
    // directory
    let paths_json = read_paths_json(package_dir, driver, options.paths_json);
    let index_json = read_index_json(package_dir, driver, options.index_json);
    let (paths_json, index_json) = tokio::try_join!(paths_json, index_json)?;

    let modification_time = modification_time(package_dir);

    // Error out if this is a noarch python package but the python information is
    // missing.
    if index_json.noarch.is_python() && options.python_info.is_none() {
        return Err(InstallError::MissingPythonInfo);
    }

    // Parse the `link.json` file and extract entry points from it.
    let link_json = if index_json.noarch.is_python() {
        read_link_json(package_dir, driver, options.link_json.flatten()).await?
    } else {
        None
    };

    // Determine whether or not we can use symbolic links
    let (allow_symbolic_links, allow_hard_links) = tokio::join!(
        // Determine if we can use symlinks
        match options.allow_symbolic_links {
            Some(value) => ready(value).left_future(),
            None => can_create_symlinks(target_dir).right_future(),
        },
        // Determine if we can use hard links
        match options.allow_hard_links {
            Some(value) => ready(value).left_future(),
            None => can_create_hardlinks(target_dir, package_dir).right_future(),
        },
    );
    let allow_ref_links = options
        .allow_ref_links
        .unwrap_or_else(|| can_create_reflinks_sync(target_dir, package_dir, allow_hard_links));

    // Determine the platform to use
    let platform = options
        .platform
        .or_else(Subdir::current)
        .ok_or(InstallError::UnknownHostPlatform)?;

    // compute all path renames
    let final_paths = compute_paths(&index_json, &paths_json, options.python_info.as_ref())?;

    // register all paths in the install driver path registry
    let clobber_paths = Arc::new(
        driver
            .clobber_registry()
            .register_paths(&index_json, &final_paths),
    );

    let final_paths: Vec<LinkPath> = final_paths
        .into_iter()
        .map(|el| {
            let (entry, computed_path) = el;
            let clobber_path = clobber_paths.get(&computed_path).cloned();
            LinkPath {
                entry,
                computed_path,
                clobber_path,
            }
        })
        .collect();

    // Figure out all the directories that we are going to need
    let mut directories_to_construct = HashSet::new();
    for link_path in &final_paths {
        let mut current_path = link_path.computed_path.parent();
        while let Some(path) = current_path {
            if !path.as_os_str().is_empty() && directories_to_construct.insert(path.to_path_buf()) {
                current_path = path.parent();
            } else {
                break;
            }
        }

        // Since we store clobbers in the separate directory
        // (`__clobbers__`) now we have to create all necessary
        // directories for it as well.
        let clobber_path = link_path.clobber_path.as_ref();
        let mut current_clobber_path = clobber_path.and_then(|p| p.parent());
        while let Some(path) = current_clobber_path {
            if !path.as_os_str().is_empty() && directories_to_construct.insert(path.to_path_buf()) {
                current_clobber_path = path.parent();
            } else {
                break;
            }
        }
    }

    let directories_target_dir = target_dir.path().to_path_buf();
    driver
        .run_blocking_io_task(move || {
            // Sorted, so that a directory is checked before the directories in it.
            let boundary = PrefixBoundary::new(&directories_target_dir);
            for directory in directories_to_construct.into_iter().sorted() {
                let full_path = directories_target_dir.join(directory);
                match fs::create_dir(&full_path) {
                    Ok(_) => (),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                        check_existing_directory(&boundary, &full_path)?;
                    }
                    Err(e) => return Err(InstallError::FailedToCreateDirectory(full_path, e)),
                }
            }
            Ok(())
        })
        .await?;

    // Wrap the python info in an `Arc` so we can more easily share it with async
    // tasks.
    let python_info = options.python_info.map(Arc::new);

    // Start linking all package files in parallel
    let mut pending_futures = FuturesUnordered::new();
    let mut number_of_paths_entries = 0;
    for link_path in final_paths {
        let entry = link_path.entry;
        let package_dir = package_dir.to_owned();
        let target_dir = target_dir.to_owned();
        let target_prefix = target_prefix.clone();

        let install_future = async move {
            let _permit = driver.acquire_io_permit().await;

            // Spawn a blocking task to link the specific file. We use a blocking task here
            // because filesystem access is blocking anyway so its more
            // efficient to group them together in a single blocking call.
            let cloned_entry = entry.clone();
            let is_clobber = link_path.clobber_path.is_some();
            let result = match tokio::task::spawn_blocking(move || {
                link_file(
                    &cloned_entry,
                    link_path.clobber_path.unwrap_or(link_path.computed_path),
                    &package_dir,
                    &target_dir,
                    &target_prefix,
                    allow_symbolic_links && !cloned_entry.no_link,
                    allow_hard_links && !cloned_entry.no_link,
                    allow_ref_links && !cloned_entry.no_link,
                    platform,
                    options.apple_codesign_behavior,
                    modification_time,
                    options.external_symlink_policy,
                )
            })
            .await
            .map_err(JoinError::try_into_panic)
            {
                Ok(Ok(Some(linked_file))) => linked_file,
                Ok(Ok(None)) => return Ok(vec![]),
                Ok(Err(e)) => {
                    return Err(InstallError::FailedToLink(entry.relative_path.clone(), e));
                }
                Err(Ok(payload)) => std::panic::resume_unwind(payload),
                Err(Err(_err)) => return Err(InstallError::Cancelled),
            };

            // Construct a `PathsEntry` from the result of the linking operation
            let paths_entry = prefix_record::PathsEntry {
                relative_path: result.relative_path,
                original_path: if is_clobber {
                    Some(entry.relative_path)
                } else {
                    None
                },
                path_type: entry.path_type.into(),
                no_link: entry.no_link,
                sha256: entry.sha256,
                // Only set sha256_in_prefix if it differs from the original sha256
                sha256_in_prefix: if entry.path_type == PathType::SoftLink
                    || entry.path_type == PathType::Directory
                    || Some(result.sha256) == entry.sha256
                {
                    None
                } else {
                    Some(result.sha256)
                },
                size_in_bytes: Some(result.file_size),
                file_mode: match result.method {
                    LinkMethod::Patched(file_mode) => Some(file_mode),
                    _ => None,
                },
                prefix_placeholder: entry
                    .prefix_placeholder
                    .as_ref()
                    .map(|p| p.placeholder.clone()),
            };

            Ok(vec![(number_of_paths_entries, paths_entry)])
        };

        pending_futures.push(install_future.boxed());
        number_of_paths_entries += 1;
    }

    // If this package is a noarch python package we also have to create entry
    // points.
    //
    // Be careful with the fact that this code is currently running in parallel with
    // the linking of individual files.
    if let Some(link_json) = link_json {
        // Parse the `link.json` file and extract entry points from it.
        let entry_points = match link_json.noarch {
            NoArchLinks::Python(entry_points) => entry_points.entry_points,
            NoArchLinks::Generic => {
                unreachable!("we only use link.json for noarch: python packages")
            }
        };

        // Get python info
        let python_info = python_info
            .clone()
            .expect("should be safe because its checked above that this contains a value");

        // Create entry points for each listed item. This is different between Windows
        // and unix because on Windows, two PathEntry's are created whereas on
        // Linux only one is created.
        for entry_point in entry_points {
            let python_info = python_info.clone();
            let target_dir = target_dir.to_owned();
            let target_prefix = target_prefix.clone();

            let entry_point_fut = async move {
                // Acquire an IO permit
                let _permit = driver.acquire_io_permit().await;

                let entries = if platform.is_windows() {
                    match create_windows_python_entry_point(
                        &target_dir,
                        &target_prefix,
                        &entry_point,
                        &python_info,
                        &platform,
                    ) {
                        Ok([a, b]) => vec![
                            (number_of_paths_entries, a),
                            (number_of_paths_entries + 1, b),
                        ],
                        Err(e) => return Err(InstallError::FailedToCreatePythonEntryPoint(e)),
                    }
                } else {
                    match create_unix_python_entry_point(
                        &target_dir,
                        &target_prefix,
                        &entry_point,
                        &python_info,
                    ) {
                        Ok(a) => vec![(number_of_paths_entries, a)],
                        Err(e) => return Err(InstallError::FailedToCreatePythonEntryPoint(e)),
                    }
                };

                Ok(entries)
            };

            pending_futures.push(entry_point_fut.boxed());
            number_of_paths_entries += if platform.is_windows() { 2 } else { 1 };
        }
    }

    // Await the result of all the background tasks. The background tasks are
    // scheduled in order, however, they can complete in any order. This means
    // we have to reorder them back into their original order. This is achieved
    // by waiting to add finished results to the result Vec, if the result
    // before it has not yet finished. To that end we use a `BinaryHeap` as a
    // priority queue which will buffer up finished results that finished before
    // their predecessor.
    //
    // What makes this loop special is that it also aborts if any of the returned
    // results indicate a failure.
    let mut paths = Vec::with_capacity(number_of_paths_entries);
    let mut out_of_order_queue =
        BinaryHeap::<OrderWrapper<prefix_record::PathsEntry>>::with_capacity(100);
    while let Some(link_result) = pending_futures.next().await {
        for (index, data) in link_result? {
            if index == paths.len() {
                // If this is the next element expected in the sorted list, add it immediately.
                // This basically means the future finished in order.
                paths.push(data);

                // By adding a finished future we have to check if there might also be another
                // future that finished earlier and should also now be added to
                // the result Vec.
                while let Some(next_output) = out_of_order_queue.peek_mut() {
                    if next_output.index == paths.len() {
                        paths.push(PeekMut::pop(next_output).data);
                    } else {
                        break;
                    }
                }
            } else {
                // Otherwise add it to the out-of-order queue. This means that we still have to
                // wait for another element before we can add the result to the
                // ordered list.
                out_of_order_queue.push(OrderWrapper { index, data });
            }
        }
    }
    debug_assert_eq!(
        paths.len(),
        paths.capacity(),
        "some futures where not added to the result"
    );

    Ok(paths)
}

/// Given an extracted package archive (`package_dir`), installs its files to
/// the `target_dir`.
///
/// Returns a [`PathsEntry`] for every file that was linked into the target
/// directory. The entries are ordered in the same order as they appear in the
/// `paths.json` file of the package.
#[instrument(skip_all, fields(package_dir = % package_dir.display()))]
pub fn link_package_sync(
    package_dir: &Path,
    target_dir: &Prefix,
    clobber_registry: Arc<Mutex<ClobberRegistry>>,
    options: InstallOptions,
) -> Result<(Vec<prefix_record::PathsEntry>, LinkType), InstallError> {
    // Determine the target prefix for linking
    let target_prefix = options
        .target_prefix
        .as_deref()
        .unwrap_or(target_dir)
        .to_str()
        .ok_or(InstallError::TargetPrefixIsNotUtf8)?
        .to_owned();

    // Reuse or read the `paths.json` and `index.json` files from the package
    // directory
    let paths_json = options.paths_json.map_or_else(
        || {
            PathsJson::from_package_directory_with_deprecated_fallback(package_dir)
                .map_err(InstallError::FailedToReadPathsJson)
        },
        Ok,
    )?;
    let index_json = options.index_json.map_or_else(
        || {
            IndexJson::from_package_directory(package_dir)
                .map_err(InstallError::FailedToReadIndexJson)
        },
        Ok,
    )?;
    let modification_time = modification_time(package_dir);

    // Error out if this is a noarch python package but the python information is
    // missing.
    if index_json.noarch.is_python() && options.python_info.is_none() {
        return Err(InstallError::MissingPythonInfo);
    }

    // Parse the `link.json` file and extract entry points from it.
    let link_json = if index_json.noarch.is_python() {
        options.link_json.flatten().map_or_else(
            || {
                LinkJson::from_package_directory(package_dir)
                    .map_or_else(
                        |e| {
                            // Its ok if the file is not present.
                            if e.kind() == ErrorKind::NotFound {
                                Ok(None)
                            } else {
                                Err(e)
                            }
                        },
                        |link_json| Ok(Some(link_json)),
                    )
                    .map_err(InstallError::FailedToReadLinkJson)
            },
            |value| Ok(Some(value)),
        )?
    } else {
        None
    };

    // Determine whether or not we can use symbolic links
    let allow_symbolic_links = options
        .allow_symbolic_links
        .unwrap_or_else(|| can_create_symlinks_sync(target_dir));
    let allow_hard_links = options
        .allow_hard_links
        .unwrap_or_else(|| can_create_hardlinks_sync(target_dir, package_dir));
    // Record the link type that will be used for this package. Hard links take
    // priority
    let link_type = if allow_hard_links {
        LinkType::HardLink
    } else {
        LinkType::Copy
    };
    let mut allow_ref_links = options
        .allow_ref_links
        .unwrap_or_else(|| can_create_reflinks_sync(target_dir, package_dir, allow_hard_links));

    // Determine the platform to use
    let platform = options
        .platform
        .or_else(Subdir::current)
        .ok_or(InstallError::UnknownHostPlatform)?;

    // compute all path renames
    let final_paths = compute_paths(&index_json, &paths_json, options.python_info.as_ref())?;

    // register all paths in the install driver path registry
    let clobber_paths = clobber_registry
        .lock()
        .unwrap()
        .register_paths(&index_json, &final_paths);

    let final_paths = final_paths.into_iter().map(|el| {
        let (entry, computed_path) = el;
        let clobber_path = clobber_paths.get(&computed_path).cloned();
        LinkPath {
            entry,
            computed_path,
            clobber_path,
        }
    });

    // Figure out all the directories that we are going to need
    let mut directories_to_construct = HashSet::new();
    let mut paths_by_directory = HashMap::new();
    for link_path in final_paths {
        let Some(entry_parent) = link_path.computed_path.parent() else {
            continue;
        };

        // Iterate over all parent directories and create them if they do not exist.
        let mut current_path = Some(entry_parent);
        while let Some(path) = current_path {
            if !path.as_os_str().is_empty() && directories_to_construct.insert(path.to_path_buf()) {
                current_path = path.parent();
            } else {
                break;
            }
        }

        // Since we store clobbers in the separate directory
        // (`__clobbers__`) now we have to create all necessary
        // directories for it as well.
        let clobber_path = link_path.clobber_path.as_ref();
        let mut current_path = clobber_path.and_then(|p| p.parent());
        while let Some(path) = current_path {
            if !path.as_os_str().is_empty() && directories_to_construct.insert(path.to_path_buf()) {
                current_path = path.parent();
            } else {
                break;
            }
        }

        // Store the path by directory so we can create them in parallel
        paths_by_directory
            .entry(entry_parent.to_path_buf())
            .or_insert_with(Vec::new)
            .push(link_path);
    }

    let mut created_directories = HashSet::new();
    let mut reflinked_files = HashMap::new();
    // Sorted by depth, so that a directory is checked before the directories in it.
    let boundary = PrefixBoundary::new(target_dir.path());
    for directory in directories_to_construct
        .into_iter()
        .sorted_by(|a, b| a.components().count().cmp(&b.components().count()))
    {
        let full_path = target_dir.path().join(&directory);

        // if we already (recursively) created the parent directory we can skip this
        if created_directories
            .iter()
            .any(|dir| directory.starts_with(dir))
        {
            continue;
        }

        // A directory that exists is kept, as long as it does not lead out of
        // the prefix.
        if check_existing_directory(&boundary, &full_path)? {
            continue;
        }

        if allow_ref_links
            && cfg!(target_os = "macos")
            && !directory.starts_with(CLOBBERS_DIR_NAME)
            && !index_json.noarch.is_python()
        {
            // reflink the whole directory if possible
            // currently this does not handle noarch packages
            match reflink_copy::reflink(package_dir.join(&directory), &full_path) {
                Ok(_) => {
                    created_directories.insert(directory.clone());
                    // remove paths that we just reflinked (everything that starts with the directory)
                    let (matching, non_matching): (HashMap<_, _>, HashMap<_, _>) =
                        paths_by_directory
                            .drain()
                            .partition(|(k, _)| k.starts_with(&directory));

                    // Store matching paths in reflinked_files
                    reflinked_files.extend(matching);
                    // Keep non-matching paths in paths_by_directory
                    paths_by_directory = non_matching;
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    check_existing_directory(&boundary, &full_path)?;
                }
                Err(_) => {
                    allow_ref_links = false;
                    match fs::create_dir(&full_path) {
                        Ok(_) => (),
                        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                            check_existing_directory(&boundary, &full_path)?;
                        }
                        Err(e) => return Err(InstallError::FailedToCreateDirectory(full_path, e)),
                    }
                }
            }
        } else {
            match fs::create_dir(&full_path) {
                Ok(_) => (),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    check_existing_directory(&boundary, &full_path)?;
                }
                Err(e) => return Err(InstallError::FailedToCreateDirectory(full_path, e)),
            }
        }
    }

    // Take care of all the reflinked files (macos only)
    //  - Add them to the paths.json
    //  - Fix any occurrences of the prefix in the files
    //  - Rename files that need clobber-renames
    let mut reflinked_paths_entries = Vec::new();
    for (parent_dir, files) in reflinked_files {
        // files that are either in the clobber map or contain a placeholder,
        // we defer to the regular linking that comes after this block
        // and re-add them to the paths_by_directory map
        for link_path in files {
            if link_path.clobber_path.is_some() || link_path.entry.prefix_placeholder.is_some() {
                paths_by_directory
                    .entry(parent_dir.clone())
                    .or_insert_with(Vec::new)
                    .push(link_path);
            } else {
                let entry = link_path.entry;
                reflinked_paths_entries.push(prefix_record::PathsEntry {
                    relative_path: entry.relative_path,
                    path_type: entry.path_type.into(),
                    no_link: entry.no_link,
                    sha256: entry.sha256,
                    size_in_bytes: entry.size_in_bytes,
                    // No placeholder, no clobbering, so these are none for sure
                    original_path: None,
                    sha256_in_prefix: None,
                    file_mode: None,
                    prefix_placeholder: None,
                });
            }
        }
    }

    // Wrap the python info in an `Arc` so we can more easily share it with async
    // tasks.
    let python_info = options.python_info;

    // Link the individual files in parallel
    let link_target_prefix = target_prefix.clone();
    let package_dir = package_dir.to_path_buf();
    let mut paths = paths_by_directory
        .into_values()
        .collect_vec()
        .into_par_iter()
        .with_min_len(100)
        .flat_map(move |entries_in_subdir| {
            let mut path_entries = Vec::with_capacity(entries_in_subdir.len());
            for link_path in entries_in_subdir {
                let entry = link_path.entry;

                let is_clobber = link_path.clobber_path.is_some();
                let link_result = link_file(
                    &entry,
                    link_path
                        .clobber_path
                        .unwrap_or(link_path.computed_path.clone()),
                    &package_dir,
                    target_dir,
                    &link_target_prefix,
                    allow_symbolic_links && !entry.no_link,
                    allow_hard_links && !entry.no_link,
                    allow_ref_links && !entry.no_link,
                    platform,
                    options.apple_codesign_behavior,
                    modification_time,
                    options.external_symlink_policy,
                );

                let result = match link_result {
                    Ok(Some(linked_file)) => linked_file,
                    Ok(None) => continue,
                    Err(e) => {
                        return vec![Err(InstallError::FailedToLink(
                            entry.relative_path.clone(),
                            e,
                        ))];
                    }
                };

                // Construct a `PathsEntry` from the result of the linking operation
                path_entries.push(Ok(prefix_record::PathsEntry {
                    relative_path: result.relative_path,
                    original_path: if is_clobber {
                        Some(link_path.computed_path)
                    } else {
                        None
                    },
                    path_type: entry.path_type.into(),
                    no_link: entry.no_link,
                    sha256: entry.sha256,
                    // Only set sha256_in_prefix if it differs from the original sha256
                    sha256_in_prefix: if entry.path_type == PathType::SoftLink
                        || entry.path_type == PathType::Directory
                        || Some(result.sha256) == entry.sha256
                    {
                        None
                    } else {
                        Some(result.sha256)
                    },
                    size_in_bytes: Some(result.file_size),
                    file_mode: match result.method {
                        LinkMethod::Patched(file_mode) => Some(file_mode),
                        _ => None,
                    },
                    prefix_placeholder: entry
                        .prefix_placeholder
                        .as_ref()
                        .map(|p| p.placeholder.clone()),
                }));
            }

            path_entries
        })
        .collect::<Result<Vec<_>, _>>()?;

    paths.extend(reflinked_paths_entries);

    // If this package is a noarch python package we also have to create entry
    // points.
    //
    // Be careful with the fact that this code is currently running in parallel with
    // the linking of individual files.
    if let Some(link_json) = link_json {
        // Parse the `link.json` file and extract entry points from it.
        let entry_points = match link_json.noarch {
            NoArchLinks::Python(entry_points) => entry_points.entry_points,
            NoArchLinks::Generic => {
                unreachable!("we only use link.json for noarch: python packages")
            }
        };

        // Get python info
        let python_info = python_info
            .clone()
            .expect("should be safe because its checked above that this contains a value");

        let target_prefix = target_prefix.clone();

        // Create entry points for each listed item. This is different between Windows
        // and unix because on Windows, two PathEntry's are created whereas on
        // Linux only one is created.
        let mut entry_point_paths = if platform.is_windows() {
            entry_points
                .into_iter()
                // .into_par_iter()
                // .with_min_len(100)
                .flat_map(move |entry_point| {
                    match create_windows_python_entry_point(
                        target_dir,
                        &target_prefix,
                        &entry_point,
                        &python_info,
                        &platform,
                    ) {
                        Ok([a, b]) => Either::Left([Ok(a), Ok(b)].into_iter()),
                        Err(e) => Either::Right(std::iter::once(Err(
                            InstallError::FailedToCreatePythonEntryPoint(e),
                        ))),
                    }
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            entry_points
                .into_iter()
                // .into_par_iter()
                // .with_min_len(100)
                .map(move |entry_point| {
                    match create_unix_python_entry_point(
                        target_dir,
                        &target_prefix,
                        &entry_point,
                        &python_info,
                    ) {
                        Ok(a) => Ok(a),
                        Err(e) => Err(InstallError::FailedToCreatePythonEntryPoint(e)),
                    }
                })
                .collect::<Result<_, _>>()?
        };

        paths.append(&mut entry_point_paths);
    };

    paths.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok((paths, link_type))
}

fn compute_paths(
    index_json: &IndexJson,
    paths_json: &PathsJson,
    python_info: Option<&PythonInfo>,
) -> Result<Vec<(rattler_conda_types::package::PathsEntry, PathBuf)>, InstallError> {
    let mut final_paths = Vec::with_capacity(paths_json.paths.len());
    for entry in &paths_json.paths {
        ensure_path_stays_inside(&entry.relative_path)?;
        let path = if index_json.noarch.is_python() {
            python_info
                .unwrap()
                .get_python_noarch_target_path(&entry.relative_path)
                .to_path_buf()
        } else {
            entry.relative_path.clone()
        };
        ensure_path_stays_inside(&path)?;

        final_paths.push((entry.clone(), path));
    }
    Ok(final_paths)
}

/// Rejects a path from `paths.json` that is not made of normal components
/// only: one that is empty, absolute, or contains `.` or `..`.
///
/// The path is joined to the package directory and to the prefix, so with a
/// `..` it could read or write outside of them. A leading `.` does not leave
/// the prefix, but `./share/x` does not compare equal to `share/x`, and
/// comparing paths is how the clobber registry keeps a package from writing
/// below a symlink that another package owns.
fn ensure_path_stays_inside(path: &Path) -> Result<(), InstallError> {
    let mut components = path.components().peekable();
    if components.peek().is_some() && components.all(|c| matches!(c, Component::Normal(_))) {
        return Ok(());
    }
    Err(InstallError::FailedToReadPathsJson(std::io::Error::new(
        ErrorKind::InvalidData,
        format!(
            "path '{}' is empty, absolute or contains a '.' or '..' component",
            path.display()
        ),
    )))
}

/// Returns whether `directory`, which a package links files into, already
/// exists. That is an error if it is a symlink that leads out of the prefix:
/// the files would end up there.
fn check_existing_directory(
    boundary: &PrefixBoundary<'_>,
    directory: &Path,
) -> Result<bool, InstallError> {
    boundary
        .check_directory(directory)
        .map_err(|e| InstallError::FailedToCreateDirectory(directory.to_path_buf(), e))
}

/// A helper function that reads the `paths.json` file from a package unless it
/// has already been provided, in which case it is returned immediately.
async fn read_paths_json(
    package_dir: &Path,
    driver: &InstallDriver,
    paths_json: Option<PathsJson>,
) -> Result<PathsJson, InstallError> {
    if let Some(paths_json) = paths_json {
        Ok(paths_json)
    } else {
        let package_dir = package_dir.to_owned();
        driver
            .run_blocking_io_task(move || {
                PathsJson::from_package_directory_with_deprecated_fallback(&package_dir)
                    .map_err(InstallError::FailedToReadPathsJson)
            })
            .await
    }
}

/// A helper function that reads the `index.json` file from a package unless it
/// has already been provided, in which case it is returned immediately.
async fn read_index_json(
    package_dir: &Path,
    driver: &InstallDriver,
    index_json: Option<IndexJson>,
) -> Result<IndexJson, InstallError> {
    if let Some(index) = index_json {
        Ok(index)
    } else {
        let package_dir = package_dir.to_owned();
        driver
            .run_blocking_io_task(move || {
                IndexJson::from_package_directory(package_dir)
                    .map_err(InstallError::FailedToReadIndexJson)
            })
            .await
    }
}

/// A helper function that reads the `link.json` file from a package unless it
/// has already been provided, in which case it is returned immediately.
async fn read_link_json(
    package_dir: &Path,
    driver: &InstallDriver,
    index_json: Option<LinkJson>,
) -> Result<Option<LinkJson>, InstallError> {
    if let Some(index) = index_json {
        Ok(Some(index))
    } else {
        let package_dir = package_dir.to_owned();
        driver
            .run_blocking_io_task(move || {
                LinkJson::from_package_directory(package_dir)
                    .map_or_else(
                        |e| {
                            // Its ok if the file is not present.
                            if e.kind() == ErrorKind::NotFound {
                                Ok(None)
                            } else {
                                Err(e)
                            }
                        },
                        |link_json| Ok(Some(link_json)),
                    )
                    .map_err(InstallError::FailedToReadLinkJson)
            })
            .await
    }
}

/// Returns true if it is possible to create symlinks in the target directory.
fn can_create_symlinks_sync(target_dir: &Prefix) -> bool {
    let uuid = uuid::Uuid::new_v4();
    let symlink_path = target_dir.path().join(format!("symtest_{uuid}"));
    #[cfg(windows)]
    let result = std::os::windows::fs::symlink_file("./", &symlink_path);
    #[cfg(unix)]
    let result = fs_err::os::unix::fs::symlink("./", &symlink_path);
    match result {
        Ok(_) => {
            if let Err(e) = fs_err::remove_file(&symlink_path) {
                tracing::warn!(
                    "failed to delete temporary file '{}': {e}",
                    symlink_path.display()
                );
            }
            true
        }
        Err(e) => {
            tracing::debug!(
                "failed to create symlink in target directory: {e}. Disabling use of symlinks."
            );
            false
        }
    }
}

/// A helper struct for a `BinaryHeap` to provides ordering to items that are
/// otherwise unordered.
struct OrderWrapper<T> {
    index: usize,
    data: T,
}

impl<T> PartialEq for OrderWrapper<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<T> Eq for OrderWrapper<T> {}

impl<T> PartialOrd for OrderWrapper<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for OrderWrapper<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap is a max heap, so compare backwards here.
        other.index.cmp(&self.index)
    }
}

/// Returns true if it is possible to create symlinks in the target directory.
async fn can_create_symlinks(target_dir: &Prefix) -> bool {
    let uuid = uuid::Uuid::new_v4();
    let symlink_path = target_dir.path().join(format!("symtest_{uuid}"));
    #[cfg(windows)]
    let result = tokio_fs::symlink_file("./", &symlink_path).await;
    #[cfg(unix)]
    let result = tokio_fs::symlink("./", &symlink_path).await;
    match result {
        Ok(_) => {
            if let Err(e) = tokio_fs::remove_file(&symlink_path).await {
                tracing::warn!(
                    "failed to delete temporary file '{}': {e}",
                    symlink_path.display()
                );
            }
            true
        }
        Err(e) => {
            tracing::debug!(
                "failed to create symlink in target directory: {e}. Disabling use of symlinks."
            );
            false
        }
    }
}

/// Returns true if it is possible to create hard links from the target
/// directory to the package cache directory.
async fn can_create_hardlinks(target_dir: &Prefix, package_dir: &Path) -> bool {
    paths_have_same_filesystem(target_dir, package_dir).await
}

/// Returns true if it is possible to create hard links from the target
/// directory to the package cache directory.
fn can_create_hardlinks_sync(target_dir: &Prefix, package_dir: &Path) -> bool {
    paths_have_same_filesystem_sync(target_dir.path(), package_dir)
}

/// Returns true if it is possible to create reflinks (copy-on-write clones)
/// from the package cache directory to the target directory.
///
/// [`reflink_copy::check_reflink_support`] only returns a definitive answer on
/// Windows; on all other platforms it returns `Unknown`. Guessing wrong is
/// expensive: every failed reflink attempt creates the destination file,
/// issues the clone ioctl, and removes the destination again before falling
/// back to a hard link or copy. To avoid paying that cost for every file we
/// probe reflink support once per filesystem and cache the result for the
/// lifetime of the process.
fn can_create_reflinks_sync(target_dir: &Prefix, package_dir: &Path, fallback: bool) -> bool {
    match reflink_copy::check_reflink_support(package_dir, target_dir.path()) {
        Ok(reflink_copy::ReflinkSupport::Supported) => true,
        Ok(reflink_copy::ReflinkSupport::NotSupported) | Err(_) => false,
        Ok(reflink_copy::ReflinkSupport::Unknown) => {
            probe_reflink_support(target_dir.path(), package_dir, fallback)
        }
    }
}

/// Determines whether reflinks work between the two paths by performing a
/// trial reflink in the target directory. The result is cached per device so
/// the probe runs at most once per filesystem.
#[cfg(unix)]
fn probe_reflink_support(target_dir: &Path, package_dir: &Path, _fallback: bool) -> bool {
    use std::os::unix::fs::MetadataExt;

    static REFLINK_SUPPORT_CACHE: OnceLock<Mutex<HashMap<u64, bool>>> = OnceLock::new();

    let (Ok(target_meta), Ok(package_meta)) = (
        std::fs::metadata(target_dir),
        std::fs::metadata(package_dir),
    ) else {
        return false;
    };

    // Reflinks cannot cross filesystem boundaries.
    if target_meta.dev() != package_meta.dev() {
        return false;
    }

    let mut cache = REFLINK_SUPPORT_CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap();
    if let Some(&supported) = cache.get(&target_meta.dev()) {
        return supported;
    }

    // Probe by reflinking a small file inside a temporary directory in the
    // target directory. Since the package directory resides on the same
    // filesystem the result also holds for cache-to-prefix reflinks. The
    // temporary directory is removed again when it goes out of scope, even if
    // the probe fails halfway through.
    let supported = tempfile::Builder::new()
        .prefix(".refprobe-")
        .tempdir_in(target_dir)
        .is_ok_and(|probe_dir| {
            let probe_src = probe_dir.path().join("src");
            let probe_dst = probe_dir.path().join("dst");
            std::fs::write(&probe_src, b"reflink probe").is_ok()
                && reflink_copy::reflink(&probe_src, &probe_dst).is_ok()
        });

    if !supported {
        tracing::debug!(
            "filesystem of '{}' does not support reflinks, disabling reflink usage",
            target_dir.display()
        );
    }

    cache.insert(target_meta.dev(), supported);
    supported
}

/// On platforms where we cannot cheaply identify the filesystem we keep the
/// previous heuristic.
#[cfg(not(unix))]
fn probe_reflink_support(_target_dir: &Path, _package_dir: &Path, fallback: bool) -> bool {
    fallback
}

/// Returns true if two paths share the same filesystem
#[cfg(unix)]
async fn paths_have_same_filesystem(a: &Prefix, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match tokio::join!(tokio_fs::metadata(a.path()), tokio_fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

/// Returns true if two paths share the same filesystem
#[cfg(unix)]
fn paths_have_same_filesystem_sync(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let a = std::fs::metadata(a);
    let b = std::fs::metadata(b);
    match (a, b) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

/// Returns true if two paths share the same filesystem
#[cfg(not(unix))]
async fn paths_have_same_filesystem(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a.components().next() == b.components().next(),
        _ => false,
    }
}

/// Returns true if two paths share the same filesystem
#[cfg(not(unix))]
fn paths_have_same_filesystem_sync(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a.components().next() == b.components().next(),
        _ => false,
    }
}

#[cfg(test)]
mod test {
    use std::{collections::HashSet, env::temp_dir, path::Path, process::Command, str::FromStr};

    use crate::{
        get_test_data_dir,
        install::{InstallDriver, InstallOptions, Prefix, PythonInfo, link_package},
        package_cache::PackageCache,
    };
    use futures::{StreamExt, stream};
    use rattler_conda_types::{
        ExplicitEnvironmentSpec, Subdir, Version, package::CondaArchiveIdentifier,
    };
    use rattler_lock::LockFile;
    use rattler_networking::LazyClient;
    use tempfile::tempdir;
    use url::Url;

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_explicit_lock() {
        // Load a prepared explicit environment file for the current platform.
        let current_platform = Subdir::current().expect("host platform");
        let explicit_env_path =
            get_test_data_dir().join(format!("python/explicit-env-{current_platform}.txt"));
        let env = ExplicitEnvironmentSpec::from_path(&explicit_env_path).unwrap();

        assert_eq!(
            env.platform,
            Some(current_platform),
            "the platform for which the explicit lock file was created does not match the current platform"
        );

        test_install_python(
            env.packages.into_iter().map(|p| p.url),
            "explicit",
            current_platform,
        )
        .await;
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    pub async fn test_conda_lock() {
        // Load a prepared explicit environment file for the current platform.
        let lock_path = get_test_data_dir().join("conda-lock/v4/python-lock.yml");
        let lock = LockFile::from_path(&lock_path).unwrap();

        let current_platform = Subdir::current().expect("host platform");
        let lock_env = lock
            .default_environment()
            .expect("no default environment in lock file");

        let packages_platform = lock.platform(current_platform.as_str()).unwrap();
        let Some(packages) = lock_env.packages(packages_platform) else {
            panic!(
                "the platform for which the explicit lock file was created does not match the current platform"
            )
        };

        test_install_python(
            packages.filter_map(|p| p.as_conda()?.location().as_url().cloned()),
            "conda-lock",
            current_platform,
        )
        .await;
    }

    pub async fn test_install_python(
        urls: impl Iterator<Item = Url>,
        cache_name: &str,
        platform: Subdir,
    ) {
        // Open a package cache in the systems temporary directory with a specific name.
        // This allows us to reuse a package cache across multiple invocations
        // of this test. Useful if you're debugging.
        let package_cache = PackageCache::new(temp_dir().join("rattler").join(cache_name));

        // Create an HTTP client we can use to download packages
        let client = LazyClient::default();

        // Specify python version
        let python_version =
            PythonInfo::from_version(&Version::from_str("3.11.0").unwrap(), None, platform)
                .unwrap();

        // Download and install each layer into an environment.
        let install_driver = InstallDriver::default();
        let target_dir = tempdir().unwrap();
        let prefix_path = Prefix::create(target_dir.path()).unwrap();
        stream::iter(urls)
            .for_each_concurrent(Some(50), |package_url| {
                let client = client.clone();
                let package_cache = &package_cache;
                let install_driver = &install_driver;
                let python_version = &python_version;
                let prefix_path = prefix_path.clone();
                async move {
                    // Populate the cache
                    let package_info = CondaArchiveIdentifier::try_from_url(&package_url).unwrap();
                    let package_cache_lock = package_cache
                        .get_or_fetch_from_url(
                            package_info,
                            package_url.clone(),
                            client.clone(),
                            None,
                            None,
                        )
                        .await
                        .unwrap();

                    // Install the package to the prefix
                    link_package(
                        package_cache_lock.path(),
                        &prefix_path,
                        install_driver,
                        InstallOptions {
                            python_info: Some(python_version.clone()),
                            ..InstallOptions::default()
                        },
                    )
                    .await
                    .unwrap();
                }
            })
            .await;

        // Run the python command and validate the version it outputs
        let python_path = if Subdir::current().expect("host platform").is_windows() {
            "python.exe"
        } else {
            "bin/python"
        };
        let python_version = Command::new(target_dir.path().join(python_path))
            .arg("--version")
            .output()
            .unwrap();

        assert!(python_version.status.success());
        assert_eq!(
            String::from_utf8_lossy(&python_version.stdout).trim(),
            "Python 3.11.0"
        );
    }

    #[tracing_test::traced_test]
    #[tokio::test]
    async fn test_prefix_paths() {
        let environment_dir = tempfile::TempDir::new().unwrap();
        let package_dir = tempfile::TempDir::new().unwrap();

        let package_path = tools::download_and_cache_file_async(
            "https://conda.anaconda.org/conda-forge/win-64/ruff-0.0.171-py310h298983d_0.conda"
                .parse()
                .unwrap(),
            "25c755b97189ee066576b4ae3999d5e7ff4406d236b984742194e63941838dcd",
        )
        .await
        .unwrap();

        // Create package cache
        rattler_package_streaming::fs::extract(&package_path, package_dir.path()).unwrap();

        let install_driver = InstallDriver::default();

        // Link the package
        let paths = link_package(
            package_dir.path(),
            &Prefix::create(environment_dir.path()).unwrap(),
            &install_driver,
            InstallOptions::default(),
        )
        .await
        .unwrap();

        insta::assert_yaml_snapshot!(paths);
    }

    /// A raw wheel script must use the target interpreter, not retain `#!python`.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_wheel_raw_script_uses_environment_python() {
        use rattler_conda_types::{NoArchType, PackageRecord};
        use std::{fs, os::unix::fs::PermissionsExt};

        let root = tempdir().unwrap();
        let record = PackageRecord {
            noarch: NoArchType::python(),
            subdir: "noarch".into(),
            ..PackageRecord::new(
                "script-probe".parse().unwrap(),
                "1.0".parse::<Version>().unwrap(),
                "py3_none_any_0".parse().unwrap(),
            )
        };
        let cached = PackageCache::new(root.path().join("cache"))
            .get_or_fetch_from_path(
                &get_test_data_dir().join("wheels/script_probe-1.0-py3-none-any.whl"),
                Some(&record),
                None,
            )
            .await
            .unwrap();
        let cached_script = cached.path().join("python-scripts/script-probe");
        let original = fs::read(&cached_script).unwrap();
        let original_mode = cached_script.metadata().unwrap().permissions().mode();
        crate::validation::validate_package_directory(
            cached.path(),
            crate::validation::ValidationMode::Full,
        )
        .unwrap();
        let python_info = PythonInfo::from_version(
            &"3.12.0".parse::<Version>().unwrap(),
            None,
            Subdir::current().unwrap(),
        )
        .unwrap();

        for name in [
            "env-one".to_owned(),
            "env with spaces".to_owned(),
            format!("{0}/{0}/{0}", "long-prefix".repeat(16)),
        ] {
            let target = root.path().join(name);
            let prefix = Prefix::create(&target).unwrap();
            // Conversion cannot know the target Python minor version; conda's
            // Python packages provide an unversioned interpreter in bin/python.
            let python = target.join("bin/python");
            fs::create_dir_all(python.parent().unwrap()).unwrap();
            // Use a native executable as an interpreter stand-in: macOS does
            // not support another shebang script as a shebang interpreter.
            // echo prints the script path handed to it by the kernel/wrapper.
            std::os::unix::fs::symlink("/bin/echo", &python).unwrap();

            link_package(
                cached.path(),
                &prefix,
                &InstallDriver::default(),
                InstallOptions {
                    python_info: Some(python_info.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

            for script_name in ["script-probe", "script-probe-gui"] {
                let script = target.join("bin").join(script_name);
                assert!(script.is_file());
                assert_ne!(script.metadata().unwrap().permissions().mode() & 0o111, 0);
                let output = Command::new(&script)
                    .current_dir(root.path())
                    .output()
                    .expect("raw wheel script should execute using the environment's Python");
                assert!(output.status.success(), "{output:?}");
                assert_eq!(
                    String::from_utf8(output.stdout).unwrap(),
                    format!("{}\n", script.display())
                );
            }
            assert_eq!(fs::read(&cached_script).unwrap(), original);
            assert_eq!(
                cached_script.metadata().unwrap().permissions().mode(),
                original_mode
            );
        }
    }

    /// `link_package_sync` runs the per-file linking in parallel via rayon,
    /// so its result must be sorted by `relative_path` before returning to
    /// produce reproducible `conda-meta/<package>.json` files.
    #[tracing_test::traced_test]
    #[tokio::test]
    async fn test_link_package_sync_sorts_paths() {
        let environment_dir = tempfile::TempDir::new().unwrap();
        let package_dir = tempfile::TempDir::new().unwrap();

        let package_path = tools::download_and_cache_file_async(
            "https://conda.anaconda.org/conda-forge/win-64/ruff-0.0.171-py310h298983d_0.conda"
                .parse()
                .unwrap(),
            "25c755b97189ee066576b4ae3999d5e7ff4406d236b984742194e63941838dcd",
        )
        .await
        .unwrap();
        rattler_package_streaming::fs::extract(&package_path, package_dir.path()).unwrap();

        let install_driver = InstallDriver::default();
        let prefix = Prefix::create(environment_dir.path()).unwrap();

        let (paths, _link_type) = crate::install::link_package_sync(
            package_dir.path(),
            &prefix,
            install_driver.clobber_registry.clone(),
            InstallOptions::default(),
        )
        .unwrap();

        // The package must contain entries in more than one directory, otherwise
        // the sort guarantee is trivial and we are not actually exercising the
        // multi-directory ordering that the fix addresses.
        let distinct_parents: HashSet<_> = paths
            .iter()
            .filter_map(|entry| entry.relative_path.parent().map(Path::to_path_buf))
            .collect();
        assert!(
            distinct_parents.len() > 1,
            "test package must span multiple directories to exercise sort ordering"
        );

        for window in paths.windows(2) {
            assert!(
                window[0].relative_path <= window[1].relative_path,
                "link_package_sync must return entries sorted by relative_path: {:?} > {:?}",
                window[0].relative_path,
                window[1].relative_path,
            );
        }
    }

    /// Softlinks must never record `sha256_in_prefix` in `conda-meta` records,
    /// ensuring deterministic prefix records across different link methods
    /// (e.g. APFS directory reflinks vs per-file linking; see #2966).
    #[tracing_test::traced_test]
    #[tokio::test]
    async fn test_softlink_sha256_in_prefix_is_none() {
        use rattler_conda_types::package::{
            FileMode, IndexJson, PathType, PathsEntry, PathsJson, PrefixPlaceholder,
        };
        use std::path::PathBuf;

        let temp_dir = tempdir().unwrap();
        let package_dir = temp_dir.path().join("pkg");
        fs_err::create_dir_all(&package_dir).unwrap();
        fs_err::write(package_dir.join("link.txt"), "target content").unwrap();
        fs_err::write(
            package_dir.join("patched.txt"),
            "prefix = '/placeholder/path'\n",
        )
        .unwrap();

        let index_json: IndexJson = serde_json::from_str(
            r#"{"name": "test-pkg", "version": "1.0.0", "build": "0", "build_number": 0}"#,
        )
        .unwrap();

        // Even though the original hash differs from the linked file, softlinks
        // must never have sha256_in_prefix recorded in prefix records.
        // Files patched with prefix placeholders SHOULD record sha256_in_prefix.
        let paths_json = PathsJson {
            paths: vec![
                PathsEntry {
                    relative_path: PathBuf::from("link.txt"),
                    no_link: false,
                    path_type: PathType::SoftLink,
                    prefix_placeholder: None,
                    sha256: Some(
                        rattler_digest::parse_digest_from_hex::<rattler_digest::Sha256>(
                            "1111111111111111111111111111111111111111111111111111111111111111",
                        )
                        .unwrap(),
                    ),
                    size_in_bytes: Some(14),
                },
                PathsEntry {
                    relative_path: PathBuf::from("patched.txt"),
                    no_link: false,
                    path_type: PathType::HardLink,
                    prefix_placeholder: Some(PrefixPlaceholder {
                        file_mode: FileMode::Text,
                        placeholder: "/placeholder/path".to_string(),
                        experimental_offsets: None,
                    }),
                    sha256: Some(
                        rattler_digest::parse_digest_from_hex::<rattler_digest::Sha256>(
                            "2222222222222222222222222222222222222222222222222222222222222222",
                        )
                        .unwrap(),
                    ),
                    size_in_bytes: Some(30),
                },
            ],
            paths_version: 1,
        };

        let install_options = InstallOptions {
            index_json: Some(index_json),
            paths_json: Some(paths_json),
            allow_symbolic_links: Some(false),
            ..InstallOptions::default()
        };

        let install_driver = InstallDriver::default();

        // 1. Test async link_package
        let target_dir_async = tempdir().unwrap();
        let prefix_async = Prefix::create(target_dir_async.path()).unwrap();
        let paths_async = link_package(
            &package_dir,
            &prefix_async,
            &install_driver,
            install_options.clone(),
        )
        .await
        .unwrap();

        let softlink_async = paths_async
            .iter()
            .find(|p| p.path_type == rattler_conda_types::prefix_record::PathType::SoftLink)
            .expect("expected softlink entry in async link");
        assert_eq!(softlink_async.sha256_in_prefix, None);

        let patched_async = paths_async
            .iter()
            .find(|p| p.path_type == rattler_conda_types::prefix_record::PathType::HardLink)
            .expect("expected patched entry in async link");
        assert!(patched_async.sha256_in_prefix.is_some());

        // 2. Test sync link_package_sync
        let target_dir_sync = tempdir().unwrap();
        let prefix_sync = Prefix::create(target_dir_sync.path()).unwrap();
        let (paths_sync, _link_type) = crate::install::link_package_sync(
            &package_dir,
            &prefix_sync,
            install_driver.clobber_registry.clone(),
            install_options,
        )
        .unwrap();

        let softlink_sync = paths_sync
            .iter()
            .find(|p| p.path_type == rattler_conda_types::prefix_record::PathType::SoftLink)
            .expect("expected softlink entry in sync link");
        assert_eq!(softlink_sync.sha256_in_prefix, None);

        let patched_sync = paths_sync
            .iter()
            .find(|p| p.path_type == rattler_conda_types::prefix_record::PathType::HardLink)
            .expect("expected patched entry in sync link");
        assert!(patched_sync.sha256_in_prefix.is_some());
    }

    /// A `paths.json` entry with a `..` component must not be linked outside
    /// of the prefix.
    #[tokio::test]
    async fn test_paths_json_entry_with_parent_dir_is_rejected() {
        use rattler_conda_types::package::{IndexJson, PathType, PathsEntry, PathsJson};
        use std::path::PathBuf;

        let temp_dir = tempdir().unwrap();
        let package_dir = temp_dir.path().join("pkg");
        fs_err::create_dir_all(&package_dir).unwrap();
        fs_err::write(temp_dir.path().join("escaped.txt"), "outside").unwrap();
        let target_dir = temp_dir.path().join("envs").join("prefix");
        let escaped = temp_dir.path().join("envs").join("escaped.txt");

        let index_json: IndexJson = serde_json::from_str(
            r#"{"name": "test-pkg", "version": "1.0.0", "build": "0", "build_number": 0}"#,
        )
        .unwrap();
        let paths_json = PathsJson {
            paths: vec![PathsEntry {
                relative_path: PathBuf::from("../escaped.txt"),
                no_link: false,
                path_type: PathType::HardLink,
                prefix_placeholder: None,
                sha256: None,
                size_in_bytes: None,
            }],
            paths_version: 1,
        };
        let install_options = InstallOptions {
            index_json: Some(index_json),
            paths_json: Some(paths_json),
            ..InstallOptions::default()
        };
        let install_driver = InstallDriver::default();
        let prefix = Prefix::create(&target_dir).unwrap();

        let result = link_package(
            &package_dir,
            &prefix,
            &install_driver,
            install_options.clone(),
        )
        .await;
        assert!(result.is_err());
        assert!(!escaped.exists());

        let result = crate::install::link_package_sync(
            &package_dir,
            &prefix,
            install_driver.clobber_registry.clone(),
            install_options,
        );
        assert!(result.is_err());
        assert!(!escaped.exists());
    }

    /// A package must not be able to write outside of the prefix through a
    /// symlink that is in the prefix. The tests create symlinks, which needs
    /// `std::os::unix`.
    #[cfg(unix)]
    mod stays_inside_prefix {
        use std::{
            os::unix::fs::symlink,
            path::{Path, PathBuf},
            str::FromStr,
        };

        use rattler_conda_types::{
            Subdir, Version,
            package::{
                FileMode, IndexJson, LinkJson, PathType, PathsEntry, PathsJson, PrefixPlaceholder,
            },
        };
        use tempfile::{TempDir, tempdir};

        use crate::install::{
            InstallDriver, InstallError, InstallOptions, Prefix, PythonInfo, link_package,
            link_package_sync,
        };

        /// A package directory together with the options to link it.
        struct TestPackage {
            dir: PathBuf,
            options: InstallOptions,
        }

        impl TestPackage {
            const CONTENT: &str = "from the package";

            /// Creates a package called `name` in `root`, with the given
            /// `(path, path_type)` entries in its `paths.json`. The files
            /// themselves still have to be added to `dir`.
            fn new(root: &Path, name: &str, paths: &[(&str, PathType)]) -> Self {
                let dir = root.join(name);
                fs_err::create_dir(&dir).unwrap();
                let index_json: IndexJson = serde_json::from_value(serde_json::json!({
                    "name": name, "version": "1.0.0", "build": "0", "build_number": 0,
                }))
                .unwrap();
                // Not deserialized, because that rejects some of the paths that
                // the installer has to reject as well.
                let paths = paths
                    .iter()
                    .map(|&(path, path_type)| PathsEntry {
                        relative_path: PathBuf::from(path),
                        no_link: false,
                        path_type,
                        prefix_placeholder: None,
                        sha256: None,
                        size_in_bytes: None,
                    })
                    .collect();
                let options = InstallOptions {
                    index_json: Some(index_json),
                    paths_json: Some(PathsJson {
                        paths,
                        paths_version: 1,
                    }),
                    ..InstallOptions::default()
                };
                Self { dir, options }
            }

            /// Creates a package with one regular file. `path` is what
            /// `paths.json` says, `file` is where the file is in the package.
            fn with_file(root: &Path, path: &str, file: &str) -> Self {
                let package = Self::new(root, "pkg", &[(path, PathType::HardLink)]);
                let file = package.dir.join(file);
                fs_err::create_dir_all(file.parent().unwrap()).unwrap();
                fs_err::write(file, Self::CONTENT).unwrap();
                package
            }

            /// Links the package with `link_package` or `link_package_sync`.
            async fn link(
                &self,
                prefix: &Prefix,
                driver: &InstallDriver,
                sync: bool,
            ) -> Result<(), InstallError> {
                if sync {
                    link_package_sync(
                        &self.dir,
                        prefix,
                        driver.clobber_registry.clone(),
                        self.options.clone(),
                    )
                    .map(drop)
                } else {
                    link_package(&self.dir, prefix, driver, self.options.clone())
                        .await
                        .map(drop)
                }
            }
        }

        /// A prefix, and next to it a directory that nothing may write to.
        struct Environment {
            root: TempDir,
            prefix: Prefix,
            outside: PathBuf,
        }

        impl Environment {
            const OUTSIDE_CONTENT: &str = "outside of the prefix";

            fn new() -> Self {
                let root = tempdir().unwrap();
                let prefix = Prefix::create(root.path().join("prefix")).unwrap();
                let outside = root.path().join("outside");
                fs_err::create_dir(&outside).unwrap();
                fs_err::write(outside.join(".bashrc"), Self::OUTSIDE_CONTENT).unwrap();
                Self {
                    root,
                    prefix,
                    outside,
                }
            }

            /// Creates the symlink `<prefix>/<path>` that points to `target`.
            fn symlink_in_prefix(&self, path: &str, target: impl AsRef<Path>) -> PathBuf {
                let link = self.prefix.path().join(path);
                fs_err::create_dir_all(link.parent().unwrap()).unwrap();
                symlink(target, &link).unwrap();
                link
            }

            fn assert_outside_untouched(&self) {
                let files: Vec<_> = fs_err::read_dir(&self.outside)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name())
                    .collect();
                assert_eq!(files, [".bashrc"]);
                assert_eq!(
                    fs_err::read_to_string(self.outside.join(".bashrc")).unwrap(),
                    Self::OUTSIDE_CONTENT
                );
            }
        }

        /// `..` is not the only component that gets a path past the clobber
        /// registry: `./share/esc/x` is not recognized as a path below the
        /// symlink `share/esc` either.
        #[tokio::test]
        async fn test_paths_json_entry_with_special_component_is_rejected() {
            for path in [
                "../outside/.bashrc",
                "share/../../outside/.bashrc",
                "./share/esc/.bashrc",
                "/share/esc/.bashrc",
                "",
            ] {
                for sync in [false, true] {
                    let env = Environment::new();
                    env.symlink_in_prefix("share/esc", &env.outside);
                    let package =
                        TestPackage::with_file(env.root.path(), path, "share/esc/.bashrc");

                    let result = package
                        .link(&env.prefix, &InstallDriver::default(), sync)
                        .await;
                    assert!(
                        matches!(result, Err(InstallError::FailedToReadPathsJson(_))),
                        "'{path}' (sync: {sync}) resulted in {result:?}"
                    );
                    env.assert_outside_untouched();
                }
            }
        }

        /// A directory in the prefix that is a symlink to somewhere else, and
        /// that the clobber registry does not know about.
        #[tokio::test]
        async fn test_link_does_not_follow_directory_symlink_out_of_prefix() {
            for symlink_path in ["share/esc", "share"] {
                for sync in [false, true] {
                    let env = Environment::new();
                    let link = env.symlink_in_prefix(symlink_path, &env.outside);
                    let package = TestPackage::with_file(
                        env.root.path(),
                        "share/esc/.bashrc",
                        "share/esc/.bashrc",
                    );

                    match package
                        .link(&env.prefix, &InstallDriver::default(), sync)
                        .await
                    {
                        Err(InstallError::FailedToCreateDirectory(path, _)) => {
                            assert_eq!(path, link);
                        }
                        result => panic!(
                            "symlink at '{symlink_path}' (sync: {sync}) resulted in {result:?}"
                        ),
                    }
                    env.assert_outside_untouched();
                }
            }
        }

        /// The clobber registry knows that the first package owns `share/esc`,
        /// but on a case-insensitive file system `share/ESC` is the same symlink.
        #[tokio::test]
        async fn test_link_does_not_follow_symlink_of_other_package_with_different_case() {
            for sync in [false, true] {
                let env = Environment::new();
                if !env.prefix.path().join("CONDA-META").exists() {
                    // The file system is case-sensitive.
                    return;
                }
                let driver = InstallDriver::default();

                let first = TestPackage::new(
                    env.root.path(),
                    "first",
                    &[("share/esc", PathType::SoftLink)],
                );
                fs_err::create_dir(first.dir.join("share")).unwrap();
                symlink(&env.outside, first.dir.join("share/esc")).unwrap();
                first.link(&env.prefix, &driver, sync).await.unwrap();

                let second = TestPackage::new(
                    env.root.path(),
                    "second",
                    &[("share/ESC/.bashrc", PathType::HardLink)],
                );
                fs_err::create_dir_all(second.dir.join("share/ESC")).unwrap();
                fs_err::write(second.dir.join("share/ESC/.bashrc"), TestPackage::CONTENT).unwrap();

                let result = second.link(&env.prefix, &driver, sync).await;
                assert!(
                    matches!(result, Err(InstallError::FailedToCreateDirectory(..))),
                    "sync: {sync} resulted in {result:?}"
                );
                env.assert_outside_untouched();
            }
        }

        /// A symlink to a directory that does not exist is not a place to
        /// create that directory.
        #[tokio::test]
        async fn test_link_does_not_follow_dangling_directory_symlink() {
            for sync in [false, true] {
                let env = Environment::new();
                let missing = env.root.path().join("missing");
                env.symlink_in_prefix("share/esc", &missing);
                let package = TestPackage::with_file(
                    env.root.path(),
                    "share/esc/.bashrc",
                    "share/esc/.bashrc",
                );

                let result = package
                    .link(&env.prefix, &InstallDriver::default(), sync)
                    .await;
                assert!(
                    matches!(result, Err(InstallError::FailedToCreateDirectory(..))),
                    "sync: {sync} resulted in {result:?}"
                );
                assert!(!missing.exists());
                env.assert_outside_untouched();
            }
        }

        /// Symlinks that stay inside the prefix keep working: `lib64 -> lib`,
        /// and a prefix that is itself reached through a symlink.
        #[tokio::test]
        async fn test_link_follows_directory_symlink_inside_prefix() {
            for sync in [false, true] {
                let root = tempdir().unwrap();
                let real_prefix = root.path().join("real-prefix");
                fs_err::create_dir_all(real_prefix.join("lib")).unwrap();
                symlink(&real_prefix, root.path().join("prefix")).unwrap();
                let prefix = Prefix::create(root.path().join("prefix")).unwrap();
                symlink("lib", prefix.path().join("lib64")).unwrap();
                let package =
                    TestPackage::with_file(root.path(), "lib64/sub/file", "lib64/sub/file");

                package
                    .link(&prefix, &InstallDriver::default(), sync)
                    .await
                    .unwrap();
                assert_eq!(
                    fs_err::read_to_string(real_prefix.join("lib/sub/file")).unwrap(),
                    TestPackage::CONTENT
                );
            }
        }

        /// Copying a file must replace a symlink at the destination, not write
        /// to the file that the symlink points to. The same goes for a file in
        /// which the prefix is replaced, which is written and not copied.
        #[tokio::test]
        async fn test_copy_replaces_symlink_at_destination() {
            for prefix_placeholder in [false, true] {
                for sync in [false, true] {
                    let env = Environment::new();
                    let destination =
                        env.symlink_in_prefix("share/file", env.outside.join(".bashrc"));
                    let mut package =
                        TestPackage::with_file(env.root.path(), "share/file", "share/file");
                    package.options.allow_hard_links = Some(false);
                    package.options.allow_ref_links = Some(false);
                    if prefix_placeholder {
                        let paths_json = package.options.paths_json.as_mut().unwrap();
                        paths_json.paths[0].prefix_placeholder = Some(PrefixPlaceholder {
                            file_mode: FileMode::Text,
                            placeholder: "/placeholder".to_string(),
                            experimental_offsets: None,
                        });
                    }

                    package
                        .link(&env.prefix, &InstallDriver::default(), sync)
                        .await
                        .unwrap();
                    assert!(destination.symlink_metadata().unwrap().is_file());
                    assert_eq!(
                        fs_err::read_to_string(&destination).unwrap(),
                        TestPackage::CONTENT
                    );
                    env.assert_outside_untouched();
                }
            }
        }

        /// The entry points of a noarch python package are not in `paths.json`,
        /// and so the clobber registry does not see them.
        #[tokio::test]
        async fn test_entry_point_does_not_follow_symlink_out_of_prefix() {
            for symlink_is_directory in [false, true] {
                for sync in [false, true] {
                    let env = Environment::new();
                    if symlink_is_directory {
                        env.symlink_in_prefix("bin", &env.outside);
                    } else {
                        env.symlink_in_prefix("bin/tool", env.outside.join(".bashrc"));
                    }

                    let mut package = TestPackage::new(env.root.path(), "pkg", &[]);
                    package.options.index_json = Some(
                        serde_json::from_value(serde_json::json!({
                            "name": "pkg", "version": "1.0.0", "build": "0", "build_number": 0,
                            "noarch": "python",
                        }))
                        .unwrap(),
                    );
                    let link_json: LinkJson = serde_json::from_value(serde_json::json!({
                        "noarch": {"type": "python", "entry_points": ["tool = module:function"]},
                        "package_metadata_version": 1,
                    }))
                    .unwrap();
                    package.options.link_json = Some(Some(link_json));
                    package.options.platform = Some(Subdir::Linux64);
                    package.options.python_info = Some(
                        PythonInfo::from_version(
                            &Version::from_str("3.13.0").unwrap(),
                            None,
                            Subdir::Linux64,
                        )
                        .unwrap(),
                    );

                    let result = package
                        .link(&env.prefix, &InstallDriver::default(), sync)
                        .await;
                    if symlink_is_directory {
                        assert!(
                            matches!(result, Err(InstallError::FailedToCreatePythonEntryPoint(_))),
                            "sync: {sync} resulted in {result:?}"
                        );
                    } else {
                        result.unwrap();
                        let tool = env.prefix.path().join("bin/tool");
                        assert!(tool.symlink_metadata().unwrap().is_file());
                    }
                    env.assert_outside_untouched();
                }
            }
        }
    }
}
