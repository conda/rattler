//! Credentials must not reach errors, logs or the reporter. Kept in its own
//! test binary because tracing caches callsite interest process-wide, so
//! events can be missed while other tests run in parallel.

use std::{
    io::Write,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
};

use rattler_git::{
    CheckoutOptions, GitUrl, LazyClient, Reporter, credentials::store_credentials_from_url,
    git::GitReference, resolver::GitResolver,
};
use reqwest_middleware::ClientWithMiddleware;
use url::Url;

/// Collects everything that a user could get to see.
#[derive(Clone, Default)]
struct Output(Arc<Mutex<Vec<u8>>>);

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Reporter for Output {
    fn on_checkout_start(&self, url: &Url, _rev: &str) -> usize {
        writeln!(self.clone(), "reporter: {url}").unwrap();
        0
    }

    fn on_checkout_complete(&self, url: &Url, _rev: &str, _index: usize) {
        writeln!(self.clone(), "reporter: {url}").unwrap();
    }
}

/// Creates a repository with a submodule that is cloned from `submodule_url`.
fn init_repo(repo: &Path, submodule_url: &str) {
    let submodule = format!("[submodule \"sub\"]\n\tpath = sub\n\turl = {submodule_url}\n");
    std::fs::write(repo.join(".gitmodules"), submodule).unwrap();
    let commit = "1234567890123456789012345678901234567890";
    for args in [
        &["init", "--initial-branch=main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test"],
        // Commits must not depend on the developer's signing setup.
        &["config", "commit.gpgSign", "false"],
        &["add", ".gitmodules"],
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            commit,
            "sub",
        ],
        &["commit", "-m", "initial"],
    ] {
        let output = Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }
}

#[test]
fn failed_fetch_does_not_show_credentials() {
    let output = Output::default();
    let writer = output.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    // Nothing listens on this port, so git fails without using the network.
    let with_password = Url::parse("http://user:hunter2@127.0.0.1:1/password.git").unwrap();
    let with_token = Url::parse("http://hunter2@127.0.0.1:1/token.git").unwrap();
    // These credentials are only known from the store.
    store_credentials_from_url(&Url::parse("http://user:hunter2@127.0.0.1:1/stored.git").unwrap());
    let stored = Url::parse("http://127.0.0.1:1/stored.git").unwrap();

    let repo = tempfile::tempdir().unwrap();
    init_repo(repo.path(), "http://user:hunter2@127.0.0.1:1/submodule.git");
    let with_submodule = Url::from_directory_path(repo.path()).unwrap();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    for url in [with_password, with_token, stored, with_submodule] {
        let cache = tempfile::tempdir().unwrap();
        let error = runtime
            .block_on(GitResolver::default().fetch(
                GitUrl::from_reference(url, GitReference::Branch("main".to_string())),
                LazyClient::new(|| -> ClientWithMiddleware { panic!("only git must be used") }),
                cache.path().to_path_buf(),
                Some(Arc::new(output.clone())),
                CheckoutOptions::default(),
            ))
            .unwrap_err();
        writeln!(output.clone(), "error: {error}\nerror: {error:?}").unwrap();
    }

    let output = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    let leaks: Vec<_> = output.lines().filter(|l| l.contains("hunter2")).collect();
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
    assert!(
        output.contains("clone of 'http://127.0.0.1:1/submodule.git'"),
        "{output}"
    );
    for name in ["password", "token", "stored"] {
        let url = format!("http://127.0.0.1:1/{name}.git");
        assert!(output.contains(&format!("reporter: {url}")), "{output}");
        assert!(
            output.contains(&format!("error: failed to fetch {url}")),
            "{output}"
        );
    }
}
