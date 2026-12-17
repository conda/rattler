#![deny(missing_docs)]

//! A library to detect Conda virtual packages present on a system.
//!
//! A virtual package represents a package that is injected into the solver to
//! provide system information to packages. This allows packages to add
//! dependencies on specific system features, like the platform version, the
//! machines architecture, or the availability of a Cuda driver with a specific
//! version.
//!
//! This library provides both a low- and high level API to detect versions of
//! virtual packages for the host system.
//!
//! To detect all virtual packages for the host system use the
//! [`VirtualPackage::detect`] method which will return a memoized slice of all
//! detected virtual packages. The `VirtualPackage` enum represents all
//! available virtual package types. Using it provides some flexibility to the
//! user to not care about which exact virtual packages exist but still allows
//! users to override specific virtual package behavior. Say for instance you
//! just want to detect the capabilities of the host system but you still want
//! to restrict the targeted linux version. You can convert an instance of
//! `VirtualPackage` to `GenericVirtualPackage` which erases any typing for
//! specific virtual packages.
//!
//! Each virtual package is also represented by a struct which can be used to
//! detect the specifics of one virtual package. For instance the
//! [`Linux::current`] method returns an instance of `Linux` which contains the
//! current Linux version. It also provides conversions to the higher level API.
//!
//! Finally at the core of the library are detection functions to perform
//! specific capability detections that are not tied to anything related to
//! virtual packages. See [`cuda::detect_cuda_version_via_libcuda`] as an
//! example.

pub mod amdgpu;
pub mod cuda;
pub mod defaults;
pub mod libc;
pub mod linux;
pub mod osx;
pub mod win;

use std::{
    borrow::Cow,
    env, fmt,
    fmt::Display,
    hash::{Hash, Hasher},
    path::Path,
    str::FromStr,
    sync::Arc,
};

use archspec::cpu::Microarchitecture;
use libc::DetectLibCError;
use linux::ParseLinuxVersionError;
use rattler_conda_types::{
    GenericVirtualPackage, PackageName, ParseStrictness, ParseVersionError, Subdir, Version,
    package::BuildString,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::osx::ParseOsxVersionError;

/// An error that occurred during parsing of a virtual package override value.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ParseVirtualPackageOverrideError {
    /// The version string could not be parsed
    #[error(transparent)]
    ParseVersion(#[from] ParseVersionError),

    /// The override value failed custom validation with a specific message
    #[error("{0}")]
    ValidationError(String),
}

impl ParseVirtualPackageOverrideError {
    /// Create a validation error with a custom message
    pub fn validation_error(message: impl Into<String>) -> Self {
        Self::ValidationError(message.into())
    }
}

/// Configure the overrides used in in this crate.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Override {
    /// Use the default override env var name
    #[default]
    DefaultEnvVar,
    /// Use custom env var name
    EnvVar(String),
    /// Use a custom override directly
    String(String),
}

/// Traits for overridable virtual packages
/// Use as `Cuda::detect(override)`
pub trait EnvOverride: Sized {
    /// Parse `env_var_value`
    fn parse_version(value: &str) -> Result<Self, ParseVirtualPackageOverrideError>;

    /// Helper to convert the output of `parse_version` and handling empty
    /// strings.
    fn parse_version_opt(value: &str) -> Result<Option<Self>, DetectVirtualPackageError> {
        if value.is_empty() {
            Ok(None)
        } else {
            Ok(Some(Self::parse_version(value)?))
        }
    }

    /// Read the environment variable and if it exists, try to parse it with
    /// [`EnvOverride::parse_version`] If the output is:
    /// - `None`, then the environment variable did not exist,
    /// - `Some(Err(None))`, then the environment variable exist but was set to
    ///   zero, so the package should be disabled
    /// - `Some(Ok(pkg))`, then the override was for the package.
    fn from_env_var_name_or<F>(
        env_var_name: &str,
        fallback: F,
    ) -> Result<Option<Self>, DetectVirtualPackageError>
    where
        F: FnOnce() -> Result<Option<Self>, DetectVirtualPackageError>,
    {
        match env::var(env_var_name) {
            Ok(var) => Self::parse_version_opt(&var),
            Err(env::VarError::NotPresent) => fallback(),
            Err(e) => Err(DetectVirtualPackageError::VarError(e)),
        }
    }

    /// Default name of the environment variable that overrides the virtual
    /// package.
    const DEFAULT_ENV_NAME: &'static str;

    /// Detect the virtual package for the current system.
    /// This method is here so that `<Self as EnvOverride>::current` always
    /// returns the same error type. `current` may return different types of
    /// errors depending on the virtual package. This one always returns
    /// `DetectVirtualPackageError`.
    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError>;

    /// Apply the override to the current virtual package. If the override is
    /// `None` then use the fallback
    fn detect_with_fallback<F>(
        ov: &Override,
        fallback: F,
    ) -> Result<Option<Self>, DetectVirtualPackageError>
    where
        F: FnOnce() -> Result<Option<Self>, DetectVirtualPackageError>,
    {
        match ov {
            Override::String(str) => Self::parse_version_opt(str),
            Override::DefaultEnvVar => Self::from_env_var_name_or(Self::DEFAULT_ENV_NAME, fallback),
            Override::EnvVar(name) => Self::from_env_var_name_or(name, fallback),
        }
    }

    /// Shortcut for `Self::detect_with_fallback` with `Self::detect_from_host`
    /// as fallback
    fn detect(ov: Option<&Override>) -> Result<Option<Self>, DetectVirtualPackageError> {
        ov.map_or_else(Self::detect_from_host, |ov| {
            Self::detect_with_fallback(ov, Self::detect_from_host)
        })
    }

    /// Detect the virtual package for the current system, using `cache_dir` for any on-disk
    /// detection cache.
    ///
    /// The default implementation ignores `cache_dir` and defers to
    /// [`EnvOverride::detect_from_host`]. Virtual packages with an expensive detection step (such
    /// as CUDA) override this to thread the cache directory through.
    fn detect_from_host_with_cache_dir(
        cache_dir: Option<&Path>,
    ) -> Result<Option<Self>, DetectVirtualPackageError> {
        let _ = cache_dir;
        Self::detect_from_host()
    }

    /// Like [`EnvOverride::detect`] but funnels the host detection through
    /// [`EnvOverride::detect_from_host_with_cache_dir`] so an on-disk detection cache can be used.
    fn detect_cached(
        ov: Option<&Override>,
        cache_dir: Option<&Path>,
    ) -> Result<Option<Self>, DetectVirtualPackageError> {
        ov.map_or_else(
            || Self::detect_from_host_with_cache_dir(cache_dir),
            |ov| {
                Self::detect_with_fallback(ov, || Self::detect_from_host_with_cache_dir(cache_dir))
            },
        )
    }
}

/// An enum that represents all virtual package types provided by this library.
// Non-exhaustive so that adding new virtual package types (like `__ios` and
// `__android`) is not a breaking change for downstream crates.
#[non_exhaustive]
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub enum VirtualPackage {
    /// Available on windows
    Win(Windows),

    /// Available on `Unix` based platforms
    Unix,

    /// Available when running on `Linux`
    Linux(Linux),

    /// Available when running on `OSX`
    Osx(Osx),

    /// Available when targeting `iOS`
    Ios(Ios),

    /// Available when targeting `Android`
    Android(Android),

    /// Available `LibC` family and version
    LibC(LibC),

    /// Available `Cuda` version
    Cuda(Cuda),

    /// Available CUDA compute capability
    CudaArch(CudaArch),

    /// Available when an AMD GPU is present
    AmdGpu(AmdGpu),

    /// Available AMD GPU architecture
    AmdGpuArch(AmdGpuArch),

    /// The CPU architecture
    Archspec(Archspec),
}

/// A struct that represents all virtual packages provided by this library.
// Non-exhaustive so that adding new virtual package types (like `__ios` and
// `__android`) is not a breaking change for downstream crates.
#[non_exhaustive]
#[derive(Debug, Clone, Default)]
pub struct VirtualPackages {
    /// Available on windows
    pub win: Option<Windows>,

    /// Available on `Unix` based platforms
    pub unix: bool,

    /// Available when running on `Linux`
    pub linux: Option<Linux>,

    /// Available when running on `OSX`
    pub osx: Option<Osx>,

    /// Available when targeting `iOS`
    pub ios: Option<Ios>,

    /// Available when targeting `Android`
    pub android: Option<Android>,

    /// Available `LibC` family and version
    pub libc: Option<LibC>,

    /// Available `Cuda` version
    pub cuda: Option<Cuda>,

    /// Available CUDA compute capability
    pub cuda_arch: Option<CudaArch>,

    /// Available when an AMD GPU is present
    pub amdgpu: Option<AmdGpu>,

    /// Available AMD GPU architecture
    pub amdgpu_arch: Option<AmdGpuArch>,

    /// The CPU architecture
    pub archspec: Option<Archspec>,
}

impl VirtualPackages {
    /// Convert this struct into an iterator of [`VirtualPackage`].
    pub fn into_virtual_packages(self) -> impl Iterator<Item = VirtualPackage> {
        let Self {
            win,
            unix,
            linux,
            osx,
            ios,
            android,
            libc,
            cuda,
            cuda_arch,
            amdgpu,
            amdgpu_arch,
            archspec,
        } = self;

        [
            win.map(VirtualPackage::Win),
            unix.then_some(VirtualPackage::Unix),
            linux.map(VirtualPackage::Linux),
            osx.map(VirtualPackage::Osx),
            ios.map(VirtualPackage::Ios),
            android.map(VirtualPackage::Android),
            libc.map(VirtualPackage::LibC),
            cuda.map(VirtualPackage::Cuda),
            cuda_arch.map(VirtualPackage::CudaArch),
            amdgpu.map(VirtualPackage::AmdGpu),
            amdgpu_arch.map(VirtualPackage::AmdGpuArch),
            archspec.map(VirtualPackage::Archspec),
        ]
        .into_iter()
        .flatten()
    }

    /// Convert this struct into an iterator of [`GenericVirtualPackage`].
    pub fn into_generic_virtual_packages(self) -> impl Iterator<Item = GenericVirtualPackage> {
        self.into_virtual_packages().map(Into::into)
    }

    /// Detect the virtual packages of the current system with the given
    /// overrides.
    ///
    /// `cache_dir` is used to cache expensive detection results (currently CUDA) on disk across
    /// processes; pass `None` to disable the on-disk cache.
    pub fn detect(
        overrides: &VirtualPackageOverrides,
        cache_dir: Option<&Path>,
    ) -> Result<Self, DetectVirtualPackageError> {
        tracing::trace!(
            cache_dir = %cache_dir.map_or_else(
                || "<disabled>".to_string(),
                |path| path.display().to_string()
            ),
            "detecting virtual packages"
        );

        let cuda = Cuda::detect_with_cache_dir(overrides.cuda.as_ref(), cache_dir)?;
        tracing::trace!(?cuda, "detected CUDA virtual package");
        let mut cuda_arch =
            CudaArch::detect_with_cache_dir(overrides.cuda_arch.as_ref(), cache_dir)?;
        tracing::trace!(?cuda_arch, "detected CUDA architecture virtual package");

        // Enforce CEP requirement: __cuda_arch must be absent when __cuda is absent
        if cuda.is_none() {
            if cuda_arch.is_some() {
                tracing::debug!("dropping __cuda_arch because __cuda was not detected");
            }
            cuda_arch = None;
        }

        let amdgpu = AmdGpu::detect(overrides.amdgpu.as_ref())?;
        tracing::trace!(?amdgpu, "detected AMD GPU virtual package");
        let mut amdgpu_arch = AmdGpuArch::detect(overrides.amdgpu_arch.as_ref())?;
        tracing::trace!(
            ?amdgpu_arch,
            "detected AMD GPU architecture virtual package"
        );

        // Enforce CEP requirement: __amdgpu_arch must be absent when __amdgpu is absent
        if amdgpu.is_none() {
            if amdgpu_arch.is_some() {
                tracing::debug!("dropping __amdgpu_arch because __amdgpu was not detected");
            }
            amdgpu_arch = None;
        }

        Ok(Self {
            win: Windows::detect(overrides.win.as_ref())?,
            unix: Subdir::current().is_some_and(Subdir::is_unix),
            linux: Linux::detect(overrides.linux.as_ref())?,
            osx: Osx::detect(overrides.osx.as_ref())?,
            ios: Ios::detect(overrides.ios.as_ref())?,
            android: Android::detect(overrides.android.as_ref())?,
            libc: LibC::detect(overrides.libc.as_ref())?,
            cuda,
            cuda_arch,
            amdgpu,
            amdgpu_arch,
            archspec: Archspec::detect(overrides.archspec.as_ref())?,
        })
    }

    /// Detect the virtual packages for a given platform. This will detect the
    /// "native" packages for the platform if possible, and otherwise fall back to
    /// some reasonable defaults when cross-compiling.
    ///
    /// Overrides are always respected, even when cross-compiling to a different platform.
    /// This matches the behavior of conda, where environment variables like `CONDA_OVERRIDE_OSX`
    /// are used even when targeting osx-* from a non-macOS machine.
    ///
    /// # Cross-compilation defaults
    ///
    /// When cross-compiling (targeting a platform different from the current one), the following
    /// defaults are used if no override is provided (see the [`defaults`] module):
    ///
    /// - **Windows** (`__win`): [`defaults::default_windows_version`]
    /// - **Linux** (`__linux`): [`defaults::default_linux_version`]
    /// - **OSX** (`__osx`): [`defaults::default_mac_os_version`]
    /// - **iOS** (`__ios`): Version 0 (minimum supported iOS version)
    /// - **Android** (`__android`): Version 0 (minimum supported API level)
    /// - **`LibC`** (`__glibc`): `glibc` with [`defaults::default_glibc_version`] (only for Linux
    ///   platforms)
    /// - **CUDA** (`__cuda`, `__cuda_arch`): Not included (None)
    /// - **AMD GPU** (`__amdgpu`, `__amdgpu_arch`): Not included (None)
    /// - **Archspec**: Subdir-specific minimal architecture (e.g., `x86_64` for `osx-64`)
    pub fn detect_for_platform(
        platform: Subdir,
        overrides: &VirtualPackageOverrides,
        cache_dir: Option<&Path>,
    ) -> Result<Self, DetectVirtualPackageError> {
        let virtual_packages = Self::detect(overrides, cache_dir)?;
        if Some(platform) == Subdir::current() {
            // If we're targeting the current platform, just return the detected packages
            return Ok(virtual_packages);
        }

        // When cross-compiling, a detected or overridden value wins; anything the
        // host could not speak for falls back to what the platform is assumed to
        // provide.
        let Self {
            win: baseline_win,
            unix: baseline_unix,
            linux: baseline_linux,
            osx: baseline_osx,
            ios: baseline_ios,
            android: baseline_android,
            libc: baseline_libc,
            cuda: _,
            cuda_arch: _,
            amdgpu: _,
            amdgpu_arch: _,
            archspec: baseline_archspec,
        } = Self::baseline_for_platform(platform);

        // A slot only survives if the *target* can carry it: this machine's
        // `__linux` says nothing about a `win-64` target.
        let win = platform
            .is_windows()
            .then(|| {
                virtual_packages.win.or_else(|| {
                    let win = baseline_win?;
                    if let Some(version) = win.version.as_ref() {
                        log_default_virtual_package(
                            "__win",
                            platform,
                            version,
                            Windows::DEFAULT_ENV_NAME,
                        );
                    }
                    Some(win)
                })
            })
            .flatten();

        let linux = platform
            .is_linux()
            .then(|| {
                virtual_packages.linux.or_else(|| {
                    let linux = baseline_linux?;
                    log_default_virtual_package(
                        "__linux",
                        platform,
                        &linux.version,
                        Linux::DEFAULT_ENV_NAME,
                    );
                    Some(linux)
                })
            })
            .flatten();

        let osx = platform
            .is_osx()
            .then(|| {
                virtual_packages.osx.or_else(|| {
                    let osx = baseline_osx?;
                    log_default_virtual_package(
                        "__osx",
                        platform,
                        &osx.version,
                        Osx::DEFAULT_ENV_NAME,
                    );
                    Some(osx)
                })
            })
            .flatten();

        let libc = platform
            .is_linux()
            .then(|| {
                virtual_packages.libc.or_else(|| {
                    let libc = baseline_libc?;
                    log_default_virtual_package(
                        "__glibc",
                        platform,
                        &libc.version,
                        LibC::DEFAULT_ENV_NAME,
                    );
                    Some(libc)
                })
            })
            .flatten();

        let archspec = Archspec::detect_with_fallback(
            overrides
                .archspec
                .as_ref()
                .unwrap_or(&Override::DefaultEnvVar),
            || Ok(baseline_archspec),
        )?;

        Ok(Self {
            win,
            unix: baseline_unix,
            linux,
            osx,
            ios: platform
                .is_ios()
                .then(|| virtual_packages.ios.or(baseline_ios))
                .flatten(),
            android: platform
                .is_android()
                .then(|| virtual_packages.android.or(baseline_android))
                .flatten(),
            libc,
            cuda: virtual_packages.cuda,
            cuda_arch: virtual_packages.cuda_arch,
            amdgpu: virtual_packages.amdgpu,
            amdgpu_arch: virtual_packages.amdgpu_arch,
            archspec,
        })
    }

    /// The virtual packages `platform` is assumed to provide, without probing
    /// this machine or reading any environment variable.
    ///
    /// Every slot a platform carries at all is filled with the value conda
    /// assumes for it, and every slot it cannot carry is left empty: a
    /// `win-64` baseline has no `__linux`, `__osx` or `__glibc`, and a
    /// `linux-64` baseline has no `__win`. The GPU packages (`__cuda`,
    /// `__cuda_arch`, `__amdgpu` and `__amdgpu_arch`) are never part of a
    /// baseline - no platform is assumed to have a GPU - even though they are
    /// valid on any platform once something detects or declares them.
    ///
    /// This is what [`VirtualPackages::detect_for_platform`] falls back to per
    /// slot when it cross-compiles, exposed on its own for callers that want
    /// the assumption rather than a reading: describing a target this machine
    /// cannot run, or comparing a recorded set against what a platform is
    /// supposed to look like.
    ///
    /// See the [`defaults`] module for the individual versions.
    pub fn baseline_for_platform(platform: Subdir) -> Self {
        Self {
            win: platform.is_windows().then(|| Windows {
                version: Some(defaults::default_windows_version()),
            }),
            unix: platform.is_unix(),
            linux: platform.is_linux().then(|| Linux {
                version: defaults::default_linux_version(),
            }),
            osx: platform
                .is_osx()
                .then(|| defaults::default_mac_os_version(platform).map(|version| Osx { version }))
                .flatten(),
            ios: platform.is_ios().then(|| Ios {
                version: Version::major(0),
            }),
            android: platform.is_android().then(|| Android {
                version: Version::major(0),
            }),
            libc: platform.is_linux().then(|| LibC {
                family: "glibc".into(),
                version: defaults::default_glibc_version(platform),
            }),
            cuda: None,
            cuda_arch: None,
            amdgpu: None,
            amdgpu_arch: None,
            archspec: Archspec::from_platform(platform),
        }
    }
}

/// Logs that the version of a virtual package could not be detected for the
/// target platform and that a default version is assumed instead.
fn log_default_virtual_package(
    name: &str,
    platform: Subdir,
    version: &Version,
    env_var_name: &str,
) {
    tracing::info!(
        "cannot detect the version of the virtual package '{name}' when targeting '{platform}', assuming version {version}; set the {env_var_name} environment variable to override"
    );
}

impl From<VirtualPackage> for GenericVirtualPackage {
    fn from(package: VirtualPackage) -> Self {
        match package {
            VirtualPackage::Unix => GenericVirtualPackage {
                name: PackageName::new_unchecked("__unix"),
                version: Version::major(0),
                build_string: BuildString::new_unchecked("0"),
            },
            VirtualPackage::Win(windows) => windows.into(),
            VirtualPackage::Linux(linux) => linux.into(),
            VirtualPackage::Osx(osx) => osx.into(),
            VirtualPackage::Ios(ios) => ios.into(),
            VirtualPackage::Android(android) => android.into(),
            VirtualPackage::LibC(libc) => libc.into(),
            VirtualPackage::Cuda(cuda) => cuda.into(),
            VirtualPackage::CudaArch(cuda_arch) => cuda_arch.into(),
            VirtualPackage::AmdGpu(amdgpu) => amdgpu.into(),
            VirtualPackage::AmdGpuArch(amdgpu_arch) => amdgpu_arch.into(),
            VirtualPackage::Archspec(spec) => spec.into(),
        }
    }
}

impl VirtualPackage {
    /// Returns virtual packages detected for the current system or an error if
    /// the versions could not be properly detected.
    #[deprecated(
        since = "1.1.0",
        note = "Use `VirtualPackage::detect(&VirtualPackageOverrides::default(), None)` instead."
    )]
    pub fn current() -> Result<Vec<Self>, DetectVirtualPackageError> {
        Self::detect(&VirtualPackageOverrides::default(), None)
    }

    /// Detect the virtual packages of the current system with the given
    /// overrides.
    ///
    /// See [`VirtualPackages::detect`] for the `cache_dir` semantics.
    pub fn detect(
        overrides: &VirtualPackageOverrides,
        cache_dir: Option<&Path>,
    ) -> Result<Vec<Self>, DetectVirtualPackageError> {
        Ok(VirtualPackages::detect(overrides, cache_dir)?
            .into_virtual_packages()
            .collect())
    }
}

/// An error that might be returned by [`VirtualPackage::current`].
#[derive(Debug, thiserror::Error)]
#[allow(missing_docs)]
pub enum DetectVirtualPackageError {
    #[error(transparent)]
    ParseLinuxVersion(#[from] ParseLinuxVersionError),

    #[error(transparent)]
    ParseMacOsVersion(#[from] ParseOsxVersionError),

    #[error(transparent)]
    DetectLibC(#[from] DetectLibCError),

    #[error(transparent)]
    VarError(#[from] env::VarError),

    #[error(transparent)]
    VersionParseError(#[from] ParseVersionError),

    #[error(transparent)]
    ParseOverride(#[from] ParseVirtualPackageOverrideError),
}
/// Configure the overrides used in this crate.
///
/// The default value is `None` for all overrides which means that by default
/// none of the virtual packages are overridden.
///
/// Use `VirtualPackageOverrides::from_env()` to create an instance of this
/// struct with all overrides set to the default environment variables.
// Non-exhaustive so that adding new virtual package overrides (like `ios` and
// `android`) is not a breaking change for downstream crates.
#[non_exhaustive]
#[derive(Default, Clone, Debug)]
pub struct VirtualPackageOverrides {
    /// The override for the win virtual package
    pub win: Option<Override>,
    /// The override for the osx virtual package
    pub osx: Option<Override>,
    /// The override for the ios virtual package
    pub ios: Option<Override>,
    /// The override for the android virtual package
    pub android: Option<Override>,
    /// The override for the linux virtual package
    pub linux: Option<Override>,
    /// The override for the libc virtual package
    pub libc: Option<Override>,
    /// The override for the cuda virtual package
    pub cuda: Option<Override>,
    /// The override for the `cuda_arch` virtual package
    pub cuda_arch: Option<Override>,
    /// The override for the amdgpu virtual package
    pub amdgpu: Option<Override>,
    /// The override for the `amdgpu_arch` virtual package
    pub amdgpu_arch: Option<Override>,
    /// The override for the archspec virtual package
    pub archspec: Option<Override>,
}

impl VirtualPackageOverrides {
    /// Returns an instance of `VirtualPackageOverrides` with all overrides set
    /// to a given value.
    pub fn all(ov: Override) -> Self {
        Self {
            win: Some(ov.clone()),
            osx: Some(ov.clone()),
            ios: Some(ov.clone()),
            android: Some(ov.clone()),
            linux: Some(ov.clone()),
            libc: Some(ov.clone()),
            cuda: Some(ov.clone()),
            cuda_arch: Some(ov.clone()),
            amdgpu: Some(ov.clone()),
            amdgpu_arch: Some(ov.clone()),
            archspec: Some(ov),
        }
    }

    /// Returns an instance of `VirtualPackageOverrides` where all overrides are
    /// taken from default environment variables.
    pub fn from_env() -> Self {
        Self::all(Override::DefaultEnvVar)
    }
}

/// Linux virtual package description
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct Linux {
    /// The version of linux
    pub version: Version,
}

impl Linux {
    /// Returns the Linux version of the current platform.
    ///
    /// Returns an error if determining the Linux version resulted in an error.
    /// Returns `None` if the current platform is not a Linux based
    /// platform.
    pub fn current() -> Result<Option<Self>, ParseLinuxVersionError> {
        Ok(linux::linux_version()?.map(|version| Self { version }))
    }
}

impl From<Linux> for GenericVirtualPackage {
    fn from(linux: Linux) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__linux"),
            version: linux.version,
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<Linux> for VirtualPackage {
    fn from(linux: Linux) -> Self {
        VirtualPackage::Linux(linux)
    }
}

impl From<Version> for Linux {
    fn from(version: Version) -> Self {
        Linux { version }
    }
}

impl EnvOverride for Linux {
    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_LINUX";

    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        Ok(Self::from(Version::from_str(
            env_var_value,
            ParseStrictness::Strict,
        )?))
    }

    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current()?)
    }
}

/// `LibC` virtual package description
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct LibC {
    /// The family of `LibC`. This could be glibc for instance.
    pub family: String,

    /// The version of the libc distribution.
    pub version: Version,
}

impl LibC {
    /// Returns the `LibC` family and version of the current platform.
    ///
    /// Returns an error if determining the `LibC` family and version resulted
    /// in an error. Returns `None` if the current platform does not have an
    /// available version of `LibC`.
    pub fn current() -> Result<Option<Self>, DetectLibCError> {
        Ok(libc::libc_family_and_version()?.map(|(family, version)| Self { family, version }))
    }
}

#[allow(clippy::fallible_impl_from)]
impl From<LibC> for GenericVirtualPackage {
    fn from(libc: LibC) -> Self {
        GenericVirtualPackage {
            name: format!(
                "__{}",
                libc.family.to_lowercase().replace(
                    |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_',
                    "_"
                )
            )
            .try_into()
            .unwrap(),
            version: libc.version,
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<LibC> for VirtualPackage {
    fn from(libc: LibC) -> Self {
        VirtualPackage::LibC(libc)
    }
}

impl EnvOverride for LibC {
    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_GLIBC";

    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        Ok(Self {
            family: "glibc".into(),
            version: Version::from_str(env_var_value, ParseStrictness::Strict)?,
        })
    }

    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current()?)
    }
}

impl fmt::Display for LibC {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}", self.family, self.version)
    }
}

/// Cuda virtual package description
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct Cuda {
    /// The maximum supported Cuda version.
    pub version: Version,
}

impl Cuda {
    /// Returns the maximum Cuda version available on the current platform.
    ///
    /// See [`cuda::cuda_info`] for the `cache_dir` semantics.
    pub fn current(cache_dir: Option<&Path>) -> Option<Self> {
        cuda::cuda_version(cache_dir).map(|version| Self { version })
    }

    /// Detect the Cuda virtual package with the given override, using `cache_dir` for the on-disk
    /// detection cache.
    pub fn detect_with_cache_dir(
        ov: Option<&Override>,
        cache_dir: Option<&Path>,
    ) -> Result<Option<Self>, DetectVirtualPackageError> {
        <Self as EnvOverride>::detect_cached(ov, cache_dir)
    }
}

impl From<Version> for Cuda {
    fn from(version: Version) -> Self {
        Self { version }
    }
}

impl EnvOverride for Cuda {
    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        Ok(Self {
            version: Version::from_str(env_var_value, ParseStrictness::Strict)?,
        })
    }
    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current(None))
    }
    fn detect_from_host_with_cache_dir(
        cache_dir: Option<&Path>,
    ) -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current(cache_dir))
    }
    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_CUDA";
}

impl From<Cuda> for GenericVirtualPackage {
    fn from(cuda: Cuda) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__cuda"),
            version: cuda.version,
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<Cuda> for VirtualPackage {
    fn from(cuda: Cuda) -> Self {
        VirtualPackage::Cuda(cuda)
    }
}

/// CUDA compute capability virtual package description.
///
/// Represents the minimum CUDA compute capability (SM version) across all detected
/// devices. The compute capability determines which instruction sets and features
/// are available on a GPU.
///
/// ## Format
///
/// * Version: `{major}.{minor}` (e.g., 8.6, 9.0), representing minimum across all devices
/// * Build string: always `"0"` per CEP specification
/// * Subarchitecture letters excluded (e.g., 'a', 'f')
///
/// Packages compiled for a specific compute capability require that capability or
/// higher to run. Using the minimum ensures compatibility with all GPUs in multi-GPU
/// systems.
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct CudaArch {
    /// The compute capability version (e.g., 8.6).
    ///
    /// Formatted as `{major}.{minor}`, represents the minimum compute capability
    /// across all detected CUDA devices.
    pub version: Version,
}

impl CudaArch {
    /// Returns the minimum CUDA compute capability available on the current platform.
    ///
    /// Returns `None` if:
    /// * No CUDA drivers are installed
    /// * No CUDA devices are detected
    /// * Device enumeration fails
    ///
    /// See [`cuda::cuda_info`] for the `cache_dir` semantics.
    pub fn current(cache_dir: Option<&Path>) -> Option<Self> {
        cuda::cuda_arch(cache_dir).map(|arch_info| Self {
            version: Version::from_str(
                &format!("{}.{}", arch_info.major, arch_info.minor),
                ParseStrictness::Strict,
            )
            .unwrap_or_else(|_| Version::major(u64::from(arch_info.major))),
        })
    }

    /// Detect the CUDA compute capability virtual package with the given override, using
    /// `cache_dir` for the on-disk detection cache.
    pub fn detect_with_cache_dir(
        ov: Option<&Override>,
        cache_dir: Option<&Path>,
    ) -> Result<Option<Self>, DetectVirtualPackageError> {
        <Self as EnvOverride>::detect_cached(ov, cache_dir)
    }
}

impl EnvOverride for CudaArch {
    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        // CEP requires exactly "major.minor" format where both are digits
        if !cuda::is_valid_cuda_version_format(env_var_value) {
            return Err(ParseVirtualPackageOverrideError::validation_error(format!(
                "invalid CUDA compute capability format '{env_var_value}': expected 'major.minor' where both are digits (e.g., '8.6')"
            )));
        }

        let version = Version::from_str(env_var_value, ParseStrictness::Strict)?;
        Ok(Self { version })
    }

    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current(None))
    }

    fn detect_from_host_with_cache_dir(
        cache_dir: Option<&Path>,
    ) -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current(cache_dir))
    }

    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_CUDA_ARCH";
}

impl From<CudaArch> for GenericVirtualPackage {
    fn from(cuda_arch: CudaArch) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__cuda_arch"),
            version: cuda_arch.version,
            // Build string is always "0" per CEP specification
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<CudaArch> for VirtualPackage {
    fn from(cuda_arch: CudaArch) -> Self {
        VirtualPackage::CudaArch(cuda_arch)
    }
}

/// AMD GPU presence virtual package description (`__amdgpu`).
///
/// This is a presence-only package like `__unix`: it is exposed when at least one AMD GPU is
/// available through the host driver, and its version and build string are always `0`. The
/// version deliberately carries no driver, kernel or `ROCm` version because no single such number
/// describes compatibility across AMD GPU families and driver installation mechanisms.
///
/// The `CONDA_OVERRIDE_AMDGPU` override accepts `0` (force present) or the empty string (force
/// absent).
#[derive(Clone, Copy, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct AmdGpu;

impl AmdGpu {
    /// Returns `Some` if an AMD GPU is available on the current platform.
    pub fn current() -> Option<Self> {
        amdgpu::amdgpu_info().present.then_some(Self)
    }
}

impl EnvOverride for AmdGpu {
    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        if env_var_value == "0" {
            Ok(Self)
        } else {
            Err(ParseVirtualPackageOverrideError::validation_error(format!(
                "invalid __amdgpu override '{env_var_value}': the version of the __amdgpu virtual package is always '0'; set the override to '0' to force it on or to an empty string to force it off"
            )))
        }
    }

    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current())
    }

    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_AMDGPU";
}

impl From<AmdGpu> for GenericVirtualPackage {
    fn from(_: AmdGpu) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__amdgpu"),
            version: Version::major(0),
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<AmdGpu> for VirtualPackage {
    fn from(amdgpu: AmdGpu) -> Self {
        VirtualPackage::AmdGpu(amdgpu)
    }
}

/// AMD GPU architecture virtual package description (`__amdgpu_arch`).
///
/// ## Format
///
/// * Version: the AMDGPU ISA version `{major}.{minor}.{stepping}` (e.g. `9.0.10` for `gfx90a`,
///   `11.5.1` for `gfx1151`)
/// * Build string: always `"0"` per CEP specification
///
/// On systems with several AMD GPUs this describes the device with the most compute units, ties
/// broken by the highest ISA version. This preferentially selects a discrete GPU over an
/// integrated one. Unlike `__cuda_arch` it is *not* a minimum: version ordering does not imply
/// binary compatibility between AMDGPU architectures.
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct AmdGpuArch {
    /// The ISA version, formatted as `{major}.{minor}.{stepping}`.
    pub version: Version,
}

impl AmdGpuArch {
    /// Returns the AMD GPU architecture selected for the current platform.
    ///
    /// Returns `None` if no AMD GPU device could be enumerated, even when [`AmdGpu::current`]
    /// reports one as present.
    pub fn current() -> Option<Self> {
        amdgpu::amdgpu_info().arch_info.map(Self::from)
    }
}

impl From<amdgpu::AmdGpuArchInfo> for AmdGpuArch {
    fn from(arch_info: amdgpu::AmdGpuArchInfo) -> Self {
        Self {
            version: arch_info.to_version(),
        }
    }
}

impl EnvOverride for AmdGpuArch {
    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        // CEP requires exactly "major.minor.stepping" where all three are decimal integers
        let arch_info = amdgpu::AmdGpuArchInfo::from_str(env_var_value)
            .map_err(|err| ParseVirtualPackageOverrideError::validation_error(err.to_string()))?;
        Ok(Self::from(arch_info))
    }

    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current())
    }

    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_AMDGPU_ARCH";
}

impl From<AmdGpuArch> for GenericVirtualPackage {
    fn from(amdgpu_arch: AmdGpuArch) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__amdgpu_arch"),
            version: amdgpu_arch.version,
            // Build string is always "0" per CEP specification
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<AmdGpuArch> for VirtualPackage {
    fn from(amdgpu_arch: AmdGpuArch) -> Self {
        VirtualPackage::AmdGpuArch(amdgpu_arch)
    }
}

/// Archspec describes the CPU architecture
#[derive(Clone, Debug)]
pub enum Archspec {
    /// A micro-architecture from the archspec library.
    Microarchitecture(Arc<Microarchitecture>),

    /// An unknown micro-architecture
    Unknown,
}

impl Serialize for Archspec {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.as_str().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Archspec {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let name = Cow::<'de, str>::deserialize(deserializer)?;
        if name == "0" {
            Ok(Self::Unknown)
        } else {
            Ok(Self::from_name(&name))
        }
    }
}

impl Hash for Archspec {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialEq<Self> for Archspec {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Archspec {}

impl From<Arc<Microarchitecture>> for Archspec {
    fn from(arch: Arc<Microarchitecture>) -> Self {
        Self::Microarchitecture(arch)
    }
}

impl Display for Archspec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl Archspec {
    /// Returns the string representation of the virtual package.
    pub fn as_str(&self) -> &str {
        match self {
            Archspec::Microarchitecture(arch) => arch.name(),
            Archspec::Unknown => "0",
        }
    }

    /// Returns the current CPU architecture or `Archspec::Unknown` if the
    /// architecture could not be determined.
    pub fn current() -> Self {
        archspec::cpu::host()
            .ok()
            .map(Into::into)
            .or_else(|| Subdir::current().and_then(Self::from_platform))
            .unwrap_or(Archspec::Unknown)
    }

    /// Returns the minimal supported archspec architecture for the given
    /// platform.
    #[allow(clippy::match_same_arms)]
    pub fn from_platform(platform: Subdir) -> Option<Self> {
        // The values are taken from the archspec-json library.
        // See: https://github.com/archspec/archspec-json/blob/master/cpu/microarchitectures.json
        let archspec_name = match platform {
            Subdir::NoArch => return None,
            Subdir::EmscriptenWasm32 | Subdir::WasiWasm32 => return None,
            Subdir::Win32 | Subdir::Linux32 => "x86",
            Subdir::Win64 | Subdir::Osx64 | Subdir::Linux64 => "x86_64",
            Subdir::LinuxAarch64 | Subdir::LinuxArmV6l | Subdir::LinuxArmV7l => "aarch64",
            Subdir::LinuxLoongArch64 => "loongarch64",
            Subdir::LinuxPpc64le => "ppc64le",
            Subdir::LinuxPpc64 => "ppc64",
            Subdir::LinuxPpc => "ppc",
            Subdir::LinuxS390X => "s390x",
            Subdir::LinuxRiscv32 => "riscv32",
            Subdir::LinuxRiscv64 => "riscv64",
            // IBM Zos is a special case. It is not supported by archspec as far as I can see.
            Subdir::ZosZ => return None,

            // TODO: There must be a minimal aarch64 version that windows supports.
            Subdir::WinArm64 => "aarch64",

            // The first every Apple Silicon Macs are based on m1.
            Subdir::OsxArm64 => "m1",

            // iOS and Android arm64/aarch64 devices are all 64-bit ARM.
            Subdir::IosArm64 | Subdir::IosSimulatorArm64 | Subdir::AndroidAarch64 => "aarch64",
            Subdir::IosSimulator64 | Subdir::Android64 => "x86_64",
            Subdir::Android32 => "x86",
            // 32-bit ARM (armeabi-v7a) is not modelled by archspec.
            Subdir::AndroidArmV7a => return None,

            // Otherwise, we assume that the architecture is unknown.
            _ => return None,
        };

        Some(Self::from_name(archspec_name))
    }

    /// Constructs an `Archspec` from the given `archspec_name`. Creates a
    /// "generic" architecture if the name is not known.
    pub fn from_name(archspec_name: &str) -> Self {
        Self::from_known_name(archspec_name).unwrap_or_else(|| {
            Arc::new(archspec::cpu::Microarchitecture::generic(archspec_name)).into()
        })
    }

    /// Constructs an `Archspec` when `archspec_name` is a microarchitecture
    /// known to the bundled archspec database, `None` otherwise. Unlike
    /// [`Self::from_name`] this never invents a "generic" architecture, so
    /// callers can reject or diagnose unknown names.
    pub fn from_known_name(archspec_name: &str) -> Option<Self> {
        Microarchitecture::known_targets()
            .get(archspec_name)
            .cloned()
            .map(Into::into)
    }

    /// Returns true if a host with this microarchitecture can run code built
    /// for the `required` microarchitecture: they are equal, or this one is a
    /// descendant of the requirement in the microarchitecture DAG. An
    /// `Unknown` host is only compatible with an `Unknown` requirement, while
    /// an `Unknown` requirement constrains nothing.
    pub fn is_compatible_with(&self, required: &Self) -> bool {
        match (self, required) {
            (_, Archspec::Unknown) => true,
            (Archspec::Unknown, Archspec::Microarchitecture(_)) => false,
            (Archspec::Microarchitecture(host), Archspec::Microarchitecture(required)) => {
                host.name() == required.name() || host.is_strict_superset(required)
            }
        }
    }
}

impl From<Archspec> for GenericVirtualPackage {
    fn from(archspec: Archspec) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__archspec"),
            version: Version::major(1),
            build_string: BuildString::new_unchecked(archspec.to_string()),
        }
    }
}

impl From<Archspec> for VirtualPackage {
    fn from(archspec: Archspec) -> Self {
        VirtualPackage::Archspec(archspec)
    }
}

impl EnvOverride for Archspec {
    fn parse_version(value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        if value == "0" {
            return Ok(Archspec::Unknown);
        }
        if let Some(archspec) = Self::from_known_name(value) {
            return Ok(archspec);
        }
        // An unknown name would silently become a "generic" node that no real
        // host microarchitecture is compatible with, so reject it instead.
        let underscored = value.replace('-', "_");
        let suggestion = if Self::from_known_name(&underscored).is_some() {
            format!(", did you mean '{underscored}'?")
        } else {
            String::from(
                "; use a known microarchitecture name (e.g. 'x86_64_v3') or '0' to disable",
            )
        };
        Err(ParseVirtualPackageOverrideError::validation_error(format!(
            "'{value}' is not a known archspec microarchitecture{suggestion}"
        )))
    }

    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_ARCHSPEC";

    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Some(Self::current()))
    }
}

/// OSX virtual package description
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct Osx {
    /// The OSX version
    pub version: Version,
}

impl Osx {
    /// Returns the OSX version of the current platform.
    ///
    /// Returns an error if determining the OSX version resulted in an error.
    /// Returns `None` if the current platform is not an OSX based platform.
    pub fn current() -> Result<Option<Self>, ParseOsxVersionError> {
        Ok(osx::osx_version()?.map(|version| Self { version }))
    }
}

impl From<Osx> for GenericVirtualPackage {
    fn from(osx: Osx) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__osx"),
            version: osx.version,
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<Osx> for VirtualPackage {
    fn from(osx: Osx) -> Self {
        VirtualPackage::Osx(osx)
    }
}

impl From<Version> for Osx {
    fn from(version: Version) -> Self {
        Self { version }
    }
}

impl EnvOverride for Osx {
    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        Ok(Self {
            version: Version::from_str(env_var_value, ParseStrictness::Strict)?,
        })
    }
    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current()?)
    }
    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_OSX";
}

/// iOS virtual package description.
///
/// The version encodes the *minimum* supported iOS version (the min-OS-version
/// axis of a `PyPI` wheel tag such as `ios_13_0_arm64_iphoneos`). The arch and the
/// device/simulator distinction are encoded in the subdir (e.g. `ios-arm64`,
/// `iossimulator-arm64`) instead, so version compatibility falls out of the
/// normal solver just like `__osx` and `__glibc`.
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct Ios {
    /// The minimum supported iOS version.
    pub version: Version,
}

impl Ios {
    /// Returns the iOS version of the current platform.
    ///
    /// Runtime version detection is not implemented yet, so this always returns
    /// `None`. The `__ios` virtual package is instead produced when
    /// cross-compiling to an `ios-*` subdir (see
    /// [`VirtualPackages::detect_for_platform`]) or via the
    /// `CONDA_OVERRIDE_IOS` environment variable.
    pub fn current() -> Option<Self> {
        None
    }
}

impl From<Ios> for GenericVirtualPackage {
    fn from(ios: Ios) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__ios"),
            version: ios.version,
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<Ios> for VirtualPackage {
    fn from(ios: Ios) -> Self {
        VirtualPackage::Ios(ios)
    }
}

impl From<Version> for Ios {
    fn from(version: Version) -> Self {
        Self { version }
    }
}

impl EnvOverride for Ios {
    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        Ok(Self {
            version: Version::from_str(env_var_value, ParseStrictness::Strict)?,
        })
    }
    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current())
    }
    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_IOS";
}

/// Android virtual package description.
///
/// The version encodes the *minimum* supported Android API level (the API-level
/// axis of a `PyPI` wheel tag such as `android_21_arm64_v8a`). The ABI is encoded
/// in the subdir (e.g. `android-aarch64`, `android-armv7a`) instead, so version
/// compatibility falls out of the normal solver just like `__osx` and
/// `__glibc`.
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct Android {
    /// The minimum supported Android API level, encoded as a version.
    pub version: Version,
}

impl Android {
    /// Returns the Android API level of the current platform.
    ///
    /// Runtime version detection is not implemented yet, so this always returns
    /// `None`. The `__android` virtual package is instead produced when
    /// cross-compiling to an `android-*` subdir (see
    /// [`VirtualPackages::detect_for_platform`]) or via the
    /// `CONDA_OVERRIDE_ANDROID` environment variable.
    pub fn current() -> Option<Self> {
        None
    }
}

impl From<Android> for GenericVirtualPackage {
    fn from(android: Android) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__android"),
            version: android.version,
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<Android> for VirtualPackage {
    fn from(android: Android) -> Self {
        VirtualPackage::Android(android)
    }
}

impl From<Version> for Android {
    fn from(version: Version) -> Self {
        Self { version }
    }
}

impl EnvOverride for Android {
    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        Ok(Self {
            version: Version::from_str(env_var_value, ParseStrictness::Strict)?,
        })
    }
    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current())
    }
    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_ANDROID";
}

/// Windows virtual package description
#[derive(Clone, Eq, PartialEq, Hash, Debug, Deserialize)]
pub struct Windows {
    /// The version of windows
    pub version: Option<Version>,
}

impl Windows {
    /// Returns the Windows version of the current platform.
    ///
    /// Returns `None` if the current platform is not a Windows based platform.
    pub fn current() -> Option<Self> {
        if cfg!(target_os = "windows") {
            Some(Self {
                version: win::windows_version(),
            })
        } else {
            None
        }
    }
}

impl From<Windows> for GenericVirtualPackage {
    fn from(windows: Windows) -> Self {
        GenericVirtualPackage {
            name: PackageName::new_unchecked("__win"),
            version: windows.version.unwrap_or_else(|| Version::major(0)),
            build_string: BuildString::new_unchecked("0"),
        }
    }
}

impl From<Windows> for VirtualPackage {
    fn from(windows: Windows) -> Self {
        VirtualPackage::Win(windows)
    }
}

impl From<Version> for Windows {
    fn from(version: Version) -> Self {
        Self {
            version: Some(version),
        }
    }
}

impl EnvOverride for Windows {
    fn parse_version(env_var_value: &str) -> Result<Self, ParseVirtualPackageOverrideError> {
        Ok(Self {
            version: Some(Version::from_str(env_var_value, ParseStrictness::Strict)?),
        })
    }
    fn detect_from_host() -> Result<Option<Self>, DetectVirtualPackageError> {
        Ok(Self::current())
    }
    const DEFAULT_ENV_NAME: &'static str = "CONDA_OVERRIDE_WIN";
}

#[cfg(test)]
mod test {
    use std::env;

    use rattler_conda_types::Version;

    use super::*;

    #[test]
    fn doesnt_crash() {
        let virtual_packages =
            VirtualPackages::detect(&VirtualPackageOverrides::default(), None).unwrap();
        println!("{virtual_packages:#?}");
    }

    #[test]
    fn archspec_compatibility() {
        let arch = Archspec::from_name;

        // A descendant microarchitecture satisfies its ancestors, including
        // through multiple inheritance (m2 derives from both m1 and armv8.5a).
        assert!(arch("skylake").is_compatible_with(&arch("x86_64_v3")));
        assert!(arch("m2").is_compatible_with(&arch("m1")));
        assert!(arch("m2").is_compatible_with(&arch("armv8.5a")));
        assert!(arch("x86_64_v3").is_compatible_with(&arch("x86_64_v3")));

        // An ancestor does not satisfy a more specific requirement.
        assert!(!arch("haswell").is_compatible_with(&arch("skylake")));
        assert!(!arch("x86_64").is_compatible_with(&arch("x86_64_v3")));

        // Different microarchitecture families are never compatible.
        assert!(!arch("m2").is_compatible_with(&arch("x86_64")));
        assert!(!arch("skylake").is_compatible_with(&arch("aarch64")));

        // Unknown-name (generic, parentless) nodes only match themselves.
        assert!(arch("not-a-real-arch").is_compatible_with(&arch("not-a-real-arch")));
        assert!(!arch("skylake").is_compatible_with(&arch("not-a-real-arch")));

        // An Unknown host fails any specific requirement; an Unknown
        // requirement constrains nothing.
        assert!(!Archspec::Unknown.is_compatible_with(&arch("x86_64")));
        assert!(Archspec::Unknown.is_compatible_with(&Archspec::Unknown));
        assert!(arch("skylake").is_compatible_with(&Archspec::Unknown));
    }

    #[test]
    fn archspec_from_known_name() {
        assert_eq!(
            Archspec::from_known_name("skylake").map(|a| a.as_str().to_string()),
            Some("skylake".to_string())
        );
        assert_eq!(Archspec::from_known_name("x86-64-v3"), None);
        assert_eq!(Archspec::from_known_name("nonsense"), None);
    }

    #[test]
    fn archspec_override_rejects_unknown_names() {
        assert_eq!(
            Archspec::parse_version("skylake").unwrap().as_str(),
            "skylake"
        );
        assert_eq!(Archspec::parse_version("0").unwrap(), Archspec::Unknown);

        // The dashed spelling gets a did-you-mean hint.
        let error = Archspec::parse_version("x86-64-v3").unwrap_err();
        assert!(error.to_string().contains("did you mean 'x86_64_v3'"));

        // Other unknown names name the generic fix.
        let error = Archspec::parse_version("nonsense").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("'nonsense' is not a known archspec microarchitecture")
        );
    }

    #[test]
    fn parse_libc() {
        let v = "1.23";
        let res = LibC {
            version: Version::from_str(v, ParseStrictness::Strict).unwrap(),
            family: "glibc".into(),
        };
        let env_var_name = format!("{}_{}", LibC::DEFAULT_ENV_NAME, "12345511231");
        unsafe {
            env::set_var(env_var_name.clone(), v);
        }
        assert_eq!(
            LibC::detect(Some(&Override::EnvVar(env_var_name.clone())))
                .unwrap()
                .unwrap(),
            res
        );
        unsafe {
            env::set_var(env_var_name.clone(), "");
        }
        assert_eq!(
            LibC::detect(Some(&Override::EnvVar(env_var_name.clone()))).unwrap(),
            None
        );
        unsafe {
            env::remove_var(env_var_name.clone());
        }
        assert_eq!(
            LibC::detect_with_fallback(&Override::DefaultEnvVar, || Ok(Some(res.clone())))
                .unwrap()
                .unwrap(),
            res
        );
        assert_eq!(
            LibC::detect_with_fallback(&Override::String(v.to_string()), || Ok(None))
                .unwrap()
                .unwrap(),
            res
        );
    }

    #[test]
    fn parse_libc_invalid_family_chars() {
        let libc = LibC {
            family: "glibc 2.34 (Ubuntu)".into(),
            version: Version::from_str("2.34", ParseStrictness::Strict).unwrap(),
        };
        let pkg: GenericVirtualPackage = libc.into();
        assert_eq!(pkg.name.as_normalized(), "__glibc_2_34__ubuntu_");
    }

    #[test]
    fn parse_cuda() {
        let v = "1.234";
        let res = Cuda {
            version: Version::from_str(v, ParseStrictness::Strict).unwrap(),
        };
        let env_var_name = format!("{}_{}", Cuda::DEFAULT_ENV_NAME, "12345511231");
        unsafe {
            env::set_var(env_var_name.clone(), v);
        }
        assert_eq!(
            Cuda::detect(Some(&Override::EnvVar(env_var_name.clone())))
                .unwrap()
                .unwrap(),
            res
        );
        assert_eq!(
            Cuda::detect(None).map_err(|_x| 1),
            <Cuda as EnvOverride>::detect_from_host().map_err(|_x| 1)
        );
        unsafe {
            env::remove_var(env_var_name.clone());
        }
        assert_eq!(
            Cuda::detect(Some(&Override::String(v.to_string())))
                .unwrap()
                .unwrap(),
            res
        );
    }

    #[test]
    fn parse_osx() {
        let v = "2.345";
        let res = Osx {
            version: Version::from_str(v, ParseStrictness::Strict).unwrap(),
        };
        let env_var_name = format!("{}_{}", Osx::DEFAULT_ENV_NAME, "12345511231");
        unsafe {
            env::set_var(env_var_name.clone(), v);
        }
        assert_eq!(
            Osx::detect(Some(&Override::EnvVar(env_var_name.clone())))
                .unwrap()
                .unwrap(),
            res
        );
    }

    #[test]
    fn test_cross_platform_virtual_packages() {
        // Test that cross-platform detection works for different platforms
        let overrides = VirtualPackageOverrides::default();

        // Test Linux 64-bit
        let linux_packages =
            VirtualPackages::detect_for_platform(Subdir::Linux64, &overrides, None).unwrap();
        let linux_names: Vec<String> = linux_packages
            .into_generic_virtual_packages()
            .map(|pkg| pkg.name.as_normalized().to_string())
            .collect();
        assert!(linux_names.contains(&"__linux".to_string()));
        assert!(linux_names.contains(&"__glibc".to_string()));
        assert!(linux_names.contains(&"__archspec".to_string()));
        assert!(linux_names.contains(&"__unix".to_string()));

        // Test macOS ARM64
        let osx_packages =
            VirtualPackages::detect_for_platform(Subdir::OsxArm64, &overrides, None).unwrap();
        let osx_names: Vec<String> = osx_packages
            .into_generic_virtual_packages()
            .map(|pkg| pkg.name.as_normalized().to_string())
            .collect();
        assert!(osx_names.contains(&"__osx".to_string()));
        assert!(osx_names.contains(&"__archspec".to_string()));
        assert!(osx_names.contains(&"__unix".to_string()));

        // Test Windows 64-bit
        let win_packages =
            VirtualPackages::detect_for_platform(Subdir::Win64, &overrides, None).unwrap();
        let win_names: Vec<String> = win_packages
            .into_generic_virtual_packages()
            .map(|pkg| pkg.name.as_normalized().to_string())
            .collect();
        assert!(win_names.contains(&"__win".to_string()));
        assert!(!win_names.contains(&"__unix".to_string()));
        assert!(win_names.contains(&"__archspec".to_string()));
    }

    #[test]
    fn baseline_only_fills_slots_the_platform_carries() {
        let linux = VirtualPackages::baseline_for_platform(Subdir::Linux64);
        assert!(linux.linux.is_some());
        assert!(linux.libc.is_some());
        assert!(linux.unix);
        assert!(linux.win.is_none());
        assert!(linux.osx.is_none());

        let win = VirtualPackages::baseline_for_platform(Subdir::Win64);
        assert!(win.win.is_some());
        assert!(!win.unix);
        assert!(win.linux.is_none());
        assert!(win.libc.is_none());
        assert!(win.osx.is_none());

        let osx = VirtualPackages::baseline_for_platform(Subdir::OsxArm64);
        assert!(osx.osx.is_some());
        assert!(osx.unix);
        assert!(osx.linux.is_none());
        assert!(osx.libc.is_none());
        assert!(osx.win.is_none());
    }

    #[test]
    fn baseline_assumes_no_gpu() {
        // The GPU slots are valid on any platform, but nothing is assumed to
        // have a GPU -- they only appear once something detects or declares them.
        for platform in [Subdir::Linux64, Subdir::Win64, Subdir::OsxArm64] {
            let baseline = VirtualPackages::baseline_for_platform(platform);
            assert!(baseline.cuda.is_none(), "{platform}");
            assert!(baseline.cuda_arch.is_none(), "{platform}");
            assert!(baseline.amdgpu.is_none(), "{platform}");
            assert!(baseline.amdgpu_arch.is_none(), "{platform}");
        }
    }

    #[test]
    fn baseline_uses_the_documented_default_versions() {
        let linux = VirtualPackages::baseline_for_platform(Subdir::Linux64);
        assert_eq!(
            linux.linux.unwrap().version,
            defaults::default_linux_version()
        );
        let libc = linux.libc.unwrap();
        assert_eq!(libc.family, "glibc");
        assert_eq!(
            libc.version,
            defaults::default_glibc_version(Subdir::Linux64)
        );

        let osx = VirtualPackages::baseline_for_platform(Subdir::OsxArm64);
        assert_eq!(
            osx.osx.unwrap().version,
            defaults::default_mac_os_version(Subdir::OsxArm64).unwrap()
        );

        let win = VirtualPackages::baseline_for_platform(Subdir::Win64);
        assert_eq!(
            win.win.unwrap().version.unwrap(),
            defaults::default_windows_version()
        );

        assert_eq!(
            VirtualPackages::baseline_for_platform(Subdir::Linux64).archspec,
            Archspec::from_platform(Subdir::Linux64)
        );
    }

    /// conda-forge builds `linux-riscv64` against a much newer `glibc` than the
    /// RHEL 8 baseline the other Linux platforms use, so assuming 2.28 there
    /// would make every package look uninstallable.
    #[test]
    fn baseline_assumes_a_newer_glibc_on_riscv64() {
        let riscv = VirtualPackages::baseline_for_platform(Subdir::LinuxRiscv64);
        let libc = riscv.libc.expect("__glibc should be present");
        assert_eq!(libc.family, "glibc");
        assert_eq!(
            libc.version,
            Version::from_str("2.39", ParseStrictness::Strict).unwrap()
        );

        // Other Linux platforms keep the RHEL 8 baseline.
        assert_eq!(
            VirtualPackages::baseline_for_platform(Subdir::Linux64)
                .libc
                .expect("__glibc should be present")
                .version,
            Version::from_str("2.28", ParseStrictness::Strict).unwrap()
        );
    }

    /// The baseline is what `detect_for_platform` falls back to, so for a
    /// platform this machine cannot run the two must agree on every slot the
    /// host has nothing to say about.
    #[test]
    fn baseline_matches_cross_compiled_detection() {
        let current = Subdir::current().expect("host platform");
        let target = if current.is_linux() {
            Subdir::Win64
        } else {
            Subdir::Linux64
        };

        let baseline = VirtualPackages::baseline_for_platform(target);
        let detected =
            VirtualPackages::detect_for_platform(target, &VirtualPackageOverrides::default(), None)
                .unwrap();

        assert_eq!(baseline.win, detected.win);
        assert_eq!(baseline.unix, detected.unix);
        assert_eq!(baseline.linux, detected.linux);
        assert_eq!(baseline.osx, detected.osx);
        assert_eq!(baseline.libc, detected.libc);
    }

    #[test]
    fn test_cross_platform_default_versions() {
        // When targeting a platform whose virtual packages cannot be detected
        // on the host, the pixi default versions are used instead of 0. The
        // host's own platform family is skipped because there the detected
        // (host) versions take precedence over the defaults.
        let overrides = VirtualPackageOverrides::default();
        let current = Subdir::current().expect("host platform");

        if !current.is_linux() {
            let packages =
                VirtualPackages::detect_for_platform(Subdir::Linux64, &overrides, None).unwrap();
            assert_eq!(
                packages.linux.expect("__linux should be present").version,
                defaults::default_linux_version()
            );
            let libc = packages.libc.expect("__glibc should be present");
            assert_eq!(libc.family, "glibc");
            assert_eq!(
                libc.version,
                defaults::default_glibc_version(Subdir::Linux64)
            );
        }

        if !current.is_osx() {
            let packages =
                VirtualPackages::detect_for_platform(Subdir::OsxArm64, &overrides, None).unwrap();
            assert_eq!(
                packages.osx.expect("__osx should be present").version,
                defaults::default_mac_os_version(Subdir::OsxArm64).unwrap()
            );
        }

        if !current.is_windows() {
            let packages =
                VirtualPackages::detect_for_platform(Subdir::Win64, &overrides, None).unwrap();
            assert_eq!(
                packages.win.expect("__win should be present").version,
                Some(defaults::default_windows_version())
            );
        }
    }

    #[test]
    fn test_ios_android_virtual_packages() {
        // Cross-compiling to an ios-* subdir yields __ios (falling back to
        // version 0) plus __unix, but not __osx.
        let ios_packages = VirtualPackages::detect_for_platform(
            Subdir::IosArm64,
            &VirtualPackageOverrides::default(),
            None,
        )
        .unwrap();
        let ios_names: Vec<String> = ios_packages
            .into_generic_virtual_packages()
            .map(|pkg| pkg.name.as_normalized().to_string())
            .collect();
        assert!(ios_names.contains(&"__ios".to_string()));
        assert!(ios_names.contains(&"__unix".to_string()));
        assert!(!ios_names.contains(&"__osx".to_string()));

        // The __ios version can be overridden (mirrors CONDA_OVERRIDE_OSX).
        let overrides = VirtualPackageOverrides {
            ios: Some(Override::String("15.0".to_string())),
            ..Default::default()
        };
        let ios_packages =
            VirtualPackages::detect_for_platform(Subdir::IosSimulatorArm64, &overrides, None)
                .unwrap();
        let ios = ios_packages
            .into_generic_virtual_packages()
            .find(|pkg| pkg.name.as_normalized() == "__ios")
            .expect("__ios should be present");
        assert_eq!(
            ios.version,
            Version::from_str("15.0", ParseStrictness::Strict).unwrap()
        );

        // Cross-compiling to an android-* subdir yields __android plus __unix,
        // but not __linux.
        let android_packages = VirtualPackages::detect_for_platform(
            Subdir::AndroidAarch64,
            &VirtualPackageOverrides::default(),
            None,
        )
        .unwrap();
        let android_names: Vec<String> = android_packages
            .into_generic_virtual_packages()
            .map(|pkg| pkg.name.as_normalized().to_string())
            .collect();
        assert!(android_names.contains(&"__android".to_string()));
        assert!(android_names.contains(&"__unix".to_string()));
        assert!(!android_names.contains(&"__linux".to_string()));

        // The __android version (API level) can be overridden.
        let overrides = VirtualPackageOverrides {
            android: Some(Override::String("21".to_string())),
            ..Default::default()
        };
        let android_packages =
            VirtualPackages::detect_for_platform(Subdir::AndroidArmV7a, &overrides, None).unwrap();
        let android = android_packages
            .into_generic_virtual_packages()
            .find(|pkg| pkg.name.as_normalized() == "__android")
            .expect("__android should be present");
        assert_eq!(
            android.version,
            Version::from_str("21", ParseStrictness::Strict).unwrap()
        );
    }

    #[test]
    fn test_is_valid_cuda_version_format() {
        // Valid formats
        assert!(cuda::is_valid_cuda_version_format("8.6"));
        assert!(cuda::is_valid_cuda_version_format("7.5"));
        assert!(cuda::is_valid_cuda_version_format("10.2"));
        assert!(cuda::is_valid_cuda_version_format("0.0"));
        assert!(cuda::is_valid_cuda_version_format("12.0"));

        // Invalid formats - not major.minor
        assert!(!cuda::is_valid_cuda_version_format("8"));
        assert!(!cuda::is_valid_cuda_version_format("8.6.1"));
        assert!(!cuda::is_valid_cuda_version_format("8.6.1.0"));
        assert!(!cuda::is_valid_cuda_version_format(""));
        assert!(!cuda::is_valid_cuda_version_format(".6"));
        assert!(!cuda::is_valid_cuda_version_format("8."));
        assert!(!cuda::is_valid_cuda_version_format("."));

        // Invalid formats - non-digit characters
        assert!(!cuda::is_valid_cuda_version_format("8.6a"));
        assert!(!cuda::is_valid_cuda_version_format("a.6"));
        assert!(!cuda::is_valid_cuda_version_format("8.b"));
        assert!(!cuda::is_valid_cuda_version_format("eight.six"));
        assert!(!cuda::is_valid_cuda_version_format("8-6"));
        assert!(!cuda::is_valid_cuda_version_format("8_6"));
    }

    #[test]
    fn test_parse_cuda_arch() {
        // Test parsing valid version format
        let cuda_arch = CudaArch::parse_version("8.6").unwrap();
        assert_eq!(
            cuda_arch.version,
            Version::from_str("8.6", ParseStrictness::Strict).unwrap()
        );

        let cuda_arch = CudaArch::parse_version("7.5").unwrap();
        assert_eq!(
            cuda_arch.version,
            Version::from_str("7.5", ParseStrictness::Strict).unwrap()
        );

        let cuda_arch = CudaArch::parse_version("9.0").unwrap();
        assert_eq!(
            cuda_arch.version,
            Version::from_str("9.0", ParseStrictness::Strict).unwrap()
        );

        // Test invalid version format (should return error)
        assert!(CudaArch::parse_version("invalid").is_err());
        assert!(CudaArch::parse_version("8").is_err());
        assert!(CudaArch::parse_version("8.6.1").is_err());

        // Test override via environment variable
        let env_var_name = format!("{}_{}", CudaArch::DEFAULT_ENV_NAME, "test123");
        temp_env::with_var(&env_var_name, Some("7.5"), || {
            let result = CudaArch::detect(Some(&Override::EnvVar(env_var_name.clone()))).unwrap();
            assert!(result.is_some());
            let cuda_arch = result.unwrap();
            assert_eq!(
                cuda_arch.version,
                Version::from_str("7.5", ParseStrictness::Strict).unwrap()
            );
        });
    }

    #[test]
    fn test_cuda_arch_coupling() {
        // Test that cuda_arch is absent when cuda is absent (CEP requirement)
        // Even with cuda_arch override, it should be None if cuda is None

        // Case 1: Both not present - cuda_arch should be None
        let overrides = VirtualPackageOverrides::default();
        let packages = VirtualPackages::detect(&overrides, None).unwrap();
        // If cuda is None, cuda_arch must also be None
        if packages.cuda.is_none() {
            assert!(
                packages.cuda_arch.is_none(),
                "cuda_arch should be None when cuda is None"
            );
        }

        // Case 2: cuda_arch override with no cuda - cuda_arch should be None
        let cuda_arch_override = Override::String("8.6".to_string());
        let overrides = VirtualPackageOverrides {
            cuda: None, // No cuda
            cuda_arch: Some(cuda_arch_override),
            ..Default::default()
        };
        let packages = VirtualPackages::detect(&overrides, None).unwrap();
        if packages.cuda.is_none() {
            assert!(
                packages.cuda_arch.is_none(),
                "cuda_arch should be None when cuda is None, even with override"
            );
        }

        // Case 3: Both have overrides - cuda_arch should be present
        let cuda_override = Override::String("12.0".to_string());
        let cuda_arch_override = Override::String("8.6".to_string());
        let overrides = VirtualPackageOverrides {
            cuda: Some(cuda_override),
            cuda_arch: Some(cuda_arch_override),
            ..Default::default()
        };
        let packages = VirtualPackages::detect(&overrides, None).unwrap();
        assert!(
            packages.cuda.is_some(),
            "cuda should be present with override"
        );
        assert!(
            packages.cuda_arch.is_some(),
            "cuda_arch should be present when cuda is present"
        );
        let cuda_arch = packages.cuda_arch.unwrap();
        assert_eq!(
            cuda_arch.version,
            Version::from_str("8.6", ParseStrictness::Strict).unwrap()
        );

        // Case 4: Empty string cuda override (disables cuda) - cuda_arch should be None
        let cuda_override = Override::String("".to_string());
        let cuda_arch_override = Override::String("8.6".to_string());
        let overrides = VirtualPackageOverrides {
            cuda: Some(cuda_override),
            cuda_arch: Some(cuda_arch_override),
            ..Default::default()
        };
        let packages = VirtualPackages::detect(&overrides, None).unwrap();
        assert!(
            packages.cuda.is_none(),
            "cuda should be None with empty string override"
        );
        assert!(
            packages.cuda_arch.is_none(),
            "cuda_arch should be None when cuda is disabled via empty string"
        );
    }

    #[test]
    fn amdgpu_override_is_presence_only() {
        // `0` forces the package on, the empty string forces it off, anything
        // else is rejected because the version carries no information.
        assert_eq!(
            AmdGpu::detect(Some(&Override::String("0".to_string()))).unwrap(),
            Some(AmdGpu)
        );
        assert_eq!(
            AmdGpu::detect(Some(&Override::String(String::new()))).unwrap(),
            None
        );
        assert!(AmdGpu::detect(Some(&Override::String("1".to_string()))).is_err());
        assert!(AmdGpu::detect(Some(&Override::String("6.2".to_string()))).is_err());

        let generic: GenericVirtualPackage = AmdGpu.into();
        assert_eq!(generic.name.as_normalized(), "__amdgpu");
        assert_eq!(generic.version, Version::major(0));
        assert_eq!(generic.build_string, "0");
    }

    #[test]
    fn amdgpu_arch_override_requires_isa_version() {
        let arch = AmdGpuArch::parse_version("9.0.10").unwrap();
        assert_eq!(
            arch.version,
            Version::from_str("9.0.10", ParseStrictness::Strict).unwrap()
        );
        // Components are decimal integers; leading zeros normalize away.
        assert_eq!(
            AmdGpuArch::parse_version("11.05.1").unwrap().version,
            Version::from_str("11.5.1", ParseStrictness::Strict).unwrap()
        );

        for invalid in ["gfx90a", "9.0", "9", "9.0.10.0", "9.0.a"] {
            assert!(AmdGpuArch::parse_version(invalid).is_err(), "{invalid:?}");
        }

        let env_var_name = format!("{}_{}", AmdGpuArch::DEFAULT_ENV_NAME, "test123");
        temp_env::with_var(&env_var_name, Some("11.0.0"), || {
            let arch = AmdGpuArch::detect(Some(&Override::EnvVar(env_var_name.clone())))
                .unwrap()
                .expect("override should apply");
            assert_eq!(
                arch.version,
                Version::from_str("11.0.0", ParseStrictness::Strict).unwrap()
            );
        });

        let generic: GenericVirtualPackage = arch.into();
        assert_eq!(generic.name.as_normalized(), "__amdgpu_arch");
        assert_eq!(generic.build_string, "0");
    }

    #[test]
    fn amdgpu_arch_requires_amdgpu() {
        // __amdgpu_arch must be absent when __amdgpu is absent, even when
        // explicitly overridden.
        let overrides = VirtualPackageOverrides {
            amdgpu: Some(Override::String(String::new())),
            amdgpu_arch: Some(Override::String("11.0.0".to_string())),
            ..Default::default()
        };
        let packages = VirtualPackages::detect(&overrides, None).unwrap();
        assert!(packages.amdgpu.is_none());
        assert!(packages.amdgpu_arch.is_none());

        // Both overridden: both present with the given architecture.
        let overrides = VirtualPackageOverrides {
            amdgpu: Some(Override::String("0".to_string())),
            amdgpu_arch: Some(Override::String("11.0.0".to_string())),
            ..Default::default()
        };
        let packages = VirtualPackages::detect(&overrides, None).unwrap();
        assert_eq!(packages.amdgpu, Some(AmdGpu));
        assert_eq!(
            packages.amdgpu_arch.map(|arch| arch.version),
            Some(Version::from_str("11.0.0", ParseStrictness::Strict).unwrap())
        );

        // Presence forced on while the arch is forced off: __amdgpu without
        // __amdgpu_arch is a valid combination (e.g. a driver without HIP).
        let overrides = VirtualPackageOverrides {
            amdgpu: Some(Override::String("0".to_string())),
            amdgpu_arch: Some(Override::String(String::new())),
            ..Default::default()
        };
        let packages = VirtualPackages::detect(&overrides, None).unwrap();
        assert_eq!(packages.amdgpu, Some(AmdGpu));
        assert!(packages.amdgpu_arch.is_none());
    }
}
