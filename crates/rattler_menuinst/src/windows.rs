use create_shortcut::Shortcut;
use fs_err as fs;
use rattler_conda_types::{
    Subdir,
    menuinst::{WindowsFileExtension, WindowsTerminalProfile, WindowsTracker, WindowsUrlProtocol},
    utils::ensure_safe_path_component,
};
use rattler_shell::{
    activation::{ActivationVariables, Activator, PathModificationBehavior},
    shell,
};
use registry::{FileExtension, UrlProtocol, notify_shell_changes};
use std::{
    io::Write as _,
    path::{Path, PathBuf},
};
use terminal::TerminalProfile;
pub use terminal::TerminalUpdateError;

use crate::{
    MenuInstError, MenuMode,
    render::{BaseMenuItemPlaceholders, MenuItemPlaceholders},
    schema::{Environment, MenuItemCommand, Windows},
    utils::{log_output, slugify},
};

mod create_shortcut;
mod knownfolders;
mod lex;
mod registry;
mod terminal;

use knownfolders::{Folder, UserHandle};

pub struct Directories {
    start_menu: PathBuf,
    quick_launch: Option<PathBuf>,
    desktop: PathBuf,
    windows_terminal_settings_files: Vec<PathBuf>,
}

/// On Windows we can create shortcuts in several places:
/// - Start Menu
/// - Desktop
/// - Quick launch (only for user installs)
impl Directories {
    pub fn create(menu_mode: MenuMode) -> Directories {
        let user_handle = match menu_mode {
            MenuMode::System => UserHandle::Common,
            MenuMode::User => UserHandle::Current,
        };

        let known_folders = knownfolders::Folders::new();
        let start_menu = known_folders
            .get_folder_path(Folder::Start, user_handle)
            .unwrap();
        let quick_launch = if menu_mode == MenuMode::User {
            known_folders
                .get_folder_path(Folder::QuickLaunch, user_handle)
                .ok()
        } else {
            None
        };
        let desktop = known_folders
            .get_folder_path(Folder::Desktop, user_handle)
            .unwrap();

        let windows_terminal_settings_files =
            terminal::windows_terminal_settings_files(menu_mode, &known_folders);

        Directories {
            start_menu,
            quick_launch,
            desktop,
            windows_terminal_settings_files,
        }
    }

    /// Create a fake Directories struct for testing ONLY
    pub fn fake_folders(path: &Path) -> Directories {
        // Prepare the directories
        fs::create_dir_all(path).unwrap();

        let terminal_settings_json = path.join("terminal_settings.json");
        if !terminal_settings_json.exists() {
            // This is for testing only, so we can ignore the result
            fs::write(&terminal_settings_json, "{}").unwrap();
        }

        let start_menu = path.join("Start Menu");
        fs::create_dir_all(&start_menu).unwrap();

        let quick_launch = Some(path.join("Quick Launch"));
        fs::create_dir_all(quick_launch.as_ref().unwrap()).unwrap();

        let desktop = path.join("Desktop");
        fs::create_dir_all(&desktop).unwrap();

        Directories {
            start_menu,
            quick_launch,
            desktop,
            windows_terminal_settings_files: vec![terminal_settings_json],
        }
    }
}

/// How a menu item starts.
enum Launcher {
    /// Runs the activation script in a console window that stays open.
    Terminal { script: PathBuf },
    /// Runs the activation script without a visible window.
    Hidden { script: PathBuf },
    /// Runs the item's command, without activating the prefix.
    Direct { command: Vec<String> },
}

fn system32() -> PathBuf {
    let system_root = std::env::var("SystemRoot").unwrap_or("C:\\Windows".to_string());
    Path::new(&system_root).join("system32")
}

fn powershell_exe() -> String {
    system32()
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
        .to_string_lossy()
        .into_owned()
}

pub struct WindowsMenu {
    menu_name: String,
    prefix: PathBuf,
    name: String,
    item: Windows,
    command: MenuItemCommand,
    directories: Directories,
    placeholders: MenuItemPlaceholders,
    menu_mode: MenuMode,
}

const SHORTCUT_EXTENSION: &str = "lnk";

impl WindowsMenu {
    /// Creates a menu item.
    ///
    /// Fails if `menu_name` or the resolved item name cannot be used as a single
    /// file or directory name, because both are joined onto the shortcut
    /// directories.
    pub fn new(
        menu_name: &str,
        prefix: &Path,
        item: Windows,
        command: MenuItemCommand,
        directories: Directories,
        placeholders: &BaseMenuItemPlaceholders,
        menu_mode: MenuMode,
    ) -> Result<Self, MenuInstError> {
        let name = command.name.resolve(Environment::Base, placeholders);
        ensure_safe_path_component(menu_name)?;
        ensure_safe_path_component(&name)?;

        let shortcut_name = format!("{name}.{SHORTCUT_EXTENSION}");

        let location = directories
            .start_menu
            .join(&shortcut_name)
            .with_extension(SHORTCUT_EXTENSION);

        Ok(Self {
            menu_name: menu_name.to_string(),
            prefix: prefix.to_path_buf(),
            name,
            item,
            command,
            directories,
            placeholders: placeholders.refine(&location),
            menu_mode,
        })
    }

    fn script_content(&self) -> Result<String, MenuInstError> {
        let mut lines = vec![
            "@echo off".to_string(),
            ":: Script generated by conda/menuinst".to_string(),
        ];

        if let Some(pre_command_code) = self.command.precommand.as_ref() {
            lines.push(pre_command_code.resolve(&self.placeholders));
        }

        if self.command.activate.unwrap_or_default() {
            // create a bash activation script and emit it into the script
            let platform = Subdir::current().ok_or(MenuInstError::UnknownHostPlatform)?;
            let activator = Activator::from_path(&self.prefix, shell::CmdExe, platform)?;
            let activation_variables = ActivationVariables {
                path_modification_behavior: PathModificationBehavior::Prepend,
                ..Default::default()
            };
            let activation_env = activator.run_activation(activation_variables, None)?;

            for (k, v) in activation_env {
                lines.push(format!(r#"set "{k}={v}""#));
            }
        }

        let args: Vec<String> = self
            .command
            .command
            .iter()
            .map(|elem| elem.resolve(&self.placeholders))
            .collect();

        lines.push(lex::quote_args(&args).join(" "));

        Ok(lines.join("\n"))
    }

    fn write_script(&self, path: &Path) -> Result<(), MenuInstError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut file = fs::File::create(path)?;
        file.write_all(self.script_content()?.as_bytes())?;

        Ok(())
    }

    fn path_for_script(&self) -> PathBuf {
        self.prefix.join("Menu").join(format!("{}.bat", &self.name))
    }

    /// Decides how the menu item starts, and writes the activation script when
    /// the item activates its prefix.
    fn launcher(&self) -> Result<Launcher, MenuInstError> {
        if !self.command.activate.unwrap_or(false) {
            // Run the command directly. Note: if the target exe is a console-subsystem
            // application, Windows will show a console window. Properly suppressing it
            // would require a GUI-subsystem proxy binary (similar to conda's cwp.py
            // launched via pythonw.exe).
            let command = self
                .command
                .command
                .iter()
                .map(|elem| elem.resolve(&self.placeholders))
                .collect();
            return Ok(Launcher::Direct { command });
        }

        let script = self.path_for_script();
        self.write_script(&script)?;
        if self.command.terminal.unwrap_or(false) {
            Ok(Launcher::Terminal { script })
        } else {
            Ok(Launcher::Hidden { script })
        }
    }

    /// The program followed by its arguments, which start the menu item from a
    /// shortcut or a Windows Terminal profile.
    fn launch_command(&self) -> Result<Vec<String>, MenuInstError> {
        let cmd_exe = system32().join("cmd.exe").to_string_lossy().into_owned();
        let command = match self.launcher()? {
            Launcher::Terminal { script } => vec![
                cmd_exe,
                "/D".to_string(),
                "/K".to_string(),
                format!("\"{}\"", script.to_string_lossy()),
            ],
            Launcher::Hidden { script } => [
                cmd_exe.as_str(),
                "/D",
                "/C",
                "START",
                "/MIN",
                "\"\"",
                &powershell_exe(),
                "-WindowStyle",
                "hidden",
                &format!(
                    "\"start '{}' -WindowStyle hidden\"",
                    script.to_string_lossy()
                ),
            ]
            .map(ToString::to_string)
            .to_vec(),
            Launcher::Direct { command } => command,
        };
        Ok(command)
    }

    /// The command line that file associations and URL protocols run. Windows
    /// replaces its `%1` with the opened file or URL, which reaches the menu
    /// item's command as one argument.
    fn registry_command(&self) -> Result<String, MenuInstError> {
        let cmd_exe = system32().join("cmd.exe");
        let cmd_exe = cmd_exe.to_string_lossy();
        let command = match self.launcher()? {
            Launcher::Terminal { script } => {
                // When the text after `/K` starts with a quote and holds more than two
                // quotes, cmd strips the first and the last one. The outer pair is
                // there for cmd to strip, so the script path and `%1` keep their quotes.
                format!(
                    "{cmd_exe} /D /K \"\"{}\" \"%1\"\"",
                    script.to_string_lossy()
                )
            }
            Launcher::Hidden { script } => {
                // Inside the PowerShell command string, `%1` would be parsed as PowerShell
                // code, so a `'` or `$` in the path changes it, and `Start-Process` drops
                // the quotes of a quoted string. Instead cmd stores the quoted argument in
                // a variable, which PowerShell passes on unchanged, quotes included. No
                // space before `&&`, which would otherwise end up in the value.
                format!(
                    "{cmd_exe} /D /C set MENUINST_ARG1=\"%1\"&& START /MIN \"\" {} -WindowStyle hidden \"start '{}' $env:MENUINST_ARG1 -WindowStyle hidden\"",
                    powershell_exe(),
                    script.to_string_lossy()
                )
            }
            Launcher::Direct { mut command } => {
                if !command.iter().any(|s| s.contains("%1")) {
                    command.push("%1".to_string());
                }
                lex::quote_command_line(&command)
            }
        };
        Ok(command)
    }

    fn precreate(&self) -> Result<(), MenuInstError> {
        if let Some(precreate_code) = self.command.precreate.as_ref() {
            let precreate_code = precreate_code.resolve(&self.placeholders);

            if precreate_code.is_empty() {
                return Ok(());
            }

            let mut temp_file = tempfile::NamedTempFile::with_suffix(".bat")?;
            temp_file.write_all(precreate_code.as_bytes())?;

            // Close file and keep temporary path around
            let path = temp_file.into_temp_path();

            let output = std::process::Command::new("cmd")
                .arg("/c")
                .arg(&path)
                .output()?;

            log_output("precreate", output);
        }
        Ok(())
    }

    fn app_id(&self) -> String {
        match self.item.app_user_model_id.as_ref() {
            Some(aumi) => aumi.resolve(&self.placeholders),
            None => format!(
                "Menuinst.{}",
                slugify(&self.name)
                    .replace(".", "")
                    .chars()
                    .take(128)
                    .collect::<String>()
            ),
        }
    }

    fn create_shortcut(
        &self,
        args: &[String],
        tracker: &mut WindowsTracker,
    ) -> Result<(), MenuInstError> {
        let icon = self
            .command
            .icon
            .as_ref()
            .map(|s| s.resolve(&self.placeholders));

        let workdir = if let Some(workdir) = &self.command.working_dir {
            workdir.resolve(&self.placeholders)
        } else {
            "%HOMEPATH%".to_string()
        };

        if workdir != "%HOMEPATH%" {
            fs::create_dir_all(&workdir)?;
        }

        let app_id = self.app_id();

        // split args into command and arguments
        let Some((command, args)) = args.split_first() else {
            return Ok(());
        };
        let args = lex::quote_args(args).join(" ");

        let link_name = format!("{}.lnk", self.name);

        // install start menu shortcut
        let start_menu_subdir_path = self.directories.start_menu.join(&self.menu_name);
        if !start_menu_subdir_path.exists() {
            fs::create_dir_all(&start_menu_subdir_path)?;
            tracker.start_menu_subdir_path = Some(start_menu_subdir_path.clone());
        }

        let start_menu_link_path = start_menu_subdir_path.join(&link_name);
        let shortcut = Shortcut {
            path: command,
            description: &self.command.description.resolve(&self.placeholders),
            filename: &start_menu_link_path,
            arguments: Some(&args),
            workdir: Some(&workdir),
            iconpath: icon.as_deref(),
            iconindex: Some(0),
            app_id: Some(&app_id),
        };
        create_shortcut::create_shortcut(shortcut)?;
        tracker.shortcuts.push(start_menu_link_path.clone());

        // install desktop shortcut
        if self.item.desktop.unwrap_or(true) {
            let desktop_link_path = self.directories.desktop.join(&link_name);
            let shortcut = Shortcut {
                path: command,
                description: &self.command.description.resolve(&self.placeholders),
                filename: &desktop_link_path,
                arguments: Some(&args),
                workdir: Some(&workdir),
                iconpath: icon.as_deref(),
                iconindex: Some(0),
                app_id: Some(&app_id),
            };

            create_shortcut::create_shortcut(shortcut)?;
            tracker.shortcuts.push(desktop_link_path.clone());
        }

        // install quicklaunch shortcut
        if let Some(quick_launch_dir) = self.directories.quick_launch.as_ref() {
            if self.item.quicklaunch.unwrap_or(false) {
                let quicklaunch_link_path = quick_launch_dir.join(link_name);
                let shortcut = Shortcut {
                    path: command,
                    description: &self.command.description.resolve(&self.placeholders),
                    filename: &quicklaunch_link_path,
                    arguments: Some(&args),
                    workdir: Some(&workdir),
                    iconpath: icon.as_deref(),
                    iconindex: Some(0),
                    app_id: Some(&app_id),
                };

                create_shortcut::create_shortcut(shortcut)?;
                tracker.shortcuts.push(quicklaunch_link_path.clone());
            }
        }
        Ok(())
    }

    fn icon(&self) -> Option<String> {
        self.command
            .icon
            .as_ref()
            .map(|s| s.resolve(&self.placeholders))
    }

    fn register_file_extensions(&self, tracker: &mut WindowsTracker) -> Result<(), MenuInstError> {
        let Some(extensions) = &self.item.file_extensions else {
            return Ok(());
        };

        let icon = self.icon();
        let command = self.registry_command()?;
        let name = &self.name;
        let app_user_model_id = self.app_id();

        for extension in extensions {
            let extension = extension.resolve(&self.placeholders);
            let identifier = format!("{name}.AssocFile{extension}");
            // Generate a friendly type name from the extension, e.g. ".h5" -> "H5 File"
            let ext_no_dot = extension.trim_start_matches('.');
            let friendly_name = if ext_no_dot.is_empty() {
                "File".to_string()
            } else {
                let mut chars = ext_no_dot.chars();
                let first = chars.next().unwrap().to_uppercase().to_string();
                format!("{}{} File", first, chars.as_str())
            };
            let file_extension = FileExtension {
                extension: &extension,
                identifier: &identifier,
                command: &command,
                icon: icon.as_deref(),
                app_name: Some(name),
                app_user_model_id: Some(&app_user_model_id),
                friendly_type_name: Some(&friendly_name),
            };

            registry::register_file_extension(file_extension, self.menu_mode)?;

            tracker.file_extensions.push(WindowsFileExtension {
                extension: extension.clone(),
                identifier: identifier.clone(),
            });
        }

        Ok(())
    }

    fn register_url_protocols(&self, tracker: &mut WindowsTracker) -> Result<bool, MenuInstError> {
        let protocols = match &self.item.url_protocols {
            Some(protocols) if !protocols.is_empty() => protocols,
            _ => return Ok(false),
        };

        let command = self.registry_command()?;
        let icon = self.icon();
        let name = &self.name;
        let app_user_model_id = format!("{name}.Protocol");

        for protocol in protocols {
            let protocol = protocol.resolve(&self.placeholders);
            let identifier = format!("{name}.Protocol{protocol}");

            let url_protocol = UrlProtocol {
                protocol: &protocol,
                command: &command,
                identifier: &identifier,
                icon: icon.as_deref(),
                app_name: Some(name),
                app_user_model_id: Some(&app_user_model_id),
            };

            registry::register_url_protocol(url_protocol, self.menu_mode)?;
            tracker.url_protocols.push(WindowsUrlProtocol {
                protocol: protocol.clone(),
                identifier: identifier.clone(),
            });
        }

        Ok(true)
    }

    fn register_windows_terminal(&self, tracker: &mut WindowsTracker) -> Result<(), MenuInstError> {
        let Some(terminal_profile) = self.item.terminal_profile.as_ref() else {
            return Ok(());
        };

        let terminal_profile = terminal_profile.resolve(&self.placeholders);

        // Windows Terminal passes `%1` on as is, so the item would receive it literally.
        let mut command = self.launch_command()?;
        command.retain(|arg| !lex::is_positional(arg));

        let profile = TerminalProfile {
            name: terminal_profile,
            icon: self.icon(),
            commandline: lex::quote_command_line(&command),
            starting_directory: self
                .command
                .working_dir
                .as_ref()
                .map(|s| s.resolve(&self.placeholders)),
        };

        for location in &self.directories.windows_terminal_settings_files {
            terminal::add_windows_terminal_profile(location, &profile)?;
            tracker.terminal_profiles.push(WindowsTerminalProfile {
                configuration_file: location.clone(),
                identifier: profile.name.clone(),
            });
        }

        Ok(())
    }

    pub fn install(&self, tracker: &mut WindowsTracker) -> Result<(), MenuInstError> {
        let args = self.launch_command()?;
        self.precreate()?;
        self.create_shortcut(&args, tracker)?;
        self.register_file_extensions(tracker)?;
        self.register_url_protocols(tracker)?;
        self.register_windows_terminal(tracker)?;
        notify_shell_changes();
        Ok(())
    }
}

pub(crate) fn install_menu_item(
    menu_name: &str,
    prefix: &Path,
    windows_item: Windows,
    command: MenuItemCommand,
    placeholders: &BaseMenuItemPlaceholders,
    menu_mode: MenuMode,
) -> Result<WindowsTracker, MenuInstError> {
    let mut tracker = WindowsTracker::new(menu_mode);
    let directories = if let Ok(fake_dirs) = std::env::var("MENUINST_FAKE_DIRECTORIES") {
        Directories::fake_folders(Path::new(&fake_dirs))
    } else {
        Directories::create(menu_mode)
    };

    let menu = WindowsMenu::new(
        menu_name,
        prefix,
        windows_item,
        command,
        directories,
        placeholders,
        menu_mode,
    )?;
    menu.install(&mut tracker)?;
    Ok(tracker)
}

pub(crate) fn remove_menu_item(tracker: &WindowsTracker) -> Result<(), MenuInstError> {
    for file in &tracker.shortcuts {
        match fs::remove_file(file) {
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("Failed to remove shortcut {}: {}", file.display(), e);
            }
        }
    }

    if let Some(subdir) = &tracker.start_menu_subdir_path {
        // Check if subdir exists and is empty.
        if subdir.exists() && subdir.read_dir()?.next().is_none() {
            match fs::remove_dir(subdir) {
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(
                        "Failed to remove start menu sub-directory {}: {}",
                        subdir.display(),
                        e
                    );
                }
            }
        }
    }

    let menu_mode = tracker.menu_mode;
    for ext in &tracker.file_extensions {
        match registry::unregister_file_extension(&ext.extension, &ext.identifier, menu_mode) {
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    "Failed to remove file extension {} with identifier {}: {}",
                    ext.extension,
                    ext.identifier,
                    e
                );
            }
        }
    }

    for protocol in &tracker.url_protocols {
        match registry::unregister_url_protocol(&protocol.protocol, &protocol.identifier, menu_mode)
        {
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    "Failed to remove URL protocol {} with identifier {}: {}",
                    protocol.protocol,
                    protocol.identifier,
                    e
                );
            }
        }
    }

    for profile in &tracker.terminal_profiles {
        match terminal::remove_terminal_profile(&profile.configuration_file, &profile.identifier) {
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    "Failed to remove terminal profile {} in {}: {}",
                    profile.identifier,
                    profile.configuration_file.display(),
                    e
                );
            }
        }
    }

    notify_shell_changes();
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::windows::process::CommandExt,
        path::PathBuf,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    use rattler_conda_types::{
        Subdir,
        menuinst::{MenuMode, WindowsTracker},
    };

    use super::{Directories, WindowsMenu};
    use crate::{MenuInstError, render::BaseMenuItemPlaceholders, schema::MenuInstSchema};

    /// Builds a menu item from a schema with the given menu name and item name,
    /// using shortcut directories inside a temporary directory.
    fn new_menu(menu_name: &str, name: &str) -> Result<WindowsMenu, MenuInstError> {
        let tmp_dir = tempfile::tempdir().unwrap();
        let prefix = tmp_dir.path().join("prefix");
        let schema: MenuInstSchema = serde_json::from_value(serde_json::json!({
            "$id": "https://schemas.conda.io/menuinst-1.schema.json",
            "$schema": "https://json-schema.org/draft-07/schema",
            "menu_name": menu_name,
            "menu_items": [{
                "name": name,
                "description": "test",
                "command": ["{{ PREFIX }}/python.exe"],
                "platforms": { "win": {} }
            }]
        }))
        .unwrap();
        let item = schema.menu_items[0].clone();
        let windows = item.platforms.win.unwrap();
        let placeholders =
            BaseMenuItemPlaceholders::new(&prefix, &prefix, Subdir::current().unwrap());

        WindowsMenu::new(
            &schema.menu_name,
            &prefix,
            windows.specific,
            item.command.merge(windows.base),
            Directories::fake_folders(&tmp_dir.path().join("dirs")),
            &placeholders,
            MenuMode::User,
        )
    }

    #[test]
    fn test_accepts_regular_names() {
        assert!(new_menu("Anaconda3 (64-bit)", "Spyder 6 (base)").is_ok());
    }

    #[test]
    fn test_rejects_traversing_item_name() {
        let result = new_menu("Menu", r"..\..\escape");
        assert!(matches!(result, Err(MenuInstError::InvalidMenuName(_))));
    }

    #[test]
    fn test_rejects_traversing_menu_name() {
        let result = new_menu(r"..\escape", "Item");
        assert!(matches!(result, Err(MenuInstError::InvalidMenuName(_))));
    }

    /// Writes the arguments after `--` to the file in `MENUINST_RECORD_OUTPUT`,
    /// one per line. Other tests run the test binary with only this test selected,
    /// as a program that records how Windows split its command line.
    #[test]
    #[ignore = "run by other tests to record its arguments"]
    fn record_arguments() {
        let Some(output) = std::env::var_os("MENUINST_RECORD_OUTPUT") else {
            return;
        };
        let arguments: String = std::env::args()
            .skip_while(|argument| argument != "--")
            .skip(1)
            .map(|argument| argument + "\r\n")
            .collect();
        let output = PathBuf::from(output);
        let partial = output.with_extension("tmp");
        fs::write(&partial, arguments).unwrap();
        fs::rename(&partial, &output).unwrap();
    }

    /// A program and arguments that run [`record_arguments`], to which a menu item
    /// adds the arguments to record.
    fn record_arguments_command() -> Vec<String> {
        let test_name = module_path!()
            .split_once("::")
            .map_or("", |(_, module)| module);
        vec![
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            "--exact".to_string(),
            format!("{test_name}::record_arguments"),
            "--ignored".to_string(),
            "--".to_string(),
        ]
    }

    /// A menu item in a prefix whose path holds a space, which also ends up in the
    /// path of the script that activates the prefix. Its command runs a script that
    /// records the arguments it receives, which [`Recorder::run`] returns.
    struct Recorder {
        tmp_dir: tempfile::TempDir,
        script: String,
        tools: PathBuf,
        output: PathBuf,
    }

    impl Recorder {
        fn new() -> Self {
            let tmp_dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(tmp_dir.path().join("my prefix")).unwrap();
            let tools = tmp_dir.path().join("my tools");
            fs::create_dir_all(&tools).unwrap();
            // Writes its first two arguments, and moves the file into place only once
            // both are written because the hidden PowerShell command returns before
            // the script runs.
            let output = tmp_dir.path().join("arguments.txt");
            let script = tools.join("record.bat");
            fs::write(
                &script,
                format!(
                    "@echo off\r\n>\"{0}.tmp\" echo(%~1\r\n>>\"{0}.tmp\" echo(%~2\r\nmove /y \"{0}.tmp\" \"{0}\" >nul\r\n",
                    output.display()
                ),
            )
            .unwrap();
            let script = script.to_string_lossy().into_owned();
            Self {
                tmp_dir,
                script,
                tools,
                output,
            }
        }

        fn menu(&self, item: serde_json::Value) -> WindowsMenu {
            let prefix = self.tmp_dir.path().join("my prefix");
            let placeholders =
                BaseMenuItemPlaceholders::new(&prefix, &prefix, Subdir::current().unwrap());
            let schema: MenuInstSchema = serde_json::from_value(serde_json::json!({
                "$id": "https://schemas.conda.io/menuinst-1.schema.json",
                "$schema": "https://json-schema.org/draft-07/schema",
                "menu_name": "Menu",
                "menu_items": [item]
            }))
            .unwrap();
            let item = schema.menu_items[0].clone();
            let windows = item.platforms.win.unwrap();
            WindowsMenu::new(
                &schema.menu_name,
                &prefix,
                windows.specific,
                item.command.merge(windows.base),
                Directories::fake_folders(&self.tmp_dir.path().join("dirs")),
                &placeholders,
                MenuMode::User,
            )
            .unwrap()
        }

        /// Hands the command line to `CreateProcess` unchanged, as Explorer and
        /// Windows Terminal do, and returns what the script or
        /// [`record_arguments`] recorded. `MENUINST_TOOLS` holds the directory of
        /// the script.
        fn run(&self, command_line: &str) -> String {
            let (program, arguments) = match command_line.strip_prefix('"') {
                Some(rest) => rest.split_once("\" ").unwrap(),
                None => command_line.split_once(' ').unwrap(),
            };
            let mut child = Command::new(program)
                .raw_arg(arguments)
                .env("MENUINST_TOOLS", &self.tools)
                .env("MENUINST_RECORD_OUTPUT", &self.output)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(60);
            while !self.output.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(100));
            }
            // `cmd /K` keeps running after the script.
            let _ = child.kill();
            child.wait().unwrap();

            let recorded = fs::read_to_string(&self.output)
                .unwrap_or_else(|_| panic!("nothing was recorded for {command_line}"));
            fs::remove_file(&self.output).unwrap();
            recorded
        }
    }

    /// Runs the command registered for file associations and URL protocols with
    /// `%1` replaced by the opened path. The menu item's command must receive that
    /// path as one argument.
    #[test]
    fn test_registry_command_passes_arg1_as_one_argument() {
        let recorder = Recorder::new();
        let script = recorder.script.as_str();
        let opened = recorder
            .tmp_dir
            .path()
            .join("my files")
            .join("it's $HOME.txt");
        let opened = opened.to_string_lossy();

        let one_argument = format!("{opened}\r\n\r\n");
        let program = record_arguments_command();
        let with_program = |arguments: &[&str]| {
            let mut command = program.clone();
            command.extend(arguments.iter().map(ToString::to_string));
            serde_json::json!(command)
        };

        for (activate, terminal, command, expected) in [
            (
                true,
                true,
                serde_json::json!([script, "%1"]),
                one_argument.clone(),
            ),
            (
                true,
                false,
                serde_json::json!([script, "%1"]),
                one_argument.clone(),
            ),
            (
                false,
                false,
                serde_json::json!(["cmd.exe", "/D", "/C", script]),
                one_argument.clone(),
            ),
            (
                false,
                false,
                serde_json::json!(["cmd.exe", "/D", "/C", script, "%1"]),
                one_argument.clone(),
            ),
            (
                false,
                false,
                serde_json::json!(["cmd.exe", "/D", "/C", script, "\"%1\""]),
                one_argument.clone(),
            ),
            (
                false,
                false,
                serde_json::json!(["cmd.exe", "/D", "/C", "%MENUINST_TOOLS%\\record.bat", "%1"]),
                one_argument.clone(),
            ),
            (false, false, with_program(&[]), format!("{opened}\r\n")),
            (
                false,
                false,
                with_program(&["--title=\"My App\"", "--file=%1"]),
                format!("--title=My App\r\n--file={opened}\r\n"),
            ),
        ] {
            let menu = recorder.menu(serde_json::json!({
                "name": "Item",
                "description": "test",
                "command": command,
                "activate": activate,
                "terminal": terminal,
                "platforms": { "win": {} }
            }));

            let registry_command = menu.registry_command().unwrap();
            assert_eq!(
                recorder.run(&registry_command.replace("%1", &opened)),
                expected,
                "activate: {activate}, terminal: {terminal}, command: {registry_command}"
            );
        }
    }

    /// Windows Terminal runs a profile's command line without replacing `%1`, so
    /// the menu item's command must start without arguments.
    #[test]
    fn test_terminal_profile_starts_without_arguments() {
        let recorder = Recorder::new();
        let mut program_with_arg1 = record_arguments_command();
        program_with_arg1.push("%1".to_string());

        for (activate, terminal, command, expected) in [
            (
                true,
                true,
                serde_json::json!([recorder.script, "%*"]),
                "\r\n\r\n",
            ),
            (false, false, serde_json::json!(program_with_arg1), ""),
        ] {
            let menu = recorder.menu(serde_json::json!({
                "name": "Item",
                "description": "test",
                "command": command,
                "activate": activate,
                "terminal": terminal,
                "platforms": { "win": { "terminal_profile": "Profile" } }
            }));

            menu.register_windows_terminal(&mut WindowsTracker::default())
                .unwrap();

            let settings_file = &menu.directories.windows_terminal_settings_files[0];
            let settings: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(settings_file).unwrap()).unwrap();
            let command_line = settings["profiles"]["list"][0]["commandline"]
                .as_str()
                .unwrap();
            assert_eq!(recorder.run(command_line), expected, "{command_line}");
        }
    }
}
