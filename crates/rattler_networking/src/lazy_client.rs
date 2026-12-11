use reqwest_middleware::ClientWithMiddleware;
use std::{
    convert::Infallible,
    sync::{Arc, LazyLock},
};

type ClientResult<E> = Result<ClientWithMiddleware, Arc<E>>;
type Factory<E> = Box<dyn FnOnce() -> ClientResult<E> + Send + Sync>;

/// Initialization of the reqwest client can be expensive, using this struct
/// allows creating the client only when needed.
///
/// Clones of this struct will share the same underlying client.
pub struct LazyClient<E = Infallible> {
    initializer: Arc<LazyLock<ClientResult<E>, Factory<E>>>,
}

impl<E> Clone for LazyClient<E> {
    fn clone(&self) -> Self {
        Self {
            initializer: self.initializer.clone(),
        }
    }
}

impl<E> std::fmt::Debug for LazyClient<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyClient").finish_non_exhaustive()
    }
}

impl Default for LazyClient {
    fn default() -> Self {
        reqwest_middleware::ClientWithMiddleware::default().into()
    }
}

impl<E> From<reqwest_middleware::ClientWithMiddleware> for LazyClient<E> {
    fn from(client: reqwest_middleware::ClientWithMiddleware) -> Self {
        let result = Self {
            initializer: Arc::new(LazyLock::new(Box::new(move || Ok(client)))),
        };
        let _ = LazyLock::force(&result.initializer);
        result
    }
}

impl From<reqwest::Client> for LazyClient {
    fn from(client: reqwest::Client) -> Self {
        reqwest_middleware::ClientWithMiddleware::from(client).into()
    }
}

impl LazyClient {
    /// Construct a new lazy client from the given initializer function.
    pub fn new<F: FnOnce() -> reqwest_middleware::ClientWithMiddleware + Send + Sync + 'static>(
        f: F,
    ) -> Self {
        Self::new_fallible(move || Ok(f()))
    }

    /// Returns the initialized reqwest client. This will initialize the client
    /// on the first request.
    pub fn client(&self) -> &reqwest_middleware::ClientWithMiddleware {
        match self.try_client() {
            Ok(client) => client,
            Err(never) => match *never {},
        }
    }
}

impl<E> LazyClient<E> {
    /// Run the factory on first use and share its result, including errors, across clones.
    pub fn new_fallible(
        f: impl FnOnce() -> Result<ClientWithMiddleware, E> + Send + Sync + 'static,
    ) -> Self {
        Self {
            initializer: Arc::new(LazyLock::new(Box::new(move || f().map_err(Arc::new)))),
        }
    }

    /// Get the shared client, or the cached initialization error.
    pub fn try_client(&self) -> Result<&ClientWithMiddleware, Arc<E>> {
        self.initializer.as_ref().as_ref().map_err(Arc::clone)
    }
}
