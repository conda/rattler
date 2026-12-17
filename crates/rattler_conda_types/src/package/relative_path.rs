use std::{
    io,
    ops::Deref,
    path::{Component, Path, PathBuf},
    str::FromStr,
};

use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use thiserror::Error;

/// A non-empty path relative to the package root, without roots, drive
/// prefixes or parent components. A leading `./` is removed. This lexical
/// check uses the host's path syntax and does not resolve symlinks.
#[serde_as]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "PathBuf")]
pub struct PackageRelativePath(
    #[serde_as(serialize_as = "crate::utils::serde::NormalizedPath")] PathBuf,
);

/// A path that cannot name an entry relative to the package root.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("invalid package-relative path: {0:?}")]
pub struct InvalidPackageRelativePath(pub PathBuf);

impl From<InvalidPackageRelativePath> for io::Error {
    fn from(error: InvalidPackageRelativePath) -> Self {
        Self::new(io::ErrorKind::InvalidData, error)
    }
}

impl TryFrom<PathBuf> for PackageRelativePath {
    type Error = InvalidPackageRelativePath;

    fn try_from(path: PathBuf) -> Result<Self, Self::Error> {
        let stripped = path.strip_prefix(".").ok();
        let relative = stripped.unwrap_or(&path);
        if relative.as_os_str().is_empty()
            || !relative.components().all(|component| match component {
                Component::Normal(_) => true,
                Component::CurDir
                | Component::ParentDir
                | Component::RootDir
                | Component::Prefix(_) => false,
            })
        {
            return Err(InvalidPackageRelativePath(path));
        }
        Ok(Self(stripped.map(Path::to_owned).unwrap_or(path)))
    }
}

impl FromStr for PackageRelativePath {
    type Err = InvalidPackageRelativePath;

    fn from_str(path: &str) -> Result<Self, Self::Err> {
        PathBuf::from(path).try_into()
    }
}

impl Deref for PackageRelativePath {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for PackageRelativePath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl From<PackageRelativePath> for PathBuf {
    fn from(path: PackageRelativePath) -> Self {
        path.0
    }
}
