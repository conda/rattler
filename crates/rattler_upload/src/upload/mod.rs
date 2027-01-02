//! The upload module provides the package upload functionality.

use self::opt::ArtifactoryAuthentication;
use crate::{
    AnacondaData, ArtifactoryData, CloudsmithData, QuetzData, tool_configuration::APP_USER_AGENT,
};
use fs_err::tokio as fs;
use futures::TryStreamExt;
use indicatif::{HumanBytes, ProgressState, style::TemplateError};
use reqwest_retry::{RetryDecision, RetryPolicy, policies::ExponentialBackoff};
use std::{
    fmt::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tokio_util::io::ReaderStream;

use miette::IntoDiagnostic;
use rattler_networking::{Authentication, AuthenticationStorage};
use rattler_redaction::Redact;
use reqwest::{Method, StatusCode};
use tracing::{info, warn};
use url::Url;

use crate::upload::package::{ExtractedPackage, sha256_sum};

#[cfg(test)]
pub(crate) mod test_utils;

mod anaconda;
#[cfg(feature = "sigstore-sign")]
pub mod attestation;
mod cloudsmith;
pub mod conda_forge;
pub mod opt;
mod package;
mod prefix;
#[cfg(feature = "s3")]
mod s3;
#[cfg(feature = "s3")]
pub use opt::S3Data;
#[cfg(feature = "s3")]
pub use s3::upload_package_to_s3;

pub use anaconda::AnacondaError;
pub use cloudsmith::CloudsmithError;
pub use prefix::{PrefixUploadError, upload_package_to_prefix};

/// Returns the style to use for a progress bar that is currently in progress.
fn default_bytes_style() -> Result<indicatif::ProgressStyle, TemplateError> {
    Ok(indicatif::ProgressStyle::default_bar()
            .template("{spinner:.green} {prefix:20!} [{elapsed_precise}] [{bar:40!.bright.yellow/dim.white}] {bytes:>8} @ {smoothed_bytes_per_sec:8}")?
            .progress_chars("━━╾─")
            .with_key(
                "smoothed_bytes_per_sec",
                |s: &ProgressState, w: &mut dyn Write| match (s.pos(), s.elapsed().as_millis()) {
                    (pos, elapsed_ms) if elapsed_ms > 0 => {
                        // TODO: log with tracing?
                        _ = write!(w, "{}/s", HumanBytes((pos as f64 * 1000_f64 / elapsed_ms as f64) as u64));
                    }
                    _ => {
                        _ = write!(w, "-");
                    },
                },
            ))
}

fn get_default_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .no_gzip()
        .user_agent(APP_USER_AGENT)
        .build()
}

/// Returns a reqwest client with retry middleware.
fn get_client_with_retry() -> Result<reqwest_middleware::ClientWithMiddleware, reqwest::Error> {
    let client = reqwest::Client::builder()
        .no_gzip()
        .user_agent(APP_USER_AGENT)
        .build()?;

    Ok(reqwest_middleware::ClientBuilder::new(client)
        .with(reqwest_retry::RetryTransientMiddleware::new_with_policy(
            reqwest_retry::policies::ExponentialBackoff::builder().build_with_max_retries(3),
        ))
        .build())
}

/// Uploads package files to a Quetz server.
pub async fn upload_package_to_quetz(
    storage: &AuthenticationStorage,
    package_files: &Vec<PathBuf>,
    quetz_data: QuetzData,
) -> miette::Result<()> {
    let token = match quetz_data.api_key {
        Some(api_key) => api_key,
        None => match storage.get_by_url(Url::from(quetz_data.url.clone())) {
            Ok((_, Some(Authentication::CondaToken(token)))) => token,
            Ok((_, Some(_))) => {
                return Err(miette::miette!("A Conda token is required for authentication with quetz.
                        Authentication information found in the keychain / auth file, but it was not a Conda token"));
            }
            Ok((_, None)) => {
                return Err(miette::miette!(
                    "No quetz api key was given and none was found in the keychain / auth file"
                ));
            }
            Err(e) => {
                return Err(miette::miette!(
                    "Failed to get authentication information form keychain: {e}"
                ));
            }
        },
    };

    let client = get_default_client().into_diagnostic()?;

    for package_file in package_files {
        let upload_url = quetz_data
            .url
            .join(&format!(
                "api/channels/{}/upload/{}",
                quetz_data.channels,
                package_file.file_name().unwrap().to_string_lossy()
            ))
            .into_diagnostic()?;

        let hash = sha256_sum(package_file).into_diagnostic()?;

        let force = if quetz_data.force.is_enabled() {
            "true"
        } else {
            "false"
        };
        let prepared_request = client
            .request(Method::POST, upload_url)
            .query(&[("force", force), ("sha256", &hash)])
            .header("X-API-Key", token.clone());

        let response = send_request_with_retry(prepared_request, package_file).await?;
        if response.status() == StatusCode::CONFLICT {
            if quetz_data.skip_existing.is_enabled() {
                info!(
                    "Skip existing package: {}",
                    package_file.file_name().unwrap().to_string_lossy()
                );
            } else {
                let body = response.text().await.into_diagnostic()?;
                miette::bail!(
                    "Resource conflict: Failed to upload package file: {}\nStatus: {}\nBody: {}\nHelp: use --force to overwrite or --skip-existing to skip",
                    package_file.display(),
                    StatusCode::CONFLICT,
                    body
                );
            }
        }
    }

    info!("Packages successfully uploaded to Quetz server");

    Ok(())
}

/// Uploads package files to an Artifactory server.
pub async fn upload_package_to_artifactory(
    storage: &AuthenticationStorage,
    package_files: &Vec<PathBuf>,
    artifactory_data: ArtifactoryData,
) -> miette::Result<()> {
    let authentication = match artifactory_data.authentication {
        Some(ArtifactoryAuthentication::Token(token)) => Authentication::BearerToken(token),
        Some(ArtifactoryAuthentication::Basic { username, password }) => {
            Authentication::BasicHTTP { username, password }
        }
        None => match storage
            .get_by_url_refreshed(Url::from(artifactory_data.url.clone()))
            .await
        {
            Ok((
                _,
                Some(
                    authentication @ (Authentication::BearerToken(_)
                    | Authentication::BasicHTTP { .. }),
                ),
            )) => authentication,
            Ok((_, Some(Authentication::OAuth { access_token, .. }))) => {
                Authentication::BearerToken(access_token)
            }
            Ok((_, Some(_))) => {
                return Err(miette::miette!(
                    "Authentication information found in the keychain / auth file, but it was neither a bearer token, OAuth token, nor HTTP basic auth credentials"
                ));
            }
            Ok((_, None)) => {
                return Err(miette::miette!(
                    "No bearer token or HTTP basic auth credentials were given or found in the keychain / auth file"
                ));
            }
            Err(e) => {
                return Err(miette::miette!(
                    "Failed to get authentication information from keychain: {e}"
                ));
            }
        },
    };

    for package_file in package_files {
        let package = ExtractedPackage::from_package_file(package_file)?;

        let subdir = package.subdir().ok_or_else(|| {
            miette::miette!(
                "index.json of package {} has no subdirectory. Cannot determine which directory to upload to",
                package_file.display()
            )
        })?;

        let package_name = package.filename().ok_or(miette::miette!(
            "Package file {} has no filename",
            package_file.display()
        ))?;

        let client = get_default_client().into_diagnostic()?;

        let upload_url = artifactory_data
            .url
            .join(&format!(
                "{}/{}/{}",
                artifactory_data.channels, subdir, package_name
            ))
            .into_diagnostic()?;

        if artifactory_data.skip_existing.is_enabled() {
            let head_request = client.request(Method::HEAD, upload_url.clone());
            let head_request = match &authentication {
                Authentication::BearerToken(token) => head_request.bearer_auth(token),
                Authentication::BasicHTTP { username, password } => {
                    head_request.basic_auth(username, Some(password))
                }
                _ => unreachable!("Artifactory authentication was validated above"),
            };

            match head_request.send().await {
                Ok(head_response) if head_response.status() == StatusCode::OK => {
                    info!("Skip existing package: {package_name}");
                    continue;
                }
                Ok(_) => {}
                Err(e) => {
                    let err = Redact::redact(e);
                    warn!(
                        "HEAD request to check existing package failed for {package_name}: {err}. Proceeding with upload."
                    );
                }
            }
        }

        let prepared_request = client.request(Method::PUT, upload_url);
        let prepared_request = match &authentication {
            Authentication::BearerToken(token) => prepared_request.bearer_auth(token),
            Authentication::BasicHTTP { username, password } => {
                prepared_request.basic_auth(username, Some(password))
            }
            _ => unreachable!("Artifactory authentication was validated above"),
        };

        let response = send_request_with_retry(prepared_request, package_file).await?;
        if response.status() == StatusCode::CONFLICT {
            if artifactory_data.skip_existing.is_enabled() {
                info!("Skip existing package: {package_name}");
            } else {
                return Err(miette::miette!(
                    "Package {package_name} already exists. Use --skip-existing to skip existing packages."
                ));
            }
        }
    }

    info!("Packages successfully uploaded to Artifactory server");

    Ok(())
}

/// Uploads package files to an Anaconda server.
pub async fn upload_package_to_anaconda(
    storage: &AuthenticationStorage,
    package_files: &Vec<PathBuf>,
    anaconda_data: AnacondaData,
) -> Result<(), anaconda::AnacondaError> {
    let token = match anaconda_data.api_key {
        Some(token) => token,
        None => match storage.get_by_url(Url::from(anaconda_data.url.clone())) {
            Ok((_, Some(Authentication::CondaToken(token)))) => token,
            Ok((_, Some(_))) => {
                return Err(anaconda::AnacondaError::WrongAuthenticationType);
            }
            Ok((_, None)) => {
                return Err(anaconda::AnacondaError::MissingApiKey);
            }
            Err(e) => {
                return Err(anaconda::AnacondaError::KeychainError {
                    message: e.to_string(),
                });
            }
        },
    };

    let anaconda = anaconda::Anaconda::new(token, anaconda_data.url);

    for package_file in package_files {
        loop {
            let package = package::ExtractedPackage::from_package_file(package_file)?;

            anaconda
                .create_or_update_package(&anaconda_data.owner, &package)
                .await?;

            anaconda
                .create_or_update_release(&anaconda_data.owner, &package)
                .await?;

            let successful = anaconda
                .upload_file(
                    &anaconda_data.owner,
                    &anaconda_data.channels,
                    anaconda_data.force,
                    anaconda_data.skip_existing,
                    &package,
                )
                .await?;

            // When running with --force and experiencing a conflict error, we delete the conflicting file.
            // Anaconda automatically deletes releases / packages when the deletion of a file would leave them empty.
            // Therefore, we need to ensure that the release / package still exists before trying to upload again.
            if successful {
                break;
            }
        }
    }
    Ok(())
}

/// Uploads package files to a Cloudsmith repository.
pub async fn upload_package_to_cloudsmith(
    storage: &AuthenticationStorage,
    package_files: &Vec<PathBuf>,
    cloudsmith_data: CloudsmithData,
) -> Result<(), cloudsmith::CloudsmithError> {
    let auth = match cloudsmith_data.api_key {
        Some(token) => cloudsmith::CloudsmithAuth::ApiKey(token),
        None => match storage
            .get_by_url_refreshed(Url::from(cloudsmith_data.url.clone()))
            .await
        {
            Ok((
                _,
                Some(Authentication::CondaToken(token) | Authentication::BearerToken(token)),
            )) => cloudsmith::CloudsmithAuth::ApiKey(token),
            Ok((_, Some(Authentication::OAuth { access_token, .. }))) => {
                cloudsmith::CloudsmithAuth::Bearer(access_token)
            }
            Ok((_, Some(_))) => {
                return Err(cloudsmith::CloudsmithError::WrongAuthenticationType);
            }
            Ok((_, None)) => {
                return Err(cloudsmith::CloudsmithError::MissingApiKey);
            }
            Err(e) => {
                return Err(cloudsmith::CloudsmithError::KeychainError {
                    message: e.to_string(),
                });
            }
        },
    };

    let client = cloudsmith::Cloudsmith::with_auth(
        auth,
        cloudsmith_data.url,
        cloudsmith_data.owner,
        cloudsmith_data.repo,
    );

    for package_file in package_files {
        let package = package::ExtractedPackage::from_package_file(package_file)?;
        let filename = package.filename().ok_or_else(|| {
            miette::miette!("Package file {} has no filename", package_file.display())
        })?;

        if cloudsmith_data.skip_existing.is_enabled() {
            match client.package_exists(filename).await {
                Ok(true) => {
                    info!("Skip existing package: {filename}");
                    continue;
                }
                Ok(false) => {}
                Err(e) => {
                    warn!(
                        "Failed to check if package exists on Cloudsmith ({filename}): {e}. Proceeding with upload."
                    );
                }
            }
        }

        let md5 = package.md5_hex().into_diagnostic()?;
        let file_size = package.file_size().into_diagnostic()?;
        let is_multipart = file_size >= cloudsmith::CHUNK_SIZE as u64;

        let upload_response = client.request_upload(filename, &md5, is_multipart).await?;

        if is_multipart {
            client
                .upload_file_multipart(
                    &upload_response.upload_url,
                    &upload_response.identifier,
                    package_file,
                )
                .await?;
        } else {
            let upload_fields = upload_response.upload_fields.as_ref().ok_or_else(|| {
                miette::miette!("Cloudsmith single-part upload response missing upload_fields")
            })?;
            client
                .upload_file_single(&upload_response.upload_url, upload_fields, package_file)
                .await?;
        }

        let pkg_response = client
            .create_package(
                &upload_response.identifier,
                cloudsmith_data.force.is_enabled(),
                cloudsmith_data.skip_existing,
            )
            .await?;
        if let Some(pkg_response) = pkg_response {
            info!(
                "Package created: slug_perm={}, slug={}",
                pkg_response.slug_perm, pkg_response.slug
            );
        } else {
            info!("Skip existing package: {filename}");
        }
    }

    info!("Packages successfully uploaded to Cloudsmith");
    Ok(())
}

async fn send_request_with_retry(
    prepared_request: reqwest::RequestBuilder,
    package_file: &Path,
) -> miette::Result<reqwest::Response> {
    let retry_policy = ExponentialBackoff::builder().build_with_max_retries(3);
    let mut current_try = 0;

    let request_start = SystemTime::now();

    loop {
        let request = prepared_request
            .try_clone()
            .expect("Could not clone request. Does it have a streaming body?");
        let response = send_request(request, package_file).await?;

        if response.status().is_success() || response.status() == StatusCode::CONFLICT {
            return Ok(response);
        }

        let status = response.status();
        let body = response.text().await.into_diagnostic()?;
        let err = miette::miette!(
            "Failed to upload package file: {}\nStatus: {}\nBody: {}",
            package_file.display(),
            status,
            body
        );

        // Non-retry status codes
        match status {
            // Authentication/Authorization errors
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(miette::miette!("Authentication error: {}", err));
            }
            // Resource conflicts
            StatusCode::UNPROCESSABLE_ENTITY => {
                return Err(miette::miette!("Resource conflict: {}", err));
            }
            // Client errors
            StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::PAYLOAD_TOO_LARGE => {
                return Err(miette::miette!("Client error: {}", err));
            }
            _ => {}
        }

        match retry_policy.should_retry(request_start, current_try) {
            RetryDecision::DoNotRetry => {
                return Err(err);
            }
            RetryDecision::Retry { execute_after } => {
                let sleep_for = execute_after
                    .duration_since(SystemTime::now())
                    .unwrap_or(Duration::ZERO);
                warn!(
                    "Failed to upload package file: {}\nStatus: {}\nBody: {}\nRetrying in {} seconds",
                    package_file.display(),
                    status,
                    body,
                    sleep_for.as_secs()
                );
                tokio::time::sleep(sleep_for).await;
            }
        }

        current_try += 1;
    }
}

/// Note that we need to use a regular request. `reqwest_retry` does not support streaming requests.
async fn send_request(
    prepared_request: reqwest::RequestBuilder,
    package_file: &Path,
) -> miette::Result<reqwest::Response> {
    let file = fs::File::open(package_file).await.into_diagnostic()?;

    let file_size = file.metadata().await.into_diagnostic()?.len();
    info!(
        "Uploading package file: {} ({})\n",
        package_file
            .file_name()
            .expect("no filename found")
            .to_string_lossy(),
        HumanBytes(file_size)
    );
    let progress_bar = indicatif::ProgressBar::new(file_size)
        .with_prefix("Uploading")
        .with_style(default_bytes_style().into_diagnostic()?);

    let progress_bar_clone = progress_bar.clone();
    let reader_stream = ReaderStream::new(file)
        .inspect_ok(move |bytes| {
            progress_bar_clone.inc(bytes.len() as u64);
        })
        .inspect_err(|e| {
            println!("Error while uploading: {e}");
        });

    let body = reqwest::Body::wrap_stream(reader_stream);

    let response = prepared_request
        .body(body)
        .send()
        .await
        .map_err(Redact::redact)
        .into_diagnostic()?;

    progress_bar.finish();
    if response.status().is_success() {
        info!(
            "\nUpload complete for package file: {}",
            package_file
                .file_name()
                .expect("no filename found")
                .to_string_lossy()
        );
    }

    Ok(response)
}

#[cfg(test)]
mod test {
    use std::sync::Arc;

    use axum::{Router, http::StatusCode};
    use rattler_networking::{
        Authentication, AuthenticationStorage,
        authentication_storage::backends::memory::MemoryStorage,
    };

    use crate::upload::opt::{ArtifactoryData, QuetzData, SkipExisting};
    use crate::upload::test_utils::{start_test_server, test_package_path};

    async fn ok_with_api_key(
        headers: axum::http::HeaderMap,
        _body: axum::body::Bytes,
    ) -> StatusCode {
        assert!(headers.get("x-api-key").is_some());
        StatusCode::OK
    }

    async fn ok_with_bearer(
        headers: axum::http::HeaderMap,
        _body: axum::body::Bytes,
    ) -> StatusCode {
        let auth = headers.get("authorization").unwrap().to_str().unwrap();
        assert!(auth.starts_with("Bearer "));
        StatusCode::OK
    }

    async fn ok_with_basic(headers: axum::http::HeaderMap, _body: axum::body::Bytes) -> StatusCode {
        let auth = headers.get("authorization").unwrap().to_str().unwrap();
        // Base64 encoding of `test-user:test-password`, as required by HTTP basic auth.
        assert_eq!(auth, "Basic dGVzdC11c2VyOnRlc3QtcGFzc3dvcmQ=");
        StatusCode::OK
    }

    async fn unauthorized(_body: axum::body::Bytes) -> StatusCode {
        StatusCode::UNAUTHORIZED
    }

    async fn conflict(_body: axum::body::Bytes) -> StatusCode {
        StatusCode::CONFLICT
    }

    #[tokio::test]
    async fn test_quetz_upload_success() {
        let router = Router::new().fallback(ok_with_api_key);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let quetz_data = QuetzData::new(
            url,
            "test-channel".to_string(),
            Some("test-api-key".to_string()),
            false.into(),
        );
        let result =
            super::upload_package_to_quetz(&storage, &vec![test_package_path()], quetz_data).await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_quetz_upload_force() {
        async fn ok_with_force_true(
            axum::extract::RawQuery(query): axum::extract::RawQuery,
            _body: axum::body::Bytes,
        ) -> StatusCode {
            let query = query.unwrap_or_default();
            assert!(query.contains("force=true"), "query: {query}");
            StatusCode::OK
        }
        let router = Router::new().fallback(ok_with_force_true);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let quetz_data = QuetzData::new(
            url,
            "test-channel".to_string(),
            Some("test-api-key".to_string()),
            true.into(),
        );
        let result =
            super::upload_package_to_quetz(&storage, &vec![test_package_path()], quetz_data).await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_quetz_upload_auth_failure() {
        let router = Router::new().fallback(unauthorized);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let quetz_data = QuetzData::new(
            url,
            "test-channel".to_string(),
            Some("bad-key".to_string()),
            false.into(),
        );
        let result =
            super::upload_package_to_quetz(&storage, &vec![test_package_path()], quetz_data).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_quetz_upload_conflict() {
        let router = Router::new().fallback(conflict);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let quetz_data = QuetzData::new(
            url,
            "test-channel".to_string(),
            Some("test-key".to_string()),
            false.into(),
        );
        let result =
            super::upload_package_to_quetz(&storage, &vec![test_package_path()], quetz_data).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_quetz_upload_conflict_skip_existing() {
        let router = Router::new().fallback(conflict);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let quetz_data = QuetzData::new(
            url,
            "test-channel".to_string(),
            Some("test-key".to_string()),
            false.into(),
        )
        .with_skip_existing(SkipExisting(true));
        let result =
            super::upload_package_to_quetz(&storage, &vec![test_package_path()], quetz_data).await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[test]
    fn test_quetz_opts_skip_existing() {
        use crate::upload::opt::QuetzOpts;
        use clap::Parser;

        let opts_default = QuetzOpts::try_parse_from([
            "quetz",
            "--url",
            "https://quetz.example.com",
            "--channel",
            "test-channel",
        ])
        .unwrap();
        assert!(!opts_default.skip_existing);

        let opts_skip = QuetzOpts::try_parse_from([
            "quetz",
            "--url",
            "https://quetz.example.com",
            "--channel",
            "test-channel",
            "--skip-existing",
        ])
        .unwrap();
        assert!(opts_skip.skip_existing);

        let opts_alias = QuetzOpts::try_parse_from([
            "quetz",
            "--url",
            "https://quetz.example.com",
            "--channel",
            "test-channel",
            "--skip-if-exists",
        ])
        .unwrap();
        assert!(opts_alias.skip_existing);

        let opts_short = QuetzOpts::try_parse_from([
            "quetz",
            "--url",
            "https://quetz.example.com",
            "--channel",
            "test-channel",
            "-s",
        ])
        .unwrap();
        assert!(opts_short.skip_existing);

        // Verify conflict with --force
        let err_force_skip = QuetzOpts::try_parse_from([
            "quetz",
            "--url",
            "https://quetz.example.com",
            "--channel",
            "test-channel",
            "--force",
            "--skip-existing",
        ])
        .unwrap_err();
        assert_eq!(
            err_force_skip.kind(),
            clap::error::ErrorKind::ArgumentConflict
        );

        let err_force_alias = QuetzOpts::try_parse_from([
            "quetz",
            "--url",
            "https://quetz.example.com",
            "--channel",
            "test-channel",
            "--force",
            "--skip-if-exists",
        ])
        .unwrap_err();
        assert_eq!(
            err_force_alias.kind(),
            clap::error::ErrorKind::ArgumentConflict
        );

        let err_force_short = QuetzOpts::try_parse_from([
            "quetz",
            "--url",
            "https://quetz.example.com",
            "--channel",
            "test-channel",
            "--force",
            "-s",
        ])
        .unwrap_err();
        assert_eq!(
            err_force_short.kind(),
            clap::error::ErrorKind::ArgumentConflict
        );
    }

    #[tokio::test]
    async fn test_artifactory_bearer_upload_success() {
        let router = Router::new().fallback(ok_with_bearer);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string())
            .with_bearer_auth("test-token".to_string());
        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_artifactory_basic_upload_success() {
        let router = Router::new().fallback(ok_with_basic);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string())
            .with_basic_auth("test-user".to_string(), "test-password".to_string());
        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_artifactory_basic_upload_from_auth_storage() {
        let router = Router::new().fallback(ok_with_basic);
        let url = start_test_server(router).await;
        let mut storage = AuthenticationStorage::empty();
        storage.add_backend(Arc::new(MemoryStorage::new()));
        storage
            .store(
                url.host_str().unwrap(),
                &Authentication::BasicHTTP {
                    username: "test-user".to_string(),
                    password: "test-password".to_string(),
                },
            )
            .unwrap();
        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string());
        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_artifactory_upload_auth_failure() {
        let router = Router::new().fallback(unauthorized);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string())
            .with_bearer_auth("bad-token".to_string());
        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_cloudsmith_upload_success() {
        use axum::routing::post;
        use std::net::SocketAddr;

        // Bind the listener first so we know the port for the upload_url response
        let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url: url::Url = format!("http://{}:{}", addr.ip(), addr.port())
            .parse()
            .unwrap();

        let upload_handler = {
            let base_url = base_url.clone();
            move |headers: axum::http::HeaderMap| {
                let base_url = base_url.clone();
                async move {
                    assert!(headers.get("X-Api-Key").is_some());
                    let upload_url = base_url.join("s3-upload").unwrap();
                    (
                        axum::http::StatusCode::OK,
                        [("content-type", "application/json")],
                        serde_json::json!({
                            "identifier": "test-file-id",
                            "upload_url": upload_url.to_string(),
                            "upload_fields": {"key": "value"}
                        })
                        .to_string(),
                    )
                }
            }
        };

        let router = Router::new()
            .route("/files/{owner}/{repo}/", post(upload_handler))
            .route("/s3-upload", post(|| async { StatusCode::OK }))
            .route(
                "/packages/{owner}/{repo}/upload/conda/",
                post(|body: String| async move {
                    let payload: serde_json::Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(payload.get("package_file").unwrap(), "test-file-id");
                    assert_eq!(payload.get("republish").unwrap(), &false);
                    (
                        StatusCode::OK,
                        [("content-type", "application/json")],
                        serde_json::json!({
                            "slug_perm": "test-slug-perm",
                            "slug": "test-slug"
                        })
                        .to_string(),
                    )
                }),
            );

        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let storage = AuthenticationStorage::empty();
        let cloudsmith_data = crate::upload::opt::CloudsmithData::new(
            "test-owner".to_string(),
            "test-repo".to_string(),
            Some("test-api-key".to_string()),
            Some(base_url),
        );
        let result = super::upload_package_to_cloudsmith(
            &storage,
            &vec![test_package_path()],
            cloudsmith_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_cloudsmith_upload_republish() {
        use axum::routing::post;
        use std::net::SocketAddr;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url: url::Url = format!("http://{}:{}", addr.ip(), addr.port())
            .parse()
            .unwrap();

        let upload_handler = {
            let base_url = base_url.clone();
            move |headers: axum::http::HeaderMap| {
                let base_url = base_url.clone();
                async move {
                    assert!(headers.get("X-Api-Key").is_some());
                    let upload_url = base_url.join("s3-upload").unwrap();
                    (
                        axum::http::StatusCode::OK,
                        [("content-type", "application/json")],
                        serde_json::json!({
                            "identifier": "test-file-id",
                            "upload_url": upload_url.to_string(),
                            "upload_fields": {"key": "value"}
                        })
                        .to_string(),
                    )
                }
            }
        };

        let republish_seen = Arc::new(AtomicBool::new(false));
        let republish_seen_clone = republish_seen.clone();

        let router = Router::new()
            .route("/files/{owner}/{repo}/", post(upload_handler))
            .route("/s3-upload", post(|| async { StatusCode::OK }))
            .route(
                "/packages/{owner}/{repo}/upload/conda/",
                post(move |body: String| {
                    let republish_seen = republish_seen_clone.clone();
                    async move {
                        let payload: serde_json::Value = serde_json::from_str(&body).unwrap();
                        assert_eq!(payload.get("package_file").unwrap(), "test-file-id");
                        republish_seen.store(
                            payload.get("republish").unwrap().as_bool().unwrap(),
                            Ordering::SeqCst,
                        );
                        (
                            StatusCode::OK,
                            [("content-type", "application/json")],
                            serde_json::json!({
                                "slug_perm": "test-slug-perm",
                                "slug": "test-slug"
                            })
                            .to_string(),
                        )
                    }
                }),
            );

        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let storage = AuthenticationStorage::empty();
        let cloudsmith_data = crate::upload::opt::CloudsmithData::new(
            "test-owner".to_string(),
            "test-repo".to_string(),
            Some("test-api-key".to_string()),
            Some(base_url),
        )
        .with_force(true.into());

        let result = super::upload_package_to_cloudsmith(
            &storage,
            &vec![test_package_path()],
            cloudsmith_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
        assert!(republish_seen.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn test_cloudsmith_upload_missing_api_key() {
        let storage = AuthenticationStorage::empty();
        let cloudsmith_data = crate::upload::opt::CloudsmithData::new(
            "test-owner".to_string(),
            "test-repo".to_string(),
            None,
            Some("http://127.0.0.1:1".parse().unwrap()),
        );
        let result = super::upload_package_to_cloudsmith(
            &storage,
            &vec![test_package_path()],
            cloudsmith_data,
        )
        .await;
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            super::cloudsmith::CloudsmithError::MissingApiKey
        ),);
    }
    #[test]
    fn test_cloudsmith_opts_force() {
        use crate::upload::opt::CloudsmithOpts;
        use clap::Parser;

        let opts_force = CloudsmithOpts::try_parse_from([
            "cloudsmith",
            "--owner",
            "test-owner",
            "--repo",
            "test-repo",
            "--force",
        ])
        .unwrap();
        assert!(opts_force.force);

        let opts_default = CloudsmithOpts::try_parse_from([
            "cloudsmith",
            "--owner",
            "test-owner",
            "--repo",
            "test-repo",
        ])
        .unwrap();
        assert!(!opts_default.force);
    }

    #[test]
    fn test_cloudsmith_opts_skip_existing() {
        use crate::upload::opt::{CloudsmithData, CloudsmithOpts};
        use clap::Parser;

        let opts_default = CloudsmithOpts::try_parse_from([
            "cloudsmith",
            "--owner",
            "test-owner",
            "--repo",
            "test-repo",
        ])
        .unwrap();
        assert!(!opts_default.skip_existing);
        let data_default: CloudsmithData = opts_default.into();
        assert!(!data_default.skip_existing.is_enabled());

        let opts_skip = CloudsmithOpts::try_parse_from([
            "cloudsmith",
            "--owner",
            "test-owner",
            "--repo",
            "test-repo",
            "--skip-existing",
        ])
        .unwrap();
        assert!(opts_skip.skip_existing);
        let data_skip: CloudsmithData = opts_skip.into();
        assert!(data_skip.skip_existing.is_enabled());

        let opts_skip_alias = CloudsmithOpts::try_parse_from([
            "cloudsmith",
            "--owner",
            "test-owner",
            "--repo",
            "test-repo",
            "--skip-if-exists",
        ])
        .unwrap();
        assert!(opts_skip_alias.skip_existing);

        let opts_skip_short = CloudsmithOpts::try_parse_from([
            "cloudsmith",
            "--owner",
            "test-owner",
            "--repo",
            "test-repo",
            "-s",
        ])
        .unwrap();
        assert!(opts_skip_short.skip_existing);

        // Verify --force and --skip-existing conflict
        let opts_conflict = CloudsmithOpts::try_parse_from([
            "cloudsmith",
            "--owner",
            "test-owner",
            "--repo",
            "test-repo",
            "--force",
            "--skip-existing",
        ]);
        assert!(opts_conflict.is_err());
    }

    #[tokio::test]
    async fn test_cloudsmith_upload_skip_existing() {
        use crate::upload::opt::SkipExisting;
        use axum::routing::post;
        use std::net::SocketAddr;

        let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url: url::Url = format!("http://{}:{}", addr.ip(), addr.port())
            .parse()
            .unwrap();

        let upload_handler = {
            let base_url = base_url.clone();
            move |headers: axum::http::HeaderMap| {
                let base_url = base_url.clone();
                async move {
                    assert!(headers.get("X-Api-Key").is_some());
                    let upload_url = base_url.join("s3-upload").unwrap();
                    (
                        axum::http::StatusCode::OK,
                        [("content-type", "application/json")],
                        serde_json::json!({
                            "identifier": "test-file-id",
                            "upload_url": upload_url.to_string(),
                            "upload_fields": {"key": "value"}
                        })
                        .to_string(),
                    )
                }
            }
        };

        let router = Router::new()
            .route("/files/{owner}/{repo}/", post(upload_handler))
            .route("/s3-upload", post(|| async { StatusCode::OK }))
            .route(
                "/packages/{owner}/{repo}/upload/conda/",
                post(|| async {
                    (
                        StatusCode::CONFLICT,
                        [("content-type", "application/json")],
                        serde_json::json!({
                            "error": "Package already exists"
                        })
                        .to_string(),
                    )
                }),
            );

        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let storage = AuthenticationStorage::empty();

        // 1. With skip_existing = false: should fail with PackageCreationFailed 409
        let cloudsmith_data = crate::upload::opt::CloudsmithData::new(
            "test-owner".to_string(),
            "test-repo".to_string(),
            Some("test-api-key".to_string()),
            Some(base_url.clone()),
        )
        .with_skip_existing(SkipExisting(false));

        let result = super::upload_package_to_cloudsmith(
            &storage,
            &vec![test_package_path()],
            cloudsmith_data,
        )
        .await;
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            super::cloudsmith::CloudsmithError::PackageCreationFailed { status: 409, .. }
        ));

        // 2. With skip_existing = true: should succeed (skip)
        let cloudsmith_data = crate::upload::opt::CloudsmithData::new(
            "test-owner".to_string(),
            "test-repo".to_string(),
            Some("test-api-key".to_string()),
            Some(base_url),
        )
        .with_skip_existing(SkipExisting(true));

        let result = super::upload_package_to_cloudsmith(
            &storage,
            &vec![test_package_path()],
            cloudsmith_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_cloudsmith_upload_skip_existing_pre_check() {
        use crate::upload::opt::SkipExisting;
        use axum::routing::{get, post};
        use std::net::SocketAddr;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let upload_called = Arc::new(AtomicBool::new(false));
        let upload_called_clone = upload_called.clone();

        let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url: url::Url = format!("http://{}:{}", addr.ip(), addr.port())
            .parse()
            .unwrap();

        let router = Router::new()
            .route(
                "/packages/{owner}/{repo}/",
                get(|| async {
                    (
                        StatusCode::OK,
                        [("content-type", "application/json")],
                        serde_json::json!([
                            {
                                "filename": "empty-0.1.0-h4616a5c_0.conda",
                                "status": 4,
                                "status_str": "Completed",
                                "is_sync_completed": true
                            }
                        ])
                        .to_string(),
                    )
                }),
            )
            .route(
                "/files/{owner}/{repo}/",
                post(move || {
                    let upload_called = upload_called_clone.clone();
                    async move {
                        upload_called.store(true, Ordering::SeqCst);
                        StatusCode::INTERNAL_SERVER_ERROR
                    }
                }),
            );

        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let storage = AuthenticationStorage::empty();
        let cloudsmith_data = crate::upload::opt::CloudsmithData::new(
            "test-owner".to_string(),
            "test-repo".to_string(),
            Some("test-api-key".to_string()),
            Some(base_url),
        )
        .with_skip_existing(SkipExisting(true));

        let result = super::upload_package_to_cloudsmith(
            &storage,
            &vec![test_package_path()],
            cloudsmith_data,
        )
        .await;

        assert!(result.is_ok(), "{:?}", result.unwrap_err());
        assert!(
            !upload_called.load(Ordering::SeqCst),
            "Upload slots and file upload should be skipped when package already exists in pre-check"
        );
    }

    #[test]
    fn test_anaconda_opts_skip_existing() {
        use crate::upload::opt::{AnacondaData, AnacondaOpts};
        use clap::Parser;

        let opts_default =
            AnacondaOpts::try_parse_from(["anaconda", "--owner", "test-owner"]).unwrap();
        assert!(!opts_default.skip_existing);

        let opts_skip =
            AnacondaOpts::try_parse_from(["anaconda", "--owner", "test-owner", "--skip-existing"])
                .unwrap();
        assert!(opts_skip.skip_existing);
        let data_skip: AnacondaData = opts_skip.into();
        assert!(data_skip.skip_existing.is_enabled());

        let opts_skip_alias =
            AnacondaOpts::try_parse_from(["anaconda", "--owner", "test-owner", "--skip-if-exists"])
                .unwrap();
        assert!(opts_skip_alias.skip_existing);

        let opts_skip_short =
            AnacondaOpts::try_parse_from(["anaconda", "--owner", "test-owner", "-s"]).unwrap();
        assert!(opts_skip_short.skip_existing);
    }

    #[tokio::test]
    async fn test_anaconda_upload_skip_existing() {
        use super::upload_package_to_anaconda;
        use crate::upload::opt::{AnacondaData, ForceOverwrite, SkipExisting};
        use axum::routing::{get, post};

        let router = Router::new()
            .route(
                "/package/{owner}/{name}",
                get(|| async { StatusCode::OK }).patch(|| async { StatusCode::OK }),
            )
            .route(
                "/release/{owner}/{name}/{version}",
                get(|| async { StatusCode::OK }).patch(|| async { StatusCode::OK }),
            )
            .route(
                "/stage/{owner}/{name}/{version}/{subdir}/{filename}",
                post(|| async { StatusCode::CONFLICT }),
            );
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let anaconda_data = AnacondaData::new(
            "test-owner".to_string(),
            Some(vec!["main".to_string()]),
            Some("test-token".to_string()),
            Some(url),
            ForceOverwrite(false),
        )
        .with_skip_existing(SkipExisting(true));

        let package_files = vec![test_package_path()];
        let result = upload_package_to_anaconda(&storage, &package_files, anaconda_data).await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[test]
    fn test_artifactory_opts_skip_existing() {
        use crate::upload::opt::{ArtifactoryData, ArtifactoryOpts};
        use clap::Parser;

        let opts_default = ArtifactoryOpts::try_parse_from([
            "artifactory",
            "--url",
            "https://artifactory.example.com",
            "--channel",
            "test-channel",
        ])
        .unwrap();
        assert!(!opts_default.skip_existing);
        let data_default = ArtifactoryData::try_from(opts_default).unwrap();
        assert!(!data_default.skip_existing.is_enabled());

        let opts_skip = ArtifactoryOpts::try_parse_from([
            "artifactory",
            "--url",
            "https://artifactory.example.com",
            "--channel",
            "test-channel",
            "--skip-existing",
        ])
        .unwrap();
        assert!(opts_skip.skip_existing);
        let data_skip = ArtifactoryData::try_from(opts_skip).unwrap();
        assert!(data_skip.skip_existing.is_enabled());

        let opts_skip_alias = ArtifactoryOpts::try_parse_from([
            "artifactory",
            "--url",
            "https://artifactory.example.com",
            "--channel",
            "test-channel",
            "--skip-if-exists",
        ])
        .unwrap();
        assert!(opts_skip_alias.skip_existing);

        let opts_skip_short = ArtifactoryOpts::try_parse_from([
            "artifactory",
            "--url",
            "https://artifactory.example.com",
            "--channel",
            "test-channel",
            "-s",
        ])
        .unwrap();
        assert!(opts_skip_short.skip_existing);

        let opts_with_token = ArtifactoryOpts::try_parse_from([
            "artifactory",
            "--url",
            "https://artifactory.example.com",
            "--channel",
            "test-channel",
            "--token",
            "secret-token",
            "--skip-existing",
        ])
        .unwrap();
        assert!(opts_with_token.skip_existing);
        let data_with_token = ArtifactoryData::try_from(opts_with_token).unwrap();
        assert!(data_with_token.skip_existing.is_enabled());
    }

    #[tokio::test]
    async fn test_artifactory_upload_skip_existing_head() {
        use crate::upload::opt::SkipExisting;
        use std::sync::atomic::{AtomicBool, Ordering};

        let head_called = Arc::new(AtomicBool::new(false));
        let put_called = Arc::new(AtomicBool::new(false));

        let head_called_clone = head_called.clone();
        let put_called_clone = put_called.clone();

        let handler = move |req: axum::extract::Request| {
            let head_called = head_called_clone.clone();
            let put_called = put_called_clone.clone();
            async move {
                if req.method() == axum::http::Method::HEAD {
                    head_called.store(true, Ordering::SeqCst);
                    StatusCode::OK
                } else if req.method() == axum::http::Method::PUT {
                    put_called.store(true, Ordering::SeqCst);
                    StatusCode::OK
                } else {
                    StatusCode::METHOD_NOT_ALLOWED
                }
            }
        };

        let router = Router::new().fallback(handler);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string())
            .with_bearer_auth("test-token".to_string())
            .with_skip_existing(SkipExisting(true));

        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;

        assert!(result.is_ok(), "{:?}", result.unwrap_err());
        assert!(
            head_called.load(Ordering::SeqCst),
            "HEAD request should have been sent"
        );
        assert!(
            !put_called.load(Ordering::SeqCst),
            "PUT request should not have been sent"
        );
    }

    #[tokio::test]
    async fn test_artifactory_upload_conflict_skip_existing() {
        use crate::upload::opt::SkipExisting;

        let handler = move |method: axum::http::Method, _body: axum::body::Bytes| async move {
            if method == axum::http::Method::HEAD {
                StatusCode::NOT_FOUND
            } else if method == axum::http::Method::PUT {
                StatusCode::CONFLICT
            } else {
                StatusCode::METHOD_NOT_ALLOWED
            }
        };

        let router = Router::new().fallback(handler);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();

        // 1. With skip_existing = false: should fail with error mentioning --skip-existing
        let artifactory_data = ArtifactoryData::new(url.clone(), "test-channel".to_string())
            .with_bearer_auth("test-token".to_string())
            .with_skip_existing(SkipExisting(false));

        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("--skip-existing"),
            "Error should mention --skip-existing: {err_msg}"
        );

        // 2. With skip_existing = true: should succeed (skip)
        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string())
            .with_bearer_auth("test-token".to_string())
            .with_skip_existing(SkipExisting(true));

        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_artifactory_upload_head_error_fallback_to_put() {
        use crate::upload::opt::SkipExisting;
        use std::sync::atomic::{AtomicBool, Ordering};

        let head_called = Arc::new(AtomicBool::new(false));
        let put_called = Arc::new(AtomicBool::new(false));

        let head_called_clone = head_called.clone();
        let put_called_clone = put_called.clone();

        let handler = move |method: axum::http::Method, _body: axum::body::Bytes| {
            let head_called = head_called_clone.clone();
            let put_called = put_called_clone.clone();
            async move {
                if method == axum::http::Method::HEAD {
                    head_called.store(true, Ordering::SeqCst);
                    StatusCode::INTERNAL_SERVER_ERROR
                } else if method == axum::http::Method::PUT {
                    put_called.store(true, Ordering::SeqCst);
                    StatusCode::OK
                } else {
                    StatusCode::METHOD_NOT_ALLOWED
                }
            }
        };

        let router = Router::new().fallback(handler);
        let url = start_test_server(router).await;
        let storage = AuthenticationStorage::empty();
        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string())
            .with_bearer_auth("test-token".to_string())
            .with_skip_existing(SkipExisting(true));

        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;

        assert!(result.is_ok(), "{:?}", result.unwrap_err());
        assert!(
            head_called.load(Ordering::SeqCst),
            "HEAD request should have been sent"
        );
        assert!(
            put_called.load(Ordering::SeqCst),
            "PUT request should have been sent as fallback when HEAD fails"
        );
    }

    #[tokio::test]
    async fn test_artifactory_upload_oauth_from_storage_success() {
        let router = Router::new().fallback(
            |headers: axum::http::HeaderMap, _body: axum::body::Bytes| async move {
                assert_eq!(
                    headers
                        .get(axum::http::header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok()),
                    Some("Bearer oauth-test-access-token")
                );
                StatusCode::OK
            },
        );
        let url = start_test_server(router).await;
        let mut storage = AuthenticationStorage::empty();
        storage.add_backend(Arc::new(MemoryStorage::new()));
        storage
            .store(
                url.host_str().unwrap(),
                &Authentication::OAuth {
                    audience: None,
                    access_token: "oauth-test-access-token".to_string(),
                    refresh_token: None,
                    expires_at: None,
                    token_endpoint: "https://auth.example.com/token".to_string(),
                    revocation_endpoint: None,
                    client_id: "test-client".to_string(),
                },
            )
            .unwrap();

        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string());
        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
    }

    #[tokio::test]
    async fn test_artifactory_upload_oauth_expired_token_refresh() {
        use axum::routing::post;
        use std::sync::atomic::{AtomicBool, Ordering};

        let token_refreshed = Arc::new(AtomicBool::new(false));
        let token_refreshed_clone = token_refreshed.clone();

        let router = Router::new()
            .route(
                "/token",
                post(move || {
                    let token_refreshed = token_refreshed_clone.clone();
                    async move {
                        token_refreshed.store(true, Ordering::SeqCst);
                        (
                            StatusCode::OK,
                            [("content-type", "application/json")],
                            serde_json::json!({
                                "access_token": "refreshed-artifactory-token",
                                "token_type": "Bearer",
                                "expires_in": 3600
                            })
                            .to_string(),
                        )
                    }
                }),
            )
            .fallback(
                |headers: axum::http::HeaderMap, _body: axum::body::Bytes| async move {
                    assert_eq!(
                        headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok()),
                        Some("Bearer refreshed-artifactory-token")
                    );
                    StatusCode::OK
                },
            );

        let url = start_test_server(router).await;
        let mut storage = AuthenticationStorage::empty();
        storage.add_backend(Arc::new(MemoryStorage::new()));
        storage
            .store(
                url.host_str().unwrap(),
                &Authentication::OAuth {
                    audience: None,
                    access_token: "expired-artifactory-token".to_string(),
                    refresh_token: Some("refresh-token".to_string()),
                    expires_at: Some(0),
                    token_endpoint: url.join("token").unwrap().to_string(),
                    revocation_endpoint: None,
                    client_id: "test-client".to_string(),
                },
            )
            .unwrap();

        let artifactory_data = ArtifactoryData::new(url, "test-channel".to_string());
        let result = super::upload_package_to_artifactory(
            &storage,
            &vec![test_package_path()],
            artifactory_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
        assert!(
            token_refreshed.load(Ordering::SeqCst),
            "expired OAuth token should have been refreshed"
        );
    }

    #[tokio::test]
    async fn test_cloudsmith_upload_oauth_from_storage_success() {
        run_cloudsmith_oauth_test(false).await;
    }

    #[tokio::test]
    async fn test_cloudsmith_upload_oauth_expired_token_refresh() {
        run_cloudsmith_oauth_test(true).await;
    }

    async fn run_cloudsmith_oauth_test(expired: bool) {
        use axum::routing::post;
        use std::net::SocketAddr;
        use std::sync::atomic::{AtomicBool, Ordering};

        let addr = SocketAddr::new([127, 0, 0, 1].into(), 0);
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url: url::Url = format!("http://{}:{}", addr.ip(), addr.port())
            .parse()
            .unwrap();

        let expected_token = if expired {
            "refreshed-cloudsmith-token"
        } else {
            "oauth-cloudsmith-token"
        };
        let token_refreshed = Arc::new(AtomicBool::new(false));
        let token_refreshed_clone = token_refreshed.clone();

        let upload_handler = {
            let base_url = base_url.clone();
            move |headers: axum::http::HeaderMap| {
                let base_url = base_url.clone();
                async move {
                    assert_eq!(
                        headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok()),
                        Some(format!("Bearer {expected_token}").as_str())
                    );
                    assert!(headers.get("X-Api-Key").is_none());
                    let upload_url = base_url.join("s3-upload").unwrap();
                    (
                        axum::http::StatusCode::OK,
                        [("content-type", "application/json")],
                        serde_json::json!({
                            "identifier": "test-file-id",
                            "upload_url": upload_url.to_string(),
                            "upload_fields": {"key": "value"}
                        })
                        .to_string(),
                    )
                }
            }
        };

        let router = Router::new()
            .route(
                "/token",
                post(move || {
                    let token_refreshed = token_refreshed_clone.clone();
                    async move {
                        token_refreshed.store(true, Ordering::SeqCst);
                        (
                            StatusCode::OK,
                            [("content-type", "application/json")],
                            serde_json::json!({
                                "access_token": "refreshed-cloudsmith-token",
                                "token_type": "Bearer",
                                "expires_in": 3600
                            })
                            .to_string(),
                        )
                    }
                }),
            )
            .route("/files/{owner}/{repo}/", post(upload_handler))
            .route("/s3-upload", post(|| async { StatusCode::OK }))
            .route(
                "/packages/{owner}/{repo}/upload/conda/",
                post(move |headers: axum::http::HeaderMap| async move {
                    assert_eq!(
                        headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok()),
                        Some(format!("Bearer {expected_token}").as_str())
                    );
                    (
                        axum::http::StatusCode::CREATED,
                        [("content-type", "application/json")],
                        serde_json::json!({"slug": "test-pkg", "slug_perm": "test-slug-perm"})
                            .to_string(),
                    )
                }),
            );

        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let mut storage = AuthenticationStorage::empty();
        storage.add_backend(Arc::new(MemoryStorage::new()));
        storage
            .store(
                base_url.host_str().unwrap(),
                &Authentication::OAuth {
                    audience: None,
                    access_token: if expired {
                        "expired-cloudsmith-token".to_string()
                    } else {
                        "oauth-cloudsmith-token".to_string()
                    },
                    refresh_token: expired.then(|| "refresh-token".to_string()),
                    expires_at: expired.then_some(0),
                    token_endpoint: base_url.join("token").unwrap().to_string(),
                    revocation_endpoint: None,
                    client_id: "test-client".to_string(),
                },
            )
            .unwrap();

        let cloudsmith_data = crate::upload::opt::CloudsmithData::new(
            "test-owner".to_string(),
            "test-repo".to_string(),
            None,
            Some(base_url),
        );
        let result = super::upload_package_to_cloudsmith(
            &storage,
            &vec![test_package_path()],
            cloudsmith_data,
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.unwrap_err());
        assert_eq!(token_refreshed.load(Ordering::SeqCst), expired);
    }
}
