//! Standard configuration file locations shared by rattler-based tools.
//!
//! Configuration comes from two layers:
//!
//! - the **shared** layer: files every rattler-based tool reads. They may
//!   only contain the keys shared by all tools ([`crate::config::CommonConfig`]);
//!   tool-specific keys in these files are ignored with a warning.
//! - the **tool** layer: the tool's own files, which accept the shared keys
//!   plus the tool-specific extension keys.
//!
//! The shared layer lives in the `rattler` directory:
//! `/etc/rattler/config.toml` (`C:\ProgramData\rattler\config.toml` on
//! Windows) and `$XDG_CONFIG_HOME/rattler/config.toml` (or the platform
//! equivalent reported by [`dirs::config_dir`]). `$RATTLER_HOME/config.toml`
//! is honored when the environment variable is set, but unlike the tool
//! layer there is no `~/.rattler` fallback: the shared layer is pure
//! configuration and does not warrant a home directory.
//!
//! Each tool has three conventional configuration locations, from lowest to
//! highest precedence:
//!
//! 1. a system-wide file: `/etc/<tool>/config.toml` (Linux/macOS) or
//!    `C:\ProgramData\<tool>\config.toml` (Windows),
//! 2. a file in the user configuration directory:
//!    `$XDG_CONFIG_HOME/<tool>/config.toml` (or the platform equivalent
//!    reported by [`dirs::config_dir`]),
//! 3. a file in the tool's home directory: `$<TOOL>_HOME/config.toml` if the
//!    environment variable is set (e.g. `PIXI_HOME`), otherwise
//!    `~/.<tool>/config.toml`.
//!
//! [`config_search_paths`] combines both layers for a tool, from lowest to
//! highest precedence: system shared, system tool, user shared, user tool.
//! The user always overrides the system, and within each level the
//! tool-specific file overrides the shared one.
//!
//! System-wide files are [`SystemConfigPath`]s, which are only read through
//! [`SystemConfigPath::read_trusted`]: on Windows, every user may create
//! files under `ProgramData`, so a system-wide file must be owned by, and
//! only be writable by, an administrator, `SYSTEM`, or the current user to
//! take effect.

use std::path::{Path, PathBuf};

#[cfg(windows)]
mod windows;

/// The conventional file name of a configuration file.
pub const CONFIG_FILE_NAME: &str = "config.toml";

/// The directory name of the shared configuration layer.
pub const SHARED_CONFIG_DIR: &str = "rattler";

/// The configuration layer a file belongs to, which determines the keys the
/// file may contain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigLayer {
    /// A file shared by all rattler-based tools; only the common keys are
    /// allowed.
    Shared,
    /// A tool's own file; common keys plus the tool's extension keys are
    /// allowed.
    Tool,
}

/// A system-wide configuration file, which applies to every user of the
/// machine.
///
/// Its contents are only available through [`Self::read_trusted`], which
/// only accepts files owned by an account that may configure the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemConfigPath(PathBuf);

impl SystemConfigPath {
    /// Marks `path` as a system-wide configuration file. Tools with their
    /// own system-wide location use this instead of [`system_config_path`].
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }

    /// The path of the file, for display or for writing to it.
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    /// Reads the file if its owner may configure every user of the machine.
    ///
    /// On Windows, the file must be owned by the `Administrators` group,
    /// `SYSTEM`, or the current user, and no other account may be allowed to
    /// modify it. Both are checked on the opened file, so replacing the file
    /// after the check has no effect. Elsewhere
    /// system-wide files live in directories only `root` can write, and the
    /// file is read without further checks.
    pub fn read_trusted(&self) -> Result<String, SystemConfigError> {
        #[cfg(windows)]
        return windows::read_trusted(&self.0);
        #[cfg(not(windows))]
        return Ok(fs_err::read_to_string(&self.0)?);
    }
}

/// An error reading a [`SystemConfigPath`].
#[derive(Debug, thiserror::Error)]
pub enum SystemConfigError {
    /// The file could not be read.
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// The file is owned by, or can be modified by, an account that must not
    /// configure other users.
    #[error("{} {reason}", path.display())]
    Untrusted {
        /// The path of the refused file.
        path: PathBuf,
        /// Why the file is refused.
        reason: UntrustedReason,
    },
}

/// Why a system-wide configuration file is not trusted. Each variant holds
/// the security identifier of the offending account, such as
/// `S-1-5-32-545` for `Users`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UntrustedReason {
    /// The file is owned by this account.
    Owner(String),
    /// This account is allowed to modify the file.
    Writer(String),
}

impl std::fmt::Display for UntrustedReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Owner(sid) => write!(
                f,
                "is owned by {sid}, not by an administrator, SYSTEM, or the current user"
            ),
            Self::Writer(sid) => write!(
                f,
                "can be modified by {sid}, which is not an administrator, SYSTEM, or the current user"
            ),
        }
    }
}

/// The path of a configuration file and whether it applies system-wide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigPath {
    /// A system-wide file, read only when its owner is trusted.
    System(SystemConfigPath),
    /// A file chosen by or belonging to the current user.
    User(PathBuf),
}

impl ConfigPath {
    /// The path of the file.
    pub fn as_path(&self) -> &Path {
        match self {
            Self::System(path) => path.as_path(),
            Self::User(path) => path,
        }
    }
}

/// A candidate configuration file together with the layer it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLocation {
    /// The path of the configuration file.
    pub path: ConfigPath,
    /// The layer the file belongs to.
    pub layer: ConfigLayer,
}

/// The name of the environment variable pointing at a tool's home directory,
/// e.g. `PIXI_HOME` for `pixi` or `RATTLER_BUILD_HOME` for `rattler-build`.
fn home_env_var(tool: &str) -> String {
    format!("{}_HOME", tool.to_uppercase().replace('-', "_"))
}

/// The system-wide configuration file for a tool:
/// `/etc/<tool>/config.toml`, or `<ProgramData>\<tool>\config.toml` on
/// Windows, where `<ProgramData>` is usually `C:\ProgramData`.
pub fn system_config_path(tool: &str) -> SystemConfigPath {
    #[cfg(windows)]
    let base_path = windows::program_data();
    #[cfg(not(windows))]
    let base_path = PathBuf::from("/etc");

    SystemConfigPath::new(base_path.join(tool).join(CONFIG_FILE_NAME))
}

/// The per-user configuration files for a tool, from lowest to highest
/// precedence. Paths are returned regardless of whether the files exist.
pub fn user_config_paths(tool: &str) -> Vec<PathBuf> {
    [
        // On macOS, honor an explicitly set XDG_CONFIG_HOME even though it
        // is not part of the platform convention used by `dirs`.
        #[cfg(target_os = "macos")]
        std::env::var("XDG_CONFIG_HOME")
            .ok()
            .map(|d| PathBuf::from(d).join(tool).join(CONFIG_FILE_NAME)),
        dirs::config_dir().map(|d| d.join(tool).join(CONFIG_FILE_NAME)),
        tool_home(tool).map(|d| d.join(CONFIG_FILE_NAME)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The home directory of a tool: `$<TOOL>_HOME` if set, otherwise
/// `~/.<tool>`.
pub fn tool_home(tool: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(home_env_var(tool)) {
        Some(PathBuf::from(path))
    } else {
        dirs::home_dir().map(|home| home.join(format!(".{tool}")))
    }
}

/// The system-wide shared configuration file:
/// `/etc/rattler/config.toml`, or `C:\ProgramData\rattler\config.toml` on
/// Windows.
pub fn shared_system_config_path() -> SystemConfigPath {
    system_config_path(SHARED_CONFIG_DIR)
}

/// The per-user shared configuration files, from lowest to highest
/// precedence. Unlike [`user_config_paths`], `$RATTLER_HOME/config.toml` is
/// only included when the environment variable is set: the shared layer has
/// no `~/.rattler` fallback.
pub fn shared_user_config_paths() -> Vec<PathBuf> {
    [
        // On macOS, honor an explicitly set XDG_CONFIG_HOME even though it
        // is not part of the platform convention used by `dirs`.
        #[cfg(target_os = "macos")]
        std::env::var("XDG_CONFIG_HOME").ok().map(|d| {
            PathBuf::from(d)
                .join(SHARED_CONFIG_DIR)
                .join(CONFIG_FILE_NAME)
        }),
        dirs::config_dir().map(|d| d.join(SHARED_CONFIG_DIR).join(CONFIG_FILE_NAME)),
        std::env::var_os(home_env_var(SHARED_CONFIG_DIR))
            .map(|home| PathBuf::from(home).join(CONFIG_FILE_NAME)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// All configuration file locations for a tool, from lowest to highest
/// precedence: the system-wide shared file, the system-wide tool file, the
/// per-user shared files, and the per-user tool files. The user always
/// overrides the system, and within each level the tool file overrides the
/// shared one.
///
/// The returned paths are candidates; they are not checked for existence.
/// Duplicates are removed, keeping the occurrence with the highest
/// precedence; a path that appears in both layers (e.g. `RATTLER_HOME`
/// pointing into a tool's directory) is parsed as a tool file, since the
/// tool layer accepts a superset of the shared keys.
pub fn config_search_paths(tool: &str) -> Vec<ConfigLocation> {
    let system_paths = [shared_system_config_path(), system_config_path(tool)];
    let mut locations: Vec<ConfigLocation> = [
        (
            ConfigPath::System(system_paths[0].clone()),
            ConfigLayer::Shared,
        ),
        (
            ConfigPath::System(system_paths[1].clone()),
            ConfigLayer::Tool,
        ),
    ]
    .into_iter()
    .chain(
        shared_user_config_paths()
            .into_iter()
            .map(|path| (ConfigPath::User(path), ConfigLayer::Shared)),
    )
    .chain(
        user_config_paths(tool)
            .into_iter()
            .map(|path| (ConfigPath::User(path), ConfigLayer::Tool)),
    )
    .map(|(path, layer)| ConfigLocation { path, layer })
    .collect();

    let tool_paths: std::collections::HashSet<PathBuf> = locations
        .iter()
        .filter(|location| location.layer == ConfigLayer::Tool)
        .map(|location| location.path.as_path().to_path_buf())
        .collect();

    // Deduplicate by path, keeping the *last* occurrence (highest
    // precedence). A path that also appears in the tool layer keeps the
    // `Tool` parse mode regardless of which occurrence survives, and a path
    // that is also a system-wide path keeps its ownership check.
    let mut seen = std::collections::HashSet::new();
    let mut deduped: Vec<ConfigLocation> = locations
        .drain(..)
        .rev()
        .filter(|location| seen.insert(location.path.as_path().to_path_buf()))
        .map(|location| {
            let layer = if tool_paths.contains(location.path.as_path()) {
                ConfigLayer::Tool
            } else {
                ConfigLayer::Shared
            };
            let path = match system_paths
                .iter()
                .find(|system| system.as_path() == location.path.as_path())
            {
                Some(system) => ConfigPath::System(system.clone()),
                None => location.path,
            };
            ConfigLocation { path, layer }
        })
        .collect();
    deduped.reverse();
    deduped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_env_var_is_derived_from_tool_name() {
        assert_eq!(home_env_var("pixi"), "PIXI_HOME");
        assert_eq!(home_env_var("rattler-build"), "RATTLER_BUILD_HOME");
    }

    #[test]
    fn shared_user_paths_have_no_dotdir_fallback() {
        // Without RATTLER_HOME set, the shared layer must not fall back to
        // `~/.rattler` the way `user_config_paths` falls back to `~/.<tool>`.
        if std::env::var_os("RATTLER_HOME").is_none()
            && let Some(home) = dirs::home_dir()
        {
            let dotdir = home.join(".rattler").join(CONFIG_FILE_NAME);
            assert!(
                !shared_user_config_paths().contains(&dotdir),
                "shared layer must not use a ~/.rattler dotdir"
            );
        }
    }

    #[test]
    fn search_paths_interleave_layers_by_level() {
        let locations = config_search_paths("pixi");
        let position =
            |path: &std::path::Path| locations.iter().position(|l| l.path.as_path() == path);

        let system_shared = position(shared_system_config_path().as_path());
        let system_tool = position(system_config_path("pixi").as_path());
        let user_shared = shared_user_config_paths().first().and_then(|p| position(p));
        let user_tool = user_config_paths("pixi").first().and_then(|p| position(p));

        if let (Some(system_shared), Some(system_tool)) = (system_shared, system_tool) {
            assert!(
                system_shared < system_tool,
                "system tool config must override system shared config"
            );
        }
        if let (Some(system_tool), Some(user_shared)) = (system_tool, user_shared) {
            assert!(
                system_tool < user_shared,
                "user shared config must override system tool config"
            );
        }
        if let (Some(user_shared), Some(user_tool)) = (user_shared, user_tool) {
            assert!(
                user_shared < user_tool,
                "user tool config must override user shared config"
            );
        }
    }

    #[test]
    fn search_paths_mark_layers() {
        let locations = config_search_paths("pixi");
        let tool_paths: Vec<PathBuf> = [system_config_path("pixi").as_path().to_path_buf()]
            .into_iter()
            .chain(user_config_paths("pixi"))
            .collect();
        for location in &locations {
            let path = location.path.as_path();
            let is_shared_path = path == shared_system_config_path().as_path()
                || shared_user_config_paths()
                    .iter()
                    .any(|shared| shared == path);
            // A path in both layers is parsed as a tool file.
            match location.layer {
                ConfigLayer::Shared => {
                    assert!(is_shared_path && !tool_paths.iter().any(|tool| tool == path));
                }
                ConfigLayer::Tool => assert!(tool_paths.iter().any(|tool| tool == path)),
            }
        }
    }
}
