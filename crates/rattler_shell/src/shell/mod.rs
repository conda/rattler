//! This module contains the [`Shell`] trait and implementations for various
//! shells.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fmt::Write,
    path::{Path, PathBuf},
    process::Command,
    str::FromStr,
};

use enum_dispatch::enum_dispatch;
use indexmap::IndexMap;
use itertools::Itertools;
use rattler_conda_types::Subdir;
use thiserror::Error;

use crate::activation::PathModificationBehavior;

/// A trait for generating shell scripts.
/// The trait is implemented for each shell individually.
///
/// # Example
///
/// ```
/// use std::path::PathBuf;
/// use rattler_shell::shell::Bash;
/// use rattler_shell::shell::Shell;
///
/// let mut script = String::new();
/// let shell = Bash::default();
/// shell.set_env_var(&mut script, "FOO", "bar").unwrap();
///
/// assert_eq!(script, "export FOO=bar\n");
/// ```
#[enum_dispatch(ShellEnum)]
pub trait Shell {
    /// Write a command to the script that forces the usage of UTF8-encoding for
    /// the shell script.
    fn force_utf8(&self, _f: &mut impl Write) -> ShellResult {
        Ok(())
    }

    /// Write a command to the script that restores the previous encoding after
    /// the script has finished running.
    fn restore_utf8(&self, _f: &mut impl Write) -> ShellResult {
        Ok(())
    }

    /// Set an env var by `export`-ing it.
    fn set_env_var(&self, f: &mut impl Write, env_var: &str, value: &str) -> ShellResult;

    /// Unset an env var by `unset`-ing it.
    fn unset_env_var(&self, f: &mut impl Write, env_var: &str) -> ShellResult;

    /// Run a script in the current shell.
    fn run_script(&self, f: &mut impl Write, path: &Path) -> ShellResult;

    /// Source completion scripts for the shell from a given prefix path.
    /// Note: the `completions_dir` is the directory where the completions are
    /// stored. You can use [`Self::completion_script_location`] to get the
    /// correct location for a given shell type.
    fn source_completions(&self, _f: &mut impl Write, _completions_dir: &Path) -> ShellResult {
        Ok(())
    }

    /// Test to see if the path can be executed by the shell, based on the
    /// extension of the path.
    fn can_run_script(&self, path: &Path) -> bool {
        path.is_file()
            && path
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|ext| ext == self.extension())
    }

    /// Executes a command in the current shell. Use [`Self::run_script`] when
    /// you want to run another shell script.
    fn run_command<'a>(
        &self,
        f: &mut impl Write,
        command: impl IntoIterator<Item = &'a str> + 'a,
    ) -> std::fmt::Result {
        writeln!(f, "{}", command.into_iter().join(" "))
    }

    /// Set the PATH variable to the given paths.
    fn set_path(
        &self,
        f: &mut impl Write,
        paths: &[PathBuf],
        modification_behavior: PathModificationBehavior,
        platform: &Subdir,
    ) -> ShellResult {
        let mut paths_vec = paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect_vec();
        // Replace, Append, or Prepend the path variable to the paths.
        let path_var = self.path_var(platform);
        match modification_behavior {
            PathModificationBehavior::Replace => (),
            PathModificationBehavior::Append => paths_vec.insert(0, self.format_env_var(path_var)),
            PathModificationBehavior::Prepend => paths_vec.push(self.format_env_var(path_var)),
        }
        // Create the shell specific list of paths.
        let paths_string = paths_vec.join(self.path_separator(platform));

        self.set_env_var(f, self.path_var(platform), paths_string.as_str())
    }

    /// The extension that shell scripts for this interpreter usually use.
    fn extension(&self) -> &str;

    /// The executable that can be called to start this shell.
    fn executable(&self) -> &str;

    /// Constructs a [`Command`] that will execute the specified script by this
    /// shell.
    fn create_run_script_command(&self, path: &Path) -> Command;

    /// Path separator
    fn path_separator(&self, platform: &Subdir) -> &str {
        if platform.is_unix() { ":" } else { ";" }
    }

    /// Returns the name of the PATH variable for the given platform. On
    /// Windows, path variables are case-insensitive but not all shells treat
    /// them case-insensitive.
    fn path_var(&self, platform: &Subdir) -> &str {
        if platform.is_windows() {
            "Path"
        } else {
            "PATH"
        }
    }

    /// Format the environment variable for the shell.
    fn format_env_var(&self, var_name: &str) -> String {
        format!("${{{var_name}}}")
    }

    /// Emits echoing certain text to stdout.
    fn echo(&self, f: &mut impl Write, text: &str) -> std::fmt::Result {
        writeln!(f, "echo {}", shlex::try_quote(text).unwrap_or_default())
    }

    /// Emits writing all current environment variables to stdout.
    ///
    /// Records are NUL-separated so that values which themselves contain
    /// newlines survive the round-trip through [`Shell::parse_env`]. Older
    /// macOS versions fall back to newline-separated records because their
    /// `/usr/bin/env` does not support `-0`.
    fn print_env(&self, f: &mut impl Write) -> std::fmt::Result {
        default_print_env(f)
    }

    /// Write the script to the writer and do some post-processing for
    /// line-endings. Only really relevant for cmd.exe scripts.
    fn write_script(&self, f: &mut impl std::io::Write, script: &str) -> std::io::Result<()> {
        f.write_all(script.as_bytes())
    }

    /// Parses environment variables emitted by [`Shell::print_env`].
    ///
    /// NUL-separated records preserve values containing newlines. The
    /// newline separator supports older macOS versions where `env -0` is
    /// unavailable.
    fn parse_env<'i>(&self, env: &'i str) -> HashMap<&'i str, &'i str> {
        let separator = if env.contains('\0') { '\0' } else { '\n' };
        env.split(separator)
            .filter_map(|record| record.split_once('='))
            // A record can carry a leading newline echoed just before the
            // environment dump; variable names never do, so trimming the
            // key is safe while the value is left untouched.
            .map(|(key, value)| (key.trim_start_matches(['\n', '\r'].as_slice()), value))
            .collect()
    }

    /// Get the line ending for this shell. Only `CmdExe` uses `\r\n`.
    fn line_ending(&self) -> &str {
        "\n"
    }

    /// Return the location where completion scripts are found in a Conda
    /// environment.
    ///
    /// - bash: `share/bash-completion/completions`
    /// - zsh: `share/zsh/site-functions`
    /// - fish: `share/fish/vendor_completions.d`
    ///
    /// The return value must be joined with
    /// `prefix.join(completion_script_location())`.
    fn completion_script_location(&self) -> Option<&'static Path> {
        None
    }

    /// Restores an environment variable from its backup if it exists, otherwise
    /// unsets it.
    ///
    /// # Arguments
    /// * `key` - The name of the environment variable to restore
    /// * `backup_key` - The name of the backup environment variable
    fn restore_env_var(&self, f: &mut impl Write, key: &str, backup_key: &str) -> ShellResult {
        // Default implementation that just unsets both variables
        self.unset_env_var(f, backup_key)?;
        self.unset_env_var(f, key)
    }
}

fn default_print_env(f: &mut impl Write) -> std::fmt::Result {
    #[cfg(target_os = "macos")]
    {
        writeln!(
            f,
            r#"/bin/sh -c '/usr/bin/env -0 2>/dev/null || /usr/bin/env'"#
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        writeln!(f, "/usr/bin/env -0")
    }
}

/// Convert a native PATH on Windows to a Unix style path using cygpath. This uses
/// the `--path` option of cygpath, which converts a search PATH like
/// "C:\path1;D:\path2" to "/c/path1:/d/path2" or the equivalent for the specific
/// build of cygpath. Batching multiple paths together is better for performance.
pub(crate) fn native_path_to_unix(path: &str) -> Result<String, std::io::Error> {
    // call cygpath on Windows to convert paths to Unix style
    let output = Command::new("cygpath")
        .arg("--unix")
        .arg("--path")
        .arg(path)
        .output();

    match output {
        Ok(output) if output.status.success() => Ok(String::from_utf8(output.stdout)
            .map_err(|_err| std::io::Error::other("failed to convert path to Unix style"))?
            .trim()
            .to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(e),
        Err(e) => Err(std::io::Error::other(format!(
            "failed to convert path to Unix style: {e}"
        ))),
        _ => Err(std::io::Error::other(
            "failed to convert path to Unix style: cygpath failed",
        )),
    }
}

/// An error that can occur when working with shell scripts.
#[derive(Debug, Error)]
pub enum ShellError {
    /// An invalid environment variable name or value was provided.
    #[error("Invalid environment variable name '{0}': {1}")]
    InvalidName(String, &'static str),

    /// An invalid environment variable value was provided.
    #[error("Invalid environment variable value for '{0}': {1}")]
    InvalidValue(String, &'static str),

    /// An error occurred while writing to the shell script.
    #[error("Could not format with std::fmt::Error")]
    FmtError(#[from] std::fmt::Error),
}

/// Validates an environment variable name according to POSIX standards
/// and common security practices
fn validate_env_var_name(name: &str) -> Result<(), ShellError> {
    if name.is_empty() {
        return Err(ShellError::InvalidName(
            name.to_string(),
            "name cannot be empty",
        ));
    }

    // Check for control characters (0-31 and 127) and equals sign
    for ch in name.chars() {
        if ch.is_control() || ch == '=' {
            return Err(ShellError::InvalidName(
                name.to_string(),
                "name cannot contain control characters or '='",
            ));
        }
    }

    Ok(())
}

type ShellResult = Result<(), ShellError>;

/// Selects which POSIX-compatible sh-family shell is in use.
///
/// All flavors share Bash's script generation logic (POSIX-compatible dot
/// sourcing, `export`, `unset`, etc.).  The differences are:
/// - `executable()` returns the correct binary name per flavor.
/// - Bash-specific features like completion sourcing are only enabled for
///   Bash-compatible flavors (`BashFlavor::Bash` and `BashFlavor::Brush`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum BashFlavor {
    /// Standard GNU Bash – default.
    #[default]
    Bash,
    /// POSIX `/bin/sh`.
    Sh,
    /// Debian Almquist Shell.
    Dash,
    /// `KornShell`.
    Ksh,
    /// `BusyBox` `sh` (identifies itself as `sh`).
    BusyBox,
    /// Brush, a Bash-compatible shell written in Rust (<https://brush.sh>).
    Brush,
}

/// A [`Shell`] implementation for the Bash shell and compatible sh-family
/// shells (`sh`, `dash`, `ksh`, `busybox`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Bash {
    /// Which flavour of sh-compatible shell this instance represents.
    pub flavor: BashFlavor,
}

impl Shell for Bash {
    fn print_env(&self, f: &mut impl Write) -> std::fmt::Result {
        match self.flavor {
            // Use shell builtins rather than `/usr/bin/env`: on macOS, SIP
            // strips `DYLD_*` variables from the environment of protected
            // binaries such as `/usr/bin/env`. Reading names line by line
            // keeps the dump independent of an `IFS` left changed by an
            // activation script, and `builtin` bypasses functions that shadow
            // `compgen` or `printf`.
            BashFlavor::Bash => writeln!(
                f,
                r#"builtin compgen -e | while IFS= read -r __rattler_v; do builtin printf '%s=%s\0' "$__rattler_v" "${{!__rattler_v}}"; done"#
            ),
            // Brush aborts the builtin dump on inherited variable names that
            // are not shell identifiers, and the other sh-family shells have
            // no portable builtin to list exported variables.
            BashFlavor::Brush
            | BashFlavor::Sh
            | BashFlavor::Dash
            | BashFlavor::Ksh
            | BashFlavor::BusyBox => default_print_env(f),
        }
    }

    fn set_env_var(&self, f: &mut impl Write, env_var: &str, value: &str) -> ShellResult {
        validate_env_var_name(env_var)?;

        // Check if the value contains variable references ($)
        // If so, use double quotes to allow variable expansion, otherwise use shlex quoting
        if value.contains('$') {
            // Use double quotes to allow variable expansion, but escape any existing double quotes
            let escaped_value = value.replace('"', "\\\"");
            Ok(writeln!(f, "export {env_var}=\"{escaped_value}\"")?)
        } else {
            // Use shlex quoting for values that don't need variable expansion
            let quoted_value = shlex::try_quote(value).unwrap_or_else(|_| value.into());
            Ok(writeln!(f, "export {env_var}={quoted_value}")?)
        }
    }

    fn unset_env_var(&self, f: &mut impl Write, env_var: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        writeln!(f, "unset {env_var}")?;
        Ok(())
    }

    fn run_script(&self, f: &mut impl Write, path: &Path) -> ShellResult {
        let lossy_path = path.to_string_lossy();
        let quoted_path = shlex::try_quote(&lossy_path).unwrap_or_default();
        Ok(writeln!(f, ". {quoted_path}")?)
    }

    fn set_path(
        &self,
        f: &mut impl Write,
        paths: &[PathBuf],
        modification_behavior: PathModificationBehavior,
        platform: &Subdir,
    ) -> ShellResult {
        // Put paths in a vector of the correct format.
        let paths_vec = paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect_vec();

        // Create the shell specific list of paths.
        let paths_string = if cfg!(windows) {
            // Use cygpath to convert the paths joined with the Windows ";" separator.
            match native_path_to_unix(&paths_vec.join(";")) {
                Ok(path) => path,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    // When cygpath isn't found, join the paths with the posix separator.
                    paths_vec.join(":")
                }
                Err(e) => panic!("{e}"),
            }
        } else {
            paths_vec.join(":")
        };
        // Replace, Append, or Prepend the path variable to the paths.
        let path_var = self.path_var(platform);
        let combined_paths_string: String = match modification_behavior {
            PathModificationBehavior::Replace => paths_string,
            PathModificationBehavior::Prepend => {
                format!("{paths_string}:{}", self.format_env_var(path_var))
            }
            PathModificationBehavior::Append => {
                format!("{}:{paths_string}", self.format_env_var(path_var))
            }
        };
        // Use double quotes "" so that ${PATH} is substituted. Calling set_env_var
        // would correctly escape ${PATH} so that it literally is in the result.
        Ok(writeln!(
            f,
            "export {path_var}=\"{combined_paths_string}\""
        )?)
    }

    /// For Bash, the path variable is always all capital PATH, even on Windows.
    fn path_var(&self, _platform: &Subdir) -> &str {
        "PATH"
    }

    fn extension(&self) -> &str {
        "sh"
    }

    fn completion_script_location(&self) -> Option<&'static Path> {
        // Only Bash-compatible flavors have the bash-completion infrastructure.
        match self.flavor {
            BashFlavor::Bash | BashFlavor::Brush => {
                Some(Path::new("share/bash-completion/completions"))
            }
            _ => None,
        }
    }

    fn source_completions(&self, f: &mut impl Write, completions_dir: &Path) -> ShellResult {
        // The `source dir/*` glob pattern is a bashism – skip for POSIX shells.
        if !matches!(self.flavor, BashFlavor::Bash | BashFlavor::Brush) {
            return Ok(());
        }
        if completions_dir.exists() {
            // check if we are on Windows, and if yes, convert native path to unix for (Git)
            // Bash
            let completions_dir_str = if cfg!(windows) {
                match native_path_to_unix(completions_dir.to_string_lossy().as_ref()) {
                    Ok(path) => path,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        // This indicates that the cygpath executable could not be found. In that
                        // case we just ignore any conversion and use the windows path directly.
                        completions_dir.to_string_lossy().to_string()
                    }
                    Err(e) => panic!("{e}"),
                }
            } else {
                completions_dir.to_string_lossy().to_string()
            };
            let scripts = unique_completion_scripts(completions_dir);
            if scripts.is_empty() {
                return Ok(());
            }
            let quoted_scripts = scripts
                .iter()
                .map(|name| {
                    let path = format!("{completions_dir_str}/{name}");
                    shlex::try_quote(&path).map(Cow::into_owned).unwrap_or(path)
                })
                .join(" ");

            // bash-completion >= 2.12 (which defines `_comp_load`) lazily loads
            // completions from `<prefix>/share/bash-completion/completions` for
            // every `<prefix>/bin` on `PATH`, so sourcing them eagerly only slows
            // down shell startup.
            writeln!(f, "if ! declare -F _comp_load >/dev/null 2>&1; then")?;
            writeln!(f, "    for _pixi_f in {quoted_scripts}; do")?;
            writeln!(f, "        [ -r \"$_pixi_f\" ] && . \"$_pixi_f\"")?;
            writeln!(f, "    done")?;
            writeln!(f, "    unset _pixi_f")?;
            writeln!(f, "fi")?;
        }
        Ok(())
    }

    fn executable(&self) -> &str {
        match self.flavor {
            BashFlavor::Bash => "bash",
            BashFlavor::Sh | BashFlavor::BusyBox => "sh",
            BashFlavor::Dash => "dash",
            BashFlavor::Ksh => "ksh",
            BashFlavor::Brush => "brush",
        }
    }

    fn create_run_script_command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(self.executable());

        // check if we are on Windows, and if yes, convert native path to unix for (Git)
        // Bash
        if cfg!(windows) {
            cmd.arg(native_path_to_unix(path.to_str().unwrap()).unwrap());
        } else {
            cmd.arg(path);
        }

        cmd
    }

    fn restore_env_var(&self, f: &mut impl Write, key: &str, backup_key: &str) -> ShellResult {
        validate_env_var_name(key)?;
        validate_env_var_name(backup_key)?;
        Ok(writeln!(
            f,
            r#"if [ -n "${{{backup_key}:-}}" ]; then
                {key}="${{{backup_key}}}"
                unset {backup_key}
            else
                unset {key}
            fi"#
        )?)
    }
}

/// A [`Shell`] implementation for the Zsh shell.
#[derive(Debug, Clone, Copy, Default)]
pub struct Zsh;

impl Shell for Zsh {
    // See `Bash::print_env`.
    fn print_env(&self, f: &mut impl Write) -> std::fmt::Result {
        writeln!(
            f,
            r#"for __rattler_v in ${{(k)parameters[(R)*export*]}}; do builtin printf '%s=%s\0' "$__rattler_v" "${{(P)__rattler_v}}"; done"#
        )
    }

    fn set_env_var(&self, f: &mut impl Write, env_var: &str, value: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        let value = escape_double_quoted(value);
        Ok(writeln!(f, "export {env_var}=\"{value}\"")?)
    }

    fn unset_env_var(&self, f: &mut impl Write, env_var: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        Ok(writeln!(f, "unset {env_var}")?)
    }

    fn run_script(&self, f: &mut impl Write, path: &Path) -> ShellResult {
        Ok(writeln!(f, ". \"{}\"", path.to_string_lossy())?)
    }

    fn extension(&self) -> &str {
        "sh"
    }

    fn executable(&self) -> &str {
        "zsh"
    }

    fn create_run_script_command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(self.executable());
        cmd.arg(path);
        cmd
    }

    fn completion_script_location(&self) -> Option<&'static Path> {
        Some(Path::new("share/zsh/site-functions"))
    }

    fn source_completions(&self, f: &mut impl Write, completions_dir: &Path) -> ShellResult {
        if completions_dir.exists() {
            writeln!(f, "fpath+=({})", completions_dir.to_string_lossy())?;
            writeln!(f, "autoload -Uz compinit")?;
            writeln!(f, "compinit")?;
        }
        Ok(())
    }

    fn restore_env_var(&self, f: &mut impl Write, key: &str, backup_key: &str) -> ShellResult {
        validate_env_var_name(key)?;
        validate_env_var_name(backup_key)?;
        Ok(writeln!(
            f,
            r#"if [ -n "${{{backup_key}:-}}" ]; then
                {key}="${{{backup_key}}}"
                unset {backup_key}
            else
                unset {key}
            fi"#
        )?)
    }
}

/// A [`Shell`] implementation for the Xonsh shell.
#[derive(Debug, Clone, Copy, Default)]
pub struct Xonsh;

impl Shell for Xonsh {
    fn set_env_var(&self, f: &mut impl Write, env_var: &str, value: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        let value = escape_double_quoted(value);
        Ok(writeln!(f, "${env_var} = \"{value}\"")?)
    }

    fn unset_env_var(&self, f: &mut impl Write, env_var: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        Ok(writeln!(f, "del ${env_var}")?)
    }

    fn run_script(&self, f: &mut impl Write, path: &Path) -> ShellResult {
        let ext = path.extension().and_then(OsStr::to_str);
        let cmd = match ext {
            Some("sh") => "source-bash",
            _ => "source",
        };
        Ok(writeln!(f, "{} \"{}\"", cmd, path.to_string_lossy())?)
    }

    fn can_run_script(&self, path: &Path) -> bool {
        path.is_file()
            && path
                .extension()
                .and_then(OsStr::to_str)
                .is_some_and(|ext| ext == "xsh" || ext == "sh")
    }

    fn extension(&self) -> &str {
        "xsh"
    }

    fn executable(&self) -> &str {
        "xonsh"
    }

    fn create_run_script_command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(self.executable());
        cmd.arg(path);
        cmd
    }

    fn completion_script_location(&self) -> Option<&'static Path> {
        None
    }

    fn restore_env_var(&self, f: &mut impl Write, key: &str, backup_key: &str) -> ShellResult {
        validate_env_var_name(key)?;
        validate_env_var_name(backup_key)?;
        Ok(writeln!(
            f,
            r#"if "{backup_key}" in ${{...}}:
    ${{...}}["{key}"] = ${{...}}["{backup_key}"]
    del ${{...}}["{backup_key}"]
elif "{key}" in ${{...}}:
    del ${{...}}["{key}"]"#
        )?)
    }
}

/// Parses newline-separated `KEY=VALUE` output, as emitted by the
/// `print_env` of shells whose environment dump is line-based
/// (`cmd.exe`'s `@SET`, `PowerShell`'s `dir env:`).
fn parse_env_lines(env: &str) -> HashMap<&str, &str> {
    env.lines()
        .filter_map(|line| {
            line.split_once('=')
                // Trim " as CmdExe could add this to its variables.
                .map(|(key, value)| (key, value.trim_matches('"')))
        })
        .collect()
}

/// A [`Shell`] implementation for the cmd.exe shell.
#[derive(Debug, Clone, Copy, Default)]
pub struct CmdExe;

impl Shell for CmdExe {
    fn force_utf8(&self, f: &mut impl Write) -> ShellResult {
        writeln!(
            f,
            "@FOR /F \"tokens=2 delims=:.\" %%A in ('chcp') do @for %%B in (%%A) do @set \"_RATTLER_OLD_CHCP=%%B\""
        )?;
        Ok(writeln!(f, "@chcp 65001 > nul")?)
    }

    fn restore_utf8(&self, f: &mut impl Write) -> ShellResult {
        writeln!(
            f,
            "@if defined _RATTLER_OLD_CHCP (@if not \"%_RATTLER_OLD_CHCP%\"==\"65001\" @chcp %_RATTLER_OLD_CHCP% > nul)"
        )?;
        Ok(writeln!(f, "@set \"_RATTLER_OLD_CHCP=\"")?)
    }

    fn set_env_var(&self, f: &mut impl Write, env_var: &str, value: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        Ok(writeln!(f, "@SET \"{env_var}={value}\"")?)
    }

    fn unset_env_var(&self, f: &mut impl Write, env_var: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        Ok(writeln!(f, "@SET {env_var}=")?)
    }

    fn run_script(&self, f: &mut impl Write, path: &Path) -> ShellResult {
        Ok(writeln!(f, "@CALL \"{}\"", path.to_string_lossy())?)
    }

    fn run_command<'a>(
        &self,
        f: &mut impl Write,
        command: impl IntoIterator<Item = &'a str> + 'a,
    ) -> std::fmt::Result {
        writeln!(f, "@{}", command.into_iter().join(" "))
    }

    fn extension(&self) -> &str {
        "bat"
    }

    fn executable(&self) -> &str {
        "cmd.exe"
    }

    fn create_run_script_command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(self.executable());
        cmd.arg("/D").arg("/C").arg(path);
        cmd
    }

    fn format_env_var(&self, var_name: &str) -> String {
        format!("%{var_name}%")
    }

    fn echo(&self, f: &mut impl Write, text: &str) -> std::fmt::Result {
        write!(f, "@ECHO ",)?;

        // Escape special characters (see https://ss64.com/nt/syntax-esc.html)
        let mut text = text;
        while let Some(idx) = text.find(['^', '&', '|', '\\', '<', '>']) {
            write!(f, "{}^{}", &text[..idx], &text[idx..idx + 1])?;
            text = &text[idx + 1..];
        }
        writeln!(f, "{text}")
    }

    fn write_script(&self, f: &mut impl std::io::Write, script: &str) -> std::io::Result<()> {
        let script = script.replace('\n', "\r\n");
        f.write_all(script.as_bytes())
    }

    fn print_env(&self, f: &mut impl Write) -> std::fmt::Result {
        writeln!(f, "@SET")
    }

    fn parse_env<'i>(&self, env: &'i str) -> HashMap<&'i str, &'i str> {
        parse_env_lines(env)
    }

    fn line_ending(&self) -> &str {
        "\r\n"
    }

    fn restore_env_var(&self, f: &mut impl Write, key: &str, backup_key: &str) -> ShellResult {
        validate_env_var_name(key)?;
        validate_env_var_name(backup_key)?;
        Ok(writeln!(
            f,
            r#"if defined {backup_key} (
                set "{key}=%{backup_key}%"
                set "{backup_key}="
            ) else (
                set "{key}="
            )"#
        )?)
    }
}

/// A [`Shell`] implementation for `PowerShell`.
#[derive(Debug, Clone)]
pub struct PowerShell {
    executable_path: String,
}

impl Default for PowerShell {
    fn default() -> Self {
        // Check if the modern "pwsh" PowerShell Core is available
        let test_powershell = Command::new("pwsh").arg("-v").output().is_ok();
        let exe = if test_powershell {
            "pwsh"
        } else {
            // Fall back to older "Windows PowerShell"
            "powershell"
        };

        PowerShell {
            executable_path: exe.to_string(),
        }
    }
}

impl Shell for PowerShell {
    fn force_utf8(&self, f: &mut impl Write) -> ShellResult {
        // Taken from https://stackoverflow.com/a/49481797
        Ok(writeln!(
            f,
            "$OutputEncoding = [System.Console]::OutputEncoding = [System.Console]::InputEncoding = [System.Text.Encoding]::UTF8"
        )?)
    }

    fn set_env_var(&self, f: &mut impl Write, env_var: &str, value: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        let value = escape_powershell_double_quoted(value);
        Ok(writeln!(f, "${{Env:{env_var}}} = \"{value}\"")?)
    }

    fn unset_env_var(&self, f: &mut impl Write, env_var: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        Ok(writeln!(f, "${{Env:{env_var}}}=\"\"")?)
    }

    fn run_script(&self, f: &mut impl Write, path: &Path) -> ShellResult {
        Ok(writeln!(f, ". \"{}\"", path.to_string_lossy())?)
    }

    fn extension(&self) -> &str {
        "ps1"
    }

    fn executable(&self) -> &str {
        &self.executable_path
    }

    fn create_run_script_command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(self.executable());
        cmd.arg(path);
        cmd
    }

    fn format_env_var(&self, var_name: &str) -> String {
        format!("$Env:{var_name}")
    }

    /// Emits writing all current environment variables to stdout.
    fn print_env(&self, f: &mut impl Write) -> std::fmt::Result {
        writeln!(f, r##"dir env: | %{{"{{0}}={{1}}" -f $_.Name,$_.Value}}"##)
    }

    fn parse_env<'i>(&self, env: &'i str) -> HashMap<&'i str, &'i str> {
        parse_env_lines(env)
    }

    fn restore_env_var(&self, f: &mut impl Write, key: &str, backup_key: &str) -> ShellResult {
        validate_env_var_name(key)?;
        validate_env_var_name(backup_key)?;
        Ok(writeln!(
            f,
            r#"if (Test-Path env:{backup_key}) {{
                $env:{key} = $env:{backup_key}
                Remove-Item env:{backup_key}
            }} else {{
                Remove-Item env:{key} -ErrorAction SilentlyContinue
            }}"#
        )?)
    }
}

/// A [`Shell`] implementation for the Fish shell.
#[derive(Debug, Clone, Copy, Default)]
pub struct Fish;

impl Shell for Fish {
    // See `Bash::print_env`. Quoted expansion joins list variables the way
    // fish exports them: with `:` for path variables, with spaces otherwise.
    fn print_env(&self, f: &mut impl Write) -> std::fmt::Result {
        writeln!(
            f,
            r#"for __rattler_v in (set -nx); builtin printf '%s=%s\0' $__rattler_v "$$__rattler_v"; end"#
        )
    }

    fn set_env_var(&self, f: &mut impl Write, env_var: &str, value: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        let value = escape_double_quoted(value);
        Ok(writeln!(f, "set -gx {env_var} \"{value}\"")?)
    }

    fn format_env_var(&self, var_name: &str) -> String {
        // Fish doesn't want the extra brackets '{}'
        format!("${var_name}")
    }

    fn unset_env_var(&self, f: &mut impl Write, env_var: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        Ok(writeln!(f, "set -e {env_var}")?)
    }

    fn run_script(&self, f: &mut impl Write, path: &Path) -> ShellResult {
        Ok(writeln!(f, "source \"{}\"", path.to_string_lossy())?)
    }

    fn extension(&self) -> &str {
        "fish"
    }

    fn executable(&self) -> &str {
        "fish"
    }

    fn create_run_script_command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(self.executable());
        cmd.arg(path);
        cmd
    }

    fn completion_script_location(&self) -> Option<&'static Path> {
        Some(Path::new("share/fish/vendor_completions.d"))
    }

    fn source_completions(&self, f: &mut impl Write, completions_dir: &Path) -> ShellResult {
        if completions_dir.exists() {
            // glob all files in the completions directory using fish
            let completions_glob = completions_dir.join("*");
            writeln!(f, "for file in {}", completions_glob.to_string_lossy())?;
            writeln!(f, "    source $file")?;
            writeln!(f, "end")?;
        }
        Ok(())
    }

    fn restore_env_var(&self, f: &mut impl Write, key: &str, backup_key: &str) -> ShellResult {
        validate_env_var_name(key)?;
        validate_env_var_name(backup_key)?;
        Ok(writeln!(
            f,
            r#"if set -q {backup_key}
                set -gx {key} ${backup_key}
                set -e {backup_key}
            else
                set -e {key}
            end"#
        )?)
    }
}

/// Returns the names of the completion scripts in `completions_dir`, sorted,
/// keeping only the first name for each distinct file.
///
/// Symlinks in a bash-completion directory let the lazy loader find one
/// script under each command name it covers (GDAL installs over 50). Such a
/// script registers completions for all of those commands when sourced, so
/// sourcing it once is enough. This assumes the script does not derive the
/// command name from its own path (`BASH_SOURCE`); such a script would lose
/// completions for its other names.
fn unique_completion_scripts(completions_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs_err::read_dir(completions_dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();

    let mut seen = HashSet::new();
    names.retain(|name| match completions_dir.join(name).canonicalize() {
        Ok(target) => target.is_file() && seen.insert(target),
        Err(_) => false,
    });
    names
}

fn escape_backslashes(s: &str) -> String {
    s.replace('\\', "\\\\")
}

/// Escapes `value` for inclusion inside a double-quoted string in shells that
/// use backslash escaping (zsh, fish, xonsh, nushell). Backslashes are escaped
/// first so the escapes added for the double quotes are not themselves doubled.
fn escape_double_quoted(s: &str) -> String {
    escape_backslashes(s).replace('"', "\\\"")
}

/// Escapes `value` for a `PowerShell` double-quoted string, where the backtick is
/// the escape character rather than the backslash.
fn escape_powershell_double_quoted(s: &str) -> String {
    s.replace('`', "``").replace('"', "`\"")
}
fn quote_if_required(s: &str) -> Cow<'_, str> {
    if s.contains(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-') {
        Cow::Owned(format!("\"{s}\""))
    } else {
        Cow::Borrowed(s)
    }
}

/// A [`Shell`] implementation for the `NuShell` shell.
#[derive(Debug, Clone, Copy, Default)]
pub struct NuShell;

impl Shell for NuShell {
    fn set_env_var(&self, f: &mut impl Write, env_var: &str, value: &str) -> ShellResult {
        // escape backslashes and double quotes so the value stays inside the string
        validate_env_var_name(env_var)?;
        Ok(writeln!(
            f,
            "$env.{} = \"{}\"",
            quote_if_required(env_var),
            escape_double_quoted(value)
        )?)
    }

    fn unset_env_var(&self, f: &mut impl Write, env_var: &str) -> ShellResult {
        validate_env_var_name(env_var)?;
        Ok(writeln!(f, "hide-env {}", quote_if_required(env_var))?)
    }

    fn run_script(&self, f: &mut impl Write, path: &Path) -> ShellResult {
        Ok(writeln!(f, "source-env \"{}\"", path.to_string_lossy())?)
    }

    fn set_path(
        &self,
        f: &mut impl Write,
        paths: &[PathBuf],
        modification_behavior: PathModificationBehavior,
        platform: &Subdir,
    ) -> ShellResult {
        let path = paths
            .iter()
            .map(|path| escape_backslashes(&format!("\"{}\"", path.to_string_lossy().into_owned())))
            .join(", ");

        // Replace, Append, or Prepend the path variable to the paths.
        let path_var = self.path_var(platform);
        match modification_behavior {
            PathModificationBehavior::Replace => Ok(writeln!(f, "$env.{path_var} = [{path}]",)?),
            PathModificationBehavior::Prepend => Ok(writeln!(
                f,
                "$env.{path_var} = ($env.{path_var} | prepend [{path}])"
            )?),
            PathModificationBehavior::Append => Ok(writeln!(
                f,
                "$env.{path_var} = ($env.{path_var} | append [{path}])"
            )?),
        }
    }

    fn extension(&self) -> &str {
        "nu"
    }

    fn executable(&self) -> &str {
        "nu"
    }

    fn create_run_script_command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(self.executable());
        cmd.arg(path);
        cmd
    }

    fn completion_script_location(&self) -> Option<&'static Path> {
        None
    }

    fn restore_env_var(&self, f: &mut impl Write, key: &str, backup_key: &str) -> ShellResult {
        validate_env_var_name(key)?;
        validate_env_var_name(backup_key)?;
        let key_quoted = quote_if_required(key);
        let backup_key_quoted = quote_if_required(backup_key);
        Ok(writeln!(
            f,
            r#"if "{backup_key}" in $env {{
    $env.{key_quoted} = $env.{backup_key_quoted}
    hide-env {backup_key_quoted}
}} else if "{key}" in $env {{
    hide-env {key_quoted}
}}"#
        )?)
    }
}

/// A generic [`Shell`] implementation for concrete shell types.
#[enum_dispatch]
#[allow(missing_docs)]
#[derive(Clone, Debug)]
pub enum ShellEnum {
    Bash,
    Zsh,
    Xonsh,
    CmdExe,
    PowerShell,
    Fish,
    NuShell,
}

// The default shell is determined by the current OS.
impl Default for ShellEnum {
    fn default() -> Self {
        if cfg!(windows) {
            CmdExe.into()
        } else {
            Bash::default().into()
        }
    }
}

impl ShellEnum {
    /// Parse a shell from a path to the executable for the shell.
    pub fn from_shell_path<P: AsRef<Path>>(path: P) -> Option<Self> {
        parse_shell_from_path(path.as_ref())
    }

    /// Determine the user's current shell from the environment
    ///
    /// This will read the SHELL environment variable and try to determine which
    /// shell is in use from that.
    ///
    /// If SHELL is set, but contains a value that doesn't correspond to one of
    /// the supported shell types, then return `None`.
    pub fn from_env() -> Option<Self> {
        if let Some(env_shell) = std::env::var_os("SHELL") {
            Self::from_shell_path(env_shell)
        } else if cfg!(windows) {
            Some(PowerShell::default().into())
        } else {
            None
        }
    }

    /// Guesses the current shell by checking the name of the parent process.
    #[cfg(feature = "sysinfo")]
    pub fn from_parent_process() -> Option<Self> {
        use sysinfo::get_current_pid;

        let mut system_info = sysinfo::System::new().ok()?;

        // Get current process information
        let mut current_pid = get_current_pid().ok()?;
        system_info.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[current_pid]), true);

        while let Some(parent_process_id) = system_info
            .process(current_pid)
            .and_then(sysinfo::Process::parent)
        {
            // Get the name of the parent process
            system_info
                .refresh_processes(sysinfo::ProcessesToUpdate::Some(&[parent_process_id]), true);
            let parent_process = system_info.process(parent_process_id)?;
            let parent_process_name = parent_process.name().to_string_lossy().to_lowercase();

            let shell: Option<ShellEnum> = if parent_process_name.contains("brush") {
                Some(
                    Bash {
                        flavor: BashFlavor::Brush,
                    }
                    .into(),
                )
            } else if parent_process_name.contains("bash") {
                Some(
                    Bash {
                        flavor: BashFlavor::Bash,
                    }
                    .into(),
                )
            } else if parent_process_name.contains("zsh") {
                Some(Zsh.into())
            } else if parent_process_name.contains("xonsh")
                // xonsh is a python shell, so we need to check if the parent process is python and if it
                // contains xonsh in the arguments.
                || (parent_process_name.contains("python")
                && parent_process
                .cmd().iter()
                .any(|arg| arg.to_string_lossy().contains("xonsh")))
            {
                Some(Xonsh.into())
            } else if parent_process_name.contains("fish") {
                Some(Fish.into())
            } else if parent_process_name.contains("nu") {
                Some(NuShell.into())
            } else if parent_process_name.contains("powershell")
                || parent_process_name.contains("pwsh")
            {
                Some(
                    PowerShell {
                        executable_path: parent_process_name.clone(),
                    }
                    .into(),
                )
            } else if parent_process_name.contains("cmd.exe") {
                Some(CmdExe.into())
            } else if parent_process_name == "dash" {
                Some(
                    Bash {
                        flavor: BashFlavor::Dash,
                    }
                    .into(),
                )
            } else if parent_process_name == "ksh" || parent_process_name.starts_with("ksh") {
                Some(
                    Bash {
                        flavor: BashFlavor::Ksh,
                    }
                    .into(),
                )
            } else if parent_process_name == "busybox" {
                Some(
                    Bash {
                        flavor: BashFlavor::BusyBox,
                    }
                    .into(),
                )
            } else if parent_process_name == "sh" {
                // Generic POSIX sh – must come last so more specific shells
                // (bash, dash, ksh) are matched first.
                Some(
                    Bash {
                        flavor: BashFlavor::Sh,
                    }
                    .into(),
                )
            } else {
                None
            };

            if let Some(shell) = shell {
                tracing::debug!(
                    "Guessing the current shell is {}. Parent process name: {} and args: {:?}",
                    &shell.executable(),
                    &parent_process_name,
                    &parent_process.cmd()
                );
                return Some(shell);
            }

            current_pid = parent_process_id;
        }

        None
    }
}

/// Parsing of a shell was not possible. The shell most likely is not supported.
#[derive(Debug, Error)]
#[error("{0}")]
pub struct ParseShellEnumError(String);

impl FromStr for ShellEnum {
    type Err = ParseShellEnumError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "bash" => Ok(Bash {
                flavor: BashFlavor::Bash,
            }
            .into()),
            "sh" => Ok(Bash {
                flavor: BashFlavor::Sh,
            }
            .into()),
            "dash" => Ok(Bash {
                flavor: BashFlavor::Dash,
            }
            .into()),
            "ksh" => Ok(Bash {
                flavor: BashFlavor::Ksh,
            }
            .into()),
            "busybox" => Ok(Bash {
                flavor: BashFlavor::BusyBox,
            }
            .into()),
            "brush" => Ok(Bash {
                flavor: BashFlavor::Brush,
            }
            .into()),
            "zsh" => Ok(Zsh.into()),
            "xonsh" => Ok(Xonsh.into()),
            "fish" => Ok(Fish.into()),
            "cmd" => Ok(CmdExe.into()),
            "nu" | "nushell" => Ok(NuShell.into()),
            "powershell" | "powershell_ise" => Ok(PowerShell::default().into()),
            _ => Err(ParseShellEnumError(format!(
                "'{s}' is an unknown shell variant"
            ))),
        }
    }
}

/// Determine the shell from a path to a shell.
fn parse_shell_from_path(path: &Path) -> Option<ShellEnum> {
    let name = path.file_stem()?.to_str()?;
    ShellEnum::from_str(name).ok()
}

/// A helper struct for generating shell scripts.
pub struct ShellScript<T: Shell> {
    /// The shell class to generate the script for.
    shell: T,
    /// The contents of the script.
    contents: String,
    /// The platform for which the script will be generated
    platform: Subdir,
}

impl<T: Shell + 'static> ShellScript<T> {
    /// Create a new [`ShellScript`] for the given shell.
    pub fn new(shell: T, platform: Subdir) -> Self {
        Self {
            shell,
            contents: String::new(),
            platform,
        }
    }

    /// Apply the provided environment variables to the script while
    /// backing up existing values to the current shell level.
    pub fn apply_env_vars_with_backup(
        &mut self,
        current_env: &HashMap<String, String>,
        new_shlvl: i32,
        envs: &IndexMap<String, String>,
    ) -> Result<&mut Self, ShellError> {
        for (key, value) in envs {
            if let Some(existing_value) = current_env.get(key) {
                self.set_env_var(
                    &format!("CONDA_ENV_SHLVL_{new_shlvl}_{key}"),
                    existing_value,
                )?;
            }
            self.set_env_var(key, value)?;
        }
        Ok(self)
    }

    /// Export an environment variable.
    pub fn set_env_var(&mut self, env_var: &str, value: &str) -> Result<&mut Self, ShellError> {
        self.shell.set_env_var(&mut self.contents, env_var, value)?;
        Ok(self)
    }

    /// Unset an environment variable.
    pub fn unset_env_var(&mut self, env_var: &str) -> Result<&mut Self, ShellError> {
        self.shell.unset_env_var(&mut self.contents, env_var)?;
        Ok(self)
    }

    /// Set the PATH environment variable to the given paths.
    pub fn set_path(
        &mut self,
        paths: &[PathBuf],
        path_modification_behavior: PathModificationBehavior,
    ) -> Result<&mut Self, ShellError> {
        self.shell.set_path(
            &mut self.contents,
            paths,
            path_modification_behavior,
            &self.platform,
        )?;
        Ok(self)
    }

    /// Run a script in the generated shell script.
    pub fn run_script(&mut self, path: &Path) -> Result<&mut Self, ShellError> {
        self.shell.run_script(&mut self.contents, path)?;
        Ok(self)
    }

    /// Source completion scripts for the shell from a given directory with
    /// completion scripts.
    pub fn source_completions(&mut self, completions_dir: &Path) -> Result<&mut Self, ShellError> {
        self.shell
            .source_completions(&mut self.contents, completions_dir)?;
        Ok(self)
    }

    /// Add contents to the script. The contents will be added as is, so make
    /// sure to format it correctly for the shell.
    pub fn append_script(&mut self, script: &Self) -> &mut Self {
        self.contents.push('\n');
        self.contents.push_str(&script.contents);
        self
    }

    /// Return the contents of the script.
    pub fn contents(&self) -> Result<String, ShellError> {
        let mut final_contents = String::new();
        self.shell.force_utf8(&mut final_contents)?;
        final_contents.push_str(&self.contents);
        if !final_contents.is_empty() && !final_contents.ends_with('\n') {
            final_contents.push('\n');
        }
        self.shell.restore_utf8(&mut final_contents)?;

        if self.shell.line_ending() == "\n" {
            Ok(final_contents)
        } else {
            Ok(final_contents.replace('\n', self.shell.line_ending()))
        }
    }

    /// Print all environment variables to stdout during execution.
    pub fn print_env(&mut self) -> Result<&mut Self, std::fmt::Error> {
        self.shell.print_env(&mut self.contents)?;
        Ok(self)
    }

    /// Run `echo` in the shell script.
    pub fn echo(&mut self, text: &str) -> Result<&mut Self, std::fmt::Error> {
        self.shell.echo(&mut self.contents, text)?;
        Ok(self)
    }

    /// Restores an environment variable from its backup if it exists, otherwise
    /// unsets it.
    pub fn restore_env_var(
        &mut self,
        key: &str,
        backup_key: &str,
    ) -> Result<&mut Self, ShellError> {
        self.shell
            .restore_env_var(&mut self.contents, key, backup_key)?;
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn test_set_env_var_escapes_special_chars() {
        // A value containing a literal double quote (or backslash) must stay inside
        // the generated string rather than terminating it early, which would break
        // the activation script or allow command injection. Bash is the reference.
        fn line<S: Shell>(sh: S, value: &str) -> String {
            let mut out = String::new();
            sh.set_env_var(&mut out, "FOO", value).unwrap();
            out.trim_end().to_string()
        }
        let val = r#"a"b\c"#;
        assert_eq!(line(Zsh, val), r#"export FOO="a\"b\\c""#);
        assert_eq!(line(Fish, val), r#"set -gx FOO "a\"b\\c""#);
        assert_eq!(line(Xonsh, val), r#"$FOO = "a\"b\\c""#);
        assert_eq!(line(NuShell, val), r#"$env.FOO = "a\"b\\c""#);
        // PowerShell uses the backtick as its escape character; backslash is literal.
        assert_eq!(line(PowerShell::default(), val), r#"${Env:FOO} = "a`"b\c""#);
    }

    #[test]
    fn test_bash() {
        let mut script = ShellScript::new(Bash::default(), Subdir::Linux64);

        let paths = vec![PathBuf::from("bar"), PathBuf::from("a/b")];

        script
            .set_env_var("FOO", "bar")
            .unwrap()
            .set_env_var("FOO2", "a b")
            .unwrap()
            .set_env_var("FOO3", "a\\b")
            .unwrap()
            .set_env_var("FOO4", "${UNEXPANDED_VAR}")
            .unwrap()
            .unset_env_var("FOO")
            .unwrap()
            .set_path(&paths, PathModificationBehavior::Append)
            .unwrap()
            .set_path(&paths, PathModificationBehavior::Prepend)
            .unwrap()
            .set_path(&paths, PathModificationBehavior::Replace)
            .unwrap()
            .run_script(&PathBuf::from_str("foo.sh").unwrap())
            .unwrap()
            .run_script(&PathBuf::from_str("a\\foo.sh").unwrap())
            .unwrap();

        insta::assert_snapshot!(script.contents);
    }

    #[test]
    fn test_fish() {
        let mut script = ShellScript::new(Fish, Subdir::Linux64);

        script
            .set_env_var("FOO", "bar")
            .unwrap()
            .unset_env_var("FOO")
            .unwrap()
            .run_script(&PathBuf::from_str("foo.sh").expect("blah"))
            .unwrap();

        insta::assert_snapshot!(script.contents);
    }

    #[test]
    fn test_xonsh_bash() {
        let mut script = ShellScript::new(Xonsh, Subdir::Linux64);

        script
            .run_script(&PathBuf::from_str("foo.sh").unwrap())
            .unwrap();

        insta::assert_snapshot!(script.contents);
    }

    #[test]
    fn test_xonsh_xsh() {
        let mut script = ShellScript::new(Xonsh, Subdir::Linux64);
        script
            .set_env_var("FOO", "bar")
            .unwrap()
            .unset_env_var("FOO")
            .unwrap()
            .run_script(&PathBuf::from_str("foo.xsh").unwrap())
            .unwrap();

        insta::assert_snapshot!(script.contents);
    }

    #[cfg(feature = "sysinfo")]
    #[test]
    fn test_from_parent_process_doesnt_crash() {
        let shell = ShellEnum::from_parent_process();
        println!("Detected shell: {shell:?}");
    }

    #[test]
    fn test_from_env() {
        let shell = ShellEnum::from_env();
        println!("Detected shell: {shell:?}");
    }

    #[test]
    fn test_path_separator() {
        let mut script = ShellScript::new(Bash::default(), Subdir::Linux64);
        script
            .set_path(
                &[PathBuf::from("/foo"), PathBuf::from("/bar")],
                PathModificationBehavior::Prepend,
            )
            .unwrap();
        assert!(script.contents.contains("/foo:/bar"));

        let mut script = ShellScript::new(Bash::default(), Subdir::Win64);
        script
            .set_path(
                &[PathBuf::from("/foo"), PathBuf::from("/bar")],
                PathModificationBehavior::Prepend,
            )
            .unwrap();
        assert!(script.contents.contains("/foo:/bar"));
    }

    #[test]
    fn test_bash_flavor_from_str() {
        use std::str::FromStr;
        // Standard bash
        let s = ShellEnum::from_str("bash").unwrap();
        assert_eq!(s.executable(), "bash");
        // POSIX sh
        let s = ShellEnum::from_str("sh").unwrap();
        assert_eq!(s.executable(), "sh");
        // dash
        let s = ShellEnum::from_str("dash").unwrap();
        assert_eq!(s.executable(), "dash");
        // ksh
        let s = ShellEnum::from_str("ksh").unwrap();
        assert_eq!(s.executable(), "ksh");
        // busybox
        let s = ShellEnum::from_str("busybox").unwrap();
        assert_eq!(s.executable(), "sh");
        // brush
        let s = ShellEnum::from_str("brush").unwrap();
        assert_eq!(s.executable(), "brush");
    }

    #[test]
    fn test_bash_flavor_script_generation() {
        // All sh-family shells share the exact same script generation logic,
        // so their output should be identical.
        let flavors = [
            BashFlavor::Bash,
            BashFlavor::Sh,
            BashFlavor::Dash,
            BashFlavor::Ksh,
            BashFlavor::BusyBox,
            BashFlavor::Brush,
        ];
        let paths = vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")];
        let reference = {
            let mut s = ShellScript::new(
                Bash {
                    flavor: BashFlavor::Bash,
                },
                Subdir::Linux64,
            );
            s.set_env_var("FOO", "bar").unwrap();
            s.set_path(&paths, PathModificationBehavior::Prepend)
                .unwrap();
            s.contents
        };
        for flavor in flavors {
            let mut s = ShellScript::new(Bash { flavor }, Subdir::Linux64);
            s.set_env_var("FOO", "bar").unwrap();
            s.set_path(&paths, PathModificationBehavior::Prepend)
                .unwrap();
            assert_eq!(
                s.contents, reference,
                "Script mismatch for flavor {flavor:?}",
            );
        }
    }

    #[test]
    fn test_bash_completion_location_only_for_bash_flavor() {
        assert!(
            Bash {
                flavor: BashFlavor::Bash
            }
            .completion_script_location()
            .is_some()
        );
        // Brush is Bash-compatible and shares the bash-completion infrastructure.
        assert!(
            Bash {
                flavor: BashFlavor::Brush
            }
            .completion_script_location()
            .is_some()
        );
        assert!(
            Bash {
                flavor: BashFlavor::Sh
            }
            .completion_script_location()
            .is_none()
        );
        assert!(
            Bash {
                flavor: BashFlavor::Dash
            }
            .completion_script_location()
            .is_none()
        );
        assert!(
            Bash {
                flavor: BashFlavor::Ksh
            }
            .completion_script_location()
            .is_none()
        );
        assert!(
            Bash {
                flavor: BashFlavor::BusyBox
            }
            .completion_script_location()
            .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_bash_source_completions_skips_duplicate_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let completions = dir.path().join("completions");
        fs_err::create_dir(&completions).unwrap();
        fs_err::write(completions.join("gdalinfo"), "").unwrap();
        fs_err::write(completions.join("git"), "").unwrap();
        std::os::unix::fs::symlink("gdalinfo", completions.join("gdal")).unwrap();
        std::os::unix::fs::symlink("gdalinfo", completions.join("ogr2ogr")).unwrap();
        std::os::unix::fs::symlink("missing", completions.join("dangling")).unwrap();
        fs_err::create_dir(completions.join("subdir")).unwrap();

        let mut script = ShellScript::new(Bash::default(), Subdir::Linux64);
        script.source_completions(&completions).unwrap();
        let contents = script
            .contents
            .replace(&completions.to_string_lossy().into_owned(), "$DIR");

        insta::assert_snapshot!(contents, @r#"
        if ! declare -F _comp_load >/dev/null 2>&1; then
            for _pixi_f in $DIR/gdal $DIR/git; do
                [ -r "$_pixi_f" ] && . "$_pixi_f"
            done
            unset _pixi_f
        fi
        "#);
    }

    #[test]
    fn test_env_var_name_validation() {
        // Valid cases
        assert!(validate_env_var_name("PATH").is_ok());
        assert!(validate_env_var_name("_PATH").is_ok());
        assert!(validate_env_var_name("MY_VAR_123").is_ok());
        assert!(validate_env_var_name("ProgramFiles(x86)").is_ok());

        // Invalid cases
        assert!(validate_env_var_name("").is_err());
        assert!(validate_env_var_name("VAR=1").is_err());
        assert!(validate_env_var_name("VAR\n").is_err());
        assert!(validate_env_var_name("VAR\x00123").is_err());
        assert!(validate_env_var_name("VAR\r123").is_err());
    }

    #[test]
    fn test_parse_env() {
        let script = ShellScript::new(CmdExe, Subdir::Win64);
        let input = "VAR1=\"value1\"\nNUM=1\nNUM2=\"2\"";
        let parsed_env = script.shell.parse_env(input);

        let expected_env: HashMap<&str, &str> =
            vec![("VAR1", "value1"), ("NUM", "1"), ("NUM2", "2")]
                .into_iter()
                .collect();

        assert_eq!(parsed_env, expected_env);
    }

    #[test]
    fn test_parse_env_with_newline_separator() {
        let input = "\nVAR1=value1\nVAR2=value2\n";
        let parsed_env = Bash::default().parse_env(input);

        assert_eq!(
            parsed_env,
            HashMap::from([("VAR1", "value1"), ("VAR2", "value2")])
        );
    }

    #[test]
    fn test_restore_env_var() {
        let mut out = String::new();
        Xonsh
            .restore_env_var(&mut out, "CONDA_PREFIX", "CONDA_ENV_SHLVL_1_CONDA_PREFIX")
            .unwrap();
        assert_eq!(
            out.trim(),
            r#"if "CONDA_ENV_SHLVL_1_CONDA_PREFIX" in ${...}:
    ${...}["CONDA_PREFIX"] = ${...}["CONDA_ENV_SHLVL_1_CONDA_PREFIX"]
    del ${...}["CONDA_ENV_SHLVL_1_CONDA_PREFIX"]
elif "CONDA_PREFIX" in ${...}:
    del ${...}["CONDA_PREFIX"]"#
        );

        let mut out = String::new();
        NuShell
            .restore_env_var(&mut out, "CONDA_PREFIX", "CONDA_ENV_SHLVL_1_CONDA_PREFIX")
            .unwrap();
        assert_eq!(
            out.trim(),
            r#"if "CONDA_ENV_SHLVL_1_CONDA_PREFIX" in $env {
    $env.CONDA_PREFIX = $env.CONDA_ENV_SHLVL_1_CONDA_PREFIX
    hide-env CONDA_ENV_SHLVL_1_CONDA_PREFIX
} else if "CONDA_PREFIX" in $env {
    hide-env CONDA_PREFIX
}"#
        );

        let mut out = String::new();
        NuShell
            .restore_env_var(
                &mut out,
                "ProgramFiles(x86)",
                "CONDA_ENV_SHLVL_1_ProgramFiles(x86)",
            )
            .unwrap();
        assert_eq!(
            out.trim(),
            r#"if "CONDA_ENV_SHLVL_1_ProgramFiles(x86)" in $env {
    $env."ProgramFiles(x86)" = $env."CONDA_ENV_SHLVL_1_ProgramFiles(x86)"
    hide-env "CONDA_ENV_SHLVL_1_ProgramFiles(x86)"
} else if "ProgramFiles(x86)" in $env {
    hide-env "ProgramFiles(x86)"
}"#
        );
    }

    #[test]
    fn test_cmd_exe_saves_and_restores_code_page() {
        let mut script = ShellScript::new(CmdExe, Subdir::Win64);
        script.set_env_var("FOO", "bar").unwrap();
        let contents = script.contents().unwrap();

        let lines: Vec<&str> = contents.lines().collect();
        assert_eq!(
            lines.first().copied(),
            Some(
                "@FOR /F \"tokens=2 delims=:.\" %%A in ('chcp') do @for %%B in (%%A) do @set \"_RATTLER_OLD_CHCP=%%B\""
            )
        );
        assert_eq!(lines.get(1).copied(), Some("@chcp 65001 > nul"));
        assert_eq!(
            lines.get(lines.len() - 2).copied(),
            Some(
                "@if defined _RATTLER_OLD_CHCP (@if not \"%_RATTLER_OLD_CHCP%\"==\"65001\" @chcp %_RATTLER_OLD_CHCP% > nul)"
            )
        );
        assert_eq!(lines.last().copied(), Some("@set \"_RATTLER_OLD_CHCP=\""));
    }

    #[test]
    #[cfg(windows)]
    fn test_cmd_exe_executes_and_resets_code_page() {
        let dir = tempfile::tempdir().unwrap();
        let mut script = ShellScript::new(CmdExe, Subdir::Win64);
        script.set_env_var("FOO", "bar").unwrap();
        let activate_bat = dir.path().join("activate.bat");
        std::fs::write(&activate_bat, script.contents().unwrap()).unwrap();

        for initial_cp in ["437", "65001"] {
            let runner_bat = dir.path().join(format!("runner_{initial_cp}.bat"));
            std::fs::write(
                &runner_bat,
                format!(
                    "@echo off\r\n\
                     chcp {initial_cp} > nul\r\n\
                     call \"{}\"\r\n\
                     chcp\r\n\
                     if defined _RATTLER_OLD_CHCP (echo LEAKED) else (echo CLEAN)\r\n",
                    activate_bat.display()
                ),
            )
            .unwrap();

            let output = Command::new("cmd.exe")
                .arg("/D")
                .arg("/C")
                .arg(&runner_bat)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                stdout.contains(initial_cp),
                "expected code page {initial_cp} after script, got:\n{stdout}"
            );
            assert!(
                stdout.contains("CLEAN"),
                "_RATTLER_OLD_CHCP leaked into environment:\n{stdout}"
            );
        }
    }
}
