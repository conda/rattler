use std::path::PathBuf;

use pyo3::{
    Bound, Py, PyAny, PyErr, PyResult, Python,
    exceptions::PyValueError,
    pyclass, pymethods,
    types::{PyBytes, PyDict, PyDictMethods, PyList, PyListMethods},
};
use pyo3_async_runtimes::tokio::future_into_py;
use rattler_conda_types::package::{
    FileMode, OffsetRanges, PackageFile, PackageRelativePath, PathType, PathsEntry, PathsJson,
    PrefixPlaceholder,
};
use rattler_package_streaming::seek::read_package_file;
use url::Url;

use crate::{
    error::PyRattlerError, networking::client::PyClientWithMiddleware, utils::sha256_from_pybytes,
};

/// A representation of the `paths.json` file found in package archives.
///
/// The `paths.json` file contains information about every file included with the package.
#[pyclass(from_py_object)]
#[repr(transparent)]
#[derive(Clone)]
pub struct PyPathsJson {
    pub(crate) inner: PathsJson,
}

impl From<PathsJson> for PyPathsJson {
    fn from(value: PathsJson) -> Self {
        Self { inner: value }
    }
}

impl From<PyPathsJson> for PathsJson {
    fn from(value: PyPathsJson) -> Self {
        value.inner
    }
}

#[pymethods]
impl PyPathsJson {
    /// Parses the package file from archive.
    /// Note: If you want to extract multiple `info/*` files then this will be slightly
    ///       slower than manually iterating over the archive entries with
    ///       custom logic as this skips over the rest of the archive
    #[staticmethod]
    pub fn from_package_archive(path: PathBuf) -> PyResult<Self> {
        Ok(read_package_file::<PathsJson>(path)
            .map(Into::into)
            .map_err(PyRattlerError::from)?)
    }

    /// Parses the object from a file specified by a `path`, using a format appropriate for the file
    /// type.
    ///
    /// For example, if the file is in JSON format, this function reads the data from the file at
    /// the specified path, parse the JSON string and return the resulting object. If the file is
    /// not in a parse-able format or if the file could not read, this function returns an error.
    #[staticmethod]
    pub fn from_path(path: PathBuf) -> PyResult<Self> {
        Ok(PathsJson::from_path(path)
            .map(Into::into)
            .map_err(PyRattlerError::from)?)
    }

    /// Parses the object by looking up the appropriate file from the root of the specified Conda
    /// archive directory, using a format appropriate for the file type.
    ///
    /// For example, if the file is in JSON format, this function reads the appropriate file from
    /// the archive, parse the JSON string and return the resulting object. If the file is not in a
    /// parse-able format or if the file could not be read, this function returns an error.
    #[staticmethod]
    pub fn from_package_directory(path: PathBuf) -> PyResult<Self> {
        Ok(PathsJson::from_package_directory(path)
            .map(Into::into)
            .map_err(PyRattlerError::from)?)
    }

    /// Parses the object from a string, using a format appropriate for the file type.
    ///
    /// For example, if the file is in JSON format, this function parses the JSON string and returns
    /// the resulting object. If the file is not in a parse-able format, this function returns an
    /// error.
    #[staticmethod]
    pub fn from_str(str: &str) -> PyResult<Self> {
        Ok(PathsJson::from_str(str)
            .map(Into::into)
            .map_err(PyRattlerError::from)?)
    }

    /// Fetches the file from a remote package URL.
    #[staticmethod]
    pub fn from_remote_url<'a>(
        py: Python<'a>,
        client: PyClientWithMiddleware,
        url: String,
    ) -> PyResult<Bound<'a, PyAny>> {
        let url = Url::parse(&url).map_err(|e| {
            PyErr::new::<pyo3::exceptions::PyValueError, _>(format!("Invalid URL: {e}"))
        })?;

        future_into_py(py, async move {
            let paths_json =
                rattler_package_streaming::reqwest::fetch::fetch_package_file_from_remote_url::<
                    PathsJson,
                >(client.into(), url)
                .await;

            Python::attach(|py| match paths_json {
                Ok(r) => Ok(Some(Py::new(py, PyPathsJson::from(r))?.into_any())),
                Err(rattler_package_streaming::ExtractError::MissingComponent) => Ok(None),
                Err(e) => Err(PyErr::new::<pyo3::exceptions::PyIOError, _>(e.to_string())),
            })
        })
    }

    /// Returns the path to the file within the Conda archive.
    ///
    /// The path is relative to the root of the archive and include any necessary directories.
    #[staticmethod]
    pub fn package_path() -> PathBuf {
        PathsJson::package_path().to_owned()
    }

    /// Constructs a new instance by reading older (deprecated) files from a package directory.
    ///
    /// In older package archives the `paths.json` file does not exist. These packages contain the
    /// information normally present in the `paths.json` file spread over different files in the
    /// archive.
    ///
    /// This function reads the different files and tries to reconstruct a `paths.json` from it.
    #[staticmethod]
    pub fn from_deprecated_package_directory(path: PathBuf) -> PyResult<Self> {
        Ok(PathsJson::from_deprecated_package_directory(&path)
            .map(Into::into)
            .map_err(PyRattlerError::from)?)
    }

    /// Reads the file from a package archive directory. If the `paths.json` file could not be found
    /// use the `from_deprecated_package_directory` method as a fallback.
    #[staticmethod]
    pub fn from_package_directory_with_deprecated_fallback(path: PathBuf) -> PyResult<Self> {
        Ok(
            PathsJson::from_package_directory_with_deprecated_fallback(&path)
                .map(Into::into)
                .map_err(PyRattlerError::from)?,
        )
    }

    /// All entries included in the package.
    #[getter]
    pub fn paths(&self) -> Vec<PyPathsEntry> {
        self.inner
            .paths
            .clone()
            .into_iter()
            .map(Into::into)
            .collect()
    }

    /// Set the paths entries for the package
    #[setter]
    pub fn set_paths(&mut self, paths: Vec<PyPathsEntry>) {
        self.inner.paths = paths.into_iter().map(Into::into).collect();
    }

    /// The version of the file.
    #[getter]
    pub fn paths_version(&self) -> u64 {
        self.inner.paths_version
    }

    /// Set the paths version
    #[setter]
    pub fn set_paths_version(&mut self, version: u64) {
        self.inner.paths_version = version;
    }

    /// Returns a JSON string representation of the object.
    pub fn to_json(&self) -> PyResult<String> {
        serde_json::to_string_pretty(&self.inner).map_err(|e| {
            PyValueError::new_err(format!("Failed to serialize PathsJson to JSON: {e}"))
        })
    }

    /// Sorts the entries in `paths` by their `relative_path` (`_path`).
    pub fn sort(&mut self) {
        self.inner
            .paths
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    }
}

/// A single entry in the `paths.json` file.
#[pyclass(from_py_object)]
#[repr(transparent)]
#[derive(Clone)]
pub struct PyPathsEntry {
    pub(crate) inner: PathsEntry,
}

impl From<PathsEntry> for PyPathsEntry {
    fn from(value: PathsEntry) -> Self {
        Self { inner: value }
    }
}

impl From<PyPathsEntry> for PathsEntry {
    fn from(value: PyPathsEntry) -> Self {
        value.inner
    }
}

#[pymethods]
impl PyPathsEntry {
    /// Constructor
    #[new]
    #[pyo3(signature = (relative_path, no_link, path_type, prefix_placeholder=None, sha256=None, size_in_bytes=None))]
    pub fn new(
        relative_path: PathBuf,
        no_link: bool,
        path_type: PyPathType,
        prefix_placeholder: Option<PyPrefixPlaceholder>,
        sha256: Option<Bound<'_, PyBytes>>,
        size_in_bytes: Option<u64>,
    ) -> PyResult<Self> {
        let sha256 = sha256.map(sha256_from_pybytes).transpose()?;
        Ok(Self {
            inner: PathsEntry {
                relative_path: PackageRelativePath::try_from(relative_path)
                    .map_err(|error| PyValueError::new_err(error.to_string()))?,
                no_link,
                path_type: path_type.into(),
                prefix_placeholder: prefix_placeholder.map(Into::into),
                sha256,
                size_in_bytes,
            },
        })
    }

    /// The relative path from the root of the package
    #[getter]
    pub fn relative_path(&self) -> PathBuf {
        self.inner.relative_path.as_str().into()
    }

    /// Set the relative path from the root of the package
    #[setter]
    pub fn set_relative_path(&mut self, path: PathBuf) -> PyResult<()> {
        self.inner.relative_path = PackageRelativePath::try_from(path)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(())
    }

    /// Whether or not this file should be linked or not when installing the package.
    #[getter]
    pub fn no_link(&self) -> bool {
        self.inner.no_link
    }

    /// Set whether or not this file should be linked when installing the package
    #[setter]
    pub fn set_no_link(&mut self, no_link: bool) {
        self.inner.no_link = no_link;
    }

    /// Determines how to include the file when installing the package
    #[getter]
    pub fn path_type(&self) -> PyPathType {
        self.inner.path_type.into()
    }

    /// Set how to include the file when installing the package
    #[setter]
    pub fn set_path_type(&mut self, path_type: PyPathType) {
        self.inner.path_type = path_type.into();
    }

    /// Optionally the placeholder prefix used in the file. If this value is `None` the prefix is not
    /// present in the file.
    #[getter]
    pub fn prefix_placeholder(&self) -> Option<PyPrefixPlaceholder> {
        if let Some(placeholder) = self.inner.prefix_placeholder.clone() {
            return Some(placeholder.into());
        }

        None
    }

    /// Set the placeholder prefix used in the file
    #[setter]
    pub fn set_prefix_placeholder(&mut self, placeholder: Option<PyPrefixPlaceholder>) {
        self.inner.prefix_placeholder = placeholder.map(Into::into);
    }

    /// A hex representation of the SHA256 hash of the contents of the file.
    /// This entry is only present in version 1 of the paths.json file.
    #[getter]
    pub fn sha256<'a>(&self, py: Python<'a>) -> Option<Bound<'a, PyBytes>> {
        self.inner.sha256.map(|sha| PyBytes::new(py, &sha))
    }

    /// Set the SHA256 hash of the contents of the file
    #[setter]
    pub fn set_sha256(&mut self, sha256: Option<Bound<'_, PyBytes>>) -> PyResult<()> {
        self.inner.sha256 = sha256.map(sha256_from_pybytes).transpose()?;
        Ok(())
    }

    /// The size of the file in bytes
    /// This entry is only present in version 1 of the paths.json file.
    #[getter]
    pub fn size_in_bytes(&self) -> Option<u64> {
        self.inner.size_in_bytes
    }

    /// Set the size of the file in bytes
    #[setter]
    pub fn set_size_in_bytes(&mut self, size: Option<u64>) {
        self.inner.size_in_bytes = size;
    }
}

/// The path type of the path entry
// TODO: Expose this properly later.
#[pyclass(from_py_object)]
#[repr(transparent)]
#[derive(Clone)]
pub struct PyPathType {
    pub(crate) inner: PathType,
}

impl From<PathType> for PyPathType {
    fn from(value: PathType) -> Self {
        Self { inner: value }
    }
}

impl From<PyPathType> for PathType {
    fn from(value: PyPathType) -> Self {
        value.inner
    }
}

#[pymethods]
impl PyPathType {
    // Constructor
    #[new]
    pub fn new(path_type: &str) -> PyResult<Self> {
        match path_type {
            "hardlink" => Ok(Self {
                inner: PathType::HardLink,
            }),
            "softlink" => Ok(Self {
                inner: PathType::SoftLink,
            }),
            "directory" => Ok(Self {
                inner: PathType::Directory,
            }),
            _ => Err(PyValueError::new_err(
                "path_type must be one of: hardlink, softlink, directory",
            )),
        }
    }

    /// The path should be hard linked (the default)
    #[getter]
    pub fn hardlink(&self) -> bool {
        matches!(&self.inner, PathType::HardLink)
    }

    /// The path should be soft linked
    #[getter]
    pub fn softlink(&self) -> bool {
        matches!(&self.inner, PathType::SoftLink)
    }

    /// This should explicitly create an empty directory
    #[getter]
    pub fn directory(&self) -> bool {
        matches!(&self.inner, PathType::Directory)
    }
}

/// Description off a placeholder text found in a file that must be replaced when installing the
/// file into the prefix.
#[pyclass(from_py_object)]
#[repr(transparent)]
#[derive(Clone)]
pub struct PyPrefixPlaceholder {
    pub(crate) inner: PrefixPlaceholder,
}

impl From<PrefixPlaceholder> for PyPrefixPlaceholder {
    fn from(value: PrefixPlaceholder) -> Self {
        Self { inner: value }
    }
}

impl From<PyPrefixPlaceholder> for PrefixPlaceholder {
    fn from(value: PyPrefixPlaceholder) -> Self {
        value.inner
    }
}

#[pymethods]
impl PyPrefixPlaceholder {
    /// Constructor
    #[new]
    pub fn new(file_mode: PyFileMode, placeholder: &str) -> PyResult<Self> {
        Ok(Self {
            inner: PrefixPlaceholder {
                file_mode: file_mode.into(),
                placeholder: placeholder.to_string(),
                experimental_offsets: None,
            },
        })
    }

    /// The type of the file, either binary or text. Depending on the type of file either text
    /// replacement is performed or `CString` replacement.
    #[getter]
    pub fn file_mode(&self) -> PyFileMode {
        self.inner.file_mode.into()
    }

    /// Set the file mode. The recorded offsets no longer describe the file and are removed.
    #[setter]
    pub fn set_file_mode(&mut self, mode: PyFileMode) {
        self.inner.file_mode = mode.into();
        self.inner.experimental_offsets = None;
    }

    /// The placeholder prefix used in the file. This is the path of the prefix when the package
    /// was build.
    #[getter]
    pub fn placeholder(&self) -> String {
        self.inner.placeholder.clone()
    }

    /// Set the placeholder prefix. The recorded offsets no longer describe the file and are
    /// removed.
    #[setter]
    pub fn set_placeholder(&mut self, placeholder: String) {
        self.inner.placeholder = placeholder;
        self.inner.experimental_offsets = None;
    }

    /// The placeholder's occurrences in the file, recorded per encoding.
    ///
    /// Returns `None` when the field is absent or invalid, or a list of offset groups mirroring
    /// the JSON: `[{"encoding": str, "ranges": list[int] | list[list[int]]}]`. `ranges` is a
    /// `list[int]` for text-mode files and a `list[list[int]]` for binary-mode files (grouped by
    /// c-string). Occurrences inside the shebang region (see `shebang_length`) are excluded.
    #[getter]
    pub fn experimental_offsets<'py>(
        &self,
        py: Python<'py>,
    ) -> PyResult<Option<Bound<'py, PyAny>>> {
        let Some(Ok(offsets)) = &self.inner.experimental_offsets else {
            return Ok(None);
        };
        let list = PyList::empty(py);
        for group in offsets.groups() {
            let entry = PyDict::new(py);
            entry.set_item("encoding", group.encoding().as_str())?;
            match group.ranges() {
                OffsetRanges::Text(positions) => entry.set_item("ranges", positions.clone())?,
                OffsetRanges::Binary(cstrings) => entry.set_item("ranges", cstrings.clone())?,
            }
            list.append(entry)?;
        }
        Ok(Some(list.into_any()))
    }

    /// The length in bytes of the file's shebang region (first line including its newline), or
    /// `None` when the file has no recorded shebang region or the recorded offsets are invalid.
    #[getter]
    pub fn experimental_shebang_length(&self) -> Option<usize> {
        match &self.inner.experimental_offsets {
            Some(Ok(offsets)) => offsets.shebang_length(),
            Some(Err(_)) | None => None,
        }
    }
}

/// The file mode of the entry
#[pyclass(from_py_object)]
#[repr(transparent)]
#[derive(Clone)]
pub struct PyFileMode {
    pub(crate) inner: FileMode,
}

impl From<FileMode> for PyFileMode {
    fn from(value: FileMode) -> Self {
        Self { inner: value }
    }
}

impl From<PyFileMode> for FileMode {
    fn from(value: PyFileMode) -> Self {
        value.inner
    }
}

#[pymethods]
impl PyFileMode {
    #[new]
    pub fn new(file_mode: &str) -> PyResult<Self> {
        match file_mode {
            "binary" => Ok(Self {
                inner: FileMode::Binary,
            }),
            "text" => Ok(Self {
                inner: FileMode::Text,
            }),
            _ => Err(PyValueError::new_err("Invalid file mode")),
        }
    }

    /// The file is a binary file (needs binary prefix replacement)
    #[getter]
    pub fn binary(&self) -> bool {
        matches!(&self.inner, FileMode::Binary)
    }

    /// The file is a text file (needs text prefix replacement)
    #[getter]
    pub fn text(&self) -> bool {
        matches!(&self.inner, FileMode::Text)
    }
}
