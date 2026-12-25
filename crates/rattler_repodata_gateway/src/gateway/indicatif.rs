use std::{borrow::Cow, collections::HashMap, sync::Arc, time::Duration};

use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use parking_lot::Mutex;
use rattler_conda_types::{Channel, Subdir};
use url::Url;

use crate::{DownloadOutcome, DownloadReporter, Reporter};

/// A builder to construct an [`IndicatifReporter`].
#[derive(Clone)]
pub struct IndicatifReporterBuilder {
    multi_progress: Option<MultiProgress>,
    clear_when_done: bool,
    prefix: Cow<'static, str>,
}

impl Default for IndicatifReporterBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl IndicatifReporterBuilder {
    /// Create a new builder.
    pub fn new() -> Self {
        Self {
            multi_progress: None,
            clear_when_done: false,
            prefix: Cow::Borrowed(""),
        }
    }

    /// Sets the [`MultiProgress`] to use for the progress bars.
    pub fn with_multi_progress(self, multi_progress: MultiProgress) -> Self {
        Self {
            multi_progress: Some(multi_progress),
            ..self
        }
    }

    /// Sets whether the progress bars are cleared when done.
    pub fn clear_when_done(self, clear_when_done: bool) -> Self {
        Self {
            clear_when_done,
            ..self
        }
    }

    /// Sets the prefix for all progress bars.
    pub fn with_prefix(self, prefix: impl Into<Cow<'static, str>>) -> Self {
        Self {
            prefix: prefix.into(),
            ..self
        }
    }

    /// Finish building [`IndicatifReporter`].
    pub fn finish(self) -> IndicatifReporter {
        let multi_progress = self.multi_progress.unwrap_or_default();

        IndicatifReporter {
            inner: Arc::new(Mutex::new(IndicatifReporterInner {
                multi_progress,
                downloads: HashMap::new(),
                subdirs: HashMap::new(),
                download_to_subdir: HashMap::new(),
                next_download_id: 0,
                next_subdir_id: 0,
                clear_when_done: self.clear_when_done,
                prefix: self.prefix,
            })),
        }
    }
}

/// A [`Reporter`] implementation that outputs progress bars using indicatif.
#[derive(Clone)]
pub struct IndicatifReporter {
    inner: Arc<Mutex<IndicatifReporterInner>>,
}

struct SubdirProgressEntry {
    pb: ProgressBar,
    label: String,
    platform_url: String,
}

struct IndicatifReporterInner {
    multi_progress: MultiProgress,
    downloads: HashMap<usize, ProgressBar>,
    subdirs: HashMap<usize, SubdirProgressEntry>,
    download_to_subdir: HashMap<usize, usize>,
    next_download_id: usize,
    next_subdir_id: usize,
    clear_when_done: bool,
    prefix: Cow<'static, str>,
}

impl IndicatifReporterInner {
    fn formatted_prefix(&self) -> String {
        if self.prefix.is_empty() {
            String::new()
        } else {
            format!("{} ", self.prefix)
        }
    }

    fn spinner_style(&self) -> ProgressStyle {
        ProgressStyle::with_template(&format!(
            "{prefix}{{spinner:.green}} {{msg:.dim}}",
            prefix = self.formatted_prefix()
        ))
        .expect("failed to create progress style")
        .tick_chars("⠁⠂⠄⡀⢀⠠⠐⠈ ")
    }

    fn bar_style(&self) -> ProgressStyle {
        ProgressStyle::with_template(&format!(
            "{prefix}{{spinner:.green}} [{{bar:20.cyan/blue}}] {{bytes}}/{{total_bytes}} {{msg:.dim}}",
            prefix = self.formatted_prefix()
        ))
        .expect("failed to create progress style")
        .progress_chars("━━╾─")
        .tick_chars("⠁⠂⠄⡀⢀⠠⠐⠈ ")
    }

    fn find_subdir_for_url(&self, url: &Url) -> Option<usize> {
        let url_str = url.as_str();
        self.subdirs
            .iter()
            .find(|(_, entry)| url_str.starts_with(&entry.platform_url))
            .map(|(&id, _)| id)
    }

    fn progress_bar_for_download(&self, index: usize) -> Option<&ProgressBar> {
        if let Some(subdir_id) = self.download_to_subdir.get(&index) {
            self.subdirs.get(subdir_id).map(|entry| &entry.pb)
        } else {
            self.downloads.get(&index)
        }
    }
}

impl IndicatifReporter {
    /// Returns a builder to construct an [`IndicatifReporter`].
    pub fn builder() -> IndicatifReporterBuilder {
        IndicatifReporterBuilder::new()
    }
}

impl Default for IndicatifReporter {
    fn default() -> Self {
        Self::builder().finish()
    }
}

impl Reporter for IndicatifReporter {
    fn download_reporter(&self) -> Option<&dyn DownloadReporter> {
        Some(self)
    }

    fn on_subdir_start(&self, channel: &Channel, subdir: Subdir) -> usize {
        let mut inner = self.inner.lock();
        let index = inner.next_subdir_id;
        inner.next_subdir_id += 1;

        let platform_url = channel.platform_url(subdir);
        let label = format!("{}/{}", channel.canonical_name(), subdir);

        let pb = inner.multi_progress.add(ProgressBar::new(0));
        pb.set_style(inner.spinner_style());
        pb.set_message(format!("Fetching {label}"));
        pb.enable_steady_tick(Duration::from_millis(100));

        inner.subdirs.insert(
            index,
            SubdirProgressEntry {
                pb,
                label,
                platform_url: platform_url.into(),
            },
        );
        index
    }

    fn on_subdir_complete(
        &self,
        _channel: &Channel,
        _subdir: Subdir,
        index: usize,
        outcome: DownloadOutcome,
    ) {
        let mut inner = self.inner.lock();
        inner
            .download_to_subdir
            .retain(|_, subdir_id| *subdir_id != index);
        if let Some(entry) = inner.subdirs.remove(&index) {
            if inner.clear_when_done {
                entry.pb.finish_and_clear();
            } else {
                entry.pb.set_style(inner.spinner_style());
                entry.pb.finish_with_message(format!(
                    "{} - {}",
                    entry.label,
                    outcome_message(outcome)
                ));
            }
        }
    }
}

impl DownloadReporter for IndicatifReporter {
    fn on_download_start(&self, url: &Url) -> usize {
        let mut inner = self.inner.lock();
        let index = inner.next_download_id;
        inner.next_download_id += 1;

        if let Some(subdir_id) = inner.find_subdir_for_url(url) {
            let spinner_style = inner.spinner_style();
            if let Some(entry) = inner.subdirs.get(&subdir_id) {
                entry.pb.set_style(spinner_style);
                entry.pb.set_length(0);
                entry.pb.set_position(0);
                entry
                    .pb
                    .set_message(format!("Fetching {}", simplify_url(url)));
            }
            inner.download_to_subdir.insert(index, subdir_id);
            return index;
        }

        let pb = inner.multi_progress.add(ProgressBar::new(0));
        pb.set_style(inner.spinner_style());
        pb.set_message(format!("Fetching {}", simplify_url(url)));
        pb.enable_steady_tick(Duration::from_millis(100));

        inner.downloads.insert(index, pb);
        index
    }

    fn on_download_progress(
        &self,
        _url: &Url,
        index: usize,
        bytes_downloaded: usize,
        total_bytes: Option<usize>,
    ) {
        let inner = self.inner.lock();
        if let Some(pb) = inner.progress_bar_for_download(index) {
            if let Some(total) = total_bytes {
                pb.set_length(total as u64);
                pb.set_position(bytes_downloaded as u64);
                pb.set_style(inner.bar_style());
            } else {
                pb.set_position(bytes_downloaded as u64);
            }
        }
    }

    fn on_download_complete(&self, url: &Url, index: usize) {
        self.on_download_complete_with_outcome(url, index, DownloadOutcome::Downloaded);
    }

    fn on_download_complete_with_outcome(
        &self,
        _url: &Url,
        index: usize,
        outcome: DownloadOutcome,
    ) {
        let mut inner = self.inner.lock();
        if let Some(subdir_id) = inner.download_to_subdir.remove(&index) {
            let spinner_style = inner.spinner_style();
            if let Some(entry) = inner.subdirs.get(&subdir_id) {
                entry.pb.set_style(spinner_style);
                entry.pb.set_message(format!("Fetching {}", entry.label));
            }
            return;
        }

        if let Some(pb) = inner.downloads.remove(&index) {
            if inner.clear_when_done {
                pb.finish_and_clear();
            } else {
                pb.finish_with_message(outcome_message(outcome));
            }
        }
    }
}

fn outcome_message(outcome: DownloadOutcome) -> &'static str {
    match outcome {
        DownloadOutcome::Downloaded => "Done",
        DownloadOutcome::CacheHit => "Done (cache hit)",
        DownloadOutcome::NotFound => "✗ Not found",
        DownloadOutcome::Failed => "✗ Failed",
    }
}

fn simplify_url(url: &Url) -> String {
    if let Some(domain) = url.domain() {
        let path = url.path();
        if path.len() > 50 {
            let segments: Vec<&str> = path.split('/').collect();
            if let Some(last) = segments.last() {
                return format!("{domain}/.../{last}");
            }
        }
        format!("{domain}{path}")
    } else {
        url.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use indicatif::ProgressDrawTarget;
    use rattler_conda_types::ChannelConfig;

    #[test]
    fn test_indicatif_reporter_groups_downloads_by_subdir() {
        let mp = MultiProgress::with_draw_target(ProgressDrawTarget::hidden());
        let reporter = IndicatifReporter::builder()
            .with_multi_progress(mp)
            .finish();

        let channel = Channel::from_str(
            "https://conda.anaconda.org/conda-forge",
            &ChannelConfig::default_with_root_dir(std::path::PathBuf::from(".")),
        )
        .unwrap();

        let subdir_id = reporter.on_subdir_start(&channel, Subdir::Linux64);
        assert_eq!(reporter.inner.lock().subdirs.len(), 1);

        let shards_url = Url::parse(
            "https://conda.anaconda.org/conda-forge/linux-64/repodata_shards.msgpack.zst",
        )
        .unwrap();
        let dl1 = reporter.on_download_start(&shards_url);
        {
            let inner = reporter.inner.lock();
            assert!(
                inner.downloads.is_empty(),
                "download should be grouped into subdir bar"
            );
            assert_eq!(inner.download_to_subdir.get(&dl1), Some(&subdir_id));
        }
        reporter.on_download_complete_with_outcome(&shards_url, dl1, DownloadOutcome::NotFound);

        let repodata_url =
            Url::parse("https://conda.anaconda.org/conda-forge/linux-64/repodata.json.zst")
                .unwrap();
        let dl2 = reporter.on_download_start(&repodata_url);
        reporter.on_download_progress(&repodata_url, dl2, 50, Some(100));
        reporter.on_download_complete_with_outcome(&repodata_url, dl2, DownloadOutcome::CacheHit);

        reporter.on_subdir_complete(
            &channel,
            Subdir::Linux64,
            subdir_id,
            DownloadOutcome::CacheHit,
        );

        let inner = reporter.inner.lock();
        assert!(inner.subdirs.is_empty());
        assert!(inner.download_to_subdir.is_empty());
        assert!(inner.downloads.is_empty());
    }

    #[test]
    fn test_indicatif_reporter_standalone_download_outcomes() {
        let mp = MultiProgress::with_draw_target(ProgressDrawTarget::hidden());
        let reporter = IndicatifReporter::builder()
            .with_multi_progress(mp)
            .finish();

        let url = Url::parse("https://example.com/repodata.json").unwrap();
        for outcome in [
            DownloadOutcome::Downloaded,
            DownloadOutcome::CacheHit,
            DownloadOutcome::NotFound,
            DownloadOutcome::Failed,
        ] {
            let id = reporter.on_download_start(&url);
            assert_eq!(reporter.inner.lock().downloads.len(), 1);
            reporter.on_download_complete_with_outcome(&url, id, outcome);
            assert!(reporter.inner.lock().downloads.is_empty());
        }
    }
}
