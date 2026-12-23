//! Trust policy: which signing identity is accepted and how strictly
//! verification failures are treated.
//!
//! Neither [CEP 27](https://conda.org/learn/ceps/cep-0027) nor
//! [CEP 50](https://conda.org/learn/ceps/cep-0050) prescribes this — CEP 50
//! leaves trust policy explicitly out of scope — so everything here is
//! rattler's own policy layer on top of them.

use std::{fmt, sync::Arc};

use rattler_conda_types::{RepoDataRecord, RepositoryPublisher, TrustedPublisher};
use sigstore_verify::crypto::FulcioCiClaims;
use url::Url;

use crate::{sidecar::DEFAULT_MAX_SIDECAR_SIZE, verify::VerifiedAttestation};

/// The identity (Subject Alternative Name) of a signing certificate, e.g. a
/// GitHub Actions workflow identity such as
/// `https://github.com/org/repo/.github/workflows/build.yml@refs/heads/main`.
///
/// An identity may contain `*` wildcards that match any sequence of
/// characters, so `https://github.com/org/repo/*` accepts every workflow and
/// ref of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Identity(String);

impl Identity {
    /// Creates a new identity pattern.
    pub fn new(identity: impl Into<String>) -> Self {
        Self(identity.into())
    }

    /// Returns the pattern as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns true if `actual` matches this pattern.
    pub fn matches(&self, actual: &str) -> bool {
        wildcard_match(&self.0, actual)
    }
}

impl fmt::Display for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for Identity {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for Identity {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

/// The OIDC issuer that vouched for a signing identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Issuer(String);

impl Issuer {
    /// Creates a new issuer.
    pub fn new(issuer: impl Into<String>) -> Self {
        Self(issuer.into())
    }

    /// The GitHub Actions OIDC issuer.
    pub fn github_actions() -> Self {
        Self::new("https://token.actions.githubusercontent.com")
    }

    /// The GitLab CI OIDC issuer.
    pub fn gitlab() -> Self {
        Self::new("https://gitlab.com")
    }

    /// Returns the issuer as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Issuer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for Issuer {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for Issuer {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

/// A trusted publisher: constraints on the identity and issuer of a signing
/// certificate. A constraint that is `None` accepts any value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Publisher {
    /// The identity pattern the certificate must match, if any.
    pub identity: Option<Identity>,
    /// The issuer the certificate must have been issued for, if any.
    pub issuer: Option<Issuer>,
}

impl Publisher {
    /// Creates a publisher without constraints, which accepts any valid
    /// signature.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requires the certificate identity to match `identity`.
    pub fn with_identity(mut self, identity: impl Into<Identity>) -> Self {
        self.identity = Some(identity.into());
        self
    }

    /// Requires the certificate to be issued for `issuer`.
    pub fn with_issuer(mut self, issuer: impl Into<Issuer>) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    /// Returns true if the certificate identity and issuer satisfy this
    /// publisher's constraints. A constrained field that is absent from the
    /// certificate never matches.
    pub fn matches(&self, cert_identity: Option<&str>, cert_issuer: Option<&str>) -> bool {
        let identity_ok = match &self.identity {
            None => true,
            Some(pattern) => cert_identity.is_some_and(|actual| pattern.matches(actual)),
        };
        let issuer_ok = match &self.issuer {
            None => true,
            Some(issuer) => cert_issuer == Some(issuer.as_str()),
        };
        identity_ok && issuer_ok
    }
}

impl From<Publisher> for TrustedPublisher {
    /// An identity pattern and issuer. A publisher without an identity
    /// constraint becomes the identity `*`, which accepts any signature.
    fn from(publisher: Publisher) -> Self {
        TrustedPublisher::Certificate {
            identity: publisher
                .identity
                .map_or_else(|| "*".to_string(), |identity| identity.0),
            issuer: publisher.issuer.map(|issuer| issuer.0),
        }
    }
}

/// Returns true if `attestation` was signed by `publisher`.
///
/// A [`TrustedPublisher::Repository`] matches when the certificate was issued
/// for the forge's CI, its identity names the repository (compared
/// case-insensitively), and every pinned value is present and equal: the
/// workflow path and ref from the certificate identity, the repository and
/// owner IDs and the deployment environment from its CI claims.
pub fn publisher_matches(publisher: &TrustedPublisher, attestation: &VerifiedAttestation) -> bool {
    match publisher {
        TrustedPublisher::Certificate { identity, issuer } => Publisher {
            identity: (identity != "*").then(|| Identity::new(identity.as_str())),
            issuer: issuer.as_deref().map(Issuer::new),
        }
        .matches(
            attestation.identity.as_deref(),
            attestation.issuer.as_deref(),
        ),
        TrustedPublisher::Repository(publisher) => repository_matches(
            publisher,
            attestation.identity.as_deref(),
            attestation.issuer.as_deref(),
            attestation.claims(),
        ),
    }
}

fn repository_matches(
    publisher: &RepositoryPublisher,
    identity: Option<&str>,
    issuer: Option<&str>,
    claims: Option<&FulcioCiClaims>,
) -> bool {
    if issuer != Some(publisher.provider.oidc_issuer()) {
        return false;
    }
    let repository = publisher.repository_url();
    let Some(rest) = identity.and_then(|identity| {
        identity
            .get(..repository.len())
            .filter(|prefix| prefix.eq_ignore_ascii_case(&repository))
            .map(|_| &identity[repository.len()..])
    }) else {
        return false;
    };
    // Require a repository boundary, so that `github:org/repo` does not match
    // `org/repo-fork`.
    if !(rest.is_empty() || rest.starts_with('/') || rest.starts_with('@')) {
        return false;
    }
    // The ref is everything after the first `@`, since refs may contain `@`.
    // GitHub writes `/<workflow>@<ref>`, GitLab `//<workflow>@<ref>`.
    let (path, git_ref) = match rest.split_once('@') {
        Some((path, git_ref)) => (path, Some(git_ref)),
        None => (rest, None),
    };
    let workflow = path.trim_start_matches('/');
    let pinned = |expected: &Option<String>, actual: Option<&str>| {
        expected
            .as_deref()
            .is_none_or(|expected| actual == Some(expected))
    };
    pinned(&publisher.workflow, Some(workflow))
        && pinned(&publisher.ref_constraint, git_ref)
        && pinned(
            &publisher.repository_id,
            claims.and_then(|claims| claims.source_repository_identifier.as_deref()),
        )
        && pinned(
            &publisher.owner_id,
            claims.and_then(|claims| claims.source_repository_owner_identifier.as_deref()),
        )
        && pinned(
            &publisher.environment,
            claims.and_then(|claims| claims.deployment_environment.as_deref()),
        )
}

/// What happens to a package that advertises no attestation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MissingAttestation {
    /// Verification fails.
    Error,
    /// A warning is reported.
    #[default]
    Warn,
    /// Nothing is reported.
    Ignore,
}

/// What happens to a package whose attestation cannot be fetched, does not
/// verify, or was signed by none of the trusted publishers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AttestationMismatch {
    /// Verification fails.
    #[default]
    Error,
    /// A warning is reported.
    Warn,
}

/// The policy one package is verified against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordPolicy {
    /// The publishers trusted to sign the package; one must match.
    pub publishers: Vec<TrustedPublisher>,
    /// What happens if the package has no attestation.
    pub missing: MissingAttestation,
    /// What happens if its attestation does not match.
    pub mismatch: AttestationMismatch,
}

/// Decides the [`RecordPolicy`] of each package, e.g. by the channel it comes
/// from.
pub trait RecordPolicies: fmt::Debug + Send + Sync {
    /// The policy of `record`, or `None` if it is not verified.
    fn policy_for(&self, record: &RepoDataRecord) -> Option<RecordPolicy>;
}

/// Configuration of [`VerificationPolicy::PerRecord`].
#[derive(Debug, Clone)]
pub struct PerRecordConfig {
    policies: Arc<dyn RecordPolicies>,
    max_sidecar_size: u64,
    channel_check: ChannelCheck,
}

impl PerRecordConfig {
    /// Verifies each record against the policy `policies` returns for it.
    pub fn new(policies: impl RecordPolicies + 'static) -> Self {
        Self {
            policies: Arc::new(policies),
            max_sidecar_size: DEFAULT_MAX_SIDECAR_SIZE,
            channel_check: ChannelCheck::default(),
        }
    }

    /// Sets the maximum sidecar size in bytes.
    pub fn with_max_sidecar_size(mut self, max_size: u64) -> Self {
        self.max_sidecar_size = max_size;
        self
    }

    /// Sets how `targetChannel` is checked.
    pub fn with_channel_check(mut self, channel_check: ChannelCheck) -> Self {
        self.channel_check = channel_check;
        self
    }

    /// The policy of `record`, or `None` if it is not verified.
    pub fn policy_for(&self, record: &RepoDataRecord) -> Option<RecordPolicy> {
        self.policies.policy_for(record)
    }
}

/// The policy that applies to one record, with the settings that are shared
/// by all records.
#[derive(Debug, Clone)]
pub(crate) struct EffectivePolicy {
    pub(crate) record: RecordPolicy,
    pub(crate) max_sidecar_size: u64,
    pub(crate) channel_check: ChannelCheck,
}

/// How the `targetChannel` recorded in an attestation is compared against the
/// channel a package was retrieved from.
///
/// [CEP 27](https://conda.org/learn/ceps/cep-0027) says the field SHOULD match,
/// but allows verifiers to permit mismatches for mirrors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChannelCheck {
    /// A mismatching `targetChannel` rejects the attestation.
    #[default]
    Require,
    /// A mismatching `targetChannel` is reported as a warning.
    Warn,
    /// `targetChannel` is not compared.
    Ignore,
}

/// Configuration shared by the `Warn` and `Require` verification modes.
#[derive(Debug, Clone)]
pub struct VerificationConfig {
    /// The publisher accepted for every package, regardless of channel.
    publisher: Publisher,

    /// The maximum sidecar size in bytes.
    max_sidecar_size: u64,

    /// How `targetChannel` is checked.
    channel_check: ChannelCheck,
}

impl VerificationConfig {
    /// Creates a configuration that applies `publisher` to every package.
    ///
    /// Use `Publisher::new()` explicitly to accept any cryptographically valid
    /// signer. For different publishers per channel or package, use
    /// [`VerificationPolicy::PerRecord`].
    pub fn new(publisher: Publisher) -> Self {
        Self {
            publisher,
            max_sidecar_size: DEFAULT_MAX_SIDECAR_SIZE,
            channel_check: ChannelCheck::default(),
        }
    }

    /// The publisher required for every package.
    pub fn publisher(&self) -> &Publisher {
        &self.publisher
    }

    /// Sets the maximum sidecar size in bytes.
    pub fn with_max_sidecar_size(mut self, max_size: u64) -> Self {
        self.max_sidecar_size = max_size;
        self
    }

    /// Sets how `targetChannel` is checked.
    pub fn with_channel_check(mut self, channel_check: ChannelCheck) -> Self {
        self.channel_check = channel_check;
        self
    }

    /// The maximum sidecar size in bytes.
    pub fn max_sidecar_size(&self) -> u64 {
        self.max_sidecar_size
    }

    /// How `targetChannel` is checked.
    pub fn channel_check(&self) -> ChannelCheck {
        self.channel_check
    }
}

/// Controls whether and how strictly attestations are verified.
#[derive(Debug, Clone, Default)]
pub enum VerificationPolicy {
    /// Attestations are not looked at.
    #[default]
    Disabled,
    /// Attestations are verified; problems are reported as warnings and never
    /// block an installation.
    Warn(VerificationConfig),
    /// Every package must have an attestation that verifies against a
    /// configured publisher. Anything else is an error.
    Require(VerificationConfig),
    /// Each package is verified against its own [`RecordPolicy`], e.g. the
    /// publishers of the channel it comes from.
    PerRecord(PerRecordConfig),
}

impl VerificationPolicy {
    /// Returns true unless the policy is [`VerificationPolicy::Disabled`].
    pub fn is_enabled(&self) -> bool {
        !matches!(self, Self::Disabled)
    }

    /// Returns true if every failure blocks installation. With
    /// [`VerificationPolicy::PerRecord`] this depends on the record.
    pub fn is_required(&self) -> bool {
        matches!(self, Self::Require(_))
    }

    /// The configuration of [`VerificationPolicy::Warn`] and
    /// [`VerificationPolicy::Require`].
    pub fn config(&self) -> Option<&VerificationConfig> {
        match self {
            Self::Disabled | Self::PerRecord(_) => None,
            Self::Warn(config) | Self::Require(config) => Some(config),
        }
    }

    /// The policy `record` is verified against, or `None` if it is not
    /// verified.
    pub(crate) fn effective(&self, record: &RepoDataRecord) -> Option<EffectivePolicy> {
        let (config, missing, mismatch) = match self {
            Self::Disabled => return None,
            Self::PerRecord(config) => {
                return Some(EffectivePolicy {
                    record: config.policy_for(record)?,
                    max_sidecar_size: config.max_sidecar_size,
                    channel_check: config.channel_check,
                });
            }
            Self::Warn(config) => (config, MissingAttestation::Warn, AttestationMismatch::Warn),
            Self::Require(config) => (
                config,
                MissingAttestation::Error,
                AttestationMismatch::Error,
            ),
        };
        Some(EffectivePolicy {
            record: RecordPolicy {
                publishers: vec![config.publisher.clone().into()],
                missing,
                mismatch,
            },
            max_sidecar_size: config.max_sidecar_size,
            channel_check: config.channel_check,
        })
    }
}

/// Strips a trailing slash from the channel URL path for comparison with an
/// attestation's target channel.
pub(crate) fn normalize_channel_url(mut url: Url) -> Url {
    let trimmed = url.path().trim_end_matches('/').to_owned();
    url.set_path(&trimmed);
    url.set_query(None);
    url.set_fragment(None);
    url
}

/// Matches `text` against `pattern`, where `*` matches any (possibly empty)
/// sequence of characters. All other characters match literally.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut backtrack: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == '*' {
            backtrack = Some((p, t));
            p += 1;
        } else if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if let Some((star_p, star_t)) = backtrack {
            p = star_p + 1;
            t = star_t + 1;
            backtrack = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_matching() {
        assert!(wildcard_match("abc", "abc"));
        assert!(!wildcard_match("abc", "xyz"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("*", "anything"));
        assert!(wildcard_match(
            "https://github.com/org/repo/*",
            "https://github.com/org/repo/.github/workflows/build.yml@refs/heads/main"
        ));
        assert!(!wildcard_match(
            "https://github.com/org/repo/*",
            "https://github.com/org/other/.github/workflows/build.yml@refs/heads/main"
        ));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXbYY"));
        assert!(wildcard_match(
            "https://github.com/org/*/.github/workflows/*.yml@refs/tags/*",
            "https://github.com/org/repo/.github/workflows/release.yml@refs/tags/v1.0"
        ));
    }

    #[test]
    fn publisher_matching() {
        let identity = "https://github.com/org/repo/.github/workflows/build.yml@refs/heads/main";
        let issuer = Issuer::github_actions();

        assert!(Publisher::new().matches(None, None));
        assert!(Publisher::new().matches(Some(identity), Some(issuer.as_str())));

        let publisher = Publisher::new()
            .with_identity("https://github.com/org/repo/*")
            .with_issuer(issuer.clone());
        assert!(publisher.matches(Some(identity), Some(issuer.as_str())));
        assert!(!publisher.matches(Some(identity), Some("https://gitlab.com")));
        assert!(!publisher.matches(
            Some("https://github.com/evil/repo/x"),
            Some(issuer.as_str())
        ));
        assert!(!publisher.matches(None, Some(issuer.as_str())));
        assert!(!publisher.matches(Some(identity), None));
    }

    fn claims(repository_id: &str, owner_id: &str, environment: Option<&str>) -> FulcioCiClaims {
        let mut claims = FulcioCiClaims::default();
        claims.source_repository_identifier = Some(repository_id.to_string());
        claims.source_repository_owner_identifier = Some(owner_id.to_string());
        claims.deployment_environment = environment.map(str::to_string);
        claims
    }

    #[test]
    fn repository_publisher_matching() {
        let github = Issuer::github_actions();
        let github = Some(github.as_str());
        let identity = "https://github.com/Org/Repo/.github/workflows/publish.yml@refs/tags/v1@x";
        let claims = claims("456", "123", Some("release"));
        let matches = |publisher: &str, identity: &str, issuer: Option<&str>| {
            let publisher: RepositoryPublisher = publisher.parse().unwrap();
            repository_matches(&publisher, Some(identity), issuer, Some(&claims))
        };

        assert!(matches("github:org/repo", identity, github));
        assert!(matches(
            "github:org(123)/repo(456)#.github/workflows/publish.yml@refs/tags/v1@x",
            identity,
            github
        ));
        // The issuer must be the forge's CI.
        assert!(!matches(
            "github:org/repo",
            identity,
            Some("https://gitlab.com")
        ));
        // The repository name needs a boundary.
        assert!(!matches("github:org/rep", identity, github));
        assert!(!matches(
            "github:org/repo",
            "https://github.com/org/repo-fork/.github/workflows/publish.yml@refs/tags/v1",
            github
        ));
        // The workflow path is compared in full, the ref after the first `@`.
        assert!(!matches("github:org/repo#publish.yml", identity, github));
        assert!(!matches(
            "github:org/repo#.github/workflows/other.yml",
            identity,
            github
        ));
        assert!(!matches("github:org/repo@refs/tags/v1", identity, github));
        // Pinned IDs must be equal.
        assert!(!matches("github:org(999)/repo", identity, github));
        assert!(!matches("github:org/repo(999)", identity, github));

        // The environment comes from the claims, and is required when pinned.
        let mut publisher: RepositoryPublisher = "github:org/repo".parse().unwrap();
        publisher.environment = Some("release".to_string());
        assert!(repository_matches(
            &publisher,
            Some(identity),
            github,
            Some(&claims)
        ));
        assert!(!repository_matches(
            &publisher,
            Some(identity),
            github,
            None
        ));
        publisher.environment = Some("staging".to_string());
        assert!(!repository_matches(
            &publisher,
            Some(identity),
            github,
            Some(&claims)
        ));

        // GitLab identities have a double slash before the CI config path.
        let gitlab = "https://gitlab.com/group/sub/project//.gitlab-ci.yml@refs/heads/main";
        let publisher: RepositoryPublisher =
            "gitlab:group/sub/project#.gitlab-ci.yml@refs/heads/main"
                .parse()
                .unwrap();
        assert!(repository_matches(
            &publisher,
            Some(gitlab),
            Some("https://gitlab.com"),
            None
        ));
    }
}
