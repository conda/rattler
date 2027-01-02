//! Python bytecode that a package ships for sources the installer rewrites.
//!
//! A package compiled its bytecode against the placeholder prefix. Writing the
//! target prefix into a source makes its bytecode stale by construction: the
//! bytecode records the size of the placeholder version of the source and
//! embeds the placeholder in its constants. Python only ever recompiles it,
//! rewriting the installed file on first import, so it is not installed. It is
//! still recorded, so the valid bytecode Python writes in its place when the
//! source is imported is removed with the package.

use std::collections::HashSet;

use rattler_conda_types::package::PathsEntry;

/// The `paths.json` entries of bytecode compiled from a source that has a
/// prefix placeholder, by their path as stored in `paths.json`.
pub(crate) fn stale_bytecode(paths: &[PathsEntry]) -> HashSet<&str> {
    let replaced_sources: HashSet<(&str, &str)> = paths
        .iter()
        .filter(|entry| entry.prefix_placeholder.is_some())
        .filter_map(|entry| {
            let (directory, file_name) = split(entry.relative_path.as_str());
            Some((directory, file_name.strip_suffix(".py")?))
        })
        .collect();
    if replaced_sources.is_empty() {
        return HashSet::new();
    }
    paths
        .iter()
        .map(|entry| entry.relative_path.as_str())
        .filter(|path| {
            bytecode_source(path).is_some_and(|source| replaced_sources.contains(&source))
        })
        .collect()
}

/// The directory and source name, without `.py`, of the source `path` is the
/// bytecode of, if it is bytecode: `<dir>/__pycache__/<name>.<tag>[.opt-<n>].pyc`
/// (PEP 3147 and 488, or `.pyo` before Python 3.5), or `<dir>/<name>.pyc` or
/// `.pyo` (Python 2).
fn bytecode_source(path: &str) -> Option<(&str, &str)> {
    let (directory, file_name) = split(path);
    let stem = file_name
        .strip_suffix(".pyc")
        .or_else(|| file_name.strip_suffix(".pyo"))?;
    let (directory, cached) = match split(directory) {
        (parent, "__pycache__") => (parent, true),
        _ => (directory, false),
    };
    if !cached {
        return Some((directory, stem));
    }
    // The interpreter tag contains no dots, the source name may.
    let stem = match stem.rsplit_once('.') {
        Some((rest, level)) if level.starts_with("opt-") => rest,
        _ => stem,
    };
    Some((directory, stem.rsplit_once('.')?.0))
}

/// Splits a `/`-separated path into its directory, empty at the root, and
/// its file name.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

#[cfg(test)]
mod tests {
    use rattler_conda_types::package::{FileMode, PathType, PathsEntry, PrefixPlaceholder};

    use super::*;

    fn entry(path: &str, placeholder: bool) -> PathsEntry {
        PathsEntry {
            relative_path: path.parse().unwrap(),
            no_link: false,
            path_type: PathType::HardLink,
            prefix_placeholder: placeholder.then(|| PrefixPlaceholder {
                file_mode: FileMode::Text,
                placeholder: "/old/prefix".to_string(),
                experimental_offsets: None,
            }),
            sha256: None,
            size_in_bytes: None,
        }
    }

    #[test]
    fn bytecode_of_replaced_sources_is_stale() {
        let paths = [
            entry("lib/python3.12/_sysconfigdata.py", true),
            entry(
                "lib/python3.12/__pycache__/_sysconfigdata.cpython-312.pyc",
                false,
            ),
            entry(
                "lib/python3.12/__pycache__/_sysconfigdata.cpython-312.opt-1.pyc",
                false,
            ),
            entry("lib/python3.12/shutil.py", false),
            entry("lib/python3.12/__pycache__/shutil.cpython-312.pyc", false),
            // Same module name in another directory.
            entry(
                "lib/python3.12/json/__pycache__/_sysconfigdata.cpython-312.pyc",
                false,
            ),
            // A module whose name only starts with the same characters.
            entry(
                "lib/python3.12/__pycache__/_sysconfigdata_x.cpython-312.pyc",
                false,
            ),
            entry("top.py", true),
            entry("__pycache__/top.cpython-312.pyc", false),
            entry("lib/python2.7/site.py", true),
            entry("lib/python2.7/site.pyc", false),
            entry("lib/python2.7/site.pyo", false),
            // A source name with a dot, and a module named like its prefix.
            entry("lib/python3.12/foo.bar.py", true),
            entry("lib/python3.12/__pycache__/foo.bar.cpython-312.pyc", false),
            entry("lib/python3.12/foo.py", false),
            entry("lib/python3.12/__pycache__/foo.cpython-312.pyc", false),
            // Not Python bytecode.
            entry("bin/tool", true),
        ];
        let mut stale: Vec<_> = stale_bytecode(&paths).into_iter().collect();
        stale.sort_unstable();
        assert_eq!(
            stale,
            [
                "__pycache__/top.cpython-312.pyc",
                "lib/python2.7/site.pyc",
                "lib/python2.7/site.pyo",
                "lib/python3.12/__pycache__/_sysconfigdata.cpython-312.opt-1.pyc",
                "lib/python3.12/__pycache__/_sysconfigdata.cpython-312.pyc",
                "lib/python3.12/__pycache__/foo.bar.cpython-312.pyc",
            ]
        );
    }

    #[test]
    fn bytecode_without_replaced_sources_is_kept() {
        let paths = [
            entry("lib/python3.12/shutil.py", false),
            entry("lib/python3.12/__pycache__/shutil.cpython-312.pyc", false),
        ];
        assert!(stale_bytecode(&paths).is_empty());
    }
}
