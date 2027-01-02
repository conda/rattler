//! Storage and access of authentication information

use reqwest::IntoUrl;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError},
};

use futures::lock::Mutex as AsyncMutex;
use url::Url;

use crate::authentication_storage::{AuthenticationStorageError, backends::file::FileStorage};

use super::{StorageBackend, authentication::Authentication};

#[cfg(feature = "netrc-rs")]
use super::backends::netrc::NetRcStorage;

#[cfg(feature = "keyring")]
use crate::authentication_storage::backends::keyring::KeyringAuthenticationStorageError;

#[cfg(feature = "keyring")]
use super::backends::keyring::KeyringAuthenticationStorage;

type OAuthRefreshLocks = Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>;
type LookupLocks = Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>;

/// A single entry returned by [`AuthenticationStorage::list_keys_with_sources`].
/// Carries host metadata without the stored credential, so callers can build
/// UIs (pickers, status displays) without forcing a secret read from every
/// backend.
#[derive(Debug, Clone)]
pub struct LazyListedEntry {
    /// The host this credential is stored under.
    pub host: String,
    /// Human-readable name of the backend the entry came from.
    pub source: String,
    /// `true` if this is the entry [`get`](AuthenticationStorage::get) would
    /// return; later backends with the same host are "shadowed".
    pub active: bool,
}

/// A single entry returned by [`AuthenticationStorage::list_with_sources`].
/// Carries the host and credential along with the backend's display name and
/// a flag indicating whether this is the entry [`get`](AuthenticationStorage::get)
/// would actually return (the first backend that knows the host wins).
#[derive(Debug, Clone)]
pub struct ListedEntry {
    /// The host this credential is stored under.
    pub host: String,
    /// The credential itself.
    pub auth: Authentication,
    /// Human-readable name of the backend the entry came from (see
    /// [`StorageBackend::name`]).
    pub source: String,
    /// `true` if this is the entry `get(host)` would return — i.e. the first
    /// backend (in priority order) that holds credentials for `host`. Later
    /// backends with the same host are "shadowed" and have `active = false`.
    pub active: bool,
}

#[derive(Debug, Clone)]
/// This struct implements storage and access of authentication
/// information backed by multiple storage backends
/// (e.g. keyring and file storage)
/// Credentials are stored and retrieved from the backends in the
/// order they are added to the storage
pub struct AuthenticationStorage {
    /// Authentication backends
    pub backends: Vec<Arc<dyn StorageBackend + Send + Sync>>,
    cache: Arc<Mutex<HashMap<String, Option<Authentication>>>>,
    /// One gate per host, held while [`Self::get`] reads the backends, so
    /// concurrent lookups of a host read them once instead of once each.
    lookup_locks: LookupLocks,
    oauth_refresh_locks: OAuthRefreshLocks,
}

impl AuthenticationStorage {
    /// Create a new authentication storage with no backends
    pub fn empty() -> Self {
        Self {
            backends: vec![],
            cache: Arc::new(Mutex::new(HashMap::new())),
            lookup_locks: Arc::new(Mutex::new(HashMap::new())),
            oauth_refresh_locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Create a new authentication storage with the default backends
    /// Following order:
    /// - file storage from `RATTLER_AUTH_FILE` (if set)
    /// - keyring storage
    /// - file storage from the default location
    /// - netrc storage
    pub fn from_env_and_defaults() -> Result<Self, AuthenticationStorageError> {
        let mut storage = Self::empty();

        if let Ok(auth_file) = std::env::var("RATTLER_AUTH_FILE") {
            let path = std::path::Path::new(&auth_file);
            tracing::info!(
                "\"RATTLER_AUTH_FILE\" environment variable set, using file storage at {}",
                auth_file
            );
            storage.add_backend(Arc::from(FileStorage::from_path(path.into())?));
        }
        #[cfg(feature = "keyring")]
        storage.add_backend(Arc::from(KeyringAuthenticationStorage::default()));
        #[cfg(feature = "dirs")]
        storage.add_backend(Arc::from(FileStorage::new()?));
        #[cfg(feature = "netrc-rs")]
        storage.add_backend(Arc::from(NetRcStorage::from_env().unwrap_or_else(
            |(path, err)| {
                tracing::warn!("error reading netrc file from {}: {}", path.display(), err);
                NetRcStorage::default()
            },
        )));

        Ok(storage)
    }

    /// Add a new storage backend to the authentication storage
    /// (backends are tried in the order they are added)
    pub fn add_backend(&mut self, backend: Arc<dyn StorageBackend + Send + Sync>) {
        self.backends.push(backend);
    }

    /// Returns the per-key OAuth refresh gate.
    ///
    /// The gate only coalesces concurrent refresh attempts. Refreshed tokens
    /// are still stored in and read from the configured authentication
    /// backends/cache; the gate itself never caches credentials.
    pub(crate) fn oauth_refresh_lock(&self, key: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .oauth_refresh_locks
            .lock()
            .expect("OAuth refresh lock map poisoned");
        locks
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// Store the given authentication information for the given host
    pub fn store(
        &self,
        host: &str,
        authentication: &Authentication,
    ) -> Result<(), AuthenticationStorageError> {
        {
            let mut cache = self.cache.lock().unwrap();
            cache.insert(host.to_string(), Some(authentication.clone()));
        }

        for backend in &self.backends {
            #[allow(unused_variables)]
            if let Err(error) = backend.store(host, authentication) {
                #[cfg(feature = "keyring")]
                if matches!(
                    error,
                    AuthenticationStorageError::KeyringStorageError(
                        KeyringAuthenticationStorageError::StorageError(_)
                            | KeyringAuthenticationStorageError::UnsupportedTarget { .. }
                    )
                ) {
                    tracing::debug!("Error storing credentials in keyring: {}", error);
                } else {
                    tracing::warn!("Error storing credentials from backend: {}", error);
                }
            } else {
                return Ok(());
            }
        }

        Err(AuthenticationStorageError::StoreFailed {
            host: host.to_string(),
            backends: self
                .backends
                .iter()
                .map(|backend| backend.name())
                .collect::<Vec<_>>()
                .join(", "),
        })
    }

    /// Retrieve the authentication information for the given host
    ///
    /// The backends are read at most once per host: a lookup that starts
    /// while another one is reading the backends for the same host waits for
    /// its answer. A keyring read can show the user a prompt, so reading it
    /// once per concurrent request would prompt them once per request.
    pub fn get(&self, host: &str) -> Result<Option<Authentication>, AuthenticationStorageError> {
        if let Some(auth) = self.cache.lock().unwrap().get(host) {
            return Ok(auth.clone());
        }

        let gate = self
            .lookup_locks
            .lock()
            .unwrap()
            .entry(host.to_string())
            .or_default()
            .clone();
        let _reading = gate.lock().unwrap_or_else(PoisonError::into_inner);

        // Another lookup may have read the backends while this one waited.
        if let Some(auth) = self.cache.lock().unwrap().get(host) {
            return Ok(auth.clone());
        }

        for backend in &self.backends {
            match backend.get(host) {
                Ok(Some(auth)) => {
                    let mut cache = self.cache.lock().unwrap();
                    cache.insert(host.to_string(), Some(auth.clone()));
                    return Ok(Some(auth));
                }
                Ok(None) => {}
                Err(_e) => {
                    #[cfg(feature = "keyring")]
                    if matches!(
                        _e,
                        AuthenticationStorageError::KeyringStorageError(
                            KeyringAuthenticationStorageError::StorageError(_)
                                | KeyringAuthenticationStorageError::UnsupportedTarget { .. }
                        )
                    ) {
                        tracing::trace!("Error storing credentials in keyring: {}", _e);
                    } else {
                        tracing::warn!("Error retrieving credentials from backend: {}", _e);
                    }
                }
            }
        }

        // Cache the negative result to avoid repeated backend lookups
        // (especially important for keyring which uses D-Bus IPC on Linux).
        let mut cache = self.cache.lock().unwrap();
        cache.insert(host.to_string(), None);

        Ok(None)
    }

    /// Retrieve the authentication information for the given host, bypassing
    /// the in-process cache and refreshing it from the backing store.
    pub(crate) fn get_fresh(
        &self,
        host: &str,
    ) -> Result<Option<Authentication>, AuthenticationStorageError> {
        for backend in &self.backends {
            match backend.get_fresh(host) {
                Ok(Some(auth)) => {
                    let mut cache = self.cache.lock().unwrap();
                    cache.insert(host.to_string(), Some(auth.clone()));
                    return Ok(Some(auth));
                }
                Ok(None) => {}
                Err(_e) => {
                    tracing::warn!("Error retrieving fresh credentials from backend: {}", _e);
                }
            }
        }

        let mut cache = self.cache.lock().unwrap();
        cache.insert(host.to_string(), None);

        Ok(None)
    }

    /// Return a filesystem path suitable for a cross-process lock file
    /// serializing OAuth token refreshes, if any configured backend is
    /// file-backed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn oauth_refresh_lock_path(&self) -> Option<std::path::PathBuf> {
        self.backends
            .iter()
            .find_map(|backend| backend.oauth_refresh_lock_path())
    }

    /// List authentication entries known to the configured backends.
    ///
    /// Entries are deduplicated by host using backend priority, matching the
    /// lookup behavior of [`get`](Self::get).
    pub fn list(&self) -> Result<Vec<(String, Authentication)>, AuthenticationStorageError> {
        let mut entries: BTreeMap<String, Authentication> = BTreeMap::new();

        for backend in &self.backends {
            match backend.list() {
                Ok(backend_entries) => {
                    for (host, auth) in backend_entries {
                        entries.entry(host).or_insert(auth);
                    }
                }
                Err(error) => {
                    tracing::warn!("Error listing credentials from backend: {}", error);
                }
            }
        }

        Ok(entries.into_iter().collect())
    }

    /// Like [`list`](Self::list), but reports every entry from every backend
    /// (not deduplicated) along with the backend's human-readable name (see
    /// [`StorageBackend::name`]) and whether it's the entry that `get()` would
    /// return for that host. Used by `auth status` so users can see what's
    /// stored where, including shadowed entries.
    pub fn list_with_sources(&self) -> Result<Vec<ListedEntry>, AuthenticationStorageError> {
        let mut entries: Vec<ListedEntry> = Vec::new();
        let mut seen_hosts: std::collections::HashSet<String> = std::collections::HashSet::new();

        for backend in &self.backends {
            match backend.list() {
                Ok(backend_entries) => {
                    let source = backend.name();
                    for (host, auth) in backend_entries {
                        let active = seen_hosts.insert(host.clone());
                        entries.push(ListedEntry {
                            host,
                            auth,
                            source: source.clone(),
                            active,
                        });
                    }
                }
                Err(error) => {
                    tracing::warn!("Error listing credentials from backend: {}", error);
                }
            }
        }

        entries.sort_by(|a, b| a.host.cmp(&b.host));
        Ok(entries)
    }

    /// Retrieve the authentication information for the given URL, along with the
    /// storage key that matched (exact host or wildcard).
    ///
    /// This is useful when the caller needs to store updated credentials back
    /// under the same key (e.g. after an OAuth token refresh).
    ///
    /// Returns `(url, Some((matched_key, auth)))` or `(url, None)`.
    pub fn get_by_url_with_host<U: IntoUrl>(
        &self,
        url: U,
    ) -> Result<(Url, Option<(String, Authentication)>), reqwest::Error> {
        let url = url.into_url()?;
        let host = match url.host_str() {
            Some(h) => h.to_string(),
            None => return Ok((url, None)),
        };

        match self.get(&host) {
            Ok(None) => {}
            Err(_) => return Ok((url, None)),
            Ok(Some(credentials)) => {
                return Ok((url, Some((host, credentials))));
            }
        };

        // S3 protocol URLs need to be treated separately since they follow a different schema
        if url.scheme() == "s3" {
            let mut current_url = url.clone();
            loop {
                match self.get(current_url.as_str()) {
                    Ok(None) => {
                        let possible_rest =
                            current_url.as_str().rsplit_once('/').map(|(rest, _)| rest);

                        match possible_rest {
                            Some(rest) => {
                                if let Ok(new_url) = Url::parse(rest) {
                                    current_url = new_url;
                                } else {
                                    return Ok((url, None));
                                }
                            }
                            _ => return Ok((url, None)), // No more sub-paths to check
                        }
                    }
                    Ok(Some(credentials)) => {
                        return Ok((url, Some((current_url.as_str().to_string(), credentials))));
                    }
                    Err(_) => return Ok((url, None)),
                }
            }
        }

        // Check for credentials under e.g. `*.prefix.dev`
        let Some(mut domain) = url.domain() else {
            return Ok((url, None));
        };

        loop {
            let wildcard_host = format!("*.{domain}");

            let Ok(credentials) = self.get(&wildcard_host) else {
                return Ok((url, None));
            };

            if let Some(credentials) = credentials {
                return Ok((url, Some((wildcard_host, credentials))));
            }

            let possible_rest = domain.split_once('.').map(|(_, rest)| rest);

            match possible_rest {
                Some(rest) => {
                    domain = rest;
                }
                _ => return Ok((url, None)), // No more subdomains to check
            }
        }
    }

    /// Retrieve the authentication information for the given URL
    /// (including the authentication information for the wildcard
    /// host if no credentials are found for the given host)
    ///
    /// E.g. if credentials are stored for `*.prefix.dev` and the
    /// given URL is `https://repo.prefix.dev`, the credentials
    /// for `*.prefix.dev` will be returned.
    pub fn get_by_url<U: IntoUrl>(
        &self,
        url: U,
    ) -> Result<(Url, Option<Authentication>), reqwest::Error> {
        let (url, auth) = self.get_by_url_with_host(url)?;
        Ok((url, auth.map(|(_, credentials)| credentials)))
    }

    /// Like [`get_by_url`](Self::get_by_url), but additionally refreshes
    /// expired OAuth access tokens via the provider's token endpoint
    /// before returning. Refreshed credentials are written back to the
    /// storage so subsequent calls see the new token.
    ///
    /// Non-OAuth credentials (bearer tokens, basic auth, S3, etc.) are
    /// returned unchanged.
    pub async fn get_by_url_refreshed<U: IntoUrl>(
        &self,
        url: U,
    ) -> Result<(Url, Option<Authentication>), reqwest::Error> {
        let (url, auth_with_key) = self.get_by_url_with_host(url)?;
        let auth = match auth_with_key {
            // `maybe_refresh_oauth` is a no-op for non-OAuth variants and
            // returns them as-is, so this branch covers every auth type.
            Some((matched_key, auth)) => {
                crate::oauth_refresh::maybe_refresh_oauth(self, auth, &matched_key)
                    .await
                    .into_authentication()
            }
            None => None,
        };
        Ok((url, auth))
    }

    /// Lightweight variant of [`list_with_sources`](Self::list_with_sources)
    /// that returns only host metadata — never reading stored secrets.
    ///
    /// This lets callers build UIs (e.g. an interactive picker) without paying
    /// the per-entry keychain ACL prompts that `list_with_sources` would
    /// trigger on macOS. Callers that need the actual credential should call
    /// [`get_entry`](Self::get_entry) on the chosen `(host, source)` pair.
    pub fn list_keys_with_sources(
        &self,
    ) -> Result<Vec<LazyListedEntry>, AuthenticationStorageError> {
        let mut entries: Vec<LazyListedEntry> = Vec::new();
        let mut seen_hosts: std::collections::HashSet<String> = std::collections::HashSet::new();

        for backend in &self.backends {
            match backend.list_keys() {
                Ok(hosts) => {
                    let source = backend.name();
                    for host in hosts {
                        let active = seen_hosts.insert(host.clone());
                        entries.push(LazyListedEntry {
                            host,
                            source: source.clone(),
                            active,
                        });
                    }
                }
                Err(error) => {
                    tracing::warn!("Error listing credentials from backend: {}", error);
                }
            }
        }

        entries.sort_by(|a, b| a.host.cmp(&b.host));
        Ok(entries)
    }

    /// Fetch the credential for a specific `(host, source)` pair — i.e. read
    /// from the backend whose [`name`](StorageBackend::name) matches `source`.
    ///
    /// Used together with [`list_keys_with_sources`](Self::list_keys_with_sources)
    /// to defer secret reads until needed.
    pub fn get_entry(
        &self,
        host: &str,
        source: &str,
    ) -> Result<Option<Authentication>, AuthenticationStorageError> {
        let backend = self
            .backends
            .iter()
            .find(|b| b.name() == source)
            .ok_or_else(|| AuthenticationStorageError::UnknownBackend {
                backend: source.to_string(),
            })?;
        backend.get(host)
    }

    /// Delete the entry stored under `host` in the backend identified by
    /// `source` (matching [`StorageBackend::name`]).
    ///
    /// Use this when callers want to surgically remove one backend's copy of a
    /// host without touching shadowed copies in other backends. For deleting
    /// every backend's copy of a host, see [`delete`](Self::delete).
    pub fn delete_entry(&self, host: &str, source: &str) -> Result<(), AuthenticationStorageError> {
        // Drop the host from the cache entirely. Inserting `None` instead
        // would be read back by `get()` as a definitive "no credentials"
        // answer, hiding a shadowed copy in another backend; removing the
        // key forces `get()` to re-resolve against the backends.
        {
            let mut cache = self.cache.lock().unwrap();
            cache.remove(host);
        }

        let backend = self
            .backends
            .iter()
            .find(|b| b.name() == source)
            .ok_or_else(|| AuthenticationStorageError::UnknownBackend {
                backend: source.to_string(),
            })?;

        backend.delete(host)
    }

    /// Delete the authentication information for the given host from every
    /// backend that holds it.
    pub fn delete(&self, host: &str) -> Result<(), AuthenticationStorageError> {
        {
            let mut cache = self.cache.lock().unwrap();
            cache.insert(host.to_string(), None);
        }

        let mut all_failed = true;

        for backend in &self.backends {
            if let Err(error) = backend.delete(host) {
                if is_benign_storage_error(&error) {
                    tracing::debug!("Backend ignored delete request: {}", error);
                } else {
                    tracing::warn!("Error deleting credentials from backend: {}", error);
                }
            } else {
                all_failed = false;
            }
        }

        if all_failed {
            Err(AuthenticationStorageError::DeleteFailed {
                host: host.to_string(),
            })
        } else {
            Ok(())
        }
    }
}

/// Errors that mean "this backend can't or doesn't need to do this" rather
/// than a real failure: read-only backends (netrc), platform keyrings that
/// don't support the requested operation, etc. These shouldn't WARN — they're
/// expected when multiple backends are layered.
fn is_benign_storage_error(error: &AuthenticationStorageError) -> bool {
    #[cfg(feature = "keyring")]
    if matches!(
        error,
        AuthenticationStorageError::KeyringStorageError(
            KeyringAuthenticationStorageError::StorageError(_)
                | KeyringAuthenticationStorageError::UnsupportedTarget { .. }
        )
    ) {
        return true;
    }
    #[cfg(feature = "netrc-rs")]
    if matches!(
        error,
        AuthenticationStorageError::NetRcStorageError(
            crate::authentication_storage::backends::netrc::NetRcStorageError::NotSupportedError(_)
        )
    ) {
        return true;
    }
    let _ = error;
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::authentication_storage::backends::memory::MemoryStorage;

    fn storage_with(host: &str, auth: Authentication) -> AuthenticationStorage {
        let mut storage = AuthenticationStorage::empty();
        storage.add_backend(Arc::new(MemoryStorage::new()));
        storage.store(host, &auth).unwrap();
        storage
    }

    /// Non-OAuth credentials must pass through `get_by_url_refreshed`
    /// unchanged — the refresh path only applies to OAuth.
    #[tokio::test]
    async fn get_by_url_refreshed_passes_through_non_oauth() {
        let cases = [
            Authentication::BearerToken("bearer".into()),
            Authentication::CondaToken("conda".into()),
            Authentication::BasicHTTP {
                username: "u".into(),
                password: "p".into(),
            },
            Authentication::S3Credentials {
                access_key_id: "k".into(),
                secret_access_key: "s".into(),
                session_token: None,
            },
        ];

        for auth in cases {
            let storage = storage_with("example.com", auth.clone());
            let (_, retrieved) = storage
                .get_by_url_refreshed("https://example.com/foo")
                .await
                .unwrap();
            assert_eq!(retrieved, Some(auth));
        }
    }

    #[test]
    fn list_returns_entries_from_backends() {
        let mut storage = AuthenticationStorage::empty();
        storage.add_backend(Arc::new(MemoryStorage::new()));
        storage
            .store(
                "example.com",
                &Authentication::BearerToken("token".to_string()),
            )
            .unwrap();

        assert_eq!(
            storage.list().unwrap(),
            vec![(
                "example.com".to_string(),
                Authentication::BearerToken("token".to_string())
            )]
        );
    }

    /// After surgically deleting one backend's copy via `delete_entry`,
    /// `get()` must re-resolve against the backends and return the shadowed
    /// copy from the next backend, not a stale cached result.
    #[test]
    fn delete_entry_unshadows_other_backends_for_get() {
        let mut storage = AuthenticationStorage::empty();
        let backend_a = Arc::new(MemoryStorage::with_name("a"));
        let backend_b = Arc::new(MemoryStorage::with_name("b"));
        storage.add_backend(backend_a.clone());
        storage.add_backend(backend_b.clone());

        backend_a
            .store("prefix.dev", &Authentication::BearerToken("tok-a".into()))
            .unwrap();
        backend_b
            .store("prefix.dev", &Authentication::BearerToken("tok-b".into()))
            .unwrap();

        // Prime the cache with the active (backend A) copy.
        assert_eq!(
            storage.get("prefix.dev").unwrap(),
            Some(Authentication::BearerToken("tok-a".into()))
        );

        storage
            .delete_entry("prefix.dev", &backend_a.name())
            .unwrap();

        assert_eq!(
            storage.get("prefix.dev").unwrap(),
            Some(Authentication::BearerToken("tok-b".into())),
            "shadowed copy must become visible after the active copy is deleted"
        );
    }

    /// A backend that counts its reads. The first read signals `entered` and
    /// then waits on `gate`, like a keyring prompt the user has not answered.
    #[derive(Debug)]
    struct PromptingBackend {
        reads: Mutex<usize>,
        entered: Mutex<std::sync::mpsc::Sender<()>>,
        gate: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl StorageBackend for PromptingBackend {
        fn name(&self) -> String {
            "prompting".to_string()
        }

        fn store(&self, _: &str, _: &Authentication) -> Result<(), AuthenticationStorageError> {
            Ok(())
        }

        fn get(&self, _: &str) -> Result<Option<Authentication>, AuthenticationStorageError> {
            let first = {
                let mut reads = self.reads.lock().unwrap();
                *reads += 1;
                *reads == 1
            };
            if first {
                self.entered.lock().unwrap().send(()).unwrap();
                self.gate.lock().unwrap().recv().unwrap();
            }
            Ok(Some(Authentication::BearerToken("token".into())))
        }

        fn delete(&self, _: &str) -> Result<(), AuthenticationStorageError> {
            Ok(())
        }
    }

    /// A lookup that starts while another one is reading the backends for
    /// the same host gets that answer instead of reading them again.
    #[test]
    fn concurrent_lookups_of_a_host_read_the_backends_once() {
        let (entered, first_entered) = std::sync::mpsc::channel();
        let (release, gate) = std::sync::mpsc::channel();
        let backend = Arc::new(PromptingBackend {
            reads: Mutex::new(0),
            entered: Mutex::new(entered),
            gate: Mutex::new(gate),
        });
        let mut storage = AuthenticationStorage::empty();
        storage.add_backend(backend.clone());

        let first = std::thread::spawn({
            let storage = storage.clone();
            move || storage.get("prefix.dev").unwrap()
        });
        first_entered.recv().unwrap();
        let (asking, second_asking) = std::sync::mpsc::channel();
        let second = std::thread::spawn({
            let storage = storage.clone();
            move || {
                asking.send(()).unwrap();
                storage.get("prefix.dev").unwrap()
            }
        });
        second_asking.recv().unwrap();
        release.send(()).unwrap();

        for lookup in [first, second] {
            assert_eq!(
                lookup.join().unwrap(),
                Some(Authentication::BearerToken("token".into()))
            );
        }
        assert_eq!(*backend.reads.lock().unwrap(), 1);
    }

    #[test]
    fn entry_operations_reject_unknown_source() {
        let storage = storage_with("example.com", Authentication::BearerToken("t".into()));

        for result in [
            storage
                .get_entry("example.com", "no-such-backend")
                .map(|_| ()),
            storage.delete_entry("example.com", "no-such-backend"),
        ] {
            // The name the caller asked for has to survive into the error, so
            // that a CLI can tell the user which `--source` it did not know.
            assert!(
                matches!(
                    result,
                    Err(AuthenticationStorageError::UnknownBackend { ref backend })
                        if backend == "no-such-backend"
                ),
                "expected an UnknownBackend error, got {result:?}"
            );
        }
    }

    /// A store with no backends at all cannot store anything, and says so
    /// rather than silently succeeding.
    #[test]
    fn store_without_backends_reports_the_host_it_failed_for() {
        let storage = AuthenticationStorage::empty();
        let result = storage.store("example.com", &Authentication::BearerToken("t".into()));

        assert!(
            matches!(
                result,
                Err(AuthenticationStorageError::StoreFailed { ref host, .. })
                    if host == "example.com"
            ),
            "expected a StoreFailed error, got {result:?}"
        );
    }
}
