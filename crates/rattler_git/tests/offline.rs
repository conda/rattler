//! Tests for offline mode in `GitSource::fetch`: network transports are
//! refused while local `file://` remotes and already-cached revisions keep
//! working.

use std::path::{Path, PathBuf};
use std::process::Command;

use rattler_git::{
    GitError, GitUrl,
    git::GitReference,
    sha::GitSha,
    source::{GitSource, cache_digest},
    url::RepositoryUrl,
};
use rattler_networking::LazyClient;
use reqwest_middleware::ClientWithMiddleware;
use url::Url;

/// `LazyClient` that panics if HTTP is touched. Offline mode must never use it.
fn panic_client() -> LazyClient {
    LazyClient::new(|| -> ClientWithMiddleware {
        panic!("network should not be used in offline tests")
    })
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn init_repo(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    git(path, &["init"]);
    git(path, &["config", "user.email", "test@example.com"]);
    git(path, &["config", "user.name", "Test"]);
    // Commits and tags must not depend on the developer's signing setup.
    git(path, &["config", "commit.gpgSign", "false"]);
    git(path, &["config", "tag.gpgSign", "false"]);
}

/// A repository whose `v1.0.0` tag sits on top of an ancestor tagged
/// `v0.9.0`, so a database that lost the ancestor cannot be cloned from.
struct History {
    _dir: tempfile::TempDir,
    url: Url,
    head: String,
    ancestor: String,
}

impl History {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        init_repo(&repo);

        std::fs::write(repo.join("file.txt"), "first").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "first"]);
        git(&repo, &["tag", "v0.9.0"]);
        let ancestor = git(&repo, &["rev-parse", "HEAD"]);

        std::fs::write(repo.join("file.txt"), "second").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "second"]);
        git(&repo, &["tag", "v1.0.0"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);

        Self {
            url: Url::from_directory_path(&repo).unwrap(),
            _dir: dir,
            head,
            ancestor,
        }
    }
}

/// A superproject whose submodule `sub` is recorded with the relative URL
/// `../sub`, next to the submodule repository itself, tagged `v1`.
struct Superproject {
    _dir: tempfile::TempDir,
    url: Url,
    head: String,
}

impl Superproject {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        init_repo(&sub);
        std::fs::write(sub.join("sub.txt"), "submodule").unwrap();
        git(&sub, &["add", "."]);
        git(&sub, &["commit", "-m", "submodule"]);

        let main = dir.path().join("main");
        init_repo(&main);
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
        git(
            &main,
            &[
                "config",
                "--file",
                ".gitmodules",
                "submodule.sub.url",
                "../sub",
            ],
        );
        git(&main, &["add", "."]);
        git(&main, &["commit", "-m", "add submodule"]);
        git(&main, &["tag", "v1"]);
        let head = git(&main, &["rev-parse", "HEAD"]);

        Self {
            url: Url::from_directory_path(&main).unwrap(),
            _dir: dir,
            head,
        }
    }
}

/// Fetches `rev` of `url` into `cache`.
fn source(url: &Url, rev: &str, cache: &Path) -> GitSource {
    let git = GitUrl::from_reference(url.clone(), GitReference::from_rev(rev.to_string()));
    GitSource::new(git, panic_client(), cache)
}

/// The database directory `cache` uses for `url`.
fn database_path(cache: &Path, url: &Url) -> PathBuf {
    cache
        .join("db")
        .join(cache_digest(&RepositoryUrl::new(url)))
}

/// Populates `cache` with a database for the network URL `network`, holding
/// what `rev` of the local repository at `local` resolves to, as if it had
/// been fetched from `network` earlier. Returns the database path.
fn seed_database(cache: &Path, local: &Url, rev: &str, network: &Url) -> PathBuf {
    source(local, rev, cache).fetch().unwrap();
    let database = database_path(cache, network);
    std::fs::rename(database_path(cache, local), &database).unwrap();
    std::fs::remove_dir_all(cache.join("checkouts")).unwrap();
    database
}

/// A source for `url` locked to `commit` with the given reference.
fn locked_source(url: &Url, rev: &str, commit: &str, cache: &Path) -> GitSource {
    let commit: GitSha = commit.parse().unwrap();
    let git = GitUrl::from_reference(url.clone(), GitReference::from_rev(rev.to_string()))
        .with_precise(commit);
    GitSource::new(git, panic_client(), cache).with_offline(true)
}

/// Removes the loose object `oid` from the database at `database`.
fn strip_object(database: &Path, oid: &str) {
    let object = database
        .join(".git/objects")
        .join(&oid[..2])
        .join(&oid[2..]);
    assert!(object.is_file(), "{} is a loose object", object.display());
    std::fs::remove_file(&object).unwrap();
}

fn ready_marker(checkout: &Path) -> String {
    std::fs::read_to_string(checkout.join(".ok")).expect("checkout should have a ready marker")
}

/// Local `file://` remotes are still allowed in offline mode; only network
/// transports are blocked.
#[test]
fn offline_fetch_from_local_file_remote_succeeds() {
    let history = History::new();
    let cache = tempfile::tempdir().unwrap();

    let fetch = source(&history.url, "v1.0.0", cache.path())
        .with_offline(true)
        .fetch()
        .expect("a local fetch works offline");

    assert_eq!(fetch.commit().to_string(), history.head);
    // Without LFS nothing was skipped, so later online runs keep reusing it.
    assert_eq!(ready_marker(fetch.path()), "");
}

/// Fetching over a network transport fails with `GitError::Offline` because
/// git itself refuses the transport.
#[test]
fn offline_fetch_from_network_remote_errors() {
    let cache = tempfile::tempdir().unwrap();
    let url = Url::parse("https://example.invalid/repo.git").unwrap();

    let err = source(&url, "main", cache.path())
        .with_offline(true)
        .fetch()
        .expect_err("fetching over https must fail offline");

    assert!(matches!(err, GitError::Offline { .. }), "got {err:?}");
    assert_eq!(
        err.to_string(),
        "fetching git repository `https://example.invalid/repo.git` requires network access, \
         but offline mode is enabled and the requested revision is not available in the local cache"
    );
}

/// Offline errors name the repository without its credentials.
#[test]
fn offline_error_redacts_credentials() {
    let cache = tempfile::tempdir().unwrap();
    let url = Url::parse("https://user:hunter2@example.invalid/repo.git").unwrap();

    let err = source(&url, "main", cache.path())
        .with_offline(true)
        .fetch()
        .expect_err("fetching over https must fail offline");

    assert!(matches!(err, GitError::Offline { .. }), "got {err:?}");
    let message = err.to_string();
    assert!(!message.contains("hunter2"), "{message}");
    assert!(message.contains("example.invalid/repo.git"), "{message}");
}

/// The GitHub fast path queries the GitHub API, so offline it must be skipped
/// entirely. `panic_client` panics if HTTP is touched, so reaching
/// `GitError::Offline` proves the fast path never consulted the client.
#[test]
fn offline_github_url_does_not_touch_http_client() {
    let cache = tempfile::tempdir().unwrap();
    let url = Url::parse("https://github.com/octocat/Hello-World.git").unwrap();

    let err = source(&url, "master", cache.path())
        .with_offline(true)
        .fetch()
        .expect_err("an uncached github fetch must fail offline");

    assert!(matches!(err, GitError::Offline { .. }), "got {err:?}");
}

/// Cached revisions resolve offline with a lock, a short SHA, or a tag.
#[test]
fn offline_fetch_of_cached_network_revision_succeeds() {
    let history = History::new();
    let cache = tempfile::tempdir().unwrap();
    let network = Url::parse("https://example.invalid/history.git").unwrap();
    source(&history.url, "v0.9.0", cache.path())
        .fetch()
        .expect("the ancestor tag is cached");
    seed_database(cache.path(), &history.url, "v1.0.0", &network);

    let fetch = locked_source(&network, "v1.0.0", &history.head, cache.path())
        .fetch()
        .expect("a cached revision is available offline");

    assert_eq!(fetch.commit().to_string(), history.head);
    assert_eq!(
        std::fs::read_to_string(fetch.path().join("file.txt")).unwrap(),
        "second"
    );

    for (reference, commit, contents) in [
        (&history.head[..12], &history.head, "second"),
        (&history.ancestor[..12], &history.ancestor, "first"),
        ("v1.0.0", &history.head, "second"),
        ("v0.9.0", &history.ancestor, "first"),
    ] {
        let fetch = source(&network, reference, cache.path())
            .with_offline(true)
            .fetch()
            .expect("cached references resolve offline");
        assert_eq!(fetch.commit().to_string(), *commit);
        assert_eq!(
            std::fs::read_to_string(fetch.path().join("file.txt")).unwrap(),
            contents
        );
    }
}

/// Offline, rebuilding a database that lost objects from a network remote
/// fails with `GitError::Offline` and keeps the existing database.
#[test]
fn offline_rebuild_from_network_remote_keeps_the_database() {
    let history = History::new();
    let cache = tempfile::tempdir().unwrap();
    let network = Url::parse("https://example.invalid/history.git").unwrap();
    let database = seed_database(cache.path(), &history.url, "v1.0.0", &network);
    strip_object(&database, &history.ancestor);

    let err = locked_source(&network, "v1.0.0", &history.head, cache.path())
        .fetch()
        .expect_err("a rebuild needs the network");

    assert!(matches!(err, GitError::Offline { .. }), "got {err:?}");
    assert_eq!(
        git(&database, &["rev-parse", "refs/remotes/origin/tags/v1.0.0"]),
        history.head
    );
    let leftovers = std::fs::read_dir(database.parent().unwrap())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|entry| entry.file_name().to_string_lossy().starts_with(".rebuild-"))
        })
        .count();
    assert_eq!(leftovers, 0, "a failed rebuild leaves no staging directory");
}

/// Offline, a database that lost objects is still rebuilt from a `file://`
/// remote.
#[test]
fn offline_rebuild_from_file_remote_works() {
    let history = History::new();
    let cache = tempfile::tempdir().unwrap();
    source(&history.url, "v1.0.0", cache.path())
        .fetch()
        .unwrap();
    let database = database_path(cache.path(), &history.url);
    strip_object(&database, &history.ancestor);
    std::fs::remove_dir_all(cache.path().join("checkouts")).unwrap();

    let fetch = source(&history.url, "v1.0.0", cache.path())
        .with_offline(true)
        .fetch()
        .expect("a local rebuild works offline");

    assert_eq!(fetch.commit().to_string(), history.head);
    let database = database_path(cache.path(), &history.url);
    git(&database, &["cat-file", "-e", &history.ancestor]);
    assert_eq!(
        std::fs::read_to_string(fetch.path().join("file.txt")).unwrap(),
        "second"
    );
}

/// Relative submodule URLs resolved against a `file://` source still clone
/// offline.
#[test]
fn offline_relative_submodule_from_file_remote_works() {
    let superproject = Superproject::new();
    let cache = tempfile::tempdir().unwrap();

    let fetch = source(&superproject.url, "v1", cache.path())
        .with_offline(true)
        .fetch()
        .expect("local submodules clone offline");

    assert_eq!(
        std::fs::read_to_string(fetch.path().join("sub/sub.txt")).unwrap(),
        "submodule"
    );
}

/// Relative submodule URLs resolved against a network source need the
/// network, which offline mode reports as `GitError::OfflineSubmodule`.
#[test]
fn offline_relative_submodule_resolving_to_https_errors() {
    let superproject = Superproject::new();
    let cache = tempfile::tempdir().unwrap();
    let network = Url::parse("https://example.invalid/org/main.git").unwrap();
    seed_database(cache.path(), &superproject.url, "v1", &network);

    let err = locked_source(&network, "v1", &superproject.head, cache.path())
        .fetch()
        .expect_err("the submodule must be cloned over https");

    assert!(
        matches!(err, GitError::OfflineSubmodule { .. }),
        "got {err:?}"
    );
}

/// A checkout created with `update_submodules = false` must not be reused
/// when a subsequent request for the same commit enables `update_submodules`.
#[test]
fn checkout_without_submodules_is_not_reused_when_submodules_enabled() {
    let superproject = Superproject::new();
    let cache = tempfile::tempdir().unwrap();

    let mut no_submodules = rattler_git::CheckoutOptions::default();
    no_submodules.update_submodules = false;
    let first = source(&superproject.url, "v1", cache.path())
        .with_checkout_options(no_submodules)
        .fetch()
        .unwrap();
    assert!(!first.path().join("sub/sub.txt").exists());

    let mut with_submodules = rattler_git::CheckoutOptions::default();
    with_submodules.update_submodules = true;
    let second = source(&superproject.url, "v1", cache.path())
        .with_checkout_options(with_submodules)
        .fetch()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(second.path().join("sub/sub.txt")).unwrap(),
        "submodule"
    );
}
