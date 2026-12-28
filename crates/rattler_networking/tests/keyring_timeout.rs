//! This is a separate test binary because it changes the environment and the
//! keyring store, which are shared by the whole process.
#![cfg(all(target_os = "linux", feature = "keyring"))]

use std::{
    os::unix::net::UnixListener,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use rattler_networking::{
    AuthenticationStorage, authentication_storage::backends::keyring::KeyringAuthenticationStorage,
};

/// On headless machines the session bus can accept connections without ever
/// answering. Looking up credentials must not wait for it forever.
#[test]
fn session_bus_that_never_answers() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("bus");
    // Connecting succeeds, but nothing ever reads from the socket.
    let _listener = UnixListener::bind(&socket).unwrap();
    let address = format!("unix:path={}", socket.display());
    temp_env::with_var("DBUS_SESSION_BUS_ADDRESS", Some(address), lookup_twice);
}

fn lookup_twice() {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut storage = AuthenticationStorage::empty();
        storage.add_backend(Arc::new(KeyringAuthenticationStorage::default()));
        for host in ["a.example.com", "b.example.com"] {
            let start = Instant::now();
            let credentials = storage.get(host).unwrap();
            sender.send((credentials, start.elapsed())).unwrap();
        }
    });

    let lookup = || {
        receiver
            .recv_timeout(Duration::from_secs(30))
            .expect("the lookup should not hang")
    };
    let (credentials, _) = lookup();
    assert!(credentials.is_none());

    // The first lookup already found out that the keyring is not available.
    let (credentials, elapsed) = lookup();
    assert!(credentials.is_none());
    assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
}
