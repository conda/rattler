//! Defines the `[PrefixRecord]` struct.

use std::{
    io::{BufWriter, Read},
    path::{Path, PathBuf},
    str::FromStr,
};

use rattler_digest::serde::SerializableHash;
#[cfg(feature = "rayon")]
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_repr::{Deserialize_repr, Serialize_repr};
use serde_with::serde_as;

use crate::utils::serde::is_none_or_empty_string;
use crate::{
    PackageName, PackageRecord, menuinst, package::FileMode, repo_data::RecordFromPath,
    repo_data_record::RepoDataRecord,
};

/// Information about every file installed with the package.
///
/// This struct is similar to the [`crate::package::PathsJson`] struct. The
/// difference is that this information refers to installed files whereas
/// [`crate::package::PathsJson`] describes the instructions on how to install a
/// package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrefixPaths {
    /// The version of the file
    pub paths_version: u64,

    /// All entries included in the package.
    #[serde(default)]
    pub paths: Vec<PathsEntry>,
}

impl Default for PrefixPaths {
    fn default() -> Self {
        Self {
            paths_version: 1,
            paths: Vec::default(),
        }
    }
}

impl From<Vec<PathsEntry>> for PrefixPaths {
    fn from(paths: Vec<PathsEntry>) -> Self {
        Self {
            paths,
            ..Default::default()
        }
    }
}

/// Information about a single file installed for a package.
///
/// This struct is similar to the [`crate::package::PathsEntry`] struct. The
/// difference is that this information refers to installed files whereas
/// [`crate::package::PathsEntry`] describes the instructions on how to install
/// a file.
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct PathsEntry {
    /// The relative path from the root of the package
    #[serde(rename = "_path")]
    #[serde_as(as = "crate::utils::serde::NormalizedPath")]
    pub relative_path: PathBuf,

    /// The original path of the file in the package. This is only set if the
    /// file was clobbered by another package and therefore the original
    /// path is not the same as the relative path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_path: Option<PathBuf>,

    /// How the file was installed into the environment
    pub path_type: PathType,

    /// Whether or not this file should not be linked
    #[serde(
        default = "no_link_default",
        skip_serializing_if = "is_no_link_default"
    )]
    pub no_link: bool,

    /// A hex representation of the SHA256 hash of the contents of the file.
    #[serde_as(as = "Option<SerializableHash::<rattler_digest::Sha256>>")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<rattler_digest::Sha256Hash>,

    /// A hex representation of the SHA256 hash of the original file from which
    /// this was created.
    #[serde_as(as = "Option<SerializableHash::<rattler_digest::Sha256>>")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256_in_prefix: Option<rattler_digest::Sha256Hash>,

    /// The size of the file in bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_in_bytes: Option<u64>,

    /// The file mode of the entry. This is used in conjunction with a
    /// `prefix_placeholder`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_mode: Option<FileMode>,

    /// The original sentinel value used for prefix-replacement from the package
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_placeholder: Option<String>,
}

impl PathsEntry {
    /// Returns either `original_path` or `relative_path`.
    pub fn path(&self) -> &PathBuf {
        self.original_path.as_ref().unwrap_or(&self.relative_path)
    }
}

/// Information about a single file installed for a package.
///
/// This enum is similar to the [`crate::package::PathType`] enum. This enum
/// includes more enum entries that are created when a file is installed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PathType {
    /// The file was installed as a hard link (i.e. a file that points to
    /// another file in the package cache)
    #[serde(rename = "hardlink")]
    HardLink,
    #[serde(rename = "softlink")]
    /// The file was installed as a soft link (i.e. a soft link to a file in the
    /// package cache)
    SoftLink,
    /// An empty directory was created at installation time here
    Directory,
    /// This is a file that was automatically "compiled" from Python source code
    /// when a `noarch` package was installed
    PycFile,
    /// This file is a Python entry point script for Windows (a
    /// `<entrypoint>-script.py` Python script file)
    WindowsPythonEntryPointScript,
    /// This file is a Python entry point executable for Windows (a
    /// `<entrypoint>.exe` file)
    WindowsPythonEntryPointExe,
    /// This file is a Python entry point executable for Unix (a `<entrypoint>`
    /// Python script file) Entry points are created in the `bin/...`
    /// directory when installing Python noarch packages
    UnixPythonEntryPoint,
    /// NOT USED - path to the package's .json file in conda-meta
    LinkedPackageRecord,
}

impl From<crate::package::PathType> for PathType {
    fn from(ty: crate::package::PathType) -> Self {
        match ty {
            crate::package::PathType::HardLink => PathType::HardLink,
            crate::package::PathType::SoftLink => PathType::SoftLink,
            crate::package::PathType::Directory => PathType::Directory,
        }
    }
}

impl RecordFromPath for PrefixRecord {
    fn from_path(path: &Path) -> Result<Self, std::io::Error> {
        Self::from_path(path)
    }
}

impl RecordFromPath for Box<PrefixRecord> {
    fn from_path(path: &Path) -> Result<Self, std::io::Error> {
        PrefixRecord::from_path(path).map(Box::new)
    }
}

/// A record of a single package installed within an environment. The struct
/// includes the [`RepoDataRecord`] which specifies information about where the
/// original package comes from.
#[serde_as]
#[derive(Debug, Deserialize, Serialize, Eq, PartialEq, Clone)]
pub struct PrefixRecord {
    /// The data from the repodata
    #[serde(flatten)]
    pub repodata_record: RepoDataRecord,

    /// The path to where the archive of the package was stored on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_tarball_full_path: Option<PathBuf>,

    /// The path that contains the extracted package content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extracted_package_dir: Option<PathBuf>,

    /// The spec that was used when this package was installed. Note that this
    /// field is not updated if the currently another spec was used. Note:
    /// conda seems to serialize a "None" string value instead of `null`.
    ///
    /// This field is deprecated. Use `requested_specs` instead.
    #[deprecated(note = "Use `requested_specs` instead")]
    #[serde(default, skip_serializing_if = "is_none_or_empty_string")]
    pub requested_spec: Option<String>,

    /// Multiple specs that were used when this package was installed.
    /// This field replaces the deprecated `requested_spec` field.
    #[serde(default)]
    pub requested_specs: Vec<String>,

    /// A sorted list of all files included in this package
    #[serde(default)]
    #[serde_as(as = "Vec<crate::utils::serde::NormalizedPath>")]
    pub files: Vec<PathBuf>,

    /// Information about how files have been linked when installing the
    /// package.
    #[serde(default)]
    pub paths_data: PrefixPaths,

    /// This field contains a reference to the package cache from where the
    /// package was linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,

    /// If menuinst is enabled and added menu items, this field contains the
    /// menuinst tracker data. This data is used to remove the menu items
    /// when the package is uninstalled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub installed_system_menus: Vec<menuinst::Tracker>,
}

impl PartialOrd for PrefixRecord {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PrefixRecord {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.repodata_record.cmp(&other.repodata_record)
    }
}

impl PrefixRecord {
    /// Parses a `paths.json` file from a reader.
    pub fn from_reader(mut reader: impl Read) -> Result<Self, std::io::Error> {
        let mut str = String::new();
        reader.read_to_string(&mut str)?;
        simd_json::serde::from_slice(&mut str.into_bytes()).map_err(Into::into)
    }

    /// Creates a `PrefixRecord` from a `RepoDataRecord`.
    #[allow(deprecated)]
    pub fn from_repodata_record(repodata_record: RepoDataRecord, paths: Vec<PathsEntry>) -> Self {
        let files = paths
            .iter()
            .map(|entry| entry.relative_path.clone())
            .collect();

        Self {
            repodata_record,
            package_tarball_full_path: None,
            extracted_package_dir: None,
            files,
            paths_data: paths.into(),
            link: None,
            requested_spec: None,
            requested_specs: Vec::new(),
            installed_system_menus: Vec::new(),
        }
    }

    /// Parses a `paths.json` file from a file.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        Self::from_str(&fs_err::read_to_string(path.as_ref())?)
    }

    /// Return the canonical file name for a `PrefixRecord`. Takes the form of
    /// `<package_name>-<version>-<build>.json`. The three segments are always
    /// present so that the file name can be parsed back by splitting on the
    /// last two `-` characters.
    pub fn file_name(&self) -> String {
        let record = &self.repodata_record.package_record;
        format!(
            "{}-{}-{}.json",
            record.name.as_normalized(),
            record.version,
            record.build,
        )
    }

    /// Writes the contents of this instance to the file at the specified
    /// location.
    pub fn write_to_path(
        &self,
        path: impl AsRef<Path>,
        pretty: bool,
    ) -> Result<(), std::io::Error> {
        let path = path.as_ref();
        let parent = path.parent().ok_or_else(|| {
            std::io::Error::other(format!(
                "Failed to get parent directory of path '{}'",
                path.display()
            ))
        })?;

        // Use a temporary file in the same directory for atomic writes
        let temp_file = crate::utils::shared_tempfile_builder()
            .prefix("prefix_record_")
            .tempfile_in(parent)
            .map_err(|e| {
                std::io::Error::other(format!(
                    "Failed to create temporary file in '{}': {}",
                    parent.display(),
                    e
                ))
            })?;

        // Write to temp file with buffered writer
        let writer = BufWriter::with_capacity(64 * 1024, &temp_file);
        self.write_to(writer, pretty)?;

        // Make sure that all data is written to disk
        temp_file.as_file().sync_all()?;

        // Atomically rename the temp file to the target path
        temp_file.persist(path).map_err(|e| {
            std::io::Error::other(format!("Failed to persist file {}: {}", path.display(), e))
        })?;

        Ok(())
    }

    /// Writes the contents of this instance to the file at the specified
    /// location.
    pub fn write_to(
        &self,
        writer: impl std::io::Write,
        pretty: bool,
    ) -> Result<(), std::io::Error> {
        if pretty {
            serde_json::to_writer_pretty(writer, self)?;
        } else {
            serde_json::to_writer(writer, self)?;
        }
        Ok(())
    }

    /// Collects all `PrefixRecord`s from the specified prefix. This function
    /// will read all files in the `$PREFIX/conda-meta` directory and parse
    /// them as `PrefixRecord`s.
    pub fn collect_from_prefix<T: RecordFromPath + Send>(
        prefix: &Path,
    ) -> Result<Vec<T>, std::io::Error> {
        let conda_meta_path = prefix.join("conda-meta");

        if !conda_meta_path.exists() {
            return Ok(Vec::new());
        }

        // Collect paths first to avoid holding the directory iterator during parallel
        // processing
        let json_paths: Vec<_> = fs_err::read_dir(&conda_meta_path)?
            .filter_map(|entry| {
                entry.ok().and_then(|e| {
                    if e.file_type().ok()?.is_file()
                        && e.file_name().to_string_lossy().ends_with(".json")
                    {
                        Some(e.path())
                    } else {
                        None
                    }
                })
            })
            .collect();

        #[cfg(feature = "rayon")]
        {
            // Process files in parallel
            json_paths
                .par_iter()
                .map(|path| RecordFromPath::from_path(path))
                .collect()
        }

        #[cfg(not(feature = "rayon"))]
        {
            json_paths
                .iter()
                .map(|path| RecordFromPath::from_path(path))
                .collect()
        }
    }

    /// Returns package name of a prefix record.
    pub fn name(&self) -> &PackageName {
        &self.repodata_record.package_record.name
    }
}

impl FromStr for PrefixRecord {
    type Err = std::io::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        serde_json::from_str(s).map_err(Into::into)
    }
}

/// A record of a single file that was installed into the prefix
#[derive(Debug, Deserialize, Serialize, Eq, PartialEq, Clone)]
pub struct Link {
    /// The path to the file source that was installed
    pub source: PathBuf,

    /// The link type that was used to install the file
    #[serde(rename = "type")]
    pub link_type: Option<LinkType>,
}

/// The different link types that are used
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize_repr, Deserialize_repr, Hash)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum LinkType {
    /// Hard link refers to the same inode as the source file
    HardLink = 1,
    /// Soft link is a soft link to the source file
    SoftLink = 2,
    /// Copy is a proper copy of the source file (duplicated data on hard disk)
    Copy = 3,
    /// Directory is a (empty) directory
    Directory = 4,
}

/// Returns the default value for the `no_link` value of a [`PathsEntry`]
fn no_link_default() -> bool {
    false
}

/// Returns true if the value is equal to the default value for the `no_link`
/// value of a [`PathsEntry`]
fn is_no_link_default(value: &bool) -> bool {
    *value == no_link_default()
}

impl AsRef<RepoDataRecord> for PrefixRecord {
    fn as_ref(&self) -> &RepoDataRecord {
        &self.repodata_record
    }
}

impl AsRef<PackageRecord> for PrefixRecord {
    fn as_ref(&self) -> &PackageRecord {
        &self.repodata_record.package_record
    }
}

#[cfg(test)]
mod test {
    use rstest::rstest;

    use crate::{ParseStrictness, get_test_data_dir};

    #[rstest]
    #[case::libsqlite_3_40_0_hcfcfb64_0("libsqlite-3.40.0-hcfcfb64_0.json")]
    #[case::pip_23_0_pyhd8ed1ab_0_json("pip-23.0-pyhd8ed1ab_0.json")]
    #[case::tk_8_6_12_h8ffe710_0("tk-8.6.12-h8ffe710_0.json")]
    #[case::vc_14_3_hb6edc58_10_json("vc-14.3-hb6edc58_10.json")]
    #[case::wheel_0_38_4_pyhd8ed1ab_0("wheel-0.38.4-pyhd8ed1ab_0.json")]
    fn parse_prefix_record(#[case] path_name: &str) {
        let path = get_test_data_dir().join("conda-meta").join(path_name);
        let prefix_record = super::PrefixRecord::from_path(path).unwrap();
        insta::assert_yaml_snapshot!(path_name.replace('.', "_"), prefix_record);
    }

    /// The canonical conda-meta file name must always contain three
    /// `-`-separated segments because `MinimalPrefixRecord::from_path` parses
    /// the name, version and build back out of the file name by splitting on
    /// the last two `-` characters.
    #[test]
    fn test_file_name_round_trips() {
        use itertools::Itertools;

        use crate::{
            PackageName, PackageRecord, RepoDataRecord, Version,
            package::{BuildString, DistArchiveIdentifier},
        };

        let record = super::PrefixRecord::from_repodata_record(
            RepoDataRecord {
                package_record: PackageRecord::new(
                    PackageName::new_unchecked("foo-bar"),
                    Version::from_str("1.0", ParseStrictness::Strict).unwrap(),
                    "0".parse::<BuildString>().unwrap(),
                ),
                identifier: "foo-bar-1.0-py37_0.conda"
                    .parse::<DistArchiveIdentifier>()
                    .unwrap(),
                url: url::Url::parse("https://example.com/foo-bar-1.0.conda").unwrap(),
                channel: None,
            },
            Vec::new(),
        );

        let file_name = record.file_name();
        assert_eq!(file_name, "foo-bar-1.0-0.json");

        // Parse it back the same way `MinimalPrefixRecord::from_path` does.
        let (build, version, name) = file_name
            .strip_suffix(".json")
            .unwrap()
            .rsplitn(3, '-')
            .next_tuple()
            .unwrap();
        assert_eq!(name, "foo-bar");
        assert_eq!(version, "1.0");
        assert_eq!(build, "0");
    }

    /// These records were written on Windows and separate the components of
    /// `files` and `paths_data` with `\`, which is only a path separator on
    /// Windows.
    #[cfg(windows)]
    #[rstest]
    #[case::xz_5_2_6_h8d14728_0("xz-5.2.6-h8d14728_0.json")]
    #[case::menuinst_1_4_19_py311h1ea47a8_1("menuinst-1.4.19-py311h1ea47a8_1.json")]
    #[case::pysocks_1_7_1_pyh0701188_6("pysocks-1.7.1-pyh0701188_6.json")]
    #[case::requests_2_28_2_pyhd8ed1ab_0("requests-2.28.2-pyhd8ed1ab_0.json")]
    #[case::urllib3_1_26_14_pyhd8ed1ab_0("urllib3-1.26.14-pyhd8ed1ab_0.json")]
    fn parse_windows_prefix_record(#[case] path_name: &str) {
        let path = get_test_data_dir().join("conda-meta").join(path_name);
        let prefix_record = super::PrefixRecord::from_path(path).unwrap();
        insta::assert_yaml_snapshot!(path_name.replace('.', "_"), prefix_record);
    }

    /// Prefix records must respect the umask like a plain `File::create`, so
    /// other users can read the records of a shared environment.
    #[cfg(unix)]
    #[test]
    fn write_to_path_respects_umask() {
        use std::os::unix::fs::PermissionsExt;

        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;

        let record = super::PrefixRecord::from_path(
            get_test_data_dir()
                .join("conda-meta")
                .join("pip-23.0-pyhd8ed1ab_0.json"),
        )
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let reference = dir.path().join("reference");
        std::fs::File::create(&reference).unwrap();
        let target = dir.path().join(record.file_name());
        record.write_to_path(&target, false).unwrap();

        assert_eq!(mode(&target), mode(&reference));
    }

    #[test]
    fn test_sha256_in_prefix_serialization() {
        use std::path::PathBuf;

        let hash = rattler_digest::parse_digest_from_hex::<rattler_digest::Sha256>(
            "a".repeat(64).as_str(),
        )
        .unwrap();

        // Test case 1: sha256_in_prefix is None - should NOT be serialized
        // This is how entries are created when sha256_in_prefix equals sha256
        let entry_none = super::PathsEntry {
            relative_path: PathBuf::from("test.txt"),
            original_path: None,
            path_type: super::PathType::HardLink,
            no_link: false,
            sha256: Some(hash),
            sha256_in_prefix: None,
            size_in_bytes: Some(100),
            file_mode: None,
            prefix_placeholder: None,
        };

        let json_none = serde_json::to_string(&entry_none).unwrap();
        // Should not contain sha256_in_prefix field
        assert!(!json_none.contains("sha256_in_prefix"));

        // Test case 2: sha256_in_prefix differs from sha256 - SHOULD be serialized
        // This happens when a file is patched with prefix replacement
        let hash_different = rattler_digest::parse_digest_from_hex::<rattler_digest::Sha256>(
            "b".repeat(64).as_str(),
        )
        .unwrap();
        let entry_different = super::PathsEntry {
            relative_path: PathBuf::from("test.txt"),
            original_path: None,
            path_type: super::PathType::HardLink,
            no_link: false,
            sha256: Some(hash),
            sha256_in_prefix: Some(hash_different), // Different from sha256
            size_in_bytes: Some(100),
            file_mode: None,
            prefix_placeholder: None,
        };

        let json_different = serde_json::to_string(&entry_different).unwrap();
        // Should contain sha256_in_prefix field
        assert!(json_different.contains("sha256_in_prefix"));
        assert!(json_different.contains(&"b".repeat(64)));
    }
}
