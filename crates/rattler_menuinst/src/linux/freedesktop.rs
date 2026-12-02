//! Implementation of the `freedesktop` platform of `menuinst`.
//!
//! A `freedesktop` menu item names the app ID of a desktop file that the
//! package ships, `$PREFIX/share/applications/<app_id>.desktop`. It is
//! exported together with the icons, D-Bus services, MIME definitions,
//! `AppStream` metadata and search providers of the same app ID.
//!
//! Desktop files and D-Bus services are rewritten so that `Exec=` runs in the
//! environment, and get an `X-Menuinst-Prefix` marker. All other files are
//! symbolic links into the prefix. Both tell which prefix an exported file
//! belongs to, so that an app ID is only exported from one environment.

use std::{
    collections::{BTreeSet, HashSet},
    path::{Component, Path, PathBuf},
    process::Command,
    time::Duration,
};

use fs_err as fs;
use rattler_conda_types::menuinst::{FreedesktopExport, LinuxTracker, MenuMode};

use super::{
    activation_env,
    desktop_file::{self, DESKTOP_ENTRY_GROUP, Edit, Line},
};
use crate::{
    MenuInstError, MenuInstWarning,
    render::BaseMenuItemPlaceholders,
    schema::{Freedesktop, MenuItemCommand},
    utils::{log_output, run_pre_create_command},
};

/// The key that marks rewritten files with the prefix they were exported from.
const MARKER_KEY: &str = "X-Menuinst-Prefix";

/// File extensions of icons that are exported.
const ICON_EXTENSIONS: &[&str] = &["png", "svg", "svgz", "xpm", "ico"];

/// The directory, relative to the user data directory, that files are
/// exported into in user mode.
const USER_EXPORT_DIR: &str = "menuinst/exports/share";

/// The `environment.d` file, relative to the user config directory, that adds
/// [`USER_EXPORT_DIR`] to `XDG_DATA_DIRS`. Systemd user sessions read it at
/// login.
const ENVIRONMENT_D_FILE: &str = "environment.d/60-menuinst.conf";

/// The content of [`ENVIRONMENT_D_FILE`]. systemd expands the variables at
/// login, so the file doesn't contain any path and is the same for everyone.
const ENVIRONMENT_D_CONTENT: &str = "\
# Written by menuinst: makes the applications exported by conda environments
# visible to the desktop session. Takes effect after the next login.
XDG_DATA_DIRS=\"${XDG_DATA_HOME:-$HOME/.local/share}/menuinst/exports/share:${XDG_DATA_DIRS:-/usr/local/share/:/usr/share/}\"
";

/// The type of an exported file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    DesktopFile,
    Icon,
    DBusService,
    MimeInfo,
    Metainfo,
    SearchProvider,
    KRunnerPlugin,
}

impl Kind {
    /// Returns true if files of this kind are rewritten, false if they are
    /// linked.
    fn is_rewritten(self) -> bool {
        matches!(self, Kind::DesktopFile | Kind::DBusService)
    }

    /// Determines the kind of file from its location relative to `share`
    /// (or the data directory), together with the part of the file name that
    /// has to match the app ID.
    fn from_location(rel: &Path) -> Option<(Kind, &str)> {
        let components = rel
            .components()
            .map(|c| match c {
                Component::Normal(c) => c.to_str(),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;

        match components.as_slice() {
            ["applications", name] => Some((Kind::DesktopFile, name.strip_suffix(".desktop")?)),
            ["icons", _theme, .., name] => {
                let (stem, extension) = name.rsplit_once('.')?;
                ICON_EXTENSIONS
                    .contains(&extension)
                    .then_some((Kind::Icon, stem))
            }
            ["dbus-1", "services", name] => {
                Some((Kind::DBusService, name.strip_suffix(".service")?))
            }
            ["mime", "packages", name] => Some((Kind::MimeInfo, name.strip_suffix(".xml")?)),
            ["metainfo", "releases", name] => {
                Some((Kind::Metainfo, name.strip_suffix(".releases.xml")?))
            }
            ["metainfo", name] => Some((Kind::Metainfo, name.strip_suffix(".xml")?)),
            ["gnome-shell", "search-providers", name] => {
                Some((Kind::SearchProvider, name.strip_suffix(".ini")?))
            }
            ["krunner", "dbusplugins", name] => {
                Some((Kind::KRunnerPlugin, name.strip_suffix(".desktop")?))
            }
            _ => None,
        }
    }
}

/// Returns true if `name` (without extension) matches the app ID, i.e. it is
/// equal to it or starts with `<app_id>.` or `<app_id>-`.
fn matches_app_id(name: &str, app_id: &str) -> bool {
    name.strip_prefix(app_id)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.') || rest.starts_with('-'))
}

/// Determines whether a file at `rel` (relative to `share`) is exported for
/// the given app ID, and if so, what kind of file it is.
fn select(rel: &Path, app_id: &str, icon_names: &HashSet<String>) -> Option<Kind> {
    let (kind, name) = Kind::from_location(rel)?;
    let selected = match kind {
        Kind::DesktopFile => name == app_id,
        Kind::Icon => matches_app_id(name, app_id) || icon_names.contains(name),
        Kind::DBusService => {
            name == app_id
                || name
                    .strip_prefix(app_id)
                    .is_some_and(|rest| rest.starts_with('.'))
        }
        Kind::MimeInfo | Kind::Metainfo | Kind::SearchProvider | Kind::KRunnerPlugin => {
            matches_app_id(name, app_id)
        }
    };
    selected.then_some(kind)
}

/// Who a file in a target location belongs to.
#[derive(Debug, PartialEq, Eq)]
enum Ownership {
    /// There is no file.
    Missing,
    /// The file was exported from `prefix`. It is stale if its source no
    /// longer exists.
    Owned { prefix: PathBuf, stale: bool },
    /// The file was not exported by menuinst.
    Foreign,
}

impl Ownership {
    /// Returns true if a file with this ownership may be (over)written by an
    /// export from `prefix`.
    fn may_be_replaced_by(&self, prefix: &Path) -> bool {
        match self {
            Ownership::Missing => true,
            Ownership::Owned {
                prefix: owner,
                stale,
            } => *stale || owner == prefix,
            Ownership::Foreign => false,
        }
    }

    /// Returns the prefix the file was exported from, or `None` if it was not
    /// exported by menuinst.
    fn owner(&self) -> Option<PathBuf> {
        match self {
            Ownership::Owned { prefix, .. } => Some(prefix.clone()),
            _ => None,
        }
    }

    fn describe(&self) -> String {
        match self {
            Ownership::Owned { prefix, .. } => format!("the environment {}", prefix.display()),
            _ => "a file that was not created by menuinst".to_string(),
        }
    }
}

/// Determines who the file at `target` belongs to. `rel` is its path relative
/// to the data directory, which is equal to the path of its source relative to
/// `$PREFIX/share`.
fn ownership(target: &Path, rel: &Path, kind: Kind) -> Ownership {
    let Ok(metadata) = std::fs::symlink_metadata(target) else {
        return Ownership::Missing;
    };

    if metadata.file_type().is_symlink() {
        let Ok(link) = std::fs::read_link(target) else {
            return Ownership::Foreign;
        };
        let link = match target.parent() {
            Some(parent) if link.is_relative() => parent.join(link),
            _ => link,
        };
        match strip_path_suffix(&link, &Path::new("share").join(rel)) {
            Some(prefix) => Ownership::Owned {
                prefix,
                stale: !link.exists(),
            },
            None => Ownership::Foreign,
        }
    } else if kind.is_rewritten() && metadata.is_file() {
        let Ok(content) = std::fs::read_to_string(target) else {
            return Ownership::Foreign;
        };
        match read_marker(&content, kind) {
            Some(prefix) => {
                let stale = !prefix.join("share").join(rel).is_file();
                Ownership::Owned { prefix, stale }
            }
            None => Ownership::Foreign,
        }
    } else {
        Ownership::Foreign
    }
}

/// Removes `suffix` from the end of `path`, component-wise.
fn strip_path_suffix(path: &Path, suffix: &Path) -> Option<PathBuf> {
    let path: Vec<_> = path.components().collect();
    let suffix: Vec<_> = suffix.components().collect();
    let split = path.len().checked_sub(suffix.len())?;
    (path[split..] == suffix[..]).then(|| path[..split].iter().collect())
}

/// Reads the `X-Menuinst-Prefix` marker of a rewritten file.
fn read_marker(content: &str, kind: Kind) -> Option<PathBuf> {
    content.lines().find_map(|line| {
        let line = line.trim();
        let line = match kind {
            Kind::DBusService => line.strip_prefix('#')?.trim_start(),
            _ => line,
        };
        let value = line.strip_prefix(MARKER_KEY)?.trim_start();
        let value = value.strip_prefix('=')?.trim();
        (!value.is_empty()).then(|| PathBuf::from(value))
    })
}

/// Returns the data directory that files are exported into.
fn data_dir(mode: MenuMode) -> Result<PathBuf, MenuInstError> {
    match mode {
        MenuMode::System => Ok(PathBuf::from("/usr/local/share")),
        // `dirs::data_dir` respects `$XDG_DATA_HOME`
        MenuMode::User => dirs::data_dir()
            .map(|dir| dir.join(USER_EXPORT_DIR))
            .ok_or_else(|| {
                MenuInstError::InstallError("could not determine the user data directory".into())
            }),
    }
}

/// Wraps commands so that they run in the target environment.
///
/// The wrapper is put in front of the unchanged `Exec=` value, so field codes
/// and quoting stay as they are. With activation, `env` finds a bare program
/// name in `$PREFIX/bin` through the activated `PATH`.
struct CommandWrapper {
    /// Activation environment, empty if the environment is not activated
    env: Vec<(String, String)>,
    precommand: Option<String>,
}

impl CommandWrapper {
    /// Returns the arguments that are put in front of the original command.
    fn args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(precommand) = &self.precommand {
            args.push(find_program("bash", "/bin/bash"));
            args.push("-c".to_string());
            args.push(format!("{precommand} && exec \"$@\""));
            args.push("bash".to_string());
        }
        if !self.env.is_empty() {
            args.push(find_program("env", "/usr/bin/env"));
            args.extend(self.env.iter().map(|(k, v)| format!("{k}={v}")));
        }
        args
    }

    /// Rewrites the value of an `Exec` key of a desktop file.
    fn rewrite_desktop_exec(&self, value: &str) -> String {
        // A literal `%` must be written as `%%`, so it isn't read as a field code
        let args: Vec<_> = self.args().iter().map(|a| a.replace('%', "%%")).collect();
        if args.is_empty() {
            return value.to_string();
        }
        format!("{} {value}", desktop_file::join_exec(&args))
    }

    /// Rewrites the value of an `Exec` key of a D-Bus service file.
    fn rewrite_dbus_exec(&self, value: &str) -> Result<String, String> {
        let args = self.args();
        if args.is_empty() {
            return Ok(value.to_string());
        }
        let wrapper =
            shlex::try_join(args.iter().map(String::as_str)).map_err(|e| e.to_string())?;
        Ok(format!("{wrapper} {value}"))
    }
}

/// Returns the absolute path of `name`, or `fallback` if it can't be found.
fn find_program(name: &str, fallback: &str) -> String {
    which::which(name).map_or_else(
        |_| fallback.to_string(),
        |p| p.to_string_lossy().into_owned(),
    )
}

/// Collects the icon names referenced by `Icon=` keys in any group of a
/// desktop file, including their `-symbolic` variants.
fn desktop_file_icon_names(content: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    for (_, line) in desktop_file::lines(content) {
        let Line::Entry {
            key: "Icon", value, ..
        } = line
        else {
            continue;
        };
        let value = value.trim_end();
        // Absolute paths are left unchanged and nothing is exported for them
        if value.is_empty() || value.contains('/') {
            continue;
        }
        let name = match value.rsplit_once('.') {
            Some((stem, extension)) if ICON_EXTENSIONS.contains(&extension) => stem,
            _ => value,
        };
        names.insert(format!("{name}-symbolic"));
        names.insert(name.to_string());
    }
    names
}

/// Rewrites a desktop file: wraps every `Exec=` key, removes `TryExec=` and
/// adds the `X-Menuinst-Prefix` marker.
fn rewrite_desktop_file(
    content: &str,
    wrapper: &CommandWrapper,
    prefix: &Path,
) -> Result<String, String> {
    let mut has_entry_group = false;
    let edited = desktop_file::edit::<String>(content, |line| {
        if line == Line::Group(DESKTOP_ENTRY_GROUP) && !has_entry_group {
            has_entry_group = true;
            return Ok(Edit::Replace(format!(
                "[{DESKTOP_ENTRY_GROUP}]\n{MARKER_KEY}={}",
                prefix.display()
            )));
        }
        let Line::Entry {
            group: Some(group),
            key,
            value,
        } = line
        else {
            return Ok(Edit::Keep);
        };
        let in_entry = group == DESKTOP_ENTRY_GROUP;
        let in_action = group.starts_with("Desktop Action ");
        Ok(match key {
            "TryExec" | MARKER_KEY if in_entry => Edit::Remove,
            "Exec" if in_entry || in_action => Edit::Replace(format!(
                "Exec={}",
                wrapper.rewrite_desktop_exec(value.trim_end())
            )),
            _ => Edit::Keep,
        })
    })?;

    if !has_entry_group {
        return Err(format!("missing [{DESKTOP_ENTRY_GROUP}] group"));
    }
    Ok(edited)
}

/// Rewrites a D-Bus service file: wraps `Exec=`, removes `SystemdService=`
/// and adds the `X-Menuinst-Prefix` marker. Returns `Ok(None)` if the service
/// file must not be exported because its `Name=` doesn't match its file name.
fn rewrite_dbus_service(
    content: &str,
    bus_name: &str,
    wrapper: &CommandWrapper,
    prefix: &Path,
) -> Result<Option<String>, String> {
    let mut name_matches = false;
    let edited = desktop_file::edit::<String>(content, |line| {
        Ok(match line {
            Line::Other(text) if read_marker(text, Kind::DBusService).is_some() => Edit::Remove,
            Line::Entry { key, value, .. } => match key {
                "Name" => {
                    name_matches = value.trim_end() == bus_name;
                    Edit::Keep
                }
                "SystemdService" => Edit::Remove,
                "Exec" => Edit::Replace(format!(
                    "Exec={}",
                    wrapper.rewrite_dbus_exec(value.trim_end())?
                )),
                _ => Edit::Keep,
            },
            _ => Edit::Keep,
        })
    })?;

    if !name_matches {
        return Ok(None);
    }
    Ok(Some(format!(
        "# {MARKER_KEY}={}\n{edited}",
        prefix.display()
    )))
}

/// A file that is exported.
struct ExportedFile {
    /// Path relative to `$PREFIX/share` and to the data directory
    rel: PathBuf,
    kind: Kind,
}

/// Exports the files of a `freedesktop` menu item into a data directory.
struct Exporter<'a> {
    prefix: PathBuf,
    data_dir: PathBuf,
    app_id: &'a str,
    wrapper: CommandWrapper,
    run_triggers: bool,
    /// In user mode, the `environment.d` file that adds `data_dir` to
    /// `XDG_DATA_DIRS`. `None` in system mode, where `data_dir` is in
    /// `XDG_DATA_DIRS` already.
    environment_d_file: Option<PathBuf>,
}

impl Exporter<'_> {
    fn source(&self, rel: &Path) -> PathBuf {
        self.prefix.join("share").join(rel)
    }

    fn target(&self, rel: &Path) -> PathBuf {
        self.data_dir.join(rel)
    }

    /// Selects the files to export from the files of the package.
    fn select_files(
        &self,
        package_files: &[PathBuf],
        icon_names: &HashSet<String>,
    ) -> Vec<ExportedFile> {
        let mut files: Vec<_> = package_files
            .iter()
            .filter_map(|path| path.strip_prefix("share").ok())
            .filter_map(|rel| {
                let kind = select(rel, self.app_id, icon_names)?;
                self.source(rel).is_file().then(|| ExportedFile {
                    rel: rel.to_path_buf(),
                    kind,
                })
            })
            .collect();
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        files.dedup_by(|a, b| a.rel == b.rel);
        files.sort_by_key(|file| file.kind == Kind::DesktopFile);
        files
    }

    /// Returns the content of a rewritten file, or `None` if it must not be
    /// exported.
    fn rewritten_content(
        &self,
        file: &ExportedFile,
        warnings: &mut Vec<MenuInstWarning>,
    ) -> Result<Option<String>, MenuInstError> {
        let source = self.source(&file.rel);
        let content = fs::read_to_string(&source)?;
        let invalid = |e: String| MenuInstError::InstallError(format!("{}: {e}", source.display()));
        match file.kind {
            Kind::DesktopFile => rewrite_desktop_file(&content, &self.wrapper, &self.prefix)
                .map(Some)
                .map_err(invalid),
            Kind::DBusService => {
                let bus_name = file
                    .rel
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                let rewritten =
                    rewrite_dbus_service(&content, bus_name, &self.wrapper, &self.prefix)
                        .map_err(invalid)?;
                if rewritten.is_none() {
                    warnings.push(MenuInstWarning::DBusServiceNameMismatch { file: source });
                }
                Ok(rewritten)
            }
            _ => unreachable!("only rewritten files have content"),
        }
    }

    /// Exports a single file. Returns the path of the exported file, or `None`
    /// if it was skipped.
    fn export_file(
        &self,
        file: &ExportedFile,
        warnings: &mut Vec<MenuInstWarning>,
    ) -> Result<Option<PathBuf>, MenuInstError> {
        let target = self.target(&file.rel);
        let ownership = ownership(&target, &file.rel, file.kind);
        if !ownership.may_be_replaced_by(&self.prefix) {
            warnings.push(MenuInstWarning::FileNotReplaced {
                file: self.source(&file.rel),
                target,
                owner: ownership.owner(),
            });
            return Ok(None);
        }

        let content = if file.kind.is_rewritten() {
            match self.rewritten_content(file, warnings)? {
                Some(content) => Some(content),
                None => return Ok(None),
            }
        } else {
            None
        };

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        // Remove the old file first; writing to a symbolic link would change
        // the file in the prefix it points to.
        if ownership != Ownership::Missing {
            fs::remove_file(&target)?;
        }
        match content {
            Some(content) => fs::write(&target, content)?,
            None => fs_err::os::unix::fs::symlink(self.source(&file.rel), &target)?,
        }
        tracing::debug!("Exported {}", target.display());
        Ok(Some(target))
    }

    /// Exports the menu item. Returns `None` if the app ID is already exported
    /// from another environment. Skipped files are added to `warnings`.
    fn install(
        &self,
        package_files: &[PathBuf],
        precreate: Option<&str>,
        warnings: &mut Vec<MenuInstWarning>,
    ) -> Result<Option<LinuxTracker>, MenuInstError> {
        // The package must ship the desktop file of the app ID
        let desktop_rel = Path::new("applications").join(format!("{}.desktop", self.app_id));
        let desktop_source = self.source(&desktop_rel);
        if !package_files.contains(&Path::new("share").join(&desktop_rel))
            || !desktop_source.is_file()
        {
            return Err(MenuInstError::DesktopFileNotFound(desktop_source));
        }

        // Skip the menu item if another environment exports the app ID
        let ownership = ownership(&self.target(&desktop_rel), &desktop_rel, Kind::DesktopFile);
        if !ownership.may_be_replaced_by(&self.prefix) {
            warnings.push(MenuInstWarning::AppIdAlreadyExported {
                app_id: self.app_id.to_string(),
                prefix: self.prefix.clone(),
                owner: ownership.owner(),
            });
            return Ok(None);
        }

        if let Some(precreate) = precreate {
            run_pre_create_command(precreate)?;
        }

        // Select the files of the app ID, including the icons named in the
        // desktop file
        let icon_names = desktop_file_icon_names(&fs::read_to_string(&desktop_source)?);
        let files = self.select_files(package_files, &icon_names);

        let mut tracker = LinuxTracker {
            install_mode: MenuMode::User,
            freedesktop: Some(FreedesktopExport {
                app_id: self.app_id.to_string(),
                prefix: self.prefix.clone(),
                data_dir: self.data_dir.clone(),
            }),
            ..LinuxTracker::default()
        };

        // Adds the export directory to `XDG_DATA_DIRS`
        if let Some(environment_d_file) = &self.environment_d_file
            && !fs::read_to_string(environment_d_file)
                .is_ok_and(|existing| existing == ENVIRONMENT_D_CONTENT)
        {
            if let Some(parent) = environment_d_file.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(environment_d_file, ENVIRONMENT_D_CONTENT)?;
            warnings.push(MenuInstWarning::LoginRequired {
                dir: self.data_dir.clone(),
            });
        }

        // Export the files and record them in the tracker
        for file in &files {
            match self.export_file(file, warnings) {
                Ok(Some(path)) => tracker.paths.push(path),
                Ok(None) => {}
                Err(e) => {
                    // Undo what was exported so far
                    remove_files(&tracker.paths, &self.prefix, &self.data_dir, false);
                    return Err(e);
                }
            }
        }

        // Refresh the caches of the desktop session
        if self.run_triggers {
            run_triggers(&self.data_dir, &tracker.paths);
        }

        Ok(Some(tracker))
    }
}

/// Removes the given exported files if they are still owned by `prefix`.
/// Returns the removed files.
fn remove_files(paths: &[PathBuf], prefix: &Path, data_dir: &Path, run: bool) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for path in paths {
        let Some((rel, kind)) = path
            .strip_prefix(data_dir)
            .ok()
            .and_then(|rel| Some((rel, Kind::from_location(rel)?.0)))
        else {
            tracing::warn!("Not removing unexpected file {}", path.display());
            continue;
        };
        match ownership(path, rel, kind) {
            Ownership::Owned { prefix: owner, .. } if owner == prefix => {
                match fs::remove_file(path) {
                    Ok(()) => removed.push(path.clone()),
                    Err(e) => tracing::warn!("Could not remove {}: {e}", path.display()),
                }
            }
            Ownership::Missing => {}
            ownership => tracing::debug!(
                "Not removing {}: it now belongs to {}",
                path.display(),
                ownership.describe()
            ),
        }
    }
    if run {
        run_triggers(data_dir, &removed);
    }
    removed
}

/// Runs a command to refresh a cache, logging a warning if it fails. Triggers
/// are best effort, so a missing command is skipped.
fn run_trigger(programs: &[&str], args: &[&std::ffi::OsStr]) -> bool {
    let Some(program) = programs.iter().find_map(|p| which::which(p).ok()) else {
        tracing::debug!(
            "Could not find {}; caches were not refreshed",
            programs.join(" or ")
        );
        return false;
    };
    match Command::new(&program).args(args).output() {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            tracing::warn!("{} failed", program.display());
            log_output(&program.to_string_lossy(), output);
            false
        }
        Err(e) => {
            tracing::warn!("Could not run {}: {e}", program.display());
            false
        }
    }
}

/// Refreshes the caches of the target locations that contain `changed`.
fn run_triggers(data_dir: &Path, changed: &[PathBuf]) {
    let mut desktop = false;
    let mut mime = false;
    let mut dbus = false;
    let mut themes = BTreeSet::new();

    for path in changed {
        let Ok(rel) = path.strip_prefix(data_dir) else {
            continue;
        };
        let mut components = rel.components().map(Component::as_os_str);
        match (
            components.next().and_then(|c| c.to_str()),
            components.next(),
        ) {
            (Some("applications"), _) => desktop = true,
            (Some("mime"), _) => mime = true,
            (Some("dbus-1"), _) => dbus = true,
            (Some("icons"), Some(theme)) => {
                themes.insert(theme.to_os_string());
            }
            _ => {}
        }
    }

    if desktop {
        let dir = data_dir.join("applications");
        run_trigger(&["update-desktop-database"], &[dir.as_os_str()]);
    }
    if mime {
        let dir = data_dir.join("mime");
        run_trigger(&["update-mime-database"], &[dir.as_os_str()]);
    }
    for theme in themes {
        let dir = data_dir.join("icons").join(theme);
        if dir.is_dir() {
            run_trigger(
                &["gtk-update-icon-cache", "gtk4-update-icon-cache"],
                &[
                    "--force".as_ref(),
                    "--ignore-theme-index".as_ref(),
                    dir.as_os_str(),
                ],
            );
        }
    }
    if dbus {
        reload_dbus_config();
    }
}

/// Asks the session bus to reload its configuration, so that it picks up
/// new and removed D-Bus services.
fn reload_dbus_config() {
    const BUS: &str = "org.freedesktop.DBus";
    // Without a session bus (e.g. over SSH) there is nothing to reload
    let connection = match dbus::blocking::Connection::new_session() {
        Ok(connection) => connection,
        Err(e) => {
            tracing::debug!("Not reloading the D-Bus configuration: {e}");
            return;
        }
    };
    let result: Result<(), dbus::Error> = connection
        .with_proxy(BUS, "/org/freedesktop/DBus", Duration::from_secs(5))
        .method_call(BUS, "ReloadConfig", ());
    if let Err(e) = result {
        tracing::warn!("Could not reload the D-Bus configuration: {e}");
    }
}

/// Exports a `freedesktop` menu item.
///
/// `package_files` are the files of the package, relative to the prefix.
/// Returns `None` if the app ID is already exported from another environment.
pub fn install_menu_item(
    prefix: &Path,
    item: Freedesktop,
    command: MenuItemCommand,
    placeholders: &BaseMenuItemPlaceholders,
    menu_mode: MenuMode,
    package_files: &[PathBuf],
    warnings: &mut Vec<MenuInstWarning>,
) -> Result<Option<LinuxTracker>, MenuInstError> {
    let data_dir = data_dir(menu_mode)?;
    let environment_d_file = match menu_mode {
        MenuMode::System => None,
        MenuMode::User => Some(
            dirs::config_dir()
                .ok_or_else(|| {
                    MenuInstError::InstallError(
                        "could not determine the user config directory".into(),
                    )
                })?
                .join(ENVIRONMENT_D_FILE),
        ),
    };
    let tracker = install_into(
        prefix,
        &data_dir,
        environment_d_file,
        item,
        command,
        placeholders,
        package_files,
        true,
        warnings,
    )?;
    Ok(tracker.map(|tracker| LinuxTracker {
        install_mode: menu_mode,
        ..tracker
    }))
}

#[allow(clippy::too_many_arguments)]
fn install_into(
    prefix: &Path,
    data_dir: &Path,
    environment_d_file: Option<PathBuf>,
    item: Freedesktop,
    command: MenuItemCommand,
    placeholders: &BaseMenuItemPlaceholders,
    package_files: &[PathBuf],
    run_triggers: bool,
    warnings: &mut Vec<MenuInstWarning>,
) -> Result<Option<LinuxTracker>, MenuInstError> {
    let prefix = std::path::absolute(prefix)?;
    // The prefix is written unescaped into the `X-Menuinst-Prefix` markers
    if prefix.to_string_lossy().contains(['\\', '\n', '\r', '\t']) {
        return Err(MenuInstError::InstallError(format!(
            "the prefix path '{}' contains characters that can't be stored in a desktop file",
            prefix.display()
        )));
    }
    let app_id = item.app_id.as_str();
    let placeholders = placeholders.refine(
        &data_dir
            .join("applications")
            .join(format!("{app_id}.desktop")),
    );

    let wrapper = CommandWrapper {
        env: if command.activate.unwrap_or(true) {
            activation_env(&prefix)?
        } else {
            Vec::new()
        },
        precommand: command.precommand.map(|p| p.resolve(&placeholders)),
    };

    let exporter = Exporter {
        prefix,
        data_dir: data_dir.to_path_buf(),
        app_id,
        wrapper,
        run_triggers,
        environment_d_file,
    };
    exporter.install(
        package_files,
        command
            .precreate
            .map(|p| p.resolve(&placeholders))
            .as_deref(),
        warnings,
    )
}

/// Removes the files of a `freedesktop` menu item that are still owned by the
/// prefix they were exported from.
pub fn remove_menu_item(paths: &[PathBuf], export: &FreedesktopExport) {
    remove_files(paths, &export.prefix, &export.data_dir, true);
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use fs_err as fs;
    use rattler_conda_types::{Subdir, menuinst::LinuxTracker};
    use tempfile::TempDir;

    use super::*;
    use crate::schema::MenuInstSchema;

    const APP_ID: &str = "org.example.App";

    fn wrapper(prefix: &Path) -> CommandWrapper {
        CommandWrapper {
            env: vec![
                ("CONDA_PREFIX".into(), prefix.display().to_string()),
                ("PATH".into(), format!("{}/bin:/usr/bin", prefix.display())),
            ],
            precommand: None,
        }
    }

    #[test]
    fn test_matches_app_id() {
        assert!(matches_app_id("org.example.App", APP_ID));
        assert!(matches_app_id("org.example.App-symbolic", APP_ID));
        assert!(matches_app_id("org.example.App.SearchProvider", APP_ID));
        assert!(!matches_app_id("org.example.AppHelper", APP_ID));
        assert!(!matches_app_id("org.example", APP_ID));
    }

    #[test]
    fn test_select() {
        let icons: HashSet<String> = ["kdenlive".to_string(), "kdenlive-symbolic".to_string()]
            .into_iter()
            .collect();
        let s = |p: &str| select(Path::new(p), APP_ID, &icons);

        assert_eq!(
            s("applications/org.example.App.desktop"),
            Some(Kind::DesktopFile)
        );
        assert_eq!(s("applications/org.example.App.Other.desktop"), None);
        assert_eq!(
            s("icons/hicolor/scalable/apps/org.example.App.svg"),
            Some(Kind::Icon)
        );
        assert_eq!(
            s("icons/hicolor/symbolic/apps/org.example.App-symbolic.svg"),
            Some(Kind::Icon)
        );
        assert_eq!(s("icons/hicolor/48x48/apps/kdenlive.png"), Some(Kind::Icon));
        assert_eq!(
            s("icons/hicolor/48x48/apps/kdenlive-symbolic.svgz"),
            Some(Kind::Icon)
        );
        assert_eq!(s("icons/hicolor/48x48/apps/org.example.App.txt"), None);
        assert_eq!(
            s("icons/hicolor/48x48/apps/org.example.AppHelper.png"),
            None
        );
        assert_eq!(s("icons/org.example.App.png"), None);
        assert_eq!(
            s("dbus-1/services/org.example.App.service"),
            Some(Kind::DBusService)
        );
        assert_eq!(
            s("dbus-1/services/org.example.App.SearchProvider.service"),
            Some(Kind::DBusService)
        );
        assert_eq!(s("dbus-1/services/org.example.App-foo.service"), None);
        assert_eq!(s("mime/packages/org.example.App.xml"), Some(Kind::MimeInfo));
        assert_eq!(
            s("metainfo/org.example.App.metainfo.xml"),
            Some(Kind::Metainfo)
        );
        assert_eq!(
            s("metainfo/releases/org.example.App.releases.xml"),
            Some(Kind::Metainfo)
        );
        assert_eq!(
            s("gnome-shell/search-providers/org.example.App.SearchProvider.ini"),
            Some(Kind::SearchProvider)
        );
        assert_eq!(
            s("krunner/dbusplugins/org.example.App.desktop"),
            Some(Kind::KRunnerPlugin)
        );
        assert_eq!(s("doc/org.example.App.txt"), None);
    }

    #[test]
    fn test_icon_names() {
        let names = desktop_file_icon_names(
            "[Desktop Entry]\nIcon=foo.png\n\n[Desktop Action new]\nIcon = bar\n[Other]\nIcon=/abs/path.png\nIcon=org.example.App\n",
        );
        let mut names: Vec<_> = names.into_iter().collect();
        names.sort();
        assert_eq!(
            names,
            [
                "bar",
                "bar-symbolic",
                "foo",
                "foo-symbolic",
                "org.example.App",
                "org.example.App-symbolic"
            ]
        );
    }

    #[test]
    fn test_rewrite_desktop_file() {
        let prefix = Path::new("/opt/env");
        let content = "\
# A comment
[Desktop Entry]
Name=App
Name[de]=Anwendung
Exec=app --new-window %U
TryExec=app
Icon=org.example.App
Actions=new;

[Desktop Action new]
Name=New
Exec = app \"--with space\" 100%%

[X-Other]
Exec=untouched
TryExec=untouched
";
        let mut wrapper = wrapper(prefix);
        wrapper.precommand = Some("echo $HOME".into());
        let result = rewrite_desktop_file(content, &wrapper, prefix).unwrap();
        let bash = find_program("bash", "/bin/bash");
        let env = find_program("env", "/usr/bin/env");
        let result = result
            .replace(&prefix.display().to_string(), "<PREFIX>")
            .replace(&bash, "<BASH>")
            .replace(&env, "<ENV>");
        insta::assert_snapshot!(result, @r#"
        # A comment
        [Desktop Entry]
        X-Menuinst-Prefix=<PREFIX>
        Name=App
        Name[de]=Anwendung
        Exec=<BASH> -c "echo \\$HOME && exec \\"\\$@\\"" bash <ENV> CONDA_PREFIX=<PREFIX> PATH=<PREFIX>/bin:/usr/bin app --new-window %U
        Icon=org.example.App
        Actions=new;

        [Desktop Action new]
        Name=New
        Exec=<BASH> -c "echo \\$HOME && exec \\"\\$@\\"" bash <ENV> CONDA_PREFIX=<PREFIX> PATH=<PREFIX>/bin:/usr/bin app "--with space" 100%%

        [X-Other]
        Exec=untouched
        TryExec=untouched
        "#);
        assert_eq!(
            read_marker(&result, Kind::DesktopFile),
            Some(PathBuf::from("<PREFIX>"))
        );
    }

    #[test]
    fn test_rewrite_dbus_service() {
        let prefix = Path::new("/opt/env");
        let content = "[D-BUS Service]\nName=org.example.App\nExec=/opt/env/bin/app --gapplication-service\nSystemdService=app.service\n";
        let result = rewrite_dbus_service(content, APP_ID, &wrapper(prefix), prefix)
            .unwrap()
            .unwrap();
        let env = find_program("env", "/usr/bin/env");
        let result = result.replace(&env, "<ENV>");
        insta::assert_snapshot!(result, @r"
        # X-Menuinst-Prefix=/opt/env
        [D-BUS Service]
        Name=org.example.App
        Exec=<ENV> 'CONDA_PREFIX=/opt/env' 'PATH=/opt/env/bin:/usr/bin' /opt/env/bin/app --gapplication-service
        ");
        assert_eq!(
            read_marker(&result, Kind::DBusService),
            Some(PathBuf::from("/opt/env"))
        );

        // Name does not match the file name
        assert!(
            rewrite_dbus_service(content, "org.example.Other", &wrapper(prefix), prefix)
                .unwrap()
                .is_none()
        );
    }

    /// A prefix containing a package that ships a freedesktop menu item.
    struct TestPrefix {
        _dir: TempDir,
        prefix: PathBuf,
        files: Vec<PathBuf>,
        /// Stands in for the user config directory
        config: TempDir,
    }

    impl TestPrefix {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let prefix = dir.path().join("env");
            let mut prefix_files = Vec::new();
            let mut add = |rel: &str, content: &str| {
                let path = prefix.join(rel);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
                prefix_files.push(PathBuf::from(rel));
            };

            add("bin/app", "");
            add(
                "share/applications/org.example.App.desktop",
                "[Desktop Entry]\nType=Application\nName=App\nExec=app %U\nTryExec=app\nIcon=org.example.App\nDBusActivatable=true\n",
            );
            add(
                "share/icons/hicolor/scalable/apps/org.example.App.svg",
                "<svg/>",
            );
            add(
                "share/icons/hicolor/symbolic/apps/org.example.App-symbolic.svg",
                "<svg/>",
            );
            add("share/icons/hicolor/48x48/apps/other.png", "");
            add(
                "share/dbus-1/services/org.example.App.service",
                "[D-BUS Service]\nName=org.example.App\nExec=/usr/bin/false --gapplication-service\n",
            );
            add(
                "share/dbus-1/services/org.example.App.Broken.service",
                "[D-BUS Service]\nName=org.example.Other\nExec=/usr/bin/false\n",
            );
            add(
                "share/mime/packages/org.example.App.xml",
                "<?xml version=\"1.0\"?>\n<mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\"><mime-type type=\"x/y\"><glob pattern=\"*.y\"/></mime-type></mime-info>\n",
            );
            add(
                "share/metainfo/org.example.App.metainfo.xml",
                "<component/>",
            );
            add(
                "share/gnome-shell/search-providers/org.example.App.search-provider.ini",
                "[Shell Search Provider]\n",
            );
            add("share/doc/org.example.App.txt", "");

            let menu = r#"{
                "$schema": "https://schemas.conda.org/menuinst-1-1-4.schema.json",
                "menu_name": "Example",
                "menu_items": [{
                    "name": "App",
                    "description": "An app",
                    "command": ["{{ BIN_DIR }}/app"],
                    "activate": false,
                    "platforms": {
                        "linux": {},
                        "freedesktop": { "app_id": "org.example.App" }
                    }
                }]
            }"#;
            add("Menu/app.json", menu);

            Self {
                _dir: dir,
                prefix,
                files: prefix_files,
                config: TempDir::new().unwrap(),
            }
        }

        fn environment_d_file(&self) -> PathBuf {
            self.config.path().join(ENVIRONMENT_D_FILE)
        }

        fn install(&self, data_dir: &Path) -> Result<Option<LinuxTracker>, MenuInstError> {
            self.install_with_warnings(data_dir)
                .map(|(tracker, _)| tracker)
        }

        fn install_with_warnings(
            &self,
            data_dir: &Path,
        ) -> Result<(Option<LinuxTracker>, Vec<MenuInstWarning>), MenuInstError> {
            let schema: MenuInstSchema = serde_json::from_str(
                &fs::read_to_string(self.prefix.join("Menu/app.json")).unwrap(),
            )
            .unwrap();
            let item = schema.menu_items.into_iter().next().unwrap();
            let freedesktop = item.platforms.freedesktop.unwrap();
            let placeholders = BaseMenuItemPlaceholders::new(
                &self.prefix,
                &self.prefix,
                Subdir::current().unwrap(),
            );
            let mut warnings = Vec::new();
            let tracker = install_into(
                &self.prefix,
                data_dir,
                Some(self.environment_d_file()),
                freedesktop.specific,
                item.command.merge(freedesktop.base),
                &placeholders,
                &self.files,
                false,
                &mut warnings,
            )?;
            Ok((tracker, warnings))
        }
    }

    /// Removes an export without running the triggers.
    fn remove(tracker: &LinuxTracker) {
        let export = tracker.freedesktop.as_ref().unwrap();
        remove_files(&tracker.paths, &export.prefix, &export.data_dir, false);
    }

    /// Recursively lists all files and symbolic links below `dir`, without
    /// following symbolic links.
    fn walk_files(dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_dir() {
                    pending.push(entry.path());
                } else {
                    files.push(entry.path());
                }
            }
        }
        files
    }

    fn list(data_dir: &Path) -> Vec<String> {
        let mut files: Vec<_> = walk_files(data_dir)
            .into_iter()
            .map(|p| {
                let rel = p.strip_prefix(data_dir).unwrap().display().to_string();
                if p.is_symlink() {
                    format!("{rel} -> link")
                } else {
                    rel
                }
            })
            .collect();
        files.sort();
        files
    }

    #[test]
    fn test_install_and_remove() {
        let data = TempDir::new().unwrap();
        let data_dir = data.path();
        let env = TestPrefix::new();

        let (tracker, warnings) = env.install_with_warnings(data_dir).unwrap();
        let tracker = tracker.unwrap();
        assert_eq!(
            warnings,
            [
                // The data directory is new in `XDG_DATA_DIRS`
                MenuInstWarning::LoginRequired {
                    dir: data_dir.to_path_buf(),
                },
                // The test package ships a D-Bus service whose `Name=` doesn't match
                MenuInstWarning::DBusServiceNameMismatch {
                    file: env
                        .prefix
                        .join("share/dbus-1/services/org.example.App.Broken.service"),
                },
            ]
        );
        insta::assert_debug_snapshot!(list(data_dir), @r#"
        [
            "applications/org.example.App.desktop",
            "dbus-1/services/org.example.App.service",
            "gnome-shell/search-providers/org.example.App.search-provider.ini -> link",
            "icons/hicolor/scalable/apps/org.example.App.svg -> link",
            "icons/hicolor/symbolic/apps/org.example.App-symbolic.svg -> link",
            "metainfo/org.example.App.metainfo.xml -> link",
            "mime/packages/org.example.App.xml -> link",
        ]
        "#);
        assert_eq!(tracker.paths.len(), 7);
        // The desktop file is exported last
        assert!(
            tracker
                .paths
                .last()
                .unwrap()
                .ends_with("org.example.App.desktop")
        );

        // The export directory is added to `XDG_DATA_DIRS`
        assert_eq!(
            fs::read_to_string(env.environment_d_file()).unwrap(),
            ENVIRONMENT_D_CONTENT
        );

        let desktop =
            fs::read_to_string(data_dir.join("applications/org.example.App.desktop")).unwrap();
        assert!(!desktop.contains("TryExec"));
        // `activate` is false and there is no precommand, so `Exec=` is kept
        assert!(desktop.contains("Exec=app %U"));
        assert!(desktop.contains(&format!("X-Menuinst-Prefix={}", env.prefix.display())));

        // Installing again updates the export. `XDG_DATA_DIRS` is unchanged,
        // so no login is required.
        let (tracker, warnings) = env.install_with_warnings(data_dir).unwrap();
        assert_eq!(tracker.unwrap().paths.len(), 7);
        assert!(
            !warnings
                .iter()
                .any(|w| matches!(w, MenuInstWarning::LoginRequired { .. }))
        );
        let tracker = env.install(data_dir).unwrap().unwrap();

        remove(&tracker);
        assert_eq!(list(data_dir), Vec::<String>::new());
    }

    #[test]
    fn test_environment_d_content() {
        // The `environment.d` file adds the directory that `data_dir`
        // returns in user mode
        let value = ENVIRONMENT_D_CONTENT
            .lines()
            .find_map(|line| line.strip_prefix("XDG_DATA_DIRS="))
            .unwrap();
        assert!(value.starts_with(&format!(
            "\"${{XDG_DATA_HOME:-$HOME/.local/share}}/{USER_EXPORT_DIR}:"
        )));
    }

    #[test]
    fn test_one_environment_per_app_id() {
        let data = TempDir::new().unwrap();
        let data_dir = data.path();
        let first = TestPrefix::new();
        let second = TestPrefix::new();

        let first_tracker = first.install(data_dir).unwrap().unwrap();
        // The app ID is already exported from the first environment
        let (tracker, warnings) = second.install_with_warnings(data_dir).unwrap();
        assert!(tracker.is_none());
        assert_eq!(
            warnings,
            [MenuInstWarning::AppIdAlreadyExported {
                app_id: "org.example.App".to_string(),
                prefix: second.prefix.clone(),
                owner: Some(first.prefix.clone()),
            }]
        );

        // Switching: remove from the first, then install from the second
        remove(&first_tracker);
        let second_tracker = second.install(data_dir).unwrap().unwrap();
        assert_eq!(second_tracker.paths.len(), 7);

        // Removing the first again doesn't touch the files of the second
        remove(&first_tracker);
        assert_eq!(list(data_dir).len(), 7);
    }

    #[test]
    fn test_stale_files_are_replaced() {
        let data = TempDir::new().unwrap();
        let data_dir = data.path();
        let first = TestPrefix::new();
        let second = TestPrefix::new();

        first.install(data_dir).unwrap().unwrap();
        // The first environment is deleted without removing its menu items
        fs::remove_dir_all(&first.prefix).unwrap();

        let tracker = second.install(data_dir).unwrap().unwrap();
        assert_eq!(tracker.paths.len(), 7);
        let desktop =
            fs::read_to_string(data_dir.join("applications/org.example.App.desktop")).unwrap();
        assert!(desktop.contains(&format!("X-Menuinst-Prefix={}", second.prefix.display())));
    }

    #[test]
    fn test_foreign_files_are_kept() {
        let data = TempDir::new().unwrap();
        let data_dir = data.path();
        let env = TestPrefix::new();

        // A foreign icon is not overwritten, but the rest is exported
        let icon = data_dir.join("icons/hicolor/scalable/apps/org.example.App.svg");
        fs::create_dir_all(icon.parent().unwrap()).unwrap();
        fs::write(&icon, "foreign").unwrap();
        let (tracker, warnings) = env.install_with_warnings(data_dir).unwrap();
        let tracker = tracker.unwrap();
        assert_eq!(tracker.paths.len(), 6);
        assert_eq!(fs::read_to_string(&icon).unwrap(), "foreign");
        assert!(
            warnings.contains(&MenuInstWarning::FileNotReplaced {
                file: env
                    .prefix
                    .join("share/icons/hicolor/scalable/apps/org.example.App.svg"),
                target: icon.clone(),
                owner: None,
            })
        );
        remove(&tracker);
        assert_eq!(fs::read_to_string(&icon).unwrap(), "foreign");

        // A foreign desktop file blocks the whole export
        let desktop = data_dir.join("applications/org.example.App.desktop");
        fs::create_dir_all(desktop.parent().unwrap()).unwrap();
        fs::write(&desktop, "[Desktop Entry]\n").unwrap();
        assert!(env.install(data_dir).unwrap().is_none());
    }

    #[test]
    fn test_missing_desktop_file() {
        let data = TempDir::new().unwrap();
        let mut env = TestPrefix::new();
        env.files.retain(|f| !f.starts_with("share/applications"));
        assert!(matches!(
            env.install(data.path()),
            Err(MenuInstError::DesktopFileNotFound(_))
        ));
    }
}
