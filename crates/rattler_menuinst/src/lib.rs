use std::path::{Path, PathBuf};

use rattler_conda_types::{
    PrefixRecord, Subdir,
    menuinst::{MenuMode, Tracker},
    utils::InvalidPathComponentError,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod render;
pub mod schema;
#[cfg(target_os = "windows")]
mod windows;

use crate::{
    render::BaseMenuItemPlaceholders,
    schema::{MenuInstSchema, MenuItem},
};

mod utils;

/// A non-fatal issue while installing menu items, to be shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MenuInstWarning {
    /// A `freedesktop` menu item was not installed, because its app ID is
    /// already exported from another environment.
    #[error(
        "not exporting '{app_id}' from {prefix}: it is already exported from {}. Remove it there first.",
        describe_owner(.owner)
    )]
    AppIdAlreadyExported {
        /// The app ID of the menu item.
        app_id: String,
        /// The prefix of the menu item.
        prefix: PathBuf,
        /// The prefix the app ID is exported from, or `None` if its desktop
        /// file was not created by menuinst.
        owner: Option<PathBuf>,
    },

    /// A file was not exported, because it would replace a file of another
    /// environment, or one that was not created by menuinst.
    #[error(
        "not exporting {file} because it would replace {target} from {}",
        describe_owner(.owner)
    )]
    FileNotReplaced {
        /// The file in the prefix that was not exported.
        file: PathBuf,
        /// The existing file in the target location.
        target: PathBuf,
        /// The prefix `target` was exported from, or `None` if it was not
        /// created by menuinst.
        owner: Option<PathBuf>,
    },

    /// A D-Bus service file was not exported, because its `Name=` doesn't
    /// match its file name.
    #[error("not exporting D-Bus service {file}: its Name= does not match the file name")]
    DBusServiceNameMismatch {
        /// The D-Bus service file in the prefix.
        file: PathBuf,
    },

    /// The export directory was just added to `XDG_DATA_DIRS`, so the exported
    /// menu items only appear after the next login.
    #[error(
        "{dir} was added to XDG_DATA_DIRS: the exported applications appear after the next login"
    )]
    LoginRequired {
        /// The directory the menu items are exported into.
        dir: PathBuf,
    },
}

/// Describes the owner of a conflicting file for [`MenuInstWarning`].
fn describe_owner(owner: &Option<PathBuf>) -> String {
    match owner {
        Some(prefix) => format!("the environment {}", prefix.display()),
        None => "a file that was not created by menuinst".to_string(),
    }
}

/// The result of installing menu items.
#[derive(Debug, Default)]
pub struct InstalledMenuItems {
    /// The trackers of the installed menu items, needed to remove them again.
    pub trackers: Vec<Tracker>,
    /// Warnings to show to the user.
    pub warnings: Vec<MenuInstWarning>,
}

#[derive(thiserror::Error, Debug)]
pub enum MenuInstError {
    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("deserialization error: {0}")]
    SerdeError(#[from] serde_json::Error),

    #[error("failed to install menu item: {0}")]
    InstallError(String),

    #[error("invalid path: {0}")]
    InvalidPath(PathBuf),

    #[error("the platform of the current host is not a known conda platform")]
    UnknownHostPlatform,

    /// A menu or menu item name from the package's menu schema cannot be used
    /// as a single file or directory name, for example because it contains a
    /// path separator or `..`.
    #[error("invalid menu name: {0}")]
    InvalidMenuName(#[from] InvalidPathComponentError),

    #[cfg(target_os = "linux")]
    #[error("could not quote command with shlex: {0}")]
    ShlexQuoteError(#[from] shlex::QuoteError),

    #[cfg(target_os = "macos")]
    #[error("failed to create plist: {0}")]
    PlistError(#[from] plist::Error),

    #[cfg(target_os = "macos")]
    #[error("duplicate Info.plist property ({0}) found in `info_plist_extra`")]
    PlistDuplicateError(String),

    #[cfg(target_os = "macos")]
    #[error("failed to sign plist: {0}")]
    SigningFailed(String),

    #[error("failed to install menu item: {0}")]
    ActivationError(#[from] rattler_shell::activation::ActivationError),

    #[cfg(target_os = "linux")]
    #[error("failed to install menu item: {0}")]
    XmlError(#[from] quick_xml::Error),

    #[cfg(target_os = "windows")]
    #[error("failed to install menu item: {0}")]
    WindowsError(#[from] ::windows::core::Error),

    #[cfg(target_os = "windows")]
    #[error("failed to register terminal profile: {0}")]
    TerminalProfileError(#[from] windows::TerminalUpdateError),

    #[cfg(target_os = "linux")]
    #[error("menu config location is not a file: {0:?}")]
    MenuConfigNotAFile(PathBuf),

    /// The desktop file named by the `app_id` of a `freedesktop` menu item is
    /// not shipped by the package.
    #[error(
        "the package does not contain the desktop file {0} required by its freedesktop menu item"
    )]
    DesktopFileNotFound(PathBuf),
}

/// Returns true if the given relative path points to a Menu schema JSON file
/// within a package (i.e. `Menu/*.json`).
pub fn is_menu_schema_path(path: &Path) -> bool {
    path.starts_with("Menu/") && path.extension().is_some_and(|ext| ext == "json")
}

/// Installs the menu items of a package from its `Menu/*.json` files.
///
/// Previously installed menu items of the package are removed first. The new
/// ones are stored in the prefix record.
///
/// The returned trackers can be empty even if the package has menu items, e.g.
/// if none applies to `platform` or one was skipped. Skipped menu items are
/// reported in the returned warnings, which should be shown to the user.
pub fn install_menuitems_for_record(
    target_prefix: &Path,
    prefix_record: &PrefixRecord,
    platform: Subdir,
    menu_mode: MenuMode,
) -> Result<InstalledMenuItems, MenuInstError> {
    // Remove the previous menu items, so none are left behind that are gone
    // from the menu files
    let previous_trackers = &prefix_record.installed_system_menus;
    if let Err(e) = remove_menu_items(previous_trackers) {
        tracing::warn!("Failed to remove previously installed menu items: {e}");
    }

    // Look for Menu/*.json files in the package paths
    let menu_files: Vec<_> = prefix_record
        .paths_data
        .paths
        .iter()
        .filter(|path| is_menu_schema_path(&path.relative_path))
        .collect();

    let package_files: Vec<PathBuf> = prefix_record
        .paths_data
        .paths
        .iter()
        .map(|path| path.relative_path.clone())
        .collect();

    // Stores the installed menu items in the prefix record
    let write_record = |trackers: Vec<Tracker>| {
        let mut record = prefix_record.clone();
        record.installed_system_menus = trackers;
        record.write_to_path(
            target_prefix.join("conda-meta").join(record.file_name()),
            true,
        )
    };

    let mut installed = InstalledMenuItems::default();
    for menu_file in &menu_files {
        let full_path = target_prefix.join(&menu_file.relative_path);
        match install_menuitems(
            &full_path,
            target_prefix,
            target_prefix,
            platform,
            menu_mode,
            &package_files,
        ) {
            Ok(items) => {
                installed.trackers.extend(items.trackers);
                installed.warnings.extend(items.warnings);
            }
            Err(err) => {
                // Undo the menu items of the previous menu files
                if let Err(e) = remove_menu_items(&installed.trackers) {
                    tracing::warn!("Failed to remove menu items: {e}");
                }
                // The previous menu items are gone too
                if !previous_trackers.is_empty()
                    && let Err(e) = write_record(Vec::new())
                {
                    tracing::warn!("Failed to update the prefix record: {e}");
                }
                return Err(err);
            }
        }
    }

    if !menu_files.is_empty() || !previous_trackers.is_empty() {
        write_record(installed.trackers.clone())?;
    }

    Ok(installed)
}

/// Install menu items from a given schema file.
///
/// `package_files` are the paths, relative to `prefix`, of the files of the
/// package that contains the schema file. Only these files are exported for
/// menu items of the `freedesktop` platform.
pub fn install_menuitems(
    file: &Path,
    prefix: &Path,
    base_prefix: &Path,
    platform: Subdir,
    menu_mode: MenuMode,
    package_files: &[PathBuf],
) -> Result<InstalledMenuItems, MenuInstError> {
    let text = std::fs::read_to_string(file)?;
    let menu_inst: MenuInstSchema = serde_json::from_str(&text)?;
    let placeholders = BaseMenuItemPlaceholders::new(base_prefix, prefix, platform);

    let mut installed = InstalledMenuItems::default();
    for item in menu_inst.menu_items {
        match install_menu_item(
            &menu_inst.menu_name,
            item,
            prefix,
            &placeholders,
            platform,
            menu_mode,
            package_files,
            &mut installed.warnings,
        ) {
            Ok(Some(tracker)) => installed.trackers.push(tracker),
            Ok(None) => {}
            Err(err) => {
                if let Err(e) = remove_menu_items(&installed.trackers) {
                    tracing::warn!("Failed to remove menu items: {e}");
                }
                return Err(err);
            }
        }
    }

    Ok(installed)
}

#[allow(unused_variables, clippy::too_many_arguments)]
fn install_menu_item(
    menu_name: &str,
    item: MenuItem,
    prefix: &Path,
    placeholders: &BaseMenuItemPlaceholders,
    platform: Subdir,
    menu_mode: MenuMode,
    package_files: &[PathBuf],
    warnings: &mut Vec<MenuInstWarning>,
) -> Result<Option<Tracker>, MenuInstError> {
    if platform.is_linux() {
        #[cfg(target_os = "linux")]
        {
            // `freedesktop` takes precedence over `linux`
            if let Some(freedesktop_item) = item.platforms.freedesktop {
                let command = item.command.merge(freedesktop_item.base);
                let tracker = linux::freedesktop::install_menu_item(
                    prefix,
                    freedesktop_item.specific,
                    command,
                    placeholders,
                    menu_mode,
                    package_files,
                    warnings,
                )?;
                return Ok(tracker.map(Tracker::Linux));
            }
            if let Some(linux_item) = item.platforms.linux {
                let command = item.command.merge(linux_item.base);
                let tracker = linux::install_menu_item(
                    menu_name,
                    prefix,
                    linux_item.specific,
                    command,
                    placeholders,
                    menu_mode,
                )?;
                return Ok(Some(Tracker::Linux(tracker)));
            }
        }
    } else if platform.is_osx() {
        #[cfg(target_os = "macos")]
        if let Some(macos_item) = item.platforms.osx {
            let command = item.command.merge(macos_item.base);
            let tracker = macos::install_menu_item(
                prefix,
                macos_item.specific,
                command,
                placeholders,
                menu_mode,
            )?;
            return Ok(Some(Tracker::MacOs(tracker)));
        }
    } else if platform.is_windows() {
        #[cfg(target_os = "windows")]
        if let Some(windows_item) = item.platforms.win {
            let command = item.command.merge(windows_item.base);
            let tracker = windows::install_menu_item(
                menu_name,
                prefix,
                windows_item.specific,
                command,
                placeholders,
                menu_mode,
            )?;
            return Ok(Some(Tracker::Windows(tracker)));
        }
    }
    Ok(None)
}

/// Remove all menu items from a given prefix record.
/// This function will remove the menu items from the system,
/// and update the prefix record with removing the tracker entries
pub fn remove_menuitems_for_record(
    target_prefix: &Path,
    prefix_record: PrefixRecord,
) -> Result<(), MenuInstError> {
    // Remove menu items from the system
    remove_menu_items(&prefix_record.installed_system_menus)?;

    let mut record = prefix_record.clone();
    record.installed_system_menus = Vec::new();

    // Save the updated prefix record
    record.write_to_path(
        target_prefix.join("conda-meta").join(record.file_name()),
        true,
    )?;

    Ok(())
}

/// Remove menu items from a given schema file
pub fn remove_menu_items(tracker: &[Tracker]) -> Result<(), MenuInstError> {
    for el in tracker {
        #[allow(unused)]
        match el {
            Tracker::MacOs(tracker) => {
                #[cfg(target_os = "macos")]
                macos::remove_menu_item(tracker)?;
            }
            Tracker::Linux(tracker) => {
                #[cfg(target_os = "linux")]
                linux::remove_menu_item(tracker)?;
            }
            Tracker::Windows(tracker) => {
                #[cfg(target_os = "windows")]
                windows::remove_menu_item(tracker)?;
            }
        }
    }

    Ok(())
}

#[cfg(test)]
pub mod test {
    use std::path::{Path, PathBuf};

    #[allow(dead_code)]
    pub(crate) fn test_data() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("test-data")
    }
}
