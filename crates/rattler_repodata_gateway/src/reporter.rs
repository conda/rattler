use std::future::Future;

use bytes::Bytes;
use futures::{Stream, TryStreamExt};
#[cfg(feature = "gateway")]
use rattler_conda_types::{Channel, RepodataRevisions, Subdir};
#[cfg(feature = "sparse")]
use rattler_conda_types::{RepodataRevision, RepodataRevisionMetadata};
#[cfg(feature = "gateway")]
use rattler_redaction::Redact;
use url::Url;

use crate::utils::BodyStreamExt;

/// The newest repodata revision understood by this version of rattler.
///
/// Revision `3` is the current top-level `v3` map implemented by rattler.
/// Revisions other than the legacy and current `v3` layouts are
/// intentionally ignored, but we still surface their metadata for warnings.
#[cfg(feature = "sparse")]
pub const SUPPORTED_REPODATA_REVISION: RepodataRevision = RepodataRevision::V3;

/// A structured message indicating that a channel contains a repodata layout
/// this client does not understand.
#[cfg(feature = "sparse")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedRepodataRevision {
    /// Redacted channel base URL.
    pub channel: String,

    /// Channel subdirectory, for example `linux-64` or `noarch`.
    pub subdir: String,

    /// The newest revision supported by this client.
    pub supported_revision: RepodataRevision,

    /// Unsupported revision advertised by the channel.
    pub revision: RepodataRevision,

    /// Wire metadata advertised for the unsupported revision.
    pub metadata: RepodataRevisionMetadata,
}

#[cfg(feature = "sparse")]
impl std::fmt::Display for UnsupportedRepodataRevision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} contains unsupported repodata revision {}; the newest supported revision is {}",
            self.channel, self.revision, self.supported_revision
        )?;

        if let Some(n_packages) = self.metadata.n_packages {
            write!(f, " ({n_packages} packages may be unavailable)")?;
        }

        Ok(())
    }
}

/// The outcome of a completed download or subdir fetch reported to
/// [`DownloadReporter`] / [`Reporter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadOutcome {
    /// The resource was downloaded from the remote server.
    Downloaded,
    /// The cached resource was fresh or validated as unmodified (e.g. HTTP 304).
    CacheHit,
    /// The remote server returned 404 Not Found (or equivalent missing status).
    NotFound,
    /// The download failed or was cancelled before completing.
    Failed,
}

/// A trait that enables being notified of download progress.
pub trait DownloadReporter: Send + Sync {
    /// Called when a download of a file started.
    ///
    /// Returns an index that can be used to identify the download in subsequent
    /// calls.
    fn on_download_start(&self, _url: &Url) -> usize {
        0
    }

    /// Called when the download of a file makes any progress.
    ///
    /// The `total_bytes` parameter is `None` if the total size of the file is
    /// unknown.
    ///
    /// The `index` parameter is the index returned by `on_download_start`.
    fn on_download_progress(
        &self,
        _url: &Url,
        _index: usize,
        _bytes_downloaded: usize,
        _total_bytes: Option<usize>,
    ) {
    }

    /// Called when the download of a file finished.
    ///
    /// The `index` parameter is the index returned by `on_download_start`.
    fn on_download_complete(&self, _url: &Url, _index: usize) {}

    /// Called when the download of a file finished with a [`DownloadOutcome`].
    ///
    /// By default this delegates to [`Self::on_download_complete`] for backwards
    /// compatibility.
    fn on_download_complete_with_outcome(
        &self,
        url: &Url,
        index: usize,
        _outcome: DownloadOutcome,
    ) {
        self.on_download_complete(url, index);
    }
}

/// A trait that enables being notified of repodata fetching progress.
pub trait Reporter: Send + Sync {
    /// Returns a reporter for downloading files.
    fn download_reporter(&self) -> Option<&dyn DownloadReporter>;

    /// Called when fetching repodata for a channel subdirectory starts.
    ///
    /// Returns an index that can be used to identify the subdirectory in
    /// [`Self::on_subdir_complete`].
    #[cfg(feature = "gateway")]
    fn on_subdir_start(&self, _channel: &Channel, _subdir: Subdir) -> usize {
        0
    }

    /// Called when fetching repodata for a channel subdirectory finishes.
    ///
    /// The `index` parameter is the index returned by [`Self::on_subdir_start`].
    #[cfg(feature = "gateway")]
    fn on_subdir_complete(
        &self,
        _channel: &Channel,
        _subdir: Subdir,
        _index: usize,
        _outcome: DownloadOutcome,
    ) {
    }

    /// Called when a channel advertises a repodata revision layout this client
    /// does not support.
    #[cfg(feature = "sparse")]
    fn on_unsupported_repodata_revision(&self, _message: &UnsupportedRepodataRevision) {}

    /// Called for every CEP-6 channel notice found during a query. The notice
    /// is also collected on the query output.
    #[cfg(feature = "gateway")]
    fn on_channel_notice(&self, _notice: &crate::ChannelNoticeResult) {}

    /// Called once per unique non-fatal warning as the query records
    /// it. The warning is also collected on the query output.
    #[cfg(feature = "gateway")]
    fn on_gateway_warning(&self, _warning: &crate::GatewayWarning) {}
}

#[cfg(feature = "gateway")]
pub(crate) fn report_unsupported_repodata_revisions(
    reporter: Option<&dyn Reporter>,
    channel: &Channel,
    subdir: &str,
    revisions: &RepodataRevisions,
) {
    let Some(reporter) = reporter else {
        return;
    };

    let channel = channel.base_url.url().clone().redact().to_string();
    for (&revision, metadata) in revisions {
        if !matches!(revision, RepodataRevision::Legacy | RepodataRevision::V3) {
            reporter.on_unsupported_repodata_revision(&UnsupportedRepodataRevision {
                channel: channel.clone(),
                subdir: subdir.to_string(),
                supported_revision: SUPPORTED_REPODATA_REVISION,
                revision,
                metadata: metadata.clone(),
            });
        }
    }
}

/// Reports a download to a [`DownloadReporter`] and reports it complete when
/// dropped, so a request that fails or whose future is cancelled does not
/// leave the download in progress forever.
pub(crate) struct DownloadProgressGuard<'a> {
    reporter: Option<(&'a dyn DownloadReporter, usize)>,
    url: Url,
    outcome: DownloadOutcome,
}

impl<'a> DownloadProgressGuard<'a> {
    /// Reports the start of a download of `url`, if there is a reporter.
    pub(crate) fn start(reporter: Option<&'a dyn DownloadReporter>, url: &Url) -> Self {
        Self {
            reporter: reporter.map(|reporter| (reporter, reporter.on_download_start(url))),
            url: url.clone(),
            outcome: DownloadOutcome::Failed,
        }
    }

    /// The reporter and download index to report progress to.
    pub(crate) fn reporter(&self) -> Option<(&'a dyn DownloadReporter, usize)> {
        self.reporter
    }

    /// Reports the download complete as [`DownloadOutcome::Downloaded`] under
    /// `url`, which can differ from the requested url, for example after a
    /// redirect.
    pub(crate) fn finish(self, url: &Url) {
        self.finish_with(url, DownloadOutcome::Downloaded);
    }

    /// Reports the download complete with an explicit [`DownloadOutcome`] under
    /// `url`.
    pub(crate) fn finish_with(mut self, url: &Url, outcome: DownloadOutcome) {
        // We transfer ownership into finish_with, do not return it
        // => force a "drop()" that completes the reporter.
        self.url = url.clone();
        self.outcome = outcome;
    }
}

impl Drop for DownloadProgressGuard<'_> {
    fn drop(&mut self) {
        if let Some((reporter, index)) = self.reporter {
            reporter.on_download_complete_with_outcome(&self.url, index, self.outcome);
        }
    }
}

/// Reports a subdir fetch to a [`Reporter`] and reports it complete when
/// dropped, so a cancelled or failed fetch does not leave a subdir progress bar
/// open forever.
#[cfg(feature = "gateway")]
pub(crate) struct SubdirProgressGuard<'a> {
    reporter: Option<(&'a dyn Reporter, usize)>,
    channel: &'a Channel,
    subdir: Subdir,
    outcome: DownloadOutcome,
}

#[cfg(feature = "gateway")]
impl<'a> SubdirProgressGuard<'a> {
    pub(crate) fn start(
        reporter: Option<&'a dyn Reporter>,
        channel: &'a Channel,
        subdir: Subdir,
    ) -> Self {
        Self {
            reporter: reporter.map(|r| (r, r.on_subdir_start(channel, subdir))),
            channel,
            subdir,
            outcome: DownloadOutcome::Failed,
        }
    }

    pub(crate) fn finish(mut self, outcome: DownloadOutcome) {
        self.outcome = outcome;
    }
}

#[cfg(feature = "gateway")]
impl Drop for SubdirProgressGuard<'_> {
    fn drop(&mut self) {
        if let Some((reporter, index)) = self.reporter {
            reporter.on_subdir_complete(self.channel, self.subdir, index, self.outcome);
        }
    }
}

#[allow(dead_code)]
pub(crate) trait ResponseReporterExt {
    /// Converts a response into a stream of bytes, notifying a reporter of the
    /// progress.
    fn byte_stream_with_progress(
        self,
        reporter: Option<(&dyn DownloadReporter, usize)>,
    ) -> impl Stream<Item = reqwest::Result<Bytes>>;

    /// Reads all the bytes from a stream and notifies a reporter of the
    /// progress.
    fn bytes_with_progress(
        self,
        reporter: Option<(&dyn DownloadReporter, usize)>,
    ) -> impl Future<Output = reqwest::Result<Vec<u8>>>;

    /// Reads all the bytes from a stream and convert it to text and notifies a
    /// reporter of the progress.
    fn text_with_progress(
        self,
        reporter: Option<(&dyn DownloadReporter, usize)>,
    ) -> impl Future<Output = reqwest::Result<String>>;
}

impl ResponseReporterExt for reqwest::Response {
    fn byte_stream_with_progress(
        self,
        reporter: Option<(&dyn DownloadReporter, usize)>,
    ) -> impl Stream<Item = reqwest::Result<Bytes>> {
        let total_size = self.content_length().map(|len| len as usize);
        let url = self.url().clone();
        let mut bytes_read = 0;
        self.bytes_stream().inspect_ok(move |bytes| {
            if let Some((reporter, index)) = reporter {
                bytes_read += bytes.len();
                reporter.on_download_progress(&url, index, bytes_read, total_size);
            }
        })
    }

    fn bytes_with_progress(
        self,
        reporter: Option<(&dyn DownloadReporter, usize)>,
    ) -> impl Future<Output = reqwest::Result<Vec<u8>>> {
        self.byte_stream_with_progress(reporter).bytes()
    }

    fn text_with_progress(
        self,
        reporter: Option<(&dyn DownloadReporter, usize)>,
    ) -> impl Future<Output = reqwest::Result<String>> {
        self.byte_stream_with_progress(reporter).text()
    }
}
