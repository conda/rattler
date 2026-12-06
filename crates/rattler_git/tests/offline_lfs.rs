//! Git LFS in offline mode. Offline, the smudge filter only runs when the
//! database holds validated LFS objects, and then only against that database,
//! never against an endpoint from a committed `.lfsconfig`. Checkouts made
//! with the smudge filter skipped are marked LFS-degraded and re-created once
//! online. Requires `git-lfs` on the host; tests skip themselves when it's
//! missing.

use std::path::{Path, PathBuf};
use std::process::Command;

use rattler_git::{
    GitUrl, LazyClient, LfsFilter,
    sha::GitSha,
    source::{GitSource, cache_digest},
    url::RepositoryUrl,
};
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

/// A revision that tracks no LFS files is complete without the smudge filter:
/// its (empty) set of LFS objects validates locally, and the checkout is not
/// marked degraded.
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

    assert!(fetch.lfs_ready());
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
    // remote and skips the LFS fetch, but the new revision's LFS objects are
    // the ones already cached, so they validate locally and the smudge filter
    // runs pinned to the local database. Then, without the checkouts, the
    // same holds for the locked cache hit.
    let mut paths = Vec::new();
    for step in ["update", "cache hit"] {
        let offline_fetch = repo
            .source(head, cache.path(), true)
            .fetch()
            .unwrap_or_else(|err| panic!("offline {step} despite .lfsconfig: {err}"));
        assert!(offline_fetch.lfs_ready(), "{step}");
        assert_eq!(
            fs_err::read(offline_fetch.path().join("data.bin")).unwrap(),
            original,
            "{step}: content should materialize from the local database"
        );
        assert_eq!(ready_marker(offline_fetch.path()), "", "{step}");
        paths.push(offline_fetch.path().to_path_buf());
        fs_err::remove_dir_all(cache.path().join("checkouts")).unwrap();
    }
    assert_eq!(paths[0], paths[1], "both steps use the same LFS checkout");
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

    let data = fs_err::read(repo.repo_path.join("data.bin")).unwrap();

    let online = repo
        .source(head, cache.path(), false)
        .with_lfs_filter(filter.clone())
        .fetch()
        .expect("online filtered fetch works");
    assert!(online.lfs_ready());
    assert_eq!(fs_err::read(online.path().join("data.bin")).unwrap(), data);
    assert!(is_lfs_pointer(&online.path().join("other.bin")));

    let reused = repo
        .source(head, cache.path(), true)
        .with_lfs_filter(filter.clone())
        .fetch()
        .expect("offline filtered fetch works");
    assert_eq!(reused.path(), online.path());
    assert_eq!(fs_err::read(reused.path().join("data.bin")).unwrap(), data);

    fs_err::remove_dir_all(cache.path().join("checkouts")).unwrap();
    let offline = repo
        .source(head, cache.path(), true)
        .with_lfs_filter(filter)
        .fetch()
        .expect("offline filtered fetch works");
    assert!(!offline.lfs_ready());
    assert_eq!(offline.path(), online.path(), "the filtered path is kept");
    assert!(is_lfs_pointer(&offline.path().join("data.bin")));
    assert!(is_lfs_pointer(&offline.path().join("other.bin")));
    assert_eq!(ready_marker(offline.path()), "lfs-degraded");
}

/// A locked revision cached for a network remote is checked out offline
/// whatever the LFS request: plain, LFS, or LFS with a filter. Unvalidated LFS
/// objects degrade the checkout instead of forcing a fetch that would fail.
#[test]
fn offline_cached_network_revision_works_with_any_lfs_request() {
    if !require_git_lfs("offline_cached_network_revision_works_with_any_lfs_request") {
        return;
    }
    let repo = Fixture::new(true);
    let cache = tempfile::tempdir().unwrap();
    let head = repo.head();

    // Seed a database for an https remote from the local fixture, without its
    // LFS objects.
    GitSource::new(
        GitUrl::try_from(repo.base_url.clone())
            .unwrap()
            .with_precise(head),
        panic_client(),
        cache.path(),
    )
    .fetch()
    .unwrap();
    let network = Url::parse("https://example.invalid/lfs-sample.git").unwrap();
    let db = |url: &Url| {
        cache
            .path()
            .join("db")
            .join(cache_digest(&RepositoryUrl::new(url)))
    };
    std::fs::rename(db(&repo.base_url), db(&network)).unwrap();
    fs_err::remove_dir_all(cache.path().join("checkouts")).unwrap();

    let source = |lfs: Option<bool>, filter: LfsFilter| {
        let url = GitUrl::try_from(network.clone())
            .unwrap()
            .with_precise(head);
        GitSource::new(url, panic_client(), cache.path())
            .with_lfs(lfs)
            .with_lfs_filter(filter)
            .with_offline(true)
    };
    let filter = LfsFilter {
        include: Some("data.bin".to_string()),
        exclude: None,
    };
    for (name, lfs, filter) in [
        ("plain", Some(false), LfsFilter::default()),
        ("lfs", Some(true), LfsFilter::default()),
        ("filtered", Some(true), filter),
    ] {
        let fetch = source(lfs, filter)
            .fetch()
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(fetch.commit(), head, "{name}");
        assert!(!fetch.lfs_ready(), "{name}");
        assert!(is_lfs_pointer(&fetch.path().join("data.bin")), "{name}");
    }
}

/// Offline, a checkout whose parent is complete but whose submodules skipped
/// the smudge filter is reused: re-creating it cannot improve the submodules
/// and would have to clone them again, which may no longer be possible.
#[test]
fn offline_checkout_with_submodules_is_reused() {
    if !require_git_lfs("offline_checkout_with_submodules_is_reused") {
        return;
    }
    let tempdir = tempfile::tempdir().unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr),
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    let init = |dir: &Path| {
        fs_err::create_dir_all(dir).unwrap();
        git(dir, &["init", "-b", "main"]);
        git(dir, &["config", "user.email", "test@test.com"]);
        git(dir, &["config", "user.name", "Test"]);
        git(dir, &["config", "commit.gpgsign", "false"]);
    };
    let sub = tempdir.path().join("sub");
    init(&sub);
    fs_err::write(sub.join("sub.txt"), "submodule").unwrap();
    git(&sub, &["add", "."]);
    git(&sub, &["commit", "-m", "submodule"]);
    let main = tempdir.path().join("main");
    init(&main);
    git(
        &main,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &sub.to_string_lossy(),
            "sub",
        ],
    );
    git(&main, &["commit", "-m", "add submodule"]);
    let head: GitSha = git(&main, &["rev-parse", "HEAD"]).parse().unwrap();

    let cache = tempfile::tempdir().unwrap();
    let source = || {
        let url = GitUrl::try_from(Url::from_directory_path(&main).unwrap())
            .unwrap()
            .with_precise(head);
        GitSource::new(url, panic_client(), cache.path())
            .with_lfs(Some(true))
            .with_offline(true)
    };

    let first = source().fetch().expect("offline fetch works");
    assert!(first.lfs_ready());
    assert_eq!(ready_marker(first.path()), "lfs-degraded-submodules");
    let sub_file = first.path().join("sub/sub.txt");
    assert_eq!(fs_err::read_to_string(&sub_file).unwrap(), "submodule");

    // The submodule's remote is gone, so only the existing checkout has it.
    std::fs::rename(&sub, tempdir.path().join("sub-moved")).unwrap();
    let second = source()
        .fetch()
        .expect("the existing checkout is reused offline");
    assert_eq!(second.path(), first.path());
    assert_eq!(fs_err::read_to_string(&sub_file).unwrap(), "submodule");
}
