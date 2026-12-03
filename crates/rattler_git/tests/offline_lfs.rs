//! Git LFS in offline mode. Offline, the smudge filter only runs when the
//! database holds validated LFS objects, and then only against that database,
//! never against an endpoint from a committed `.lfsconfig`. Checkouts made
//! with the smudge filter skipped are marked LFS-degraded and re-created once
//! online. Requires `git-lfs` on the host; tests skip themselves when it's
//! missing.

use std::path::{Path, PathBuf};
use std::process::Command;

use rattler_git::{GitUrl, LazyClient, LfsFilter, sha::GitSha, source::GitSource};
use reqwest_middleware::ClientWithMiddleware;
use url::Url;

/// `LazyClient` that panics if HTTP is touched. file:// URLs never trigger it.
fn panic_client() -> LazyClient {
    LazyClient::new(|| -> ClientWithMiddleware {
        panic!("network should not be used in offline LFS tests")
    })
}

/// Returns whether `path` looks like a git-lfs pointer file.
fn is_lfs_pointer(path: &Path) -> bool {
    let contents = fs_err::read_to_string(path).unwrap_or_default();
    contents.starts_with("version https://git-lfs.github.com/spec/")
}

/// Skip the test when `git lfs version` doesn't work on this host.
fn require_git_lfs(test: &str) -> bool {
    let ok = Command::new("git")
        .args(["lfs", "version"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipping {test}: git-lfs is not installed");
    }
    ok
}

/// The ready-marker contents of a checkout.
fn ready_marker(checkout: &Path) -> String {
    fs_err::read_to_string(checkout.join(".ok")).expect("checkout should have a ready marker")
}

/// A git repository, optionally with two LFS-tracked files.
struct Fixture {
    /// Kept alive to prevent cleanup until the fixture is dropped.
    _tempdir: tempfile::TempDir,
    repo_path: PathBuf,
    base_url: Url,
}

impl Fixture {
    fn new(with_lfs_files: bool) -> Self {
        let tempdir = tempfile::tempdir().expect("failed to create temp dir");
        let repo_path = tempdir.path().join("lfs-sample");
        fs_err::create_dir_all(&repo_path).unwrap();
        let fixture = Self {
            base_url: Url::from_directory_path(&repo_path).unwrap(),
            repo_path,
            _tempdir: tempdir,
        };

        fixture.git(&["init", "-b", "main"]);
        fixture.git(&["config", "user.email", "test@test.com"]);
        fixture.git(&["config", "user.name", "Test"]);
        // Disable signing so a global `commit.gpgSign = true` can't interfere.
        fixture.git(&["config", "commit.gpgsign", "false"]);
        fixture.git(&["lfs", "install", "--local"]);

        fs_err::write(
            fixture.repo_path.join(".gitattributes"),
            "*.bin filter=lfs diff=lfs merge=lfs -text\n",
        )
        .unwrap();
        fs_err::write(fixture.repo_path.join("README.md"), "# lfs sample\n").unwrap();
        if with_lfs_files {
            fs_err::write(
                fixture.repo_path.join("data.bin"),
                b"\x00\x01\x02\x03binary payload\xff\xfe",
            )
            .unwrap();
            fs_err::write(fixture.repo_path.join("other.bin"), b"other LFS payload").unwrap();
        }
        fixture.git(&["add", "."]);
        fixture.git(&["commit", "--message", "v0.1.0"]);
        fixture
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.repo_path)
            .output()
            .unwrap_or_else(|err| panic!("failed to spawn `git {}`: {err}", args.join(" ")));
        assert!(
            output.status.success(),
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr),
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn head(&self) -> GitSha {
        self.git(&["rev-parse", "HEAD"]).parse().unwrap()
    }

    /// An LFS source for the fixture locked to `head`.
    fn source(&self, head: GitSha, cache: &Path, offline: bool) -> GitSource {
        let url = GitUrl::try_from(self.base_url.clone())
            .unwrap()
            .with_precise(head);
        GitSource::new(url, panic_client(), cache)
            .with_lfs(Some(true))
            .with_offline(offline)
    }
}

/// An offline checkout without cached LFS objects degrades to pointer files
/// (marked as such), is reused while offline, and is re-created with the real
/// content on the next online fetch.
#[test]
fn offline_lfs_checkout_degrades_and_heals_online() {
    if !require_git_lfs("offline_lfs_checkout_degrades_and_heals_online") {
        return;
    }
    let repo = Fixture::new(true);
    let original = fs_err::read(repo.repo_path.join("data.bin")).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let head = repo.head();

    // The repository is fetched from the local `file://` remote, but the LFS
    // fetch is skipped, so the checkout holds pointer files.
    let degraded = repo
        .source(head, cache.path(), true)
        .fetch()
        .expect("offline fetch works");
    assert!(!degraded.lfs_ready());
    assert!(is_lfs_pointer(&degraded.path().join("data.bin")));
    assert_eq!(ready_marker(degraded.path()), "lfs-degraded");

    // Offline, the degraded checkout is reused rather than re-created.
    std::fs::write(degraded.path().join("reuse-probe"), "").unwrap();
    let reused = repo
        .source(head, cache.path(), true)
        .fetch()
        .expect("offline re-fetch works");
    assert_eq!(reused.path(), degraded.path());
    assert!(reused.path().join("reuse-probe").is_file());

    // Online, the checkout is re-created with the real content.
    let healed = repo
        .source(head, cache.path(), false)
        .fetch()
        .expect("online fetch works");
    assert!(healed.lfs_ready());
    let data = healed.path().join("data.bin");
    assert!(!is_lfs_pointer(&data), "content should have materialized");
    assert_eq!(fs_err::read(&data).unwrap(), original);
    assert_eq!(ready_marker(healed.path()), "");
}

/// A revision that tracks no LFS files is complete without the smudge filter,
/// so an offline LFS checkout of it is not marked degraded.
#[test]
fn offline_lfs_checkout_without_lfs_files_is_not_degraded() {
    if !require_git_lfs("offline_lfs_checkout_without_lfs_files_is_not_degraded") {
        return;
    }
    let repo = Fixture::new(false);
    let cache = tempfile::tempdir().unwrap();

    let fetch = repo
        .source(repo.head(), cache.path(), true)
        .fetch()
        .expect("offline fetch works");

    assert!(!fetch.lfs_ready());
    assert_eq!(ready_marker(fetch.path()), "");
}

/// When the database holds validated LFS objects, an offline checkout
/// materializes the content from that database, even when the repository
/// commits an `.lfsconfig` that points git-lfs at a server.
#[test]
fn offline_smudge_ignores_committed_lfsconfig() {
    if !require_git_lfs("offline_smudge_ignores_committed_lfsconfig") {
        return;
    }
    let repo = Fixture::new(true);
    let original = fs_err::read(repo.repo_path.join("data.bin")).unwrap();
    let cache = tempfile::tempdir().unwrap();

    // Warm the database, including its LFS objects.
    let warm = repo
        .source(repo.head(), cache.path(), false)
        .fetch()
        .expect("warming fetch works");
    assert!(warm.lfs_ready());

    // Commit an `.lfsconfig` that redirects git-lfs to an unreachable server.
    fs_err::write(
        repo.repo_path.join(".lfsconfig"),
        "[lfs]\n\turl = https://lfs.example.invalid/api\n",
    )
    .unwrap();
    repo.git(&["add", ".lfsconfig"]);
    repo.git(&["commit", "-m", "add lfsconfig"]);
    let head = repo.head();

    // Fetching the new revision offline updates the database from the local
    // remote but skips the LFS fetch, so this checkout is degraded. The LFS
    // objects of the new revision are still the validated ones from above.
    let degraded = repo
        .source(head, cache.path(), true)
        .fetch()
        .expect("offline fetch works");
    assert_eq!(ready_marker(degraded.path()), "lfs-degraded");

    // Without the checkouts, the next offline fetch is a cache hit, so the
    // smudge filter runs, pinned to the local database.
    fs_err::remove_dir_all(cache.path().join("checkouts")).unwrap();
    let offline_fetch = repo
        .source(head, cache.path(), true)
        .fetch()
        .expect("offline checkout from a warm cache works despite .lfsconfig");
    assert!(offline_fetch.lfs_ready());
    let data = offline_fetch.path().join("data.bin");
    assert!(
        !is_lfs_pointer(&data),
        "content should materialize from the local database"
    );
    assert_eq!(fs_err::read(&data).unwrap(), original);
    assert_eq!(ready_marker(offline_fetch.path()), "");
}

/// Filtered LFS objects are never validated, so the database's copy is not
/// reused offline: an offline request with an LFS filter only gets the real
/// content from a checkout that already exists, and otherwise a degraded
/// checkout with pointer files, even after the same filtered request
/// succeeded online.
#[test]
fn offline_lfs_filter_gives_a_degraded_checkout() {
    if !require_git_lfs("offline_lfs_filter_gives_a_degraded_checkout") {
        return;
    }
    let repo = Fixture::new(true);
    let cache = tempfile::tempdir().unwrap();
    let head = repo.head();
    let filter = LfsFilter {
        include: Some("data.bin".to_string()),
        exclude: None,
    };

    let online = repo
        .source(head, cache.path(), false)
        .with_lfs_filter(filter.clone())
        .fetch()
        .expect("online filtered fetch works");
    assert!(online.lfs_ready());
    assert!(!is_lfs_pointer(&online.path().join("data.bin")));

    let reused = repo
        .source(head, cache.path(), true)
        .with_lfs_filter(filter.clone())
        .fetch()
        .expect("offline filtered fetch works");
    assert_eq!(reused.path(), online.path());
    assert!(!is_lfs_pointer(&reused.path().join("data.bin")));

    fs_err::remove_dir_all(cache.path().join("checkouts")).unwrap();
    let offline = repo
        .source(head, cache.path(), true)
        .with_lfs_filter(filter)
        .fetch()
        .expect("offline filtered fetch works");
    assert!(!offline.lfs_ready());
    assert!(is_lfs_pointer(&offline.path().join("data.bin")));
    assert_eq!(ready_marker(offline.path()), "lfs-degraded");
}
