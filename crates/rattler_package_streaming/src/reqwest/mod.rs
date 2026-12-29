//! Functionality to stream and extract packages directly from a [`reqwest::Url`].
#[cfg(not(target_arch = "wasm32"))]
pub mod fetch;
pub mod full_download;
#[cfg(not(target_arch = "wasm32"))]
pub mod sparse;
pub mod tokio;

#[cfg(test)]
pub(crate) mod test_server;

/// Converts an error from [`reqwest::Response::bytes_stream`] into an I/O error
/// for a [`tokio_util::io::StreamReader`].
///
/// The stream fails only when reading the body from the connection fails, such
/// as on a reset HTTP/2 stream. reqwest reports these as decode errors rather
/// than body errors, so they are all mapped to [`std::io::ErrorKind::Interrupted`],
/// which [`crate::ExtractError::should_retry`] treats as transient.
fn body_stream_error_to_io(err: reqwest::Error) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Interrupted, err)
}
