//! Reading and editing files in the key file format of the
//! [Desktop Entry specification](https://specifications.freedesktop.org/desktop-entry/latest/),
//! which D-Bus service files use as well.
//!
//! Files are edited line by line: only the lines that are explicitly changed
//! are touched, so comments, translations, unknown keys and the order of keys
//! and groups are kept as they are.

/// Name of the group every desktop file must start with.
pub const DESKTOP_ENTRY_GROUP: &str = "Desktop Entry";

/// A line of a key file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line<'a> {
    /// A group header, e.g. `[Desktop Entry]`, with the name of the group.
    Group(&'a str),
    /// A `key=value` entry. Spaces around the equals sign are not part of
    /// the key or value. The value is still escaped.
    Entry {
        group: Option<&'a str>,
        key: &'a str,
        value: &'a str,
    },
    /// A comment, an empty line or a line that can't be parsed.
    Other(&'a str),
}

impl<'a> Line<'a> {
    /// Parses a single line. `group` is the group the line is in.
    fn parse(line: &'a str, group: Option<&'a str>) -> Self {
        // See "Basic format of the file" in the specification
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            return Line::Group(name);
        }
        if trimmed.starts_with('#') {
            return Line::Other(line);
        }
        match trimmed.split_once('=') {
            Some((key, value)) => Line::Entry {
                group,
                key: key.trim_end(),
                value: value.trim_start(),
            },
            None => Line::Other(line),
        }
    }
}

/// Iterates over the lines of a key file, together with the original text of
/// each line.
pub fn lines(content: &str) -> impl Iterator<Item = (&str, Line<'_>)> {
    let mut group = None;
    content.lines().map(move |text| {
        let line = Line::parse(text, group);
        if let Line::Group(name) = line {
            group = Some(name);
        }
        (text, line)
    })
}

/// What to do with a line when editing a key file.
pub enum Edit {
    /// Keep the line unchanged.
    Keep,
    /// Remove the line.
    Remove,
    /// Replace the line with the given text, which may span several lines.
    Replace(String),
}

/// Edits a key file line by line. `edit_line` decides for every line whether
/// it is kept, removed or replaced. Lines are terminated with `\n`.
pub fn edit<E>(
    content: &str,
    mut edit_line: impl FnMut(Line<'_>) -> Result<Edit, E>,
) -> Result<String, E> {
    let mut result = String::with_capacity(content.len());
    for (text, line) in lines(content) {
        match edit_line(line)? {
            Edit::Keep => result.push_str(text),
            Edit::Remove => continue,
            Edit::Replace(new_text) => result.push_str(&new_text),
        }
        result.push('\n');
    }
    Ok(result)
}

/// Escapes a value of type `string`, see
/// [Possible value types](https://specifications.freedesktop.org/desktop-entry/latest/value-types.html).
fn escape_string(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => result.push_str("\\\\"),
            '\n' => result.push_str("\\n"),
            '\t' => result.push_str("\\t"),
            '\r' => result.push_str("\\r"),
            c => result.push(c),
        }
    }
    result
}

/// Quotes an argument of an `Exec` key if it contains reserved characters,
/// according to [The Exec key](https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html).
///
/// `%` is not escaped: arguments must already contain the field codes they
/// need, with a literal `%` written as `%%`.
pub fn quote_exec_arg(arg: &str) -> String {
    const RESERVED: &[char] = &[
        ' ', '\t', '\n', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(',
        ')', '`',
    ];
    if !arg.is_empty() && !arg.contains(RESERVED) {
        return arg.to_string();
    }
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    for c in arg.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

/// Joins arguments into the value of an `Exec` key, quoting and escaping
/// them.
pub fn join_exec<S: AsRef<str>>(args: &[S]) -> String {
    let joined = args
        .iter()
        .map(|arg| quote_exec_arg(arg.as_ref()))
        .collect::<Vec<_>>()
        .join(" ");
    escape_string(&joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lines() {
        let content = "# comment\n[Desktop Entry]\nName = App\nName[de]=Anwendung\n\n[Desktop Action new]\nExec=app --new\ninvalid\n";
        let lines: Vec<_> = lines(content).map(|(_, line)| line).collect();
        assert_eq!(
            lines,
            [
                Line::Other("# comment"),
                Line::Group("Desktop Entry"),
                Line::Entry {
                    group: Some("Desktop Entry"),
                    key: "Name",
                    value: "App"
                },
                Line::Entry {
                    group: Some("Desktop Entry"),
                    key: "Name[de]",
                    value: "Anwendung"
                },
                Line::Other(""),
                Line::Group("Desktop Action new"),
                Line::Entry {
                    group: Some("Desktop Action new"),
                    key: "Exec",
                    value: "app --new"
                },
                Line::Other("invalid"),
            ]
        );
    }

    #[test]
    fn test_edit() {
        let content =
            "# comment\n[Desktop Entry]\nName=App\nTryExec=app\nExec=app\n\n[Other]\nExec=other\n";
        let edited = edit::<()>(content, |line| {
            Ok(match line {
                Line::Group(DESKTOP_ENTRY_GROUP) => {
                    Edit::Replace(format!("[{DESKTOP_ENTRY_GROUP}]\nX-Added=1"))
                }
                Line::Entry {
                    group: Some(DESKTOP_ENTRY_GROUP),
                    key,
                    ..
                } => match key {
                    "TryExec" => Edit::Remove,
                    "Exec" => Edit::Replace("Exec=new".into()),
                    _ => Edit::Keep,
                },
                _ => Edit::Keep,
            })
        })
        .unwrap();
        insta::assert_snapshot!(edited, @r"
        # comment
        [Desktop Entry]
        X-Added=1
        Name=App
        Exec=new

        [Other]
        Exec=other
        ");
    }

    #[test]
    fn test_edit_keeps_unchanged_file() {
        let content = "[Desktop Entry]\nName=App\nName[de]=Anwendung\n# comment\nX-Unknown = value with spaces\n\n[Desktop Action a]\nName=A\n";
        let edited = edit::<()>(content, |_| Ok(Edit::Keep)).unwrap();
        assert_eq!(edited, content);
    }

    #[test]
    fn test_escape_string() {
        let value = "a b\\c\nd\te\rf";
        assert_eq!(escape_string(value), "a b\\\\c\\nd\\te\\rf");
    }

    #[test]
    fn test_quote_exec_arg() {
        assert_eq!(quote_exec_arg("foo"), "foo");
        assert_eq!(quote_exec_arg("%U"), "%U");
        assert_eq!(quote_exec_arg("with space"), r#""with space""#);
        assert_eq!(quote_exec_arg(r#"q"uote\"#), r#""q\"uote\\""#);
        assert_eq!(quote_exec_arg(""), r#""""#);
    }

    #[test]
    fn test_join_exec() {
        let args = [
            "/opt/my env/bin/app",
            "PATH=a:b",
            "$HOME",
            "back\\slash",
            "%U",
        ];
        let value = join_exec(&args);
        assert_eq!(
            value,
            r#""/opt/my env/bin/app" PATH=a:b "\\$HOME" "back\\\\slash" %U"#
        );
    }
}
