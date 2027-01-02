/// Derived from `uv-git` implementation
/// Source: <https://github.com/astral-sh/uv/blob/4b8cc3e29e4c2a6417479135beaa9783b05195d3/crates/uv-git/src/source.rs>
/// This module expose `GitSource` type that represents a remote Git source that
/// can be checked out locally.
use std::{
    borrow::Cow,
    hash::{Hash, Hasher},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::LazyClient;
use reqwest::header::HeaderValue;
use tracing::instrument;
use xxhash_rust::xxh3::Xxh3;

use crate::{
    GitError, GitUrl, Reporter,
    credentials::GIT_STORE,
    git::{CheckoutOptions, GitRemote, LfsFilter},
    resolver::RepositoryReference,
    sha::{GitOid, GitSha},
    url::{RepositoryUrl, redact_credentials},
};

/// `url` without credentials, for diagnostics.
fn redacted(url: &::url::Url) -> ::url::Url {
    let mut url = url.clone();
    redact_credentials(&mut url);
    url
}

/// Parses a tri-state LFS preference from the environment variable named
/// `var_name`. Accepts `1`/`0`, `true`/`false`, `yes`/`no`, `on`/`off`
/// (case-insensitive). Unset/empty → `None` (LFS is not requested).
///
/// Callers pick the variable name (e.g. pixi uses `PIXI_GIT_LFS`) and pass
/// the result to [`CheckoutOptions::lfs`].
pub fn lfs_enabled_from_env(var_name: &str) -> Option<bool> {
    let raw = std::env::var(var_name).ok()?;
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if value == "0"
        || value.eq_ignore_ascii_case("false")
        || value.eq_ignore_ascii_case("no")
        || value.eq_ignore_ascii_case("off")
    {
        return Some(false);
    }
    if value == "1"
        || value.eq_ignore_ascii_case("true")
        || value.eq_ignore_ascii_case("yes")
        || value.eq_ignore_ascii_case("on")
    {
        return Some(true);
    }
    tracing::warn!("unrecognised value for {var_name}: {raw:?}; treating as enabled");
    Some(true)
}

/// A remote Git source that can be checked out locally.
pub struct GitSource {
    /// The Git reference from the manifest file.
    git: GitUrl,
    /// The HTTP client to use for fetching.
    client: LazyClient,
    /// The path to the Git source database.
    cache: PathBuf,
    /// The reporter to use for this source.
    reporter: Option<Arc<dyn Reporter>>,
    /// Options controlling checkout behavior (submodules, LFS, etc.).
    checkout_options: CheckoutOptions,
}

impl GitSource {
    /// Initialize a new Git source.
    pub fn new(git: GitUrl, client: impl Into<LazyClient>, cache: impl Into<PathBuf>) -> Self {
        Self {
            git,
            client: client.into(),
            cache: cache.into(),
            reporter: None,
            checkout_options: CheckoutOptions::default(),
        }
    }

    /// Set the [`Reporter`] to use for the [`GitSource`].
    #[must_use]
    pub fn with_reporter(self, reporter: Arc<dyn Reporter>) -> Self {
        Self {
            reporter: Some(reporter),
            ..self
        }
    }

    /// Set the [`CheckoutOptions`] to use for the [`GitSource`].
    #[must_use]
    pub fn with_checkout_options(self, options: CheckoutOptions) -> Self {
        Self {
            checkout_options: options,
            ..self
        }
    }

    /// Override the LFS preference. See [`CheckoutOptions::lfs`] for the
    /// tri-state semantics.
    #[must_use]
    pub fn with_lfs(mut self, lfs: Option<bool>) -> Self {
        self.checkout_options.lfs = lfs;
        self
    }

    /// Limit which LFS paths are fetched and materialized. The filter only has
    /// an effect when LFS is enabled.
    #[must_use]
    pub fn with_lfs_filter(mut self, filter: LfsFilter) -> Self {
        self.checkout_options.lfs_filter = filter;
        self
    }

    /// Set the `User-Agent` sent to the GitHub API. See
    /// [`CheckoutOptions::user_agent`].
    #[must_use]
    pub fn with_user_agent(mut self, user_agent: HeaderValue) -> Self {
        self.checkout_options.user_agent = Some(user_agent);
        self
    }

    /// Forbid network access. See [`CheckoutOptions::offline`].
    #[must_use]
    pub fn with_offline(mut self, offline: bool) -> Self {
        self.checkout_options.offline = offline;
        self
    }

    /// Limit the fetched history. See [`CheckoutOptions::depth`].
    #[must_use]
    pub fn with_depth(mut self, depth: Option<NonZeroU32>) -> Self {
        self.checkout_options.depth = depth;
        self
    }

    /// Fetch the underlying Git repository at the given revision.
    #[instrument(skip(self), fields(repository = %redacted(&self.git.repository), rev = self.git.precise.map(tracing::field::display)))]
    pub fn fetch(self) -> Result<Fetch, GitError> {
        // Compute the canonical URL for the repository.
        let canonical = RepositoryUrl::new(&self.git.repository);

        // The path to the repo, within the Git database.
        let mut ident = cache_digest(&canonical);
        if let Some(depth) = self.checkout_options.depth {
            // A shallow fetch would truncate a full database.
            ident.push_str(&format!("-depth{depth}"));
        }
        let db_path = self.cache.join("db").join(&ident);

        // Authenticate the URL, if necessary.
        let remote = if let Some(credentials) = GIT_STORE.get(&canonical) {
            Cow::Owned(credentials.apply(self.git.repository.clone()))
        } else {
            Cow::Borrowed(&self.git.repository)
        };

        let remote = GitRemote::new(&remote);

        // Try to open the existing database, logging a warning if it's corrupted
        let existing_db = match remote.db_at(&db_path) {
            Ok(db) => Some(db),
            Err(GitError::InvalidRepository(path)) => {
                tracing::warn!(
                    "Detected corrupted git cache at {} (not a valid git repository), removing and re-cloning",
                    path.display()
                );
                None
            }
            Err(_) => None,
        };

        let options = &self.checkout_options;
        let lfs_requested = options.lfs == Some(true);
        // Cache hit: the DB has the locked revision and, if LFS was requested,
        // its LFS objects validate. Offline the revision alone is enough: a
        // fetch could not add LFS objects, so the checkout keeps pointer files
        // instead (see `CheckoutOptions::offline`).
        let cached = match (self.git.precise, existing_db) {
            (Some(rev), Some(db)) if db.contains(rev.into()) => {
                let lfs_ready = lfs_requested
                    .then(|| db.contains_lfs_artifacts(rev.into(), &options.lfs_filter));
                if lfs_ready == Some(false) && !options.offline {
                    Err((Some(rev), Some(db)))
                } else {
                    Ok((db.with_lfs_ready(lfs_ready), rev))
                }
            }
            other => Err(other),
        };
        let (db, actual_rev, task) = match cached {
            Ok((db, rev)) => {
                tracing::debug!(
                    repository = %redacted(&self.git.repository),
                    %rev,
                    "Using existing Git source"
                );
                (db, rev, None)
            }

            // ... otherwise we use this state to update the git database. Note
            // that we still check for being offline here, for example in the
            // situation that we have a locked revision but the database
            // doesn't have it.
            Err((locked_rev, db)) => {
                tracing::debug!(
                    repository = %redacted(&self.git.repository),
                    "Updating Git source"
                );

                // Report the checkout operation to the reporter.
                let task = self.reporter.as_ref().map(|reporter| {
                    reporter.on_checkout_start(remote.url(), self.git.reference.as_rev())
                });

                let (db, actual_rev) = remote.checkout(
                    &db_path,
                    db,
                    &self.git.reference,
                    locked_rev.map(GitOid::from),
                    &self.client,
                    &self.checkout_options,
                )?;

                (db, GitSha::from(actual_rev), task)
            }
        };

        // Don’t use the full hash, in order to contribute less to reaching the
        // path length limit on Windows.
        let short_id = db.to_short_id(actual_rev.into())?;
        let checkout_path =
            checkout_path_for(&self.cache, &ident, &short_id, &self.checkout_options);

        tracing::debug!(
            "Copying git revision `{}` to path `{}`",
            actual_rev,
            checkout_path.display()
        );

        // A local clone copies the database's object store and then writes the
        // database's refs, so a database missing an object one of its refs
        // points at fails every checkout. Fetching into such a database does
        // not repair it, so rebuild it from the remote and check out once more.
        let copied = db.copy_to(
            actual_rev.into(),
            &checkout_path,
            &self.git.repository,
            &self.checkout_options,
        );
        let (db, actual_rev, short_id, checkout_path) = match copied {
            Ok(_) => (db, actual_rev, short_id, checkout_path),
            Err(err) if db.is_connected() => return Err(err),
            Err(err) => {
                tracing::warn!(
                    "Git database at `{}` is missing objects its refs point to ({err}); rebuilding it",
                    db_path.display()
                );

                let (db, rebuilt_rev) = remote.checkout(
                    &db_path,
                    None,
                    &self.git.reference,
                    self.git.precise.map(GitOid::from),
                    &self.client,
                    &self.checkout_options,
                )?;
                let short_id = db.to_short_id(rebuilt_rev)?;
                let checkout_path =
                    checkout_path_for(&self.cache, &ident, &short_id, &self.checkout_options);

                db.copy_to(
                    rebuilt_rev,
                    &checkout_path,
                    &self.git.repository,
                    &self.checkout_options,
                )?;

                (db, GitSha::from(rebuilt_rev), short_id, checkout_path)
            }
        };

        // Report the checkout operation to the reporter.
        if let (Some(task), Some(reporter)) = (task, self.reporter.as_ref()) {
            reporter.on_checkout_complete(remote.url(), short_id.as_str(), task);
        }

        tracing::trace!(
            repository = %redacted(&self.git.repository),
            "Finished fetching Git source"
        );

        Ok(Fetch {
            repository: RepositoryReference {
                url: canonical,
                reference: self.git.reference.clone(),
            },
            commit: actual_rev,
            path: checkout_path,
            lfs_ready: db.lfs_ready() == Some(true),
        })
    }
}

/// Location of the checkout for `short_id` within `cache`.
///
/// Checkouts are scoped per revision, and additionally per LFS configuration:
/// an LFS checkout materializes file contents that a plain checkout leaves as
/// pointer files, so the two must not share a path.
fn checkout_path_for(
    cache: &Path,
    ident: &str,
    short_id: &str,
    options: &CheckoutOptions,
) -> PathBuf {
    let name = if options.lfs == Some(true) {
        if options.lfs_filter.is_empty() {
            format!("{short_id}-lfs")
        } else {
            let mut hasher = Xxh3::new();
            options.lfs_filter.hash(&mut hasher);
            format!("{short_id}-lfs-{:x}", hasher.finish())
        }
    } else {
        short_id.to_string()
    };

    cache.join("checkouts").join(ident).join(name)
}

#[derive(Debug, Clone)]
pub struct Fetch {
    /// The [`RepositoryReference`] reference that was fetched.
    repository: RepositoryReference,

    /// The precise git checkout
    commit: GitSha,

    /// The path to the checked-out repository.
    path: PathBuf,

    /// True iff LFS was requested for this fetch and `git lfs fsck` passed.
    /// `false` means either LFS wasn't requested or it wasn't ready.
    lfs_ready: bool,
}

impl Fetch {
    pub fn repository(&self) -> &RepositoryReference {
        &self.repository
    }

    pub fn commit(&self) -> GitSha {
        self.commit
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn into_path(self) -> PathBuf {
        self.path
    }

    /// True iff LFS was requested for this fetch and the LFS objects for
    /// the checked-out revision validated (`git lfs fsck --objects`).
    pub fn lfs_ready(&self) -> bool {
        self.lfs_ready
    }
}

/// Directory name for `url` within the cache.
///
/// Hashed with xxh3 rather than [`std::hash::DefaultHasher`], whose output may
/// change between Rust releases, so cache directory names stay stable.
pub fn cache_digest(url: &RepositoryUrl) -> String {
    let mut hasher = Xxh3::new();
    url.hash(&mut hasher);
    let hash = hasher.finish();
    format!("{hash:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_LFS_ENV: &str = "RATTLER_GIT_TEST_LFS";

    /// Serialised env-var swap to keep parallel tests from racing.
    fn with_env<R>(value: Option<&str>, body: impl FnOnce() -> R) -> R {
        use std::sync::Mutex;
        static LOCK: Mutex<()> = Mutex::new(());
        let _g = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = std::env::var(TEST_LFS_ENV).ok();
        // SAFETY: tests are serialised by LOCK above.
        match value {
            Some(v) => unsafe { std::env::set_var(TEST_LFS_ENV, v) },
            None => unsafe { std::env::remove_var(TEST_LFS_ENV) },
        }
        let out = body();
        match previous {
            Some(v) => unsafe { std::env::set_var(TEST_LFS_ENV, v) },
            None => unsafe { std::env::remove_var(TEST_LFS_ENV) },
        }
        out
    }

    /// Pins the digest so cache directories stay stable across toolchains and
    /// match the ones pixi's `pixi_git` already created.
    #[test]
    fn cache_digest_is_stable() {
        let url = RepositoryUrl::new(&"https://github.com/prefix-dev/pixi".parse().unwrap());
        assert_eq!(cache_digest(&url), "218bc8dbef9a0fe8");
    }

    #[test]
    fn env_unset_is_none() {
        with_env(None, || {
            assert_eq!(lfs_enabled_from_env(TEST_LFS_ENV), None);
        });
    }

    #[test]
    fn env_empty_is_none() {
        with_env(Some(""), || {
            assert_eq!(lfs_enabled_from_env(TEST_LFS_ENV), None);
        });
        with_env(Some("   "), || {
            assert_eq!(lfs_enabled_from_env(TEST_LFS_ENV), None);
        });
    }

    #[test]
    fn env_truthy_is_some_true() {
        for v in ["1", "true", "TRUE", "yes", "YES", "on", "ON"] {
            with_env(Some(v), || {
                assert_eq!(lfs_enabled_from_env(TEST_LFS_ENV), Some(true), "value={v}");
            });
        }
    }

    #[test]
    fn env_falsy_is_some_false() {
        for v in ["0", "false", "FALSE", "no", "NO", "off", "OFF"] {
            with_env(Some(v), || {
                assert_eq!(lfs_enabled_from_env(TEST_LFS_ENV), Some(false), "value={v}");
            });
        }
    }
}
