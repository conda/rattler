use std::{
    io,
    ops::Deref,
    path::{Path, PathBuf},
    str::FromStr,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_with::DeserializeAs;
use thiserror::Error;
use typed_path::{Utf8Component, Utf8UnixPath, Utf8UnixPathBuf, Utf8WindowsComponent};

use crate::Subdir;

/// A normalized, non-empty path relative to the package root. Direct construction
/// rejects `..` components. Manifest strings preserve literal backslashes.
/// CEP 34 uses `/` on every platform. Parsing a manifest does not require
/// its filenames to be representable on the machine inspecting it.
/// Dereferences to [`Utf8UnixPath`] for path operations. Use
/// [`Self::as_native_path`] for local filesystem access.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct PackageRelativePath(Utf8UnixPathBuf);

/// A path that cannot name an entry relative to the package root.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("invalid package-relative path: {0:?}")]
pub struct InvalidPackageRelativePath(pub PathBuf);

impl From<InvalidPackageRelativePath> for io::Error {
    fn from(error: InvalidPackageRelativePath) -> Self {
        Self::new(io::ErrorKind::InvalidData, error)
    }
}

impl Deref for PackageRelativePath {
    type Target = Utf8UnixPath;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<Utf8UnixPath> for PackageRelativePath {
    fn as_ref(&self) -> &Utf8UnixPath {
        self
    }
}

impl PackageRelativePath {
    /// Check the filename components for the target, independently of the host.
    pub fn validate_for_platform(
        &self,
        platform: Subdir,
    ) -> Result<(), InvalidPackageRelativePath> {
        if platform.is_windows() {
            self.validate_windows()?;
        }
        Ok(())
    }

    /// Borrow a path for local filesystem access without reinterpreting a
    /// filename as a drive or multiple components. Does not resolve symlinks.
    pub fn as_native_path(&self) -> Result<&Path, InvalidPackageRelativePath> {
        #[cfg(windows)]
        self.validate_windows()?;
        Ok(Path::new(self.as_str()))
    }

    fn validate_windows(&self) -> Result<(), InvalidPackageRelativePath> {
        if self
            .as_str()
            .split('/')
            .any(|part| !Utf8WindowsComponent::Normal(part).is_valid())
        {
            return Err(InvalidPackageRelativePath(self.as_str().into()));
        }
        Ok(())
    }
}

/// Older `paths.json` entries can contain redundant parent components.
/// Resolve them before any consumer compares or joins the path.
pub(super) struct CompatiblePackagePath;

impl<'de> DeserializeAs<'de, PackageRelativePath> for CompatiblePackagePath {
    fn deserialize_as<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PackageRelativePath, D::Error> {
        PackageRelativePath::parse(String::deserialize(deserializer)?, ParseMode::Compatible)
            .map_err(D::Error::custom)
    }
}

#[derive(PartialEq, Eq)]
enum ParseMode {
    Strict,
    Compatible,
}

impl PackageRelativePath {
    fn parse(path: String, mode: ParseMode) -> Result<Self, InvalidPackageRelativePath> {
        if path.starts_with('/') || path.contains('\0') {
            return Err(InvalidPackageRelativePath(path.into()));
        }
        // `normalize` silently discards excess parents, so check the depth first.
        let mut depth = 0usize;
        let mut needs_normalization = false;
        for part in path.split('/') {
            match part {
                ".." if mode == ParseMode::Strict || depth == 0 => {
                    return Err(InvalidPackageRelativePath(path.into()));
                }
                ".." => {
                    depth -= 1;
                    needs_normalization = true;
                }
                "" | "." => needs_normalization = true,
                _ => depth += 1,
            }
        }
        if depth == 0 {
            return Err(InvalidPackageRelativePath(path.into()));
        }
        let path = Utf8UnixPathBuf::from(path);
        Ok(Self(if needs_normalization {
            path.normalize()
        } else {
            path
        }))
    }
}

impl TryFrom<String> for PackageRelativePath {
    type Error = InvalidPackageRelativePath;

    fn try_from(path: String) -> Result<Self, Self::Error> {
        Self::parse(path, ParseMode::Strict)
    }
}

/// Native paths use the host's separators, unlike manifest strings.
impl TryFrom<PathBuf> for PackageRelativePath {
    type Error = InvalidPackageRelativePath;

    fn try_from(path: PathBuf) -> Result<Self, Self::Error> {
        let path = path
            .into_os_string()
            .into_string()
            .map_err(|path| InvalidPackageRelativePath(path.into()))?;
        #[cfg(windows)]
        let path = path.replace('\\', "/");
        Self::try_from(path)
    }
}

impl FromStr for PackageRelativePath {
    type Err = InvalidPackageRelativePath;

    fn from_str(path: &str) -> Result<Self, Self::Err> {
        path.to_owned().try_into()
    }
}

impl Serialize for PackageRelativePath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}
