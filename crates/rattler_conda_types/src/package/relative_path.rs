use std::{
    fmt, io,
    ops::Deref,
    path::{Path, PathBuf},
    str::FromStr,
};

use serde::{Deserialize, Deserializer, de::Error as _};
use serde_with::{DeserializeAs, SerializeDisplay};
use thiserror::Error;
use typed_path::{Utf8Component, Utf8UnixPath, Utf8UnixPathBuf, Utf8WindowsComponent};

use crate::Subdir;

/// A normalized, non-empty path relative to the package root. Direct construction
/// rejects `..` components. Manifest strings preserve literal backslashes.
/// CEP 34 uses `/` on every platform. Parsing a manifest does not require
/// its filenames to be representable on the machine inspecting it.
/// Dereferences to [`Utf8UnixPath`] for path operations. Use
/// [`Self::as_native_path`] for local filesystem access.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, SerializeDisplay)]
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
    /// Build a package path from a native relative path for `platform`.
    /// Separators follow the host's syntax. The normalized path must pass
    /// the same host and target checks as [`Self::validated_for_platform`].
    pub fn from_path_for_platform(
        path: impl AsRef<Path>,
        platform: Subdir,
    ) -> Result<Self, InvalidPackageRelativePath> {
        let path = Self::try_from(path.as_ref())?;
        path.validated_for_platform(platform)?;
        Ok(path)
    }

    /// Borrow a native path for installation on `platform`. The components
    /// must be usable on both the target and the host, even for cross-installs.
    /// This lexical check does not resolve symlinks.
    pub fn validated_for_platform(
        &self,
        platform: Subdir,
    ) -> Result<&Path, InvalidPackageRelativePath> {
        if cfg!(windows) || platform.is_windows() {
            self.validate_windows()?;
        }
        Ok(Path::new(self.as_str()))
    }

    /// Borrow a path for host-only operations such as cache validation.
    /// For installation, use [`Self::validated_for_platform`] instead.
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
        // Most manifest paths are already normalized. Keep the deserializer's
        // allocation and only build a new path for redundant components.
        for part in path.as_bytes().split(|&byte| byte == b'/') {
            if let b"" | b"." | b".." = part {
                return Self::normalize(path, mode);
            }
        }
        Ok(Self(path.into()))
    }

    fn normalize(path: String, mode: ParseMode) -> Result<Self, InvalidPackageRelativePath> {
        let mut normalized = String::with_capacity(path.len());
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." if mode == ParseMode::Strict || normalized.is_empty() => {
                    return Err(InvalidPackageRelativePath(path.into()));
                }
                ".." => {
                    normalized.truncate(normalized.rfind('/').unwrap_or(0));
                }
                _ => {
                    if !normalized.is_empty() {
                        normalized.push('/');
                    }
                    normalized.push_str(part);
                }
            }
        }
        if normalized.is_empty() {
            return Err(InvalidPackageRelativePath(path.into()));
        }
        Ok(Self(normalized.into()))
    }
}

impl TryFrom<String> for PackageRelativePath {
    type Error = InvalidPackageRelativePath;

    fn try_from(path: String) -> Result<Self, Self::Error> {
        Self::parse(path, ParseMode::Strict)
    }
}

/// Parse a native path using the host's separators.
impl TryFrom<&Path> for PackageRelativePath {
    type Error = InvalidPackageRelativePath;

    fn try_from(path: &Path) -> Result<Self, Self::Error> {
        Self::try_from(path.to_path_buf())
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

/// Parse a slash-separated package path, preserving literal backslashes.
impl TryFrom<&str> for PackageRelativePath {
    type Error = InvalidPackageRelativePath;

    fn try_from(path: &str) -> Result<Self, Self::Error> {
        path.parse()
    }
}

impl FromStr for PackageRelativePath {
    type Err = InvalidPackageRelativePath;

    fn from_str(path: &str) -> Result<Self, Self::Err> {
        path.to_owned().try_into()
    }
}

impl fmt::Display for PackageRelativePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
