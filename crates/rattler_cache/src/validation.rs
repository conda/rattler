//! Functionality to validate the contents of a Conda package.
//!
//! Almost all Conda packages contain a file `info/paths.json` that describes
//! all the files the package contains. The [`validate_package_directory`]
//! function validates that a directory containing an extracted Conda package
//! archive actually contains the files as described by the `paths.json` file.
//!
//! Very old Conda packages do not contain a `paths.json` file. These packages
//! contain a (deprecated) `files` file as well as optionally a `has_prefix` and
//! some other files. If the `paths.json` file is missing these deprecated files
//! are used instead to reconstruct a [`PathsJson`] object. See
//! [`PathsJson::from_deprecated_package_directory`] for more information.

use std::{
    io::{BufReader, ErrorKind},
    path::{Path, PathBuf},
};

use rattler_conda_types::package::{
    IndexJson, InvalidPackageRelativePath, PackageFile, PathType, PathsEntry, PathsJson,
};
use rattler_digest::{HashingWriter, Sha256};
use rattler_package_streaming::wheel::{CONVERSION_VERSION, WheelJson};
use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
use rayon::prelude::IndexedParallelIterator;

/// The mode in which the validation should be performed.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Default, Hash)]
pub enum ValidationMode {
    /// Only check if the package directory exists and contains a valid index.json.
    /// Does not validate individual files or paths.json. This is the fastest validation
    /// mode but provides minimal guarantees about package integrity.
    #[default]
    Skip,

    /// Only check if the files exists. Do not check if the hashes match.
    Fast,

    /// Check if the files exists and the content matches the hashes.
    Full,
}

/// An error that is returned by [`validate_package_directory`] if the contents
/// of the directory seems to be corrupted.
#[derive(Debug, thiserror::Error)]
pub enum PackageValidationError {
    /// Neither a `paths.json` file nor a deprecated `files` file was found.
    #[error("neither a 'paths.json' or a deprecated 'files' file was found")]
    MetadataMissing,

    /// An error occurred while reading the `paths.json` file.
    #[error("failed to read 'paths.json' file")]
    ReadPathsJsonError(#[source] std::io::Error),

    /// An error occurred while reading the deprecated `files` file.
    #[error("failed to read validation data from deprecated files")]
    ReadDeprecatedPathsJsonError(#[source] std::io::Error),

    /// The path seems to be corrupted.
    #[error("the path '{0}' seems to be corrupted")]
    CorruptedEntry(PathBuf, #[source] PackageEntryValidationError),

    /// An error occurred while reading the `index.json` file.
    #[error("failed to read 'index.json'")]
    ReadIndexJsonError(#[source] std::io::Error),

    /// The `wheel.json` file could not be read.
    #[error("failed to read 'wheel.json'")]
    ReadWheelJsonError(#[source] std::io::Error),

    /// The cached wheel layout was produced by a different converter version.
    #[error(
        "the package was converted from a wheel with conversion version {found}, expected {expected}"
    )]
    OutdatedWheelConversion {
        /// The version recorded in `wheel.json`.
        found: u64,
        /// The version this build of rattler writes.
        expected: u64,
    },
}

/// An error that indicates that a specific file in a package archive directory
/// seems to be corrupted.
#[derive(Debug, thiserror::Error)]
pub enum PackageEntryValidationError {
    /// The package path cannot be used on the local filesystem.
    #[error(transparent)]
    InvalidPackagePath(#[from] InvalidPackageRelativePath),

    /// An error occurred while reading the metadata of the file.
    #[error("failed to retrieve file metadata'")]
    GetMetadataFailed(#[source] std::io::Error),

    /// The file does not exist.
    #[error("the file does not exist")]
    NotFound,

    /// The file is not a symbolic link.
    #[error("expected a symbolic link")]
    ExpectedSymlink,

    /// The file is not a directory.
    #[error("expected a directory")]
    ExpectedDirectory,

    /// The size of the file does not match the expected size.
    #[error("incorrect size, expected {0} but file on disk is {1}")]
    IncorrectSize(u64, u64),

    /// An IO error occurred while reading the file.
    #[error("an io error occurred")]
    IoError(#[from] std::io::Error),

    /// The SHA256 hash of the file does not match the expected hash.
    #[error("sha256 hash mismatch, expected '{0}' but file on disk is '{1}'")]
    HashMismatch(String, String),
}

/// Determine whether the files in the specified directory match what is
/// expected according to the `info/paths.json` file in the same directory.
///
/// If the `info/paths.json` file could not be found this function tries to
/// reconstruct the information from older deprecated methods. See
/// [`PathsJson::from_deprecated_package_directory`].
///
/// If validation succeeds the parsed [`PathsJson`] object is returned which
/// contains information about the files in the archive.
pub fn validate_package_directory(
    package_dir: &Path,
    mode: ValidationMode,
) -> Result<(IndexJson, PathsJson), PackageValidationError> {
    // Validate that there is a valid IndexJson
    let index_json = IndexJson::from_package_directory(package_dir)
        .map_err(PackageValidationError::ReadIndexJsonError)?;

    // Read the 'paths.json' file which describes all files that should be present.
    // If the file could not be found try reconstructing the paths information
    // from deprecated files in the package directory.
    let paths = match PathsJson::from_package_directory(package_dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            match PathsJson::from_deprecated_package_directory(package_dir) {
                Ok(paths) => paths,
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    return Err(PackageValidationError::MetadataMissing);
                }
                Err(e) => return Err(PackageValidationError::ReadDeprecatedPathsJsonError(e)),
            }
        }
        Err(e) => return Err(PackageValidationError::ReadPathsJsonError(e)),
        Ok(paths) => paths,
    };

    check_wheel_conversion(package_dir)?;

    // In Skip mode, only validate that index.json and paths.json exist and are readable.
    // Skip all file validation checks.
    if mode == ValidationMode::Skip {
        return Ok((index_json, paths));
    }

    // Validate all the entries
    validate_package_directory_from_paths(package_dir, &paths, mode)
        .map_err(|(path, err)| PackageValidationError::CorruptedEntry(path, err))?;

    Ok((index_json, paths))
}

/// Archive hashes cannot detect changes to the wheel conversion layout, so a
/// package converted from a wheel by an older layout is invalid.
fn check_wheel_conversion(package_dir: &Path) -> Result<(), PackageValidationError> {
    match WheelJson::from_package_directory(package_dir) {
        Ok(wheel) if wheel.conversion_version != CONVERSION_VERSION => {
            Err(PackageValidationError::OutdatedWheelConversion {
                found: wheel.conversion_version,
                expected: CONVERSION_VERSION,
            })
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackageValidationError::ReadWheelJsonError(e)),
    }
}

/// Like [`validate_package_directory`], but in [`ValidationMode::Skip`] only
/// checks that the package's file list exists instead of parsing it, and
/// returns no [`PathsJson`].
///
/// Parsing `paths.json` is a large part of validating a cached package (it
/// lists, and hex-decodes a hash for, every file), and in skip mode nothing
/// uses the result unless the caller needs the file list, which it can read
/// itself. The package cache uses this so that consumers that don't need the
/// file list (or read it elsewhere) don't pay for parsing it.
pub(crate) fn validate_package_directory_lazily(
    package_dir: &Path,
    mode: ValidationMode,
) -> Result<(IndexJson, Option<PathsJson>), PackageValidationError> {
    if mode != ValidationMode::Skip {
        let (index_json, paths_json) = validate_package_directory(package_dir, mode)?;
        return Ok((index_json, Some(paths_json)));
    }

    let index_json = IndexJson::from_package_directory(package_dir)
        .map_err(PackageValidationError::ReadIndexJsonError)?;
    let info = package_dir.join("info");
    if !info.join("paths.json").is_file() && !info.join("files").is_file() {
        return Err(PackageValidationError::MetadataMissing);
    }
    check_wheel_conversion(package_dir)?;
    Ok((index_json, None))
}

/// Determine whether the files in the specified directory match wat is expected
/// according to the passed in [`PathsJson`].
pub fn validate_package_directory_from_paths(
    package_dir: &Path,
    paths: &PathsJson,
    mode: ValidationMode,
) -> Result<(), (PathBuf, PackageEntryValidationError)> {
    // Check every entry in the PathsJson object
    paths
        .paths
        .par_iter()
        .with_min_len(1000)
        .try_for_each(|entry| {
            validate_package_entry(package_dir, entry, mode)
                .map_err(|e| (entry.relative_path.as_str().into(), e))
        })
}

/// Determine whether the information in the [`PathsEntry`] matches the file in
/// the package directory.
fn validate_package_entry(
    package_dir: &Path,
    entry: &PathsEntry,
    mode: ValidationMode,
) -> Result<(), PackageEntryValidationError> {
    let path = package_dir.join(entry.relative_path.as_native_path()?);

    // Validate based on the type of path
    match entry.path_type {
        PathType::HardLink => validate_package_hard_link_entry(path, entry, mode),
        PathType::SoftLink => validate_package_soft_link_entry(path, entry, mode),
        PathType::Directory => validate_package_directory_entry(path, entry, mode),
    }
}

/// Determine whether the information in the [`PathsEntry`] matches the file at
/// the specified path.
fn validate_package_hard_link_entry(
    path: PathBuf,
    entry: &PathsEntry,
    mode: ValidationMode,
) -> Result<(), PackageEntryValidationError> {
    debug_assert!(entry.path_type == PathType::HardLink);

    if mode == ValidationMode::Fast {
        if !path.is_file() {
            return Err(PackageEntryValidationError::NotFound);
        }
        return Ok(());
    }

    // Short-circuit if we have no validation reference
    if entry.sha256.is_none() && entry.size_in_bytes.is_none() {
        if !path.is_file() {
            return Err(PackageEntryValidationError::NotFound);
        }
        return Ok(());
    }

    // Open the file for reading
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(PackageEntryValidationError::NotFound);
        }
        Err(e) => return Err(PackageEntryValidationError::IoError(e)),
    };

    // Validate the size of the file
    if let Some(size_in_bytes) = entry.size_in_bytes {
        let actual_file_len = file
            .metadata()
            .map_err(PackageEntryValidationError::IoError)?
            .len();
        if size_in_bytes != actual_file_len {
            return Err(PackageEntryValidationError::IncorrectSize(
                size_in_bytes,
                actual_file_len,
            ));
        }
    }

    // Check the SHA256 hash of the file
    if let Some(expected_hash) = &entry.sha256 {
        // Determine the hash of the file on disk
        let mut file = BufReader::with_capacity(64 * 1024, file);
        let mut writer = HashingWriter::<_, Sha256>::new(std::io::sink());
        std::io::copy(&mut file, &mut writer)?;
        let (_, hash) = writer.finalize();

        // Compare the two hashes
        if expected_hash != &hash {
            return Err(PackageEntryValidationError::HashMismatch(
                hex::encode(expected_hash),
                hex::encode(hash),
            ));
        }
    }

    Ok(())
}

/// Determine whether the information in the [`PathsEntry`] matches the symbolic
/// link at the specified path.
fn validate_package_soft_link_entry(
    path: PathBuf,
    entry: &PathsEntry,
    _mode: ValidationMode,
) -> Result<(), PackageEntryValidationError> {
    debug_assert!(entry.path_type == PathType::SoftLink);

    if !path.is_symlink() {
        return Err(PackageEntryValidationError::ExpectedSymlink);
    }

    // TODO: Validate symlink content. Dont validate the SHA256 hash of the file
    // because since a symlink will most likely point to another file added as a
    // hardlink by the package this is double work. Instead check that the
    // symlink is correct e.g. `../a` points to the same file as `b/../../a` but
    // they are different.

    Ok(())
}

/// Determine whether the information in the [`PathsEntry`] matches the
/// directory at the specified path.
fn validate_package_directory_entry(
    path: PathBuf,
    entry: &PathsEntry,
    _mode: ValidationMode,
) -> Result<(), PackageEntryValidationError> {
    debug_assert!(entry.path_type == PathType::Directory);

    if path.is_dir() {
        Ok(())
    } else {
        Err(PackageEntryValidationError::ExpectedDirectory)
    }
}

#[cfg(test)]
mod test {
    use std::io::Write;
    use std::path::Path;

    use assert_matches::assert_matches;
    use rattler_conda_types::package::{PackageFile, PathType, PathsJson};
    use rstest::rstest;
    use url::Url;

    use super::{
        PackageEntryValidationError, PackageValidationError, ValidationMode,
        validate_package_directory, validate_package_directory_from_paths,
        validate_package_directory_lazily,
    };

    #[rstest]
    #[case::conda(
        "https://conda.anaconda.org/conda-forge/win-64/conda-22.9.0-py38haa244fe_2.tar.bz2",
        "3c2c2e8e81bde5fb1ac4b014f51a62411feff004580c708c97a0ec2b7058cdc4"
    )]
    #[case::mamba(
        "https://conda.anaconda.org/conda-forge/win-64/mamba-1.0.0-py38hecfeebb_2.tar.bz2",
        "f44c4bc9c6916ecc0e33137431645b029ade22190c7144eead61446dcbcc6f97"
    )]
    #[case::conda(
        "https://conda.anaconda.org/conda-forge/win-64/conda-22.11.1-py38haa244fe_1.conda",
        "a8a44c5ff2b2f423546d49721ba2e3e632233c74a813c944adf8e5742834930e"
    )]
    #[case::mamba(
        "https://conda.anaconda.org/conda-forge/win-64/mamba-1.1.0-py39hb3d9227_2.conda",
        "c172acdf9cb7655dd224879b30361a657b09bb084b65f151e36a2b51e51a080a"
    )]
    fn test_validate_package_files(#[case] url: Url, #[case] sha256: &str) {
        // Create a temporary directory and extract the given package.
        let temp_dir = tempfile::tempdir().unwrap();
        let package_path = tools::download_and_cache_file(url, sha256).unwrap();

        rattler_package_streaming::fs::extract(&package_path, temp_dir.path()).unwrap();

        // Validate that the extracted package is correct. Since it's just been
        // extracted this should work.
        let result = validate_package_directory(temp_dir.path(), ValidationMode::Full);
        if let Err(e) = result {
            panic!("{e}");
        }

        // Read the paths.json file and select the first file in the archive.
        let paths = PathsJson::from_package_directory(temp_dir.path())
            .or_else(|_| PathsJson::from_deprecated_package_directory(temp_dir.path()))
            .unwrap();
        let entry = paths
            .paths
            .iter()
            .find(|e| e.path_type == PathType::HardLink)
            .expect("package does not contain a file");

        // Change the file by writing a single character to the start of the file
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(temp_dir.path().join(entry.relative_path.as_str()))
            .unwrap();
        file.write_all(&[255]).unwrap();
        drop(file);

        // Revalidate the package, given that we changed a file it should now fail with
        // mismatched hashes.
        assert_matches!(
            validate_package_directory_from_paths(temp_dir.path(), &paths, ValidationMode::Full),
            Err((
                path,
                PackageEntryValidationError::HashMismatch(_, _)
            )) if path == Path::new(entry.relative_path.as_str())
        );
    }

    #[rstest]
    #[cfg(unix)]
    #[case::mamba(
        "https://conda.anaconda.org/conda-forge/linux-ppc64le/python-3.10.6-h2c4edbf_0_cpython.tar.bz2",
        "978c122f6529cb617b90e6e692308a5945bf9c3ba0c27acbe4bea4c8b02cdad0"
    )]
    // Very old file with deprecated paths.json
    #[case::mamba(
        "https://conda.anaconda.org/conda-forge/linux-64/zlib-1.2.8-3.tar.bz2",
        "85fcb6906b8686fe6341db89b4e6fc2631ad69ee6eab2f4823bfd64ae0b20ac8"
    )]
    fn test_validate_package_files_symlink(#[case] url: Url, #[case] sha256: &str) {
        // Create a temporary directory and extract the given package.
        let temp_dir = tempfile::tempdir().unwrap();
        let package_path = tools::download_and_cache_file(url, sha256).unwrap();

        rattler_package_streaming::fs::extract(&package_path, temp_dir.path()).unwrap();

        // Validate that the extracted package is correct. Since it's just been
        // extracted this should work.
        let result = validate_package_directory(temp_dir.path(), ValidationMode::Full);
        if let Err(e) = result {
            panic!("{e}");
        }

        // Read the paths.json file and select the first symlink in the archive.
        let paths = PathsJson::from_package_directory(temp_dir.path())
            .or_else(|_| PathsJson::from_deprecated_package_directory(temp_dir.path()))
            .unwrap();
        let entry = paths
            .paths
            .iter()
            .find(|e| e.path_type == PathType::SoftLink)
            .expect("package does not contain a file");

        // Replace the symlink with its content
        let entry_path = temp_dir.path().join(entry.relative_path.as_str());
        let contents = std::fs::read(&entry_path).unwrap();
        std::fs::remove_file(&entry_path).unwrap();
        std::fs::write(entry_path, contents).unwrap();

        // Revalidate the package, given that we replaced the symlink, it should fail.
        assert_matches!(
            validate_package_directory_from_paths(temp_dir.path(), &paths, ValidationMode::Full),
            Err((
                path,
                PackageEntryValidationError::ExpectedSymlink
            )) if path == Path::new(entry.relative_path.as_str())
        );
    }

    /// In skip mode the file list is only checked for existence, not parsed;
    /// other modes still return it.
    #[test]
    fn test_lazy_validation() {
        let temp_dir = tempfile::tempdir().unwrap();
        let info = temp_dir.path().join("info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(
            info.join("index.json"),
            r#"{"name": "foo", "version": "1.0", "build": "0", "build_number": 0}"#,
        )
        .unwrap();

        // No file list at all.
        assert_matches!(
            validate_package_directory_lazily(temp_dir.path(), ValidationMode::Skip),
            Err(PackageValidationError::MetadataMissing)
        );

        std::fs::write(
            info.join("paths.json"),
            r#"{"paths": [], "paths_version": 1}"#,
        )
        .unwrap();
        let (index, paths) =
            validate_package_directory_lazily(temp_dir.path(), ValidationMode::Skip).unwrap();
        assert_eq!(index.name.as_normalized(), "foo");
        assert!(paths.is_none());
        let (_, paths) =
            validate_package_directory_lazily(temp_dir.path(), ValidationMode::Fast).unwrap();
        assert!(paths.unwrap().paths.is_empty());
    }

    #[test]
    fn test_missing_metadata() {
        let temp_dir = tempfile::tempdir().unwrap();
        assert_matches!(
            validate_package_directory(temp_dir.path(), ValidationMode::Full),
            Err(PackageValidationError::ReadIndexJsonError(_))
        );
    }
}
