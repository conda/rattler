pub fn quote_args(args: &[String]) -> Vec<String> {
    if args.len() > 2
        && (args[0].to_uppercase().contains("CMD.EXE")
            || args[0].to_uppercase().contains("%COMSPEC%"))
        && (args[1].to_uppercase() == "/K" || args[1].to_uppercase() == "/C")
        && args[2..].iter().any(|arg| arg.contains(' '))
    {
        let cmd = ensure_pad(&args[0], '"');
        let flag = args[1].clone();
        let quoted_args = args[2..]
            .iter()
            .map(|arg| ensure_pad(arg, '"'))
            .collect::<Vec<_>>()
            .join(" ");
        vec![cmd, flag, format!("\"{}\"", quoted_args)]
    } else {
        args.iter().map(|s| quote_string(s)).collect()
    }
}

/// Joins a program and its arguments into one command line for Windows to run
/// as is, as file associations, URL protocols and Windows Terminal profiles do.
/// For the registry, Windows first replaces `%1`, `%2`, ... with the opened
/// file or URL.
///
/// An argument gets quotes so that it stays one argument when it holds a
/// space, when it holds a positional argument such as `%1` or `--file=%1`
/// that Windows replaces with a path, or when it is a path with a variable
/// such as `%USERPROFILE%\app.exe` that cmd may expand to a path with spaces.
/// Arguments that hold quotes already stay as they are. When the command runs
/// `cmd /C` or `cmd /K` and the text after the switch holds quotes, that text
/// gets one more pair of quotes, because cmd strips its first and last quote.
pub fn quote_command_line(args: &[String]) -> String {
    let mut quoted: Vec<String> = args
        .iter()
        .map(|arg| {
            let has_positional = arg
                .as_bytes()
                .windows(2)
                .any(|pair| pair[0] == b'%' && pair[1].is_ascii_digit());
            let is_variable_path = arg.contains('%') && arg.contains(['\\', '/']);
            if !arg.contains('"') && (arg.contains(' ') || has_positional || is_variable_path) {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect();

    let runs_cmd = args.first().is_some_and(|program| {
        let program = program.trim_matches('"').to_uppercase();
        let name = program.rsplit(['\\', '/']).next().unwrap_or_default();
        name == "CMD" || name == "CMD.EXE" || name == "%COMSPEC%"
    });
    if runs_cmd
        && let Some(switch) = quoted
            .iter()
            .position(|arg| arg.eq_ignore_ascii_case("/C") || arg.eq_ignore_ascii_case("/K"))
    {
        let tail = quoted.split_off(switch + 1);
        if tail.iter().any(|arg| arg.contains('"')) {
            quoted.push(format!("\"{}\"", tail.join(" ")));
        } else {
            quoted.extend(tail);
        }
    }

    quoted.join(" ")
}

/// Whether `arg` is a positional argument such as `%1` or `"%1"`, which Windows
/// replaces only in registry commands.
pub fn is_positional(arg: &str) -> bool {
    let arg = arg
        .strip_prefix('"')
        .and_then(|arg| arg.strip_suffix('"'))
        .unwrap_or(arg);
    arg.strip_prefix('%')
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
}

pub fn quote_string(s: &str) -> String {
    let s = s.trim_matches('"').to_string();
    if s.starts_with('-') || s.starts_with(' ') {
        s
    } else if s.contains(' ') || s.contains('/') {
        format!("\"{s}\"")
    } else {
        s
    }
}

pub fn ensure_pad(name: &str, pad: char) -> String {
    if name.is_empty() || (name.starts_with(pad) && name.ends_with(pad)) {
        name.to_string()
    } else {
        format!("{pad}{name}{pad}")
    }
}

#[cfg(test)]
mod tests {
    use super::{ensure_pad, quote_args, quote_string};

    #[test]
    fn test_quote_args() {
        let args = vec![
            "cmd.exe".to_string(),
            "/C".to_string(),
            "echo".to_string(),
            "Hello World".to_string(),
        ];
        let expected = vec![
            "\"cmd.exe\"".to_string(),
            "/C".to_string(),
            "\"\"echo\" \"Hello World\"\"".to_string(),
        ];
        assert_eq!(quote_args(&args), expected);
    }

    #[test]
    fn test_quote_string() {
        assert_eq!(quote_string("Hello World"), "\"Hello World\"");
        assert_eq!(quote_string("Hello"), "Hello");
        assert_eq!(quote_string("-Hello"), "-Hello");
        assert_eq!(quote_string(" Hello"), " Hello");
        assert_eq!(quote_string("Hello/World"), "\"Hello/World\"");
    }

    #[test]
    fn test_ensure_pad() {
        assert_eq!(ensure_pad("conda", '_'), "_conda_");
        assert_eq!(ensure_pad("_conda_", '_'), "_conda_");
        assert_eq!(ensure_pad("", '_'), "");
    }
}
