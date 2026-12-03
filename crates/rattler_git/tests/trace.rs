//! Credentials must not reach the debug trace. Kept in its own test binary:
//! tracing caches callsite interest process-wide, so events from a
//! thread-local subscriber can be missed while other tests run in parallel.

use rattler_git::{GitUrl, LazyClient, git::GitReference, source::GitSource};
use reqwest_middleware::ClientWithMiddleware;
use url::Url;

fn panic_client() -> LazyClient {
    LazyClient::new(|| -> ClientWithMiddleware {
        panic!("network should not be used in offline tests")
    })
}

fn source(url: &Url, rev: &str, cache: &std::path::Path) -> GitSource {
    let git = GitUrl::from_reference(url.clone(), GitReference::from_rev(rev.to_string()));
    GitSource::new(git, panic_client(), cache)
}

/// The debug trace logged before every fetch names the repository without
/// its credentials.
#[test]
fn fetch_trace_redacts_credentials() {
    #[derive(Clone, Default)]
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let cache = tempfile::tempdir().unwrap();
    let url = Url::parse("https://user:hunter2@example.invalid/repo.git").unwrap();
    tracing::subscriber::with_default(subscriber, || {
        source(&url, "main", cache.path())
            .with_offline(true)
            .fetch()
            .expect_err("fetching over https must fail offline");
    });

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let trace = log
        .lines()
        .find(|line| line.contains("Performing a Git fetch"))
        .unwrap_or_else(|| panic!("the fetch is traced: {log}"));
    assert!(!trace.contains("hunter2"), "{trace}");
    assert!(trace.contains("example.invalid/repo.git"), "{trace}");
}
