/// Derived from `uv-git` implementation
/// Source: <https://github.com/astral-sh/uv/blob/4b8cc3e29e4c2a6417479135beaa9783b05195d3/crates/uv-git/src/git.rs>
/// This module represents all necessary git types and operations to interact with git repositories.
/// Example:
///   * `GitReference` that can represent a branch, tag, commit, or named ref.
///   * `GitRemote` that represents a remote repository and can be fetched somewhere on the local filesystem.
///   * `GitDatabase` and `GitRepository` that represents a local clone of a remote repository's database.
use std::{
    fmt::Display,
    path::{Path, PathBuf},
    process::Command,
    str::FromStr,
    sync::LazyLock,
};

use crate::LazyClient;
use reqwest::{
    StatusCode,
    header::{HeaderValue, USER_AGENT},
};
use url::Url;

use crate::{
    GitError,
    sha::{GitOid, GitSha},
    url::redact_credentials,
};

/// A file indicates that if present, `git reset` has been done and a repo
/// checkout is ready to go. See [`GitCheckout::reset`] for why we need this.
const CHECKOUT_READY_LOCK: &str = ".ok";
/// Content of [`CHECKOUT_READY_LOCK`] indicating that LFS was requested but
/// the parent checkout may hold pointer files instead of the real content, because
/// `git-lfs` was unavailable or the smudge filter was skipped in offline mode.
/// Such a checkout is only reused while offline or while `git-lfs` remains
/// unavailable; see [`GitCheckout::is_fresh`].
const CHECKOUT_LFS_DEGRADED: &str = "lfs-degraded";
/// Content of [`CHECKOUT_READY_LOCK`] indicating that offline mode skipped the
/// smudge filter for submodules, whatever the state of the parent. Offline,
/// re-creating such a checkout cannot improve its submodules and would have
/// to clone them again, so it is reused until online.
const CHECKOUT_LFS_DEGRADED_SUBMODULES: &str = "lfs-degraded-submodules";
/// Content of [`CHECKOUT_READY_LOCK`] indicating that the checkout was created
/// with `update_submodules` disabled. It can be reused when submodules are not
/// requested, but must be re-created if a later request enables submodules.
const CHECKOUT_NO_SUBMODULES: &str = "no-submodules";
/// Content of [`CHECKOUT_READY_LOCK`] indicating both that the parent checkout
/// is LFS-degraded and that `update_submodules` was disabled.
const CHECKOUT_LFS_DEGRADED_NO_SUBMODULES: &str = "lfs-degraded-no-submodules";
/// Git configuration that keeps a fetch's housekeeping in the foreground.
///
/// `git fetch` ends by running `git maintenance run --auto`, which detaches by
/// default and rewrites the object store in the background. The database it
/// just fetched into is read by `git clone --local`, and a local clone is a
/// plain copy of the object store: objects a background repack removes while
/// the copy runs are simply absent from the checkout, which then fails to write
/// the refs that point at them. Keeping maintenance in the foreground holds it
/// inside the fetch, so the object store is settled before anything clones from
/// it. Both keys are needed: git only learned `maintenance.autoDetach` in 2.47,
/// older versions detach from `git gc --auto` and honour `gc.autoDetach` alone.
///
/// Passed per command rather than written to the database, so a read-only or
/// shared cache is never modified just to be read.
const FOREGROUND_MAINTENANCE_ARGS: [&str; 4] = [
    "-c",
    "maintenance.autoDetach=false",
    "-c",
    "gc.autoDetach=false",
];
pub const GIT_DIR: &str = "GIT_DIR";
pub const GIT_TERMINAL_PROMPT: &str = "GIT_TERMINAL_PROMPT";
pub const GIT_LFS_SKIP_SMUDGE: &str = "GIT_LFS_SKIP_SMUDGE";
pub const GIT_ALLOW_PROTOCOL: &str = "GIT_ALLOW_PROTOCOL";

#[derive(Debug, thiserror::Error, Clone)]
pub enum GitBinaryError {
    #[error("Git executable not found. Ensure that Git is installed and available.")]
    GitNotFound,
    #[error(transparent)]
    Other(#[from] which::Error),
}

/// A global cache of the result of `which git`.
pub static GIT: LazyLock<Result<PathBuf, GitBinaryError>> = LazyLock::new(|| {
    which::which("git").map_err(|e| match e {
        which::Error::CannotFindBinaryPath => GitBinaryError::GitNotFound,
        e => GitBinaryError::Other(e),
    })
});

/// Cached `git lfs` invoker. Probes `git lfs version` once; on success
/// callers get a `GitLfs` whose [`GitLfs::cmd`] returns a fresh `Command`
/// pre-set to `git lfs ...` with the terminal prompt disabled. Mirrors uv's
/// `GIT_LFS` static.
pub static GIT_LFS: LazyLock<Result<GitLfs, GitBinaryError>> = LazyLock::new(GitLfs::probe);

/// Pre-configured `git lfs` command builder. Kept opaque so the git path is
/// resolved exactly once.
#[derive(Debug, Clone)]
pub struct GitLfs {
    git: PathBuf,
}

impl GitLfs {
    fn probe() -> Result<Self, GitBinaryError> {
        let git = GIT.as_ref().map_err(Clone::clone)?.clone();
        let ok = Command::new(&git)
            .args(["lfs", "version"])
            .env(GIT_TERMINAL_PROMPT, "0")
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            Ok(Self { git })
        } else {
            Err(GitBinaryError::GitNotFound)
        }
    }

    /// Fresh `git lfs` command with `GIT_TERMINAL_PROMPT=0` already set.
    pub fn cmd(&self) -> Command {
        let mut c = Command::new(&self.git);
        c.arg("lfs").env(GIT_TERMINAL_PROMPT, "0");
        c
    }

    /// `git lfs fetch <url> <revision>` then `git lfs fsck --objects <revision>`.
    /// Scoping to the resolved rev (not just HEAD) means LFS objects on feature
    /// branches and tags are fetched too. Returns the fsck result; the bool of
    /// `Ok` is `true` if fsck passes. `GIT_LFS_SKIP_SMUDGE` is removed from the
    /// env so an inherited value can't suppress smudge mid-fetch.
    fn fetch(
        &self,
        repo: &GitRepository,
        url: &str,
        revision: GitOid,
        filter: &LfsFilter,
    ) -> Result<bool, GitError> {
        let remote = Self::remote_url(url);
        tracing::debug!("fetching LFS objects for {remote} at {revision}");

        let mut command = self.cmd();
        command.arg("fetch");
        filter.configure_lfs_fetch(&mut command);
        let output = command
            .arg(&*remote)
            .arg(revision.as_str())
            .env_remove(GIT_DIR)
            .env_remove(GIT_LFS_SKIP_SMUDGE)
            .current_dir(&repo.path)
            .output()?;
        if !output.status.success() {
            let stderr = String::from_utf8(output.stderr)?;
            return Err(GitError::LfsFetch(remote.into_owned(), stderr));
        }
        tracing::debug!("git lfs fetch output: {:?}", output);

        // `git lfs fsck` supports exclusions but not includes. A successful
        // filtered fetch is therefore the best available validation for a subset;
        // unfiltered requests retain the full object-integrity check.
        Ok(!filter.is_empty() || repo.lfs_fsck_objects(revision))
    }

    /// The remote to pass to `git lfs fetch`. git-lfs' standalone file transfer
    /// agent only accepts a literal `file://` URL (or the name of a configured
    /// remote) — plain local paths fail with "missing protocol" and Windows
    /// drive-letter paths (`D:/repo`, parsed with a single-letter URL scheme)
    /// fail with "no valid file:// URLs found". Convert such local paths to
    /// canonical `file://` URLs; everything else passes through unchanged.
    fn remote_url(url: &str) -> std::borrow::Cow<'_, str> {
        if let Ok(parsed) = Url::parse(url)
            && parsed.scheme().len() == 1
            && parsed.scheme().chars().all(|c| c.is_ascii_alphabetic())
            && let Ok(file_url) = Url::from_file_path(Path::new(url))
        {
            return std::borrow::Cow::Owned(file_url.to_string());
        }
        std::borrow::Cow::Borrowed(url)
    }
}

/// Runs a prepared `git` command and returns its output, failing when git
/// exits with a non-zero status. Failed commands can write misleading output;
/// `git rev-parse`, for example, echoes unresolved refnames to stdout.
fn git_output(cmd: &mut Command) -> Result<std::process::Output, GitError> {
    let output = cmd.output()?;
    if !output.status.success() {
        let args = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(GitError::Command(
            args,
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(output)
}

/// Strategy when fetching refspecs for a [`GitReference`]
enum RefspecStrategy {
    // All refspecs should be fetched, if any fail then the fetch will fail
    All,
    // Stop after the first successful fetch, if none succeed then the fetch will fail
    First,
}

/// A reference to commit or commit-ish.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
    Default,
)]
#[serde(rename_all = "kebab-case")]
pub enum GitReference {
    /// A specific branch.
    Branch(String),
    /// A specific tag.
    Tag(String),
    /// A specific (short) commit.
    ShortCommit(String),
    /// From a reference that's ambiguously a branch or tag.
    BranchOrTag(String),
    /// From a reference that's ambiguously a short commit, a branch, or a tag.
    BranchOrTagOrCommit(String),
    /// From a named reference, like `refs/pull/493/head`.
    NamedRef(String),
    /// From a specific revision, using a full 40-character commit hash.
    FullCommit(String),
    /// The default branch of the repository, the reference named `HEAD`.
    #[default]
    DefaultBranch,
}

impl GitReference {
    /// Creates a [`GitReference`] from an arbitrary revision string, which could represent a
    /// branch, tag, commit, or named ref.
    pub fn from_rev(rev: String) -> Self {
        if rev.starts_with("refs/") {
            Self::NamedRef(rev)
        } else if GitReference::looks_like_commit_hash(&rev) {
            if rev.len() == 40 {
                Self::FullCommit(rev)
            } else {
                Self::BranchOrTagOrCommit(rev)
            }
        } else {
            Self::BranchOrTag(rev)
        }
    }

    /// Converts the [`GitReference`] to a `str`.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Tag(rev)
            | Self::Branch(rev)
            | Self::ShortCommit(rev)
            | Self::BranchOrTag(rev)
            | Self::BranchOrTagOrCommit(rev)
            | Self::FullCommit(rev)
            | Self::NamedRef(rev) => Some(rev),
            Self::DefaultBranch => None,
        }
    }

    /// Converts the [`GitReference`] to a `str` that can be used as a revision.
    pub(crate) fn as_rev(&self) -> &str {
        match self {
            Self::Tag(rev)
            | Self::Branch(rev)
            | Self::ShortCommit(rev)
            | Self::BranchOrTag(rev)
            | Self::BranchOrTagOrCommit(rev)
            | Self::FullCommit(rev)
            | Self::NamedRef(rev) => rev,
            Self::DefaultBranch => "HEAD",
        }
    }

    /// Returns the precise [`GitSha`] of this reference, if it's a full commit.
    pub(crate) fn as_sha(&self) -> Option<GitSha> {
        if let Self::FullCommit(rev) = self {
            Some(GitSha::from_str(rev).expect("Full commit should be exactly 40 characters"))
        } else {
            None
        }
    }
    /// Resolves self to an object ID with objects the `repo` currently has.
    pub(crate) fn resolve(&self, repo: &GitRepository) -> Result<GitOid, GitError> {
        match self {
            // Resolve the commit pointed to by the tag.
            //
            // `^0` recursively peels away from the revision to the underlying commit object.
            // This also verifies that the tag indeed refers to a commit.
            Self::Tag(s) => repo.rev_parse(&format!("refs/remotes/origin/tags/{s}^0")),

            // Resolve the commit pointed to by the branch.
            Self::Branch(s) => repo.rev_parse(&format!("origin/{s}^0")),

            // Attempt to resolve the branch, then the tag.
            Self::BranchOrTag(s) => repo
                .rev_parse(&format!("origin/{s}^0"))
                .or_else(|_| repo.rev_parse(&format!("refs/remotes/origin/tags/{s}^0"))),

            // Attempt to resolve the commit, the tag then the branch.
            Self::BranchOrTagOrCommit(s) => repo
                .rev_parse(&format!("{s}^0"))
                .or_else(|_| repo.rev_parse(&format!("refs/remotes/origin/tags/{s}^0")))
                .or_else(|_| repo.rev_parse(&format!("origin/{s}^0"))),

            // We'll be using the HEAD commit.
            Self::DefaultBranch => repo.rev_parse("refs/remotes/origin/HEAD"),

            // Resolve a direct commit reference.
            Self::FullCommit(s) | Self::ShortCommit(s) | Self::NamedRef(s) => {
                repo.rev_parse(&format!("{s}^0"))
            }
        }
    }

    /// Whether a `rev` looks like a commit hash (ASCII hex digits).
    pub fn looks_like_commit_hash(rev: &str) -> bool {
        rev.len() >= 7 && rev.chars().all(|ch| ch.is_ascii_hexdigit())
    }

    /// Whether a `rev` looks like a commit hash (ASCII hex digits).
    pub fn looks_like_full_commit_hash(rev: &str) -> bool {
        rev.len() == 40 && rev.chars().all(|ch| ch.is_ascii_hexdigit())
    }

    pub fn is_default(&self) -> bool {
        matches!(self, Self::DefaultBranch)
    }
}

impl Display for GitReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str().unwrap_or("HEAD"))
    }
}

/// A remote repository. It gets cloned into a local [`GitDatabase`].
#[derive(PartialEq, Clone, Debug)]
pub(crate) struct GitRemote {
    /// URL to a remote repository.
    url: Url,
}

impl GitRemote {
    /// Creates an instance for a remote repository URL.
    pub(crate) fn new(url: &Url) -> Self {
        Self { url: url.clone() }
    }

    /// Fetches and checkouts to a reference or a revision from this remote
    /// into a local path.
    ///
    /// Online, this gets the up-to-date commit when a named reference is given
    /// (tag, branch, refs/*). Offline, cached references are resolved locally.
    ///
    /// When `locked_rev` is provided, it takes precedence over `reference`.
    ///
    /// If we have a previous instance of [`GitDatabase`] then fetch into that
    /// if we can. If that can successfully load our revision then we've
    /// populated the database with the latest version of `reference`, so
    /// return that database and the rev we resolve to.
    pub(crate) fn checkout(
        &self,
        into: &Path,
        db: Option<GitDatabase>,
        reference: &GitReference,
        locked_rev: Option<GitOid>,
        client: &LazyClient,
        options: &CheckoutOptions,
    ) -> Result<(GitDatabase, GitOid), GitError> {
        let locked_ref = locked_rev.map(|oid| GitReference::FullCommit(oid.to_string()));
        let reference = locked_ref.as_ref().unwrap_or(reference);
        if let Some(mut db) = db {
            if options.offline
                && let Ok(rev) = reference.resolve(&db.repo)
            {
                return Ok((db.fetch_lfs(self, rev, options), rev));
            }

            // A database that lost objects fails the fetch only when git still
            // has to transfer something; a commit-graph vouching for a missing
            // object hides it from the fetch entirely, and the checkout is left
            // to notice. Either way fetching cannot restore the object, so a
            // database that fails the fetch is rebuilt below.
            match self.fetch(&mut db.repo, reference, client, options) {
                Ok(()) => {
                    let resolved_commit_hash = match locked_rev {
                        Some(rev) => db.contains(rev).then_some(rev),
                        None => reference.resolve(&db.repo).ok(),
                    };

                    if let Some(rev) = resolved_commit_hash {
                        return Ok((db.fetch_lfs(self, rev, options), rev));
                    }
                }
                Err(err) if db.is_connected() => return Err(err),
                Err(err) => tracing::warn!(
                    "Git database at `{}` is missing objects its refs point to ({err}); rebuilding it",
                    into.display()
                ),
            }
        }

        // Otherwise start from scratch to handle corrupt git repositories.
        // The replacement is built beside the existing database and swapped in
        // once it resolves, so a failure here leaves whatever was cached
        // untouched and reports its own error.
        let parent = into.parent().expect("database path must have a parent");
        fs_err::create_dir_all(parent)?;
        let staging = tempfile::Builder::new()
            .prefix(".rebuild-")
            .tempdir_in(parent)?;

        // A failed rebuild drops the staging directory, so the cache is only
        // replaced by a database that actually resolves the reference. Offline,
        // a rebuild from a network remote therefore fails with
        // `GitError::Offline` and keeps the existing database.
        let rev = self.populate(staging.path(), reference, locked_rev, client, options)?;

        if into.exists() {
            fs_err::remove_dir_all(into)?;
        }
        fs_err::rename(staging.keep(), into)?;

        let db = GitDatabase {
            repo: GitRepository::open(into)?,
            lfs_ready: None,
        };
        Ok((db.fetch_lfs(self, rev, options), rev))
    }

    /// Initializes a database at `path` and fetches `reference` into it,
    /// returning the revision it resolves to.
    fn populate(
        &self,
        path: &Path,
        reference: &GitReference,
        locked_rev: Option<GitOid>,
        client: &LazyClient,
        options: &CheckoutOptions,
    ) -> Result<GitOid, GitError> {
        let mut repo = GitRepository::init(path)?;
        self.fetch(&mut repo, reference, client, options)?;

        match locked_rev {
            Some(rev) => Ok(rev),
            None => reference.resolve(&repo).map_err(|err| {
                let mut repository = self.url.clone();
                let _ = repository.set_password(None);
                let _ = repository.set_username("");
                GitError::ReferenceNotFound {
                    reference: reference.as_rev().to_string(),
                    repository: repository.to_string(),
                    source: Box::new(err),
                }
            }),
        }
    }

    /// Creates a [`GitDatabase`] of this remote at `db_path`.
    #[allow(clippy::unused_self)]
    pub(crate) fn db_at(&self, db_path: &Path) -> Result<GitDatabase, GitError> {
        let repo = GitRepository::open(db_path)?;
        Ok(GitDatabase {
            repo,
            lfs_ready: None,
        })
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    /// The URL of this remote without credentials, for diagnostics.
    fn redacted_url(&self) -> Url {
        let mut url = self.url.clone();
        redact_credentials(&mut url);
        url
    }
}

/// Path filters passed to Git LFS. Values use the comma-separated gitignore
/// pattern syntax accepted by `git lfs fetch --include/--exclude`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct LfsFilter {
    /// Only materialize LFS objects whose paths match these patterns.
    pub include: Option<String>,
    /// Do not materialize LFS objects whose paths match these patterns.
    pub exclude: Option<String>,
}

impl LfsFilter {
    pub fn is_empty(&self) -> bool {
        self.include.is_none() && self.exclude.is_none()
    }

    fn configure_git(&self, command: &mut Command) {
        if let Some(include) = &self.include {
            command.arg("-c").arg(format!("lfs.fetchinclude={include}"));
        }
        if let Some(exclude) = &self.exclude {
            command.arg("-c").arg(format!("lfs.fetchexclude={exclude}"));
        }
    }

    fn configure_lfs_fetch(&self, command: &mut Command) {
        if let Some(include) = &self.include {
            command.arg(format!("--include={include}"));
        }
        if let Some(exclude) = &self.exclude {
            command.arg(format!("--exclude={exclude}"));
        }
    }
}

/// Options controlling checkout behavior (submodules, LFS, etc.).
///
/// New fields may be added, so construct it with [`CheckoutOptions::default`]
/// and assign the fields you need.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CheckoutOptions {
    /// Whether to recursively initialize and update submodules.
    pub update_submodules: bool,

    /// Git LFS handling, tri-state:
    /// * `Some(true)`: fetch LFS objects into the database (`git lfs fetch`)
    ///   and run the smudge filter during checkout so pointer files are
    ///   materialised into real content.
    /// * `Some(false)`: force-skip the smudge filter (`GIT_LFS_SKIP_SMUDGE=1`)
    ///   so checkouts always contain pointer files. Callers can handle LFS
    ///   themselves afterwards.
    /// * `None`: LFS is not requested and the smudge filter is skipped. This
    ///   differs from `Some(false)` only in preserving the caller's preference.
    pub lfs: Option<bool>,

    /// Optional path filters limiting which LFS objects are fetched and
    /// materialized. Filters have no effect unless `lfs == Some(true)`.
    pub lfs_filter: LfsFilter,

    /// `User-Agent` sent to the GitHub API when checking whether a fetch is
    /// needed. Defaults to `rattler` when `None`.
    pub user_agent: Option<HeaderValue>,

    /// Forbid network access. Git may then only fetch from local `file://`
    /// remotes, so a revision that is neither cached nor available locally
    /// fails with [`GitError::Offline`], and submodules that would have to be
    /// cloned over the network fail with [`GitError::OfflineSubmodule`].
    /// Cached references, including branches and tags, resolve to their last
    /// fetched commits without contacting the remote.
    ///
    /// LFS objects are never fetched offline. When LFS is requested and the
    /// cached database holds no validated LFS objects for the revision, the
    /// checkout keeps pointer files and is re-created once online. Filtered
    /// LFS objects are never validated (`git lfs fsck` cannot apply an
    /// [`LfsFilter`]), so offline a request with a filter only gets the real
    /// content from a checkout that already exists, and pointer files
    /// otherwise.
    pub offline: bool,
}

impl CheckoutOptions {
    /// Offline, restricts `command` to git's local `file` transport, so git
    /// itself refuses any network access while local repositories keep
    /// working. `GIT_ALLOW_PROTOCOL` takes precedence over
    /// `protocol.<name>.allow`. The locale is pinned so the refusal can be
    /// recognised with [`Self::is_network_refusal`].
    fn restrict_network(&self, command: &mut Command) {
        if self.offline {
            command.env(GIT_ALLOW_PROTOCOL, "file").env("LC_ALL", "C");
        }
    }

    /// Whether git's `stderr` reports a transport refused because of
    /// [`Self::restrict_network`].
    fn is_network_refusal(&self, stderr: &str) -> bool {
        self.offline && stderr.contains("transport '") && stderr.contains("' not allowed")
    }

    /// The `User-Agent` for GitHub API requests.
    fn github_user_agent(&self) -> HeaderValue {
        self.user_agent
            .clone()
            .unwrap_or_else(|| HeaderValue::from_static("rattler"))
    }
}

impl Default for CheckoutOptions {
    fn default() -> Self {
        Self {
            update_submodules: true,
            // Skipping the smudge filter is the safe default: the checkout's
            // origin points at the local database, which has no LFS objects
            // unless `lfs == Some(true)` fetched them.
            lfs: Some(false),
            lfs_filter: LfsFilter::default(),
            user_agent: None,
            offline: false,
        }
    }
}

/// How a checkout handles LFS files, decided from the [`CheckoutOptions`] and
/// the database the checkout is cloned from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LfsCheckout {
    /// LFS was not requested: the smudge filter is skipped and pointer files
    /// are expected.
    Off,
    /// LFS was requested and the smudge filter runs. `pin` is the URL of the
    /// local database when offline, so a committed `.lfsconfig` cannot
    /// redirect git-lfs to a server.
    Smudge { pin: Option<Url> },
    /// LFS was requested, but offline mode skipped the smudge filter because
    /// it could not be pinned to validated objects in the local database.
    OfflineSkipped,
}

impl LfsCheckout {
    /// Offline, git-lfs must not get a chance to download objects through the
    /// smudge filter. It only runs when the database holds validated LFS
    /// objects, and then pinned to the database: git-lfs resolves its endpoint
    /// from config, including a committed `.lfsconfig` that could point at a
    /// server, and only an explicit `lfs.url` overrides that.
    fn new(options: &CheckoutOptions, database: &GitDatabase, source_url: &Url) -> Self {
        if options.lfs != Some(true) {
            return Self::Off;
        }
        if !options.offline {
            return Self::Smudge { pin: None };
        }
        if database.lfs_ready != Some(true) {
            let mut source_url = source_url.clone();
            redact_credentials(&mut source_url);
            tracing::warn!(
                "skipping the git-lfs smudge filter for `{source_url}` because offline mode \
                 is enabled and no validated LFS objects are cached locally; LFS-tracked \
                 files may be checked out as pointer files"
            );
            return Self::OfflineSkipped;
        }
        if let Ok(url) = Url::from_directory_path(&database.repo.path) {
            return Self::Smudge { pin: Some(url) };
        }
        tracing::warn!(
            "cannot pin the git-lfs endpoint to the local database at `{}`; \
             skipping the LFS smudge filter",
            database.repo.path.display()
        );
        Self::OfflineSkipped
    }

    fn requested(&self) -> bool {
        *self != Self::Off
    }

    fn smudges(&self) -> bool {
        matches!(self, Self::Smudge { .. })
    }

    /// Value for `GIT_LFS_SKIP_SMUDGE`. The checkout's origin is the local
    /// database, which only contains LFS objects when they were explicitly
    /// requested and fetched.
    fn skip_smudge_env(&self) -> &'static str {
        if self.smudges() { "0" } else { "1" }
    }
}

/// A local clone of a remote repository's database. Multiple [`GitCheckout`]s
/// can be cloned from a single [`GitDatabase`].
pub(crate) struct GitDatabase {
    /// Underlying Git repository instance for this database.
    repo: GitRepository,
    /// `Some(true)` = fsck passed, `Some(false)` = fsck failed or git-lfs
    /// missing, `None` = LFS never requested.
    lfs_ready: Option<bool>,
}

impl GitDatabase {
    pub(crate) fn lfs_ready(&self) -> Option<bool> {
        self.lfs_ready
    }

    /// Builder: set [`Self::lfs_ready`] and return self. Mirrors uv's
    /// `with_lfs_ready` so callers can chain after a fetch or cache hit.
    #[must_use]
    pub(crate) fn with_lfs_ready(mut self, value: Option<bool>) -> Self {
        self.lfs_ready = value;
        self
    }

    /// When LFS was requested, fetches the LFS objects of `revision` from
    /// `url` and records whether they validated in [`Self::lfs_ready`].
    /// Best-effort: warns and continues on missing git-lfs or fetch failure.
    #[must_use]
    pub(crate) fn fetch_lfs(
        self,
        remote: &GitRemote,
        revision: GitOid,
        options: &CheckoutOptions,
    ) -> Self {
        if options.lfs != Some(true) {
            return self.with_lfs_ready(None);
        }
        let url = remote.redacted_url();
        // git-lfs has its own HTTP client that ignores `GIT_ALLOW_PROTOCOL`, so
        // the only way to guarantee no network access offline is not to run
        // it. The objects already cached locally may still cover `revision`.
        if options.offline {
            let ready = self.contains_lfs_artifacts(revision, &options.lfs_filter);
            if !ready {
                tracing::warn!(
                    "skipping LFS fetch for {url} because offline mode is enabled; \
                     LFS-tracked files may be missing from the checkout"
                );
            }
            return self.with_lfs_ready(Some(ready));
        }
        let Ok(lfs) = GIT_LFS.as_ref() else {
            tracing::warn!(
                "`git-lfs` is not installed; skipping LFS fetch for {url}. \
                 Install git-lfs to download LFS-tracked files."
            );
            return self.with_lfs_ready(Some(false));
        };
        let ready = match lfs.fetch(
            &self.repo,
            remote.url().as_str(),
            revision,
            &options.lfs_filter,
        ) {
            Ok(fsck_ok) => fsck_ok,
            Err(err) => {
                tracing::warn!("failed to fetch LFS objects for {url} at {revision}: {err}");
                false
            }
        };
        self.with_lfs_ready(Some(ready))
    }

    /// True if the LFS objects reachable from `revision` are already present
    /// and valid in this database (i.e. `git lfs fsck --objects` passes).
    /// Used to decide whether a cached DB satisfies an LFS-aware request.
    pub(crate) fn contains_lfs_artifacts(&self, revision: GitOid, filter: &LfsFilter) -> bool {
        // A filtered fetch is cheap when its objects are already cached and is
        // the authoritative way to apply Git LFS's path matching semantics.
        // Do not claim a DB-only cache hit for filtered requests.
        filter.is_empty() && self.repo.lfs_fsck_objects(revision)
    }

    /// Checkouts to a revision at `destination` from this database.
    pub(crate) fn copy_to(
        &self,
        rev: GitOid,
        destination: &Path,
        source_url: &Url,
        options: &CheckoutOptions,
    ) -> Result<GitCheckout, GitError> {
        // If the existing checkout exists, and it is fresh, use it.
        // A non-fresh checkout can happen if the checkout operation was
        // interrupted. In that case, the checkout gets deleted and a new
        // clone is created. An LFS-degraded checkout is only fresh while it
        // cannot be improved on: without a usable `git-lfs`, or offline while
        // the smudge filter cannot run against the local database. Offline,
        // degraded submodules can never be improved on.
        let lfs = LfsCheckout::new(options, self, source_url);
        let accept_degraded_parent = GIT_LFS.is_err() || (options.offline && !lfs.smudges());
        let accept_degraded_submodules = GIT_LFS.is_err() || options.offline;
        let checkout = match GitRepository::open(destination)
            .ok()
            .map(|repo| GitCheckout::new(rev, repo))
            .filter(|checkout| {
                checkout.is_fresh(
                    accept_degraded_parent,
                    accept_degraded_submodules,
                    options.update_submodules,
                )
            }) {
            Some(co) => co,
            None => GitCheckout::clone_into(destination, self, rev, source_url, options, &lfs)?,
        };
        Ok(checkout)
    }

    /// Get a short OID for a `revision`, usually 7 chars or more if ambiguous.
    pub(crate) fn to_short_id(&self, revision: GitOid) -> Result<String, GitError> {
        let output = git_output(
            Command::new(GIT.as_ref().map_err(Clone::clone)?)
                .arg("rev-parse")
                .arg("--short")
                .arg(revision.as_str())
                .current_dir(&self.repo.path),
        )?;

        let mut result = String::from_utf8(output.stdout)?;

        result.truncate(result.trim_end().len());
        tracing::debug!("result of short id is  {:?}", result);
        Ok(result)
    }

    /// Checks if `oid` resolves to a commit in this database.
    pub(crate) fn contains(&self, oid: GitOid) -> bool {
        self.repo.rev_parse(&format!("{oid}^0")).is_ok()
    }

    /// Whether every ref in this database resolves to an object it has.
    ///
    /// A database that fails this check still opens and still accepts fetches,
    /// but `git clone --local` refuses to write a ref whose object is absent,
    /// so every checkout from it fails until it is rebuilt.
    pub(crate) fn is_connected(&self) -> bool {
        self.repo.is_connected()
    }
}

/// A local Git repository.
pub(crate) struct GitRepository {
    /// Path to the underlying Git repository on the local filesystem.
    path: PathBuf,
}

impl GitRepository {
    /// Opens an existing Git repository at `path`.
    ///
    /// Returns an error if the path is not a valid git repository (e.g., missing .git directory,
    /// corrupted repository, etc.)
    pub(crate) fn open(path: &Path) -> Result<GitRepository, GitError> {
        // Make sure there is a Git repository at the specified path.
        // Use --git-dir to verify this is a valid git repository.
        let output = Command::new(GIT.as_ref().map_err(Clone::clone)?)
            .args(["rev-parse", "--git-dir"])
            .current_dir(path)
            .output()?;

        if !output.status.success() {
            return Err(GitError::InvalidRepository(path.to_path_buf()));
        }

        Ok(GitRepository {
            path: path.to_path_buf(),
        })
    }

    /// Initializes a Git repository at `path`.
    fn init(path: &Path) -> Result<GitRepository, GitError> {
        // Initialize the repository.
        git_output(
            Command::new(GIT.as_ref().map_err(Clone::clone)?)
                .arg("init")
                .current_dir(path),
        )?;

        Ok(GitRepository {
            path: path.to_path_buf(),
        })
    }

    /// Whether every ref resolves to an object this repository actually has.
    ///
    /// Reflogs and the commit-graph are excluded: both can report problems in a
    /// database whose refs are entirely intact, and only the refs decide
    /// whether a local clone of this repository can succeed.
    ///
    /// Returns `false` only when git reports connectivity problems. When
    /// `git fsck` itself cannot run, the repository is reported as connected so
    /// callers keep the original failure instead of discarding a cache for an
    /// unrelated reason.
    fn is_connected(&self) -> bool {
        let output = Command::new(match GIT.as_ref() {
            Ok(git) => git,
            Err(err) => {
                tracing::warn!(
                    "failed to locate git to check {}: {err}",
                    self.path.display()
                );
                return true;
            }
        })
        .args(["-c", "core.commitGraph=false"])
        .args([
            "fsck",
            "--connectivity-only",
            "--no-progress",
            "--no-reflogs",
        ])
        .current_dir(&self.path)
        .output();

        match output {
            Ok(out) if out.status.success() => true,
            Ok(out) => {
                tracing::debug!(
                    "`git fsck` reported problems in {}: {}",
                    self.path.display(),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
                false
            }
            Err(err) => {
                tracing::warn!("failed to run `git fsck` in {}: {err}", self.path.display());
                true
            }
        }
    }

    /// Parses the object ID of the given `refname`.
    fn rev_parse(&self, refname: &str) -> Result<GitOid, GitError> {
        let result = git_output(
            Command::new(GIT.as_ref().map_err(Clone::clone)?)
                .arg("rev-parse")
                .arg(refname)
                .current_dir(&self.path),
        )?;

        let mut result = String::from_utf8(result.stdout)?;

        result.truncate(result.trim_end().len());
        result.parse().map_err(GitError::OidParse)
    }

    /// Resolve relative submodule URLs against the source URL.
    ///
    /// Reads `.gitmodules`, finds entries with relative URLs (`./` or `../`),
    /// resolves them against `source_url`, and writes the absolute URL into
    /// the repo-level git config so that `git submodule update` uses it.
    fn resolve_submodule_urls(&self, source_url: &Url) -> Result<(), GitError> {
        let gitmodules_path = self.path.join(".gitmodules");
        if !gitmodules_path.exists() {
            return Ok(());
        }

        // List all submodule URLs from .gitmodules
        let output = Command::new(GIT.as_ref().map_err(Clone::clone)?)
            .current_dir(&self.path)
            .args([
                "config",
                "--file",
                ".gitmodules",
                "--get-regexp",
                r"submodule\..*\.url",
            ])
            .output()?;

        if !output.status.success() {
            // No submodule entries — nothing to resolve
            return Ok(());
        }

        let stdout = String::from_utf8(output.stdout)?;
        for line in stdout.lines() {
            // Each line is: submodule.<name>.url <url>
            let Some((key, submodule_url)) = line.split_once(' ') else {
                continue;
            };

            if !submodule_url.starts_with("./") && !submodule_url.starts_with("../") {
                continue;
            }

            let resolved = resolve_relative_url(source_url, submodule_url)?;

            // Write the resolved URL into the repo config (not .gitmodules).
            // `git submodule update --init` reads from the repo config,
            // falling back to .gitmodules only for `submodule init`.
            let output = Command::new(GIT.as_ref().map_err(Clone::clone)?)
                .current_dir(&self.path)
                .args(["config", key, &resolved])
                .output()?;

            if !output.status.success() {
                let stderr = String::from_utf8(output.stderr)?;
                return Err(GitError::SubmoduleUrl(key.to_string(), stderr));
            }
        }

        Ok(())
    }

    /// Whether the checked-out revision tracks any LFS files (`git lfs
    /// ls-files` lists entries). Local-only, and `true` when the listing
    /// itself fails.
    fn has_lfs_files(&self) -> bool {
        let Ok(lfs) = GIT_LFS.as_ref() else {
            return false;
        };
        let output = lfs
            .cmd()
            .arg("ls-files")
            .arg("--name-only")
            .env_remove(GIT_DIR)
            .current_dir(&self.path)
            .output();
        match output {
            Ok(out) if out.status.success() => !out.stdout.trim_ascii().is_empty(),
            _ => true,
        }
    }

    /// `git lfs fsck --objects <revision>`. Returns `true` iff fsck passes;
    /// any failure (missing git-lfs, non-zero exit) is warned and returns
    /// `false`. Informational — see [`GitDatabase::lfs_ready`].
    fn lfs_fsck_objects(&self, revision: GitOid) -> bool {
        let Ok(lfs) = GIT_LFS.as_ref() else {
            return false;
        };
        let output = lfs
            .cmd()
            .arg("fsck")
            .arg("--objects")
            .arg(revision.as_str())
            .env_remove(GIT_DIR)
            .current_dir(&self.path)
            .output();
        match output {
            Ok(out) if out.status.success() => true,
            Ok(out) => {
                tracing::warn!(
                    "`git lfs fsck` reported problems for {revision} in {}: {}",
                    self.path.display(),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
                false
            }
            Err(err) => {
                tracing::warn!(
                    "failed to run `git lfs fsck` for {revision} in {}: {err}",
                    self.path.display()
                );
                false
            }
        }
    }
}

/// A local checkout of a particular revision from a [`GitRepository`].
pub(crate) struct GitCheckout {
    /// The git revision this checkout is for.
    revision: GitOid,
    /// Underlying Git repository instance for this checkout.
    repo: GitRepository,
}

impl GitCheckout {
    /// Creates an instance of [`GitCheckout`]. This doesn't imply the checkout
    /// is done. Use [`GitCheckout::is_fresh`] to check.
    ///
    /// * The `repo` will be the checked out Git repository.
    fn new(revision: GitOid, repo: GitRepository) -> Self {
        Self { revision, repo }
    }

    /// Clone a repo for a `revision` into a local path from a `database`.
    /// This is a filesystem-to-filesystem clone.
    fn clone_into(
        into: &Path,
        database: &GitDatabase,
        revision: GitOid,
        source_url: &Url,
        options: &CheckoutOptions,
        lfs: &LfsCheckout,
    ) -> Result<Self, GitError> {
        tracing::debug!("cloning into {:?} from {:?}", database.repo.path, into);
        let dirname = into.parent().expect("into path must have a parent");
        fs_err::create_dir_all(dirname)?;
        if into.exists() {
            fs_err::remove_dir_all(into)?;
        }

        // Perform a local clone of the repository, which will attempt to use
        // hardlinks to set up the repository. This should speed up the clone operation
        // quite a bit if it works.
        let mut clone_cmd = Command::new(GIT.as_ref().map_err(Clone::clone)?);
        clone_cmd
            .arg("clone")
            .arg("--local")
            // The working tree is only written by the configured reset below,
            // so no smudge filter runs before the LFS endpoint is pinned.
            .arg("--no-checkout")
            // Make sure to pass the local file path and not a file://... url. If given a url,
            // Git treats the repository as a remote origin and gets confused because we don't
            // have a HEAD checked out.
            .arg(dunce::simplified(&database.repo.path).display().to_string())
            .arg(dunce::simplified(into).display().to_string());
        let output = git_output(&mut clone_cmd)?;

        tracing::debug!("output after cloning {:?}", output);

        let repo = GitRepository::open(into)?;
        let checkout = GitCheckout::new(revision, repo);
        checkout.reset(source_url, options, lfs)?;
        Ok(checkout)
    }

    /// Checks if the `HEAD` points to the expected revision and its ready
    /// marker is usable. A checkout whose parent is LFS-degraded is only
    /// reusable when `accept_degraded_parent` is set, and one with degraded
    /// submodules when `accept_degraded_submodules` is set; otherwise it is
    /// re-created so the LFS content can materialize.
    fn is_fresh(
        &self,
        accept_degraded_parent: bool,
        accept_degraded_submodules: bool,
        require_submodules: bool,
    ) -> bool {
        match self.repo.rev_parse("HEAD") {
            Ok(id) if id == self.revision => {
                // See comments in reset() for why we check this
                match fs_err::read_to_string(self.repo.path.join(CHECKOUT_READY_LOCK)) {
                    Ok(contents) if contents == CHECKOUT_LFS_DEGRADED_NO_SUBMODULES => {
                        !require_submodules && accept_degraded_parent
                    }
                    Ok(contents) if contents == CHECKOUT_NO_SUBMODULES => !require_submodules,
                    Ok(contents) if contents == CHECKOUT_LFS_DEGRADED => accept_degraded_parent,
                    Ok(contents) if contents == CHECKOUT_LFS_DEGRADED_SUBMODULES => {
                        accept_degraded_submodules
                    }
                    Ok(_) => true,
                    Err(_) => false,
                }
            }
            _ => false,
        }
    }

    /// This performs `git reset --hard` to the revision of this checkout, with
    /// additional interrupt protection by a dummy file [`CHECKOUT_READY_LOCK`].
    ///
    /// If we're interrupted while performing a `git reset` (e.g., we die
    /// because of a signal) Cargo needs to be sure to try to check out this
    /// repo again on the next go-round.
    ///
    /// To enable this we have a dummy file in our checkout, [`.ok`],
    /// which if present means that the repo has been successfully reset and is
    /// ready to go. Hence if we start to do a reset, we make sure this file
    /// *doesn't* exist, and then once we're done we create the file.
    ///
    /// [`.ok`]: CHECKOUT_READY_LOCK
    fn reset(
        &self,
        source_url: &Url,
        options: &CheckoutOptions,
        lfs: &LfsCheckout,
    ) -> Result<(), GitError> {
        let ok_file = self.repo.path.join(CHECKOUT_READY_LOCK);
        let _ = fs_err::remove_file(&ok_file);

        tracing::debug!("reset {} to {}", self.repo.path.display(), self.revision);

        let skip_smudge = lfs.skip_smudge_env();

        // Perform the hard reset. Configure the filter explicitly when LFS is
        // enabled so materialization does not depend on a prior global
        // `git lfs install`.
        let mut reset_cmd = Command::new(GIT.as_ref().map_err(Clone::clone)?);
        if let LfsCheckout::Smudge { pin: Some(url) } = lfs {
            reset_cmd.arg("-c").arg(format!("lfs.url={url}"));
        }
        if lfs.smudges() && GIT_LFS.is_ok() {
            options.lfs_filter.configure_git(&mut reset_cmd);
            reset_cmd
                .arg("-c")
                .arg("filter.lfs.smudge=git-lfs smudge -- %f")
                .arg("-c")
                .arg("filter.lfs.process=git-lfs filter-process")
                .arg("-c")
                .arg("filter.lfs.required=true");
        }
        reset_cmd
            .arg("reset")
            .arg("--hard")
            .arg(self.revision.as_str())
            .current_dir(&self.repo.path)
            .env(GIT_LFS_SKIP_SMUDGE, skip_smudge);
        git_output(&mut reset_cmd)?;

        if options.update_submodules {
            // The checkout's origin points to the local bare cache database
            // (set by `git clone --local`). Submodules with relative URLs
            // would resolve against that local path and fail. Resolve them
            // against the real source URL first.
            self.repo.resolve_submodule_urls(source_url)?;

            // Update submodules (`git submodule update --recursive`).
            // Submodules may contain LFS files too, so apply the same smudge
            // policy. Allow file:// protocol so local clones and file-based
            // submodule URLs work on modern Git (>= 2.38.1).
            //
            // Submodules are never part of the database, so this clones them
            // from their remotes. Offline, only the local `file` transport is
            // allowed, which `GIT_ALLOW_PROTOCOL` enforces over the
            // `protocol.file.allow` setting below. The database holds no LFS
            // objects for submodules and git-lfs ignores `GIT_ALLOW_PROTOCOL`,
            // so the smudge filter is always skipped offline.
            let mut submodule_cmd = Command::new(GIT.as_ref().map_err(Clone::clone)?);
            if lfs.smudges() {
                options.lfs_filter.configure_git(&mut submodule_cmd);
            }
            submodule_cmd
                .args(["-c", "protocol.file.allow=always"])
                .arg("submodule")
                .arg("update")
                .arg("--recursive")
                .arg("--init")
                .current_dir(&self.repo.path);
            let skip_smudge = if options.offline { "1" } else { skip_smudge };
            submodule_cmd.env(GIT_LFS_SKIP_SMUDGE, skip_smudge);
            options.restrict_network(&mut submodule_cmd);
            git_output(&mut submodule_cmd).map_err(|err| match err {
                GitError::Command(_, ref stderr) if options.is_network_refusal(stderr) => {
                    GitError::OfflineSubmodule {
                        repository: self.repo.path.display().to_string(),
                    }
                }
                other => other,
            })?;
        }

        // A checkout of a revision that requested LFS is degraded when its LFS
        // files may be pointer files: git-lfs is missing, or offline mode
        // skipped the smudge filter for files this revision actually tracks
        // with LFS, or for submodules. A clean marker would let such a
        // checkout be reused once the real content could be materialized.
        // Degraded submodules are recorded separately: offline they cannot be
        // improved on, so they must not make a later offline request discard
        // the checkout to heal its parent.
        let submodules_degraded = lfs.requested()
            && options.offline
            && options.update_submodules
            && self.repo.path.join(".gitmodules").exists();
        let parent_degraded = lfs.requested()
            && (GIT_LFS.is_err()
                || (*lfs == LfsCheckout::OfflineSkipped && self.repo.has_lfs_files()));
        if !options.update_submodules {
            if parent_degraded {
                fs_err::write(ok_file, CHECKOUT_LFS_DEGRADED_NO_SUBMODULES)?;
            } else {
                fs_err::write(ok_file, CHECKOUT_NO_SUBMODULES)?;
            }
        } else if submodules_degraded {
            fs_err::write(ok_file, CHECKOUT_LFS_DEGRADED_SUBMODULES)?;
        } else if parent_degraded {
            fs_err::write(ok_file, CHECKOUT_LFS_DEGRADED)?;
        } else {
            fs_err::File::create(ok_file)?;
        }
        Ok(())
    }
}

/// The result of GitHub fast path check. See [`github_fast_path`] for more.
enum FastPathRev {
    /// The local rev (determined by `reference.resolve(repo)`) is already up to
    /// date with what this rev resolves to on GitHub's server.
    UpToDate,
    /// The following SHA must be fetched in order for the local rev to become
    /// up-to-date.
    NeedsFetch(GitOid),
    /// Don't know whether local rev is up-to-date. We'll fetch _all_ branches
    /// and tags from the server and see what happens.
    Indeterminate,
}

impl GitRemote {
    /// Attempts to fetch the given git `reference` for a Git repository.
    ///
    /// This is the main entry for git clone/fetch. It does the following:
    ///
    /// * Turns [`GitReference`] into refspecs accordingly.
    /// * Dispatches `git fetch` using the git CLI.
    ///
    /// Fetches from this remote into `repo`.
    fn fetch(
        &self,
        repo: &mut GitRepository,
        reference: &GitReference,
        client: &LazyClient,
        options: &CheckoutOptions,
    ) -> Result<(), GitError> {
        // The GitHub fast path queries the GitHub API, so offline it is skipped
        // entirely instead of relying on the client to refuse the request.
        let fast_path = if options.offline {
            Ok(FastPathRev::Indeterminate)
        } else {
            self.github_fast_path(repo, reference, client, options.github_user_agent())
        };
        let oid_to_fetch = match fast_path {
            Ok(FastPathRev::UpToDate) => return Ok(()),
            Ok(FastPathRev::NeedsFetch(rev)) => Some(rev),
            Ok(FastPathRev::Indeterminate) => None,
            Err(e) => {
                tracing::debug!("failed to check github fast path {:?}", e);
                None
            }
        };

        // Translate the reference desired here into an actual list of refspecs
        // which need to get fetched. Additionally record if we're fetching tags.
        let mut refspecs = Vec::new();
        let mut tags = false;
        let mut refspec_strategy = RefspecStrategy::All;
        // The `+` symbol on the refspec means to allow a forced (fast-forward)
        // update which is needed if there is ever a force push that requires a
        // fast-forward.
        match reference {
            // For branches and tags we can fetch simply one reference and copy it
            // locally, no need to fetch other branches/tags.
            GitReference::Branch(branch) => {
                refspecs.push(format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"));
            }

            GitReference::Tag(tag) => {
                refspecs.push(format!("+refs/tags/{tag}:refs/remotes/origin/tags/{tag}"));
            }

            GitReference::BranchOrTag(branch_or_tag) => {
                refspecs.push(format!(
                    "+refs/heads/{branch_or_tag}:refs/remotes/origin/{branch_or_tag}"
                ));
                refspecs.push(format!(
                    "+refs/tags/{branch_or_tag}:refs/remotes/origin/tags/{branch_or_tag}"
                ));
                refspec_strategy = RefspecStrategy::First;
            }

            // For ambiguous references, we can fetch the exact commit (if known); otherwise,
            // we fetch all branches and tags.
            GitReference::ShortCommit(branch_or_tag_or_commit)
            | GitReference::BranchOrTagOrCommit(branch_or_tag_or_commit) => {
                // The `oid_to_fetch` is the exact commit we want to fetch. But it could be the exact
                // commit of a branch or tag. We should only fetch it directly if it's the exact commit
                // of a short commit hash.
                if let Some(oid_to_fetch) =
                    oid_to_fetch.filter(|oid| is_short_hash_of(branch_or_tag_or_commit, *oid))
                {
                    refspecs.push(format!("+{oid_to_fetch}:refs/commit/{oid_to_fetch}"));
                } else {
                    // We don't know what the rev will point to. To handle this
                    // situation we fetch all branches and tags, and then we pray
                    // it's somewhere in there.
                    refspecs.push(String::from("+refs/heads/*:refs/remotes/origin/*"));
                    refspecs.push(String::from("+HEAD:refs/remotes/origin/HEAD"));
                    tags = true;
                }
            }

            GitReference::DefaultBranch => {
                refspecs.push(String::from("+HEAD:refs/remotes/origin/HEAD"));
            }

            GitReference::NamedRef(rev) => {
                refspecs.push(format!("+{rev}:{rev}"));
            }

            GitReference::FullCommit(rev) => {
                if let Some(oid_to_fetch) = oid_to_fetch {
                    refspecs.push(format!("+{oid_to_fetch}:refs/commit/{oid_to_fetch}"));
                } else {
                    // There is a specific commit to fetch and we will do so in shallow-mode only
                    // to not disturb the previous logic.
                    // Note that with typical settings for shallowing, we will just fetch a single `rev`
                    // as single commit.
                    // The reason we write to `refs/remotes/origin/HEAD` is that it's of special significance
                    // when during `GitReference::resolve()`, but otherwise it shouldn't matter.
                    refspecs.push(format!("+{rev}:refs/remotes/origin/HEAD"));
                }
            }
        }

        tracing::debug!(
            "Performing a Git fetch for: {} with repo path {}",
            self.redacted_url(),
            repo.path.display()
        );
        let result = match refspec_strategy {
            RefspecStrategy::All => self.fetch_with_cli(repo, refspecs.as_slice(), tags, options),
            RefspecStrategy::First => {
                // Try each refspec
                let mut errors = refspecs
                    .iter()
                    .map_while(|refspec| {
                        let fetch_result =
                            self.fetch_with_cli(repo, std::slice::from_ref(refspec), tags, options);

                        // Stop after the first success and log failures
                        match fetch_result {
                            Err(ref err) => {
                                tracing::debug!("failed to fetch refspec `{refspec}`: {err}");
                                Some(fetch_result)
                            }
                            Ok(()) => None,
                        }
                    })
                    .collect::<Vec<_>>();

                if errors.len() == refspecs.len() {
                    if let Some(result) = errors.pop() {
                        // Use the last error for the message
                        result
                    } else {
                        // Can only occur if there were no refspecs to fetch
                        Ok(())
                    }
                } else {
                    Ok(())
                }
            }
        };
        tracing::debug!("fetched with cli {:?}", result);
        result
    }

    /// Attempts to use `git` CLI installed on the system to fetch a repository.
    fn fetch_with_cli(
        &self,
        repo: &mut GitRepository,
        refspecs: &[String],
        tags: bool,
        options: &CheckoutOptions,
    ) -> Result<(), GitError> {
        let url = self.url.as_str();
        let mut cmd = Command::new(GIT.as_ref().map_err(Clone::clone)?);
        cmd.args(FOREGROUND_MAINTENANCE_ARGS).arg("fetch");
        if tags {
            cmd.arg("--tags");
        }
        cmd.arg("--force") // handle force pushes
            .arg("--update-head-ok") // see discussion in #2078
            .arg(url)
            .args(refspecs)
            //     // If cargo is run by git (for example, the `exec` command in `git
            //     // rebase`), the GIT_DIR is set by git and will point to the wrong
            //     // location (this takes precedence over the cwd). Make sure this is
            //     // unset so git will look at cwd for the repo.
            .env_remove(GIT_DIR)
            // Disable interactive credential prompts so an unreachable or
            // non-existent remote fails fast instead of hanging waiting for
            // input on the controlling TTY.
            .env(GIT_TERMINAL_PROMPT, "0")
            .current_dir(&repo.path);
        options.restrict_network(&mut cmd);

        // // We capture the output to avoid streaming it to the user's console during clones.
        // // The required `on...line` callbacks currently do nothing.
        // // The output appears to be included in error messages by default.
        let output = cmd.output()?;
        if !output.status.success() {
            let stderr = String::from_utf8(output.stderr)?;
            if options.is_network_refusal(&stderr) {
                return Err(GitError::Offline {
                    repository: self.redacted_url().to_string(),
                });
            }
            return Err(GitError::Fetch(url.to_string(), stderr));
        }
        tracing::debug!("git fetch output: {:?}", output);
        Ok(())
    }

    /// Attempts GitHub's special fast path for testing if we've already got an
    /// up-to-date copy of the repository.
    ///
    /// Updating the index is done pretty regularly so we want it to be as fast as
    /// possible. For registries hosted on GitHub (like the crates.io index) there's
    /// a fast path available to use[^1] to tell us that there's no updates to be
    /// made.
    ///
    /// Note that this function should never cause an actual failure because it's
    /// just a fast path. As a result, a caller should ignore `Err` returned from
    /// this function and move forward on the normal path.
    ///
    /// [^1]: <https://developer.github.com/v3/repos/commits/#get-the-sha-1-of-a-commit-reference>
    fn github_fast_path(
        &self,
        repo: &mut GitRepository,
        reference: &GitReference,
        client: &LazyClient,
        user_agent: HeaderValue,
    ) -> Result<FastPathRev, GitError> {
        let url = &self.url;
        if !self.is_github() {
            return Ok(FastPathRev::Indeterminate);
        }

        let local_object = reference.resolve(repo).ok();
        let github_branch_name = match reference {
            GitReference::Branch(branch) => branch,
            GitReference::Tag(tag) => tag,
            GitReference::BranchOrTag(branch_or_tag) => branch_or_tag,
            GitReference::DefaultBranch => "HEAD",
            GitReference::NamedRef(rev) => rev,
            GitReference::FullCommit(rev)
            | GitReference::ShortCommit(rev)
            | GitReference::BranchOrTagOrCommit(rev) => {
                // `revparse_single` (used by `resolve`) is the only way to turn
                // short hash -> long hash, but it also parses other things,
                // like branch and tag names, which might coincidentally be
                // valid hex.
                //
                // We only return early if `rev` is a prefix of the object found
                // by `revparse_single`. Don't bother talking to GitHub in that
                // case, since commit hashes are permanent. If a commit with the
                // requested hash is already present in the local clone, its
                // contents must be the same as what is on the server for that
                // hash.
                //
                // If `rev` is not found locally by `revparse_single`, we'll
                // need GitHub to resolve it and get a hash. If `rev` is found
                // but is not a short hash of the found object, it's probably a
                // branch and we also need to get a hash from GitHub, in case
                // the branch has moved.
                if let Some(ref local_object) = local_object
                    && is_short_hash_of(rev, *local_object)
                {
                    return Ok(FastPathRev::UpToDate);
                }
                rev
            }
        };

        // This expects GitHub urls in the form `github.com/user/repo` and nothing
        // else
        let mut pieces = url.path_segments().ok_or_else(|| {
            GitError::GitUrlFormat(
                url.as_str().to_string(),
                "no path segments on url".to_string(),
            )
        })?;
        let username = pieces.next().ok_or_else(|| {
            GitError::GitUrlFormat(
                url.as_str().to_string(),
                "couldn't find username or organisation name".to_string(),
            )
        })?;
        let repository = pieces.next().ok_or_else(|| {
            GitError::GitUrlFormat(
                url.as_str().to_string(),
                "couldn't find repository name".to_string(),
            )
        })?;
        if pieces.next().is_some() {
            return Err(GitError::GitUrlFormat(
                url.as_str().to_string(),
                "too many segments in the url".to_string(),
            ));
        }

        // Trim off the `.git` from the repository, if present, since that's
        // optional for GitHub and won't work when we try to use the API as well.
        let repository = repository.strip_suffix(".git").unwrap_or(repository);

        let url = format!(
            "https://api.github.com/repos/{username}/{repository}/commits/{github_branch_name}"
        );

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;

        runtime.block_on(async move {
            tracing::debug!("Attempting GitHub fast path for: {url}");
            let mut request = client
                .client()
                .get(&url)
                .header("Accept", "application/vnd.github.3.sha");
            if let Some(local_object) = local_object {
                request = request.header("If-None-Match", local_object.to_string());
            }
            // Set explicitly: reqwest only fills in the client's default headers
            // at execute time, and GitHub rejects API requests without one.
            let request = request.header(USER_AGENT, user_agent).build()?;

            let response = client.client().execute(request).await?;
            let response_code = response.status();
            if response_code == StatusCode::NOT_MODIFIED {
                Ok(FastPathRev::UpToDate)
            } else if response_code == StatusCode::OK {
                let oid_to_fetch = response.text().await?.parse()?;
                Ok(FastPathRev::NeedsFetch(oid_to_fetch))
            } else {
                // The fast path is only an optimization; any non-success status
                // (404 for a missing repo, 422 when the rev cannot be resolved,
                // 403 when rate-limited, 5xx, etc.) just falls back to a normal
                // git fetch.
                tracing::debug!(
                    "GitHub fast path returned {response_code}, falling back to git fetch"
                );
                Ok(FastPathRev::Indeterminate)
            }
        })
    }

    /// Whether this remote is hosted on GitHub.
    fn is_github(&self) -> bool {
        self.url.host_str() == Some("github.com")
    }
}

/// Whether `rev` is a shorter hash of `oid`.
fn is_short_hash_of(rev: &str, oid: GitOid) -> bool {
    let long_hash = oid.to_string();
    match long_hash.get(..rev.len()) {
        Some(truncated_long_hash) => truncated_long_hash.eq_ignore_ascii_case(rev),
        None => false,
    }
}

/// Resolve a relative submodule URL against a base URL.
///
/// This mirrors Cargo's `absolute_submodule_url`: if the base URL is
/// parseable (http, https, file, ssh, etc.) we use `Url::join` which
/// handles `../` normalization. The base URL gets a trailing `/`
/// appended to its path so that `join` resolves relative to the
/// directory rather than replacing the last path segment.
pub fn resolve_relative_url(base: &Url, relative: &str) -> Result<String, GitError> {
    let mut base = base.clone();

    // Ensure the base path ends with `/` so `join` treats it as a directory.
    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }

    let resolved = base.join(relative)?;
    Ok(resolved.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lfs_remote_url() {
        // A Windows drive-letter path parses as a URL with a single-letter
        // scheme; git-lfs' standalone file agent needs it as a `file://`
        // URL. (`Url::from_file_path` only accepts absolute paths, so this
        // conversion naturally only happens on Windows hosts.)
        if cfg!(windows) {
            assert_eq!(
                GitLfs::remote_url("D:/a/work/lfs_repo"),
                "file:///D:/a/work/lfs_repo"
            );
        } else {
            assert_eq!(
                GitLfs::remote_url("D:/a/work/lfs_repo"),
                "D:/a/work/lfs_repo"
            );
        }

        // file:// URLs and remote URLs pass through unchanged.
        assert_eq!(
            GitLfs::remote_url("file:///repos/sample"),
            "file:///repos/sample"
        );
        assert_eq!(
            GitLfs::remote_url("https://github.com/owner/repo.git"),
            "https://github.com/owner/repo.git"
        );
        assert_eq!(
            GitLfs::remote_url("ssh://git@github.com/owner/repo.git"),
            "ssh://git@github.com/owner/repo.git"
        );
    }

    #[test]
    fn test_resolve_relative_url() {
        let base = Url::parse("https://github.com/owner/repo.git").unwrap();

        assert_eq!(
            resolve_relative_url(&base, "../sibling.git").unwrap(),
            "https://github.com/owner/sibling.git"
        );

        assert_eq!(
            resolve_relative_url(&base, "./child.git").unwrap(),
            "https://github.com/owner/repo.git/child.git"
        );

        let file_base = Url::parse("file:///tmp/repos/main.git").unwrap();
        assert_eq!(
            resolve_relative_url(&file_base, "../sub.git").unwrap(),
            "file:///tmp/repos/sub.git"
        );
    }

    #[test]
    fn test_resolve_submodule_urls_no_gitmodules() {
        let tmp = tempfile::tempdir().unwrap();
        // No .gitmodules file — should succeed as a no-op
        let url = Url::parse("https://github.com/owner/repo.git").unwrap();
        let repo = GitRepository {
            path: tmp.path().to_path_buf(),
        };
        repo.resolve_submodule_urls(&url).unwrap();
    }

    /// Integration test: create a git repo with a `.gitmodules` containing
    /// relative URLs, then verify that `resolve_submodule_urls` rewrites
    /// them to absolute URLs in the repo config.
    #[test]
    fn test_resolve_submodule_urls_rewrites_relative() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join("repo");

        // Initialize a git repo
        Command::new("git")
            .args(["init"])
            .arg(&repo_path)
            .output()
            .unwrap();

        // Write a .gitmodules file with relative URLs
        let gitmodules = r#"
[submodule "sub-relative"]
	path = sub-relative
	url = ../sibling.git
[submodule "sub-absolute"]
	path = sub-absolute
	url = https://github.com/other/absolute.git
[submodule "sub-child"]
	path = sub-child
	url = ./child.git
"#;
        std::fs::write(repo_path.join(".gitmodules"), gitmodules.trim_ascii_start()).unwrap();

        let source_url = Url::from_file_path(&repo_path).unwrap();
        GitRepository {
            path: repo_path.clone(),
        }
        .resolve_submodule_urls(&source_url)
        .unwrap();

        // Verify relative URLs were resolved
        let output = Command::new("git")
            .current_dir(&repo_path)
            .args(["config", "submodule.sub-relative.url"])
            .output()
            .unwrap();
        let expected_sibling = Url::from_file_path(tmp.path().join("sibling.git")).unwrap();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            expected_sibling.as_str()
        );

        let output = Command::new("git")
            .current_dir(&repo_path)
            .args(["config", "submodule.sub-child.url"])
            .output()
            .unwrap();
        let expected_child = Url::from_file_path(repo_path.join("child.git")).unwrap();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            expected_child.as_str()
        );

        // Verify absolute URL was NOT written to repo config
        let output = Command::new("git")
            .current_dir(&repo_path)
            .args(["config", "submodule.sub-absolute.url"])
            .output()
            .unwrap();
        // Should fail (exit code 1) because absolute URLs are not rewritten
        assert!(!output.status.success());
    }
}
