#![deny(missing_docs)]

//! `rattler_repodata_gateway` is a crate that provides functionality to
//! interact with Conda repodata. It currently provides functionality to
//! download and cache `repodata.json` files through the
//! [`fetch::fetch_repo_data`] function.
//!
//! In the future this crate will also provide more high-level functionality to
//! query information about specific packages from different sources.
//!
//! # Install
//! Add the following to your *Cargo.toml*:
//!
//! ```toml
//! [dependencies]
//! rattler_repodata_gateway = "0.2.0"
//! ```
//!
//! or run
//!
//! ```bash
//! cargo add rattler_repodata_gateway
//! ```
//!
//! # Examples
//! Below is a basic example that shows how to retrieve and cache the repodata
//! for a conda channel using the [`fetch::fetch_repo_data`] function:
//!
//! ```no_run
//! use std::{default::Default, path::PathBuf};
//! use reqwest::Client;
//! use reqwest_middleware::ClientWithMiddleware;
//! use url::Url;
//! use rattler_repodata_gateway::fetch;
//! use rattler_networking::LazyClient;
//!
//! #[tokio::main]
//! async fn main() {
//!     let repodata_url = Url::parse("https://conda.anaconda.org/conda-forge/osx-64/").unwrap();
//!     let cache = PathBuf::from("./cache");
//!
//!     let result = fetch::fetch_repo_data(
//!         repodata_url,
//!         LazyClient::default(),
//!         cache,
//!         fetch::FetchRepoDataOptions { ..Default::default() },
//!         None,
//!     ).await;
//!
//!     let result = match result {
//!         Err(err) => {
//!             panic!("{:?}", err);
//!         }
//!         Ok(result) => result
//!     };
//!
//!     println!("{:?}", result.cache_state);
//!     println!("{:?}", result.cache_result);
//!     println!("{:?}", result.lock_file);
//!     println!("{:?}", result.repo_data_json_path);
//! }
//! ```

pub mod fetch;
mod reporter;
#[cfg(feature = "sparse")]
pub mod sparse;
mod utils;
#[cfg(feature = "gateway")]
pub mod who_needs;
pub use reporter::{DownloadOutcome, DownloadReporter, Reporter};
#[cfg(feature = "sparse")]
pub use reporter::{SUPPORTED_REPODATA_REVISION, UnsupportedRepodataRevision};
#[cfg(feature = "sparse")]
pub use sparse::RemovedPackage;
#[cfg(target_arch = "wasm32")]
pub use utils::js_fetch::{JsFetchError, JsFetchResponse, JsFetcher};

#[cfg(feature = "gateway")]
mod gateway;

#[cfg(feature = "gateway")]
pub use gateway::{
    AcceptedDetectorRegistration, CacheClearMode, ChannelConfig, ChannelNoticeResult,
    ChannelRelationsMode, ChannelRelationsWarning, DEFAULT_CHANNEL_RELATIONS_MAX_DEPTH, Gateway,
    GatewayBuilder, GatewayError, GatewayWarning, MaxConcurrency, MultiSource, MultiSourceError,
    NamesQuery, NamesQueryOutput, QueryVirtualPackageDetectors, RegistrationConflict,
    RegistrationConflictKind, RejectedDetectorRegistration, RemovedPackages, RepoData,
    RepoDataQuery, RepoDataQueryOutput, RepoDataSource, ShardHashMismatchError, Source,
    SourceConfig, SubdirSelection, VirtualPackageDetectorWarning, VirtualPackageDetectorsOutput,
    VirtualPackageDetectorsQuery, WhoNeedsQuery,
};
#[cfg(feature = "indicatif")]
pub use gateway::{IndicatifReporter, IndicatifReporterBuilder};
#[cfg(all(not(target_arch = "wasm32"), feature = "gateway"))]
pub use gateway::{RunExportExtractorError, RunExportsReporter};
