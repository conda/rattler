//! End-to-end tests that run the compiled `rattler` binary against local test
//! packages and snapshot its output, so unintended changes to command output
//! show up as a snapshot diff in review.

use std::process::Command;

const EMPTY_PACKAGE: &str = "test-data/packages/empty-0.1.0-h4616a5c_0.conda";
const CLOBBER_PACKAGE: &str = "test-data/clobber/clobber-1-0.2.0-h4616a5c_0.tar.bz2";

/// The test packages are addressed with stable relative paths from here.
const WORKSPACE_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Runs the `rattler` binary from the workspace root (so the test packages can
/// be addressed with stable relative paths) and returns its stdout. Styling is
/// disabled automatically because stdout is not a terminal.
fn run_rattler(args: &[&str]) -> String {
    run_rattler_with_env(args, &[])
}

/// [`run_rattler`] with extra environment variables set for the run.
fn run_rattler_with_env(args: &[&str], env: &[(&str, &str)]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rattler"))
        .args(args)
        .env_remove("FORCE_HYPERLINK")
        .envs(env.iter().copied())
        .current_dir(WORKSPACE_ROOT)
        .output()
        .expect("failed to run the rattler binary");
    assert!(
        output.status.success(),
        "rattler {args:?} failed with {}:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("rattler wrote non-utf8 output")
}

#[test]
fn test_inspect_local_package() {
    insta::assert_snapshot!(run_rattler(&["inspect", EMPTY_PACKAGE]));
}

#[test]
fn test_inspect_local_package_json() {
    insta::assert_snapshot!(run_rattler(&["inspect", "--json", EMPTY_PACKAGE]));
}

#[test]
fn test_compare_identical_packages() {
    insta::assert_snapshot!(run_rattler(&[
        "compare-packages",
        EMPTY_PACKAGE,
        EMPTY_PACKAGE
    ]));
}

#[test]
fn test_compare_different_packages() {
    insta::assert_snapshot!(run_rattler(&[
        "compare-packages",
        EMPTY_PACKAGE,
        CLOBBER_PACKAGE
    ]));
}

/// `test-data` doubles as a prefix here: its `conda-meta` directory holds a
/// fixed set of prefix records. It carries more than one record for a few
/// package names, of which `PrefixData` keeps the last one by file name, so the
/// listing is the same on every platform.
const FIXTURE_PREFIX: &str = "test-data";

#[test]
fn test_list_urls() {
    insta::assert_snapshot!(run_rattler(&[
        "list",
        "-p",
        FIXTURE_PREFIX,
        "--format",
        "urls"
    ]));
}

#[test]
fn test_list_json() {
    // A single record keeps the snapshot readable; the format is the same for
    // the whole listing.
    insta::assert_snapshot!(run_rattler(&[
        "list",
        "-p",
        FIXTURE_PREFIX,
        "--full-name",
        "bzip2",
        "--format",
        "json"
    ]));
}

/// The start of an OSC 8 hyperlink.
const OSC8: &str = "\u{1b}]8;;";

/// `text` as rattler writes it when it links to `url`.
fn linked(url: &str, text: &str) -> String {
    format!("{OSC8}{url}\u{1b}\\{text}{OSC8}\u{1b}\\")
}

/// Whatever else the output carries, a consumer that cannot render hyperlinks
/// must not receive any. Since stdout is a pipe here, this is the default for
/// every command.
#[test]
fn test_no_hyperlinks_when_stdout_is_not_a_terminal() {
    for args in [
        vec!["list", "-p", FIXTURE_PREFIX],
        vec!["list", "-p", FIXTURE_PREFIX, "--format", "urls"],
        vec!["inspect", EMPTY_PACKAGE],
        vec!["compare-packages", EMPTY_PACKAGE, EMPTY_PACKAGE],
        vec!["info"],
    ] {
        let output = run_rattler(&args);
        assert!(
            !output.contains(OSC8),
            "rattler {args:?} wrote a hyperlink to a piped stdout"
        );
    }
}

/// `FORCE_HYPERLINK` opts a non-terminal stdout in, which is also the only way
/// to observe the links in a test.
#[test]
fn test_hyperlinks_can_be_forced() {
    let output = run_rattler_with_env(
        &["list", "-p", FIXTURE_PREFIX, "--full-name", "bzip2"],
        &[("FORCE_HYPERLINK", "1")],
    );
    // The package name links to its page on the host that serves the
    // conda-forge channel the fixture records come from, and the name itself
    // is still there in full.
    assert!(
        output.contains(&linked("https://anaconda.org/conda-forge/bzip2", "bzip2")),
        "expected a hyperlinked package name, got:\n{output}"
    );
    // Machine-readable output stays plain even then.
    let urls = run_rattler_with_env(
        &["list", "-p", FIXTURE_PREFIX, "--format", "urls"],
        &[("FORCE_HYPERLINK", "1")],
    );
    assert!(!urls.contains(OSC8), "got hyperlinks in --format urls");
    let json = run_rattler_with_env(
        &["list", "-p", FIXTURE_PREFIX, "--format", "json"],
        &[("FORCE_HYPERLINK", "1")],
    );
    serde_json::from_str::<serde_json::Value>(&json).expect("plain JSON with forced links");
    assert!(!json.contains(OSC8));
    let plain = run_rattler_with_env(&["list", "-p", FIXTURE_PREFIX], &[("FORCE_HYPERLINK", "0")]);
    assert!(!plain.contains(OSC8));
}

/// Local package archives given on the command line link to their `file://`
/// URL, resolved to an absolute path so the link works from anywhere.
#[test]
fn test_local_package_sources_link_to_their_file() {
    let output = run_rattler_with_env(
        &["compare-packages", EMPTY_PACKAGE, CLOBBER_PACKAGE],
        &[("FORCE_HYPERLINK", "1")],
    );
    let left = output.lines().find(|line| line.contains("left:")).unwrap();
    assert!(left.contains(&format!("{OSC8}file://")), "got:\n{left}");
    assert!(left.contains(&format!(
        "empty-0.1.0-h4616a5c_0.conda\u{1b}\\{EMPTY_PACKAGE}{OSC8}"
    )));
    // A local archive comes from no channel, so the package name in `inspect`
    // has no page to link to and stays plain.
    let inspect = run_rattler_with_env(&["inspect", EMPTY_PACKAGE], &[("FORCE_HYPERLINK", "1")]);
    let name = inspect
        .lines()
        .find(|line| line.starts_with("name:"))
        .unwrap();
    assert_eq!(name, "name: empty");
}

/// A `--channel NAME=CHANNEL,...` is a multichannel, whose channels share a
/// channel priority tier. With strict channel priority `pkg` 1.0 in the first
/// member therefore does not hide `pkg` 2.0 in the second member, while
/// `pkg` 3.0 in the channel after the multichannel is still excluded.
#[test]
fn test_solve_multichannel() {
    let urls = run_rattler(&[
        "solve",
        "pkg",
        "--platform",
        "linux-64",
        "--virtual-package",
        "__unix",
        "--channel-priority",
        "strict",
        "-c",
        "grp=./test-data/channels/multichannel-a,./test-data/channels/multichannel-b",
        "-c",
        "./test-data/channels/multichannel-c",
        "--format",
        "urls",
    ]);
    let urls = regex::Regex::new(r"file://\S*/test-data/")
        .expect("the pattern is valid")
        .replace_all(&urls, "file:///[ROOT]/test-data/");
    insta::assert_snapshot!(urls);
}

/// A multichannel defined in the `multichannels` table of the configuration
/// can be requested by its name and solves like the same multichannel given
/// inline.
#[test]
fn test_solve_multichannel_from_config() {
    let home = tempfile::tempdir().expect("failed to create a temporary directory");
    std::fs::write(
        home.path().join("config.toml"),
        "[multichannels]\ngrp = [\"./test-data/channels/multichannel-a\", \"./test-data/channels/multichannel-b\"]\n",
    )
    .expect("failed to write the configuration");
    let home = home.path().to_str().expect("the path is utf-8");

    let solve = |channel: &str| {
        run_rattler_with_env(
            &[
                "solve",
                "pkg",
                "--platform",
                "linux-64",
                "--virtual-package",
                "__unix",
                "--channel-priority",
                "strict",
                "-c",
                channel,
                "-c",
                "./test-data/channels/multichannel-c",
                "--format",
                "urls",
            ],
            &[("RATTLER_HOME", home)],
        )
    };
    let inline =
        solve("grp=./test-data/channels/multichannel-a,./test-data/channels/multichannel-b");
    assert_eq!(solve("grp"), inline);
    assert!(inline.contains("multichannel-b"), "got:\n{inline}");
}

/// Commands store packages in the cache layers of the configuration.
#[test]
fn test_inject_uses_configured_package_cache_layers() {
    let dir = tempfile::tempdir().expect("failed to create a temporary directory");
    let layer = dir.path().join("layer");
    std::fs::write(
        dir.path().join("config.toml"),
        format!(
            "[[package-cache.layers]]\npath = '{}'\nwritable = true\n",
            layer.display()
        ),
    )
    .expect("failed to write the configuration");
    let home = dir.path().to_str().expect("the path is utf-8");
    let cache = dir.path().join("cache");
    let prefix = dir.path().join("env");

    std::fs::create_dir_all(prefix.join("conda-meta")).expect("failed to create the prefix");

    run_rattler_with_env(
        &[
            "inject-into-prefix",
            "-p",
            prefix.to_str().expect("the path is utf-8"),
            "--skip-compatibility-checks",
            "./test-data/clobber/clobber-1-0.1.0-h4616a5c_0.tar.bz2",
        ],
        &[
            ("RATTLER_HOME", home),
            (
                "RATTLER_CACHE_DIR",
                cache.to_str().expect("the path is utf-8"),
            ),
        ],
    );

    let packages = |dir: &std::path::Path| {
        std::fs::read_dir(dir).map_or(0, |entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().is_dir())
                .count()
        })
    };
    assert_ne!(packages(&layer), 0);
    assert_eq!(packages(&cache.join("pkgs")), 0);
}

/// A `--channel-cutoff` for the name of a multichannel applies to each of its
/// channels, both for a multichannel from the configuration and an inline
/// one. Every package is newer than `--exclude-newer`, so only the cutoff of
/// the multichannel makes the solve possible.
#[test]
fn test_solve_multichannel_channel_cutoff() {
    let home = tempfile::tempdir().expect("failed to create a temporary directory");
    std::fs::write(
        home.path().join("config.toml"),
        "[multichannels]\ngrp = [\"./test-data/channels/multichannel-a\", \"./test-data/channels/multichannel-b\"]\n",
    )
    .expect("failed to write the configuration");
    let home = home.path().to_str().expect("the path is utf-8");

    for channel in [
        "grp",
        "grp=./test-data/channels/multichannel-a,./test-data/channels/multichannel-b",
    ] {
        let urls = run_rattler_with_env(
            &[
                "solve",
                "pkg",
                "--platform",
                "linux-64",
                "--virtual-package",
                "__unix",
                "--channel-priority",
                "strict",
                "-c",
                channel,
                "-c",
                "./test-data/channels/multichannel-c",
                "--exclude-newer",
                "2020-01-01",
                "--channel-cutoff",
                "grp=2099-01-01",
                "--format",
                "urls",
            ],
            &[("RATTLER_HOME", home)],
        );
        assert!(urls.contains("multichannel-b"), "{channel}, got:\n{urls}");
    }
}

/// The skill embeds the crate version, which is replaced so the snapshot does
/// not change on every release.
///
/// The command tree depends on the enabled cargo features (`sigstore` adds
/// `rattler verify-attestation` and the attestation flags, `mount` adds
/// `rattler mount`), so the snapshot only describes a fully featured build.
/// Configurations that turn features off (the musl CI jobs and `pixi run test`
/// build with `--no-default-features`) skip this test instead of carrying a
/// snapshot per feature combination.
#[cfg(all(feature = "sigstore", feature = "mount"))]
#[test]
fn test_skill() {
    let skill = run_rattler(&["skill"]).replace(env!("CARGO_PKG_VERSION"), "[VERSION]");
    insta::assert_snapshot!(skill);
}

/// `lib/blob.bin` in this package is larger than the buffer of a pipe, so the
/// cli cannot finish writing it before the reader on the other end goes away.
const SPARSE_PACKAGE: &str = "test-data/sparse/sparse-test-1.0.0-0.conda";

/// Output of the cli is commonly piped into a program that stops reading before
/// the end (`rattler fetch-file ... | head`). The broken pipe that follows is a
/// normal way for the pipeline to end and should not be reported as an error.
#[test]
fn test_fetch_file_tolerates_closed_stdout() {
    use std::{io::Read, process::Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_rattler"))
        .args(["fetch-file", SPARSE_PACKAGE, "lib/blob.bin"])
        .current_dir(WORKSPACE_ROOT)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run the rattler binary");

    // Read a bit and then close the pipe while the cli still has data to write.
    let mut stdout = child.stdout.take().expect("stdout was piped");
    let mut head = [0u8; 16];
    stdout
        .read_exact(&mut head)
        .expect("the cli wrote less than 16 bytes");
    drop(stdout);

    let output = child
        .wait_with_output()
        .expect("failed to wait for the rattler binary");
    assert!(
        output.status.success(),
        "a closed stdout should not fail the cli, got {}:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Snapshots of `rattler verify-attestation` for a real signed package.
#[cfg(feature = "sigstore")]
mod attestation {
    use super::run_rattler;

    /// A package published to <https://prefix.dev/skill-forge> by a GitHub
    /// Actions workflow, and the attestation sidecar it was published with. Both
    /// were downloaded from `https://prefix.dev/skill-forge/noarch/` and are
    /// kept verbatim so the snapshots describe a real attestation. See
    /// `test-data/sigstore/README.md`.
    const PACKAGE: &str = "test-data/sigstore/agent-skill-conda-forge-0.0.21-h4616a5c_0.conda";
    const SIDECAR: &str = "test-data/sigstore/agent-skill-conda-forge-0.0.21-h4616a5c_0.conda.sigs";

    /// The channel the sidecar's `targetChannel` names, which the verification
    /// compares the channel of the package against.
    const CHANNEL: &str = "https://prefix.dev/skill-forge";

    /// Verifies the fixture the way the published package is verified, but
    /// entirely from local files: `--offline` keeps both the sidecar retrieval
    /// and the trusted root off the network, so the test does not depend on
    /// prefix.dev or on the Sigstore TUF repository being reachable.
    ///
    /// The signing certificate is checked against the time the signature was
    /// recorded in the transparency log rather than against the current time, so
    /// the fixture does not expire together with the certificate.
    fn run_verify_attestation(extra_args: &[&str]) -> String {
        let mut args = vec![
            "--offline",
            "verify-attestation",
            "--attestation",
            SIDECAR,
            PACKAGE,
            "--channel",
            CHANNEL,
        ];
        args.extend_from_slice(extra_args);
        normalize_file_urls(&run_rattler(&args))
    }

    /// Replaces the absolute `file://` URL a local sidecar is reported under, so
    /// the snapshots do not depend on where the repository was checked out.
    fn normalize_file_urls(output: &str) -> String {
        regex::Regex::new(r"file://\S*/test-data/")
            .expect("the pattern is valid")
            .replace_all(output, "file:///[ROOT]/test-data/")
            .into_owned()
    }

    #[test]
    fn test_verify_attestation() {
        insta::assert_snapshot!(run_verify_attestation(&[]));
    }

    #[test]
    fn test_verify_attestation_links() {
        let output = super::run_rattler_with_env(
            &[
                "--offline",
                "verify-attestation",
                "--attestation",
                SIDECAR,
                PACKAGE,
                "--channel",
                CHANNEL,
            ],
            &[("FORCE_HYPERLINK", "1")],
        );
        let identity = output
            .lines()
            .find(|line| line.trim_start().starts_with("Identity:"))
            .unwrap();
        assert!(!identity.contains(super::OSC8));
        // The text of every field is the same as without links; only the
        // workflow path gets a destination it does not spell out itself.
        let workflow = output
            .lines()
            .find(|line| line.trim_start().starts_with("Workflow:"))
            .unwrap();
        assert!(workflow.contains(&super::linked(
            "https://github.com/pavelzw/skill-forge/blob/8a96d273f7245383c451499fb65375ec408ca042/.github/workflows/package.yml",
            ".github/workflows/package.yml"
        )));
        let run = "https://github.com/pavelzw/skill-forge/actions/runs/36007002754/attempts/1";
        assert!(output.contains(&super::linked(run, run)));
        let repository = "https://github.com/pavelzw/skill-forge";
        assert!(output.contains(&super::linked(repository, repository)));
    }

    /// The JSON output carries every claim of the signing certificate and the
    /// full transparency log metadata, including what the human output folds
    /// together or leaves out.
    #[test]
    fn test_verify_attestation_json() {
        insta::assert_snapshot!(run_verify_attestation(&["--format", "json"]));
    }
}
