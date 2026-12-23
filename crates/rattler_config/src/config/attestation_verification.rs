//! Configuration of Sigstore attestation verification: which publishers are
//! trusted to sign the packages of a channel, and what happens when a package
//! has no attestation or one that does not match.
//!
//! ```toml
//! [attestation-verification]
//! # Defaults for every channel entry below.
//! missing = "warn"     # no attestation advertised: "error" | "warn" | "ignore"
//! mismatch = "error"   # attestation invalid or from another publisher: "error" | "warn"
//!
//! [attestation-verification.channels."https://prefix.dev/my-channel"]
//! missing = "error"
//! publishers = [
//!   "github:my-org(1234)/infra(5678)#.github/workflows/publish.yml",
//!   { github = "my-org/infra", ref = "refs/heads/main", environment = "release" },
//! ]
//!
//! # Packages in this channel that another repository publishes. The first
//! # rule whose `include` matches replaces the publishers of the channel.
//! [[attestation-verification.channels."https://prefix.dev/my-channel".packages]]
//! include = ["my-tool", "my-tool-*"]
//! publishers = ["github:my-org/my-tool"]
//!
//! # A multichannel applies to each of its channels.
//! [attestation-verification.channels.defaults]
//! publishers = [{ identity = "https://github.com/anaconda/*", issuer = "github" }]
//! ```
//!
//! Only packages from channels with an entry are checked. A package passes
//! when one of its publishers signed it.
//!
//! # Publishers
//!
//! A publisher is either a repository, as in rattler-build recipes, or a raw
//! certificate identity:
//!
//! - `"github:owner/repo"` or `"gitlab:group/project"`, optionally with the
//!   immutable IDs of the owner and repository in parentheses, the signing
//!   workflow file after `#` and the git ref after `@`:
//!   `"github:owner(123)/repo(456)#.github/workflows/publish.yml@refs/tags/v1"`.
//! - The same as a table: `{ github = "owner/repo", workflow = "...", ref =
//!   "...", repository-id = 456, owner-id = 123, environment = "release" }`.
//!   Only the table can pin the deployment environment.
//! - `{ identity = "https://github.com/org/*", issuer = "github" }` matches
//!   the certificate identity, where `*` matches anything. `issuer` takes
//!   `github`, `gitlab` or an issuer URL. `identity = "*"` accepts any valid
//!   signature.
//!
//! # Which entry applies
//!
//! A channel key is a channel name, a channel URL, a URL prefix such as
//! `"https://prefix.dev"`, or the name of a multichannel, which stands for
//! each of its channels. A package uses the entry whose URL is the longest
//! prefix of the channel it was retrieved from; at equal length an entry for
//! the channel itself wins over one for its multichannel. The channel is the
//! one recorded for the package, so mirrors don't change which entry applies.
//!
//! # Merging
//!
//! `missing` and `mismatch` take the strictest value of all configuration
//! files, both at the top level and within an entry for the same channel key,
//! so a project file cannot relax a system-wide policy. `publishers` and
//! `packages` of an entry come from the file with the highest precedence that
//! defines the entry.

use std::cmp::Reverse;

use indexmap::IndexMap;
use rattler_conda_types::{
    ChannelConfig, ChannelSpecifier, MatchSpec, Matches, MultiChannelError, MultiChannels,
    NamedChannelOrUrl, PackageRecord, TrustedPublisher,
};
use serde::{Deserialize, Serialize};
use serde_with::{DisplayFromStr, serde_as};
use thiserror::Error;
use url::Url;

use crate::config::{Config, MergeError, ValidationError};

/// What happens to a package that advertises no attestation.
///
/// Ordered from the most lenient to the strictest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MissingAttestationPolicy {
    /// The package is installed silently.
    Ignore,
    /// The package is installed with a warning. The default.
    #[default]
    Warn,
    /// The installation fails.
    Error,
}

/// What happens to a package whose attestation does not verify, cannot be
/// fetched, or was signed by none of the trusted publishers.
///
/// Ordered from the most lenient to the strictest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AttestationMismatchPolicy {
    /// The package is installed with a warning.
    Warn,
    /// The installation fails. The default.
    #[default]
    Error,
}

/// A rule that gives some packages of a channel their own publishers.
#[serde_as]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct PackageAttestationRule {
    /// The packages the rule applies to.
    #[serde_as(as = "Vec<DisplayFromStr>")]
    pub include: Vec<MatchSpec>,

    /// The publishers trusted for these packages, instead of the channel's.
    pub publishers: Vec<TrustedPublisher>,
}

/// The attestation policy of one channel, URL prefix or multichannel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ChannelAttestationConfig {
    /// Overrides the top-level `missing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<MissingAttestationPolicy>,

    /// Overrides the top-level `mismatch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mismatch: Option<AttestationMismatchPolicy>,

    /// The publishers trusted to sign the packages of the channel.
    pub publishers: Vec<TrustedPublisher>,

    /// Rules for packages with other publishers. The first match wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<PackageAttestationRule>,
}

/// The `attestation-verification` section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct AttestationVerificationConfig {
    /// The default for channel entries that do not set `missing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<MissingAttestationPolicy>,

    /// The default for channel entries that do not set `mismatch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mismatch: Option<AttestationMismatchPolicy>,

    /// The policy per channel, URL prefix or multichannel.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub channels: IndexMap<String, ChannelAttestationConfig>,
}

impl AttestationVerificationConfig {
    /// Whether nothing is configured.
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// Resolves the channel keys, so that [`AttestationRules::rule_for`] can
    /// find the policy of a package.
    pub fn resolve(
        &self,
        multichannels: &MultiChannels,
        channel_config: &ChannelConfig,
    ) -> Result<AttestationRules, AttestationRulesError> {
        let mut entries: Vec<ResolvedEntry> = Vec::new();
        for (key, channel) in &self.channels {
            let channel_spec: NamedChannelOrUrl = key
                .parse()
                .map_err(|_parse_error| AttestationRulesError::InvalidKey { key: key.clone() })?;
            let resolved = ChannelSpecifier::Channel(channel_spec)
                .resolve(multichannels, channel_config)
                .map_err(|source| AttestationRulesError::Resolve {
                    key: key.clone(),
                    source,
                })?;
            let via_multichannel = resolved.multi_channel_name().is_some();
            for member in resolved.channels() {
                let url = normalize(member.base_url.url().as_ref().clone());
                if let Some(other) = entries
                    .iter()
                    .find(|entry| entry.url == url && entry.via_multichannel == via_multichannel)
                {
                    return Err(AttestationRulesError::Ambiguous {
                        first: other.key.clone(),
                        second: key.clone(),
                        channel: url.to_string(),
                    });
                }
                entries.push(ResolvedEntry {
                    key: key.clone(),
                    url,
                    via_multichannel,
                    missing: channel.missing.or(self.missing).unwrap_or_default(),
                    mismatch: channel.mismatch.or(self.mismatch).unwrap_or_default(),
                    publishers: channel.publishers.clone(),
                    packages: channel.packages.clone(),
                });
            }
        }
        // Most specific first: longer URL prefixes, then entries for the
        // channel itself before entries through a multichannel.
        entries.sort_by_key(|entry| {
            (
                Reverse(segments(&entry.url).count()),
                entry.via_multichannel,
            )
        });
        Ok(AttestationRules { entries })
    }
}

impl Config for AttestationVerificationConfig {
    fn merge_config(self, other: &Self) -> Result<Self, MergeError> {
        let mut channels = self.channels;
        for (key, entry) in &other.channels {
            let merged = match channels.get(key) {
                Some(existing) => ChannelAttestationConfig {
                    missing: existing.missing.max(entry.missing),
                    mismatch: existing.mismatch.max(entry.mismatch),
                    ..entry.clone()
                },
                None => entry.clone(),
            };
            channels.insert(key.clone(), merged);
        }
        Ok(Self {
            missing: self.missing.max(other.missing),
            mismatch: self.mismatch.max(other.mismatch),
            channels,
        })
    }

    fn validate(&self) -> Result<(), ValidationError> {
        for (key, channel) in &self.channels {
            let invalid = |message: &str| {
                Err(ValidationError::InvalidValue(
                    format!("attestation-verification.channels.{key}"),
                    message.to_string(),
                ))
            };
            if channel.publishers.is_empty() {
                return invalid("`publishers` must list at least one publisher");
            }
            for rule in &channel.packages {
                if rule.include.is_empty() {
                    return invalid("every `packages` rule needs at least one `include` spec");
                }
                if rule.publishers.is_empty() {
                    return invalid("every `packages` rule needs at least one publisher");
                }
            }
        }
        Ok(())
    }

    fn keys(&self) -> Vec<String> {
        vec![
            "missing".to_string(),
            "mismatch".to_string(),
            "channels".to_string(),
        ]
    }
}

/// An error resolving the channel keys of an [`AttestationVerificationConfig`].
#[derive(Debug, Error)]
pub enum AttestationRulesError {
    /// A key is not a valid channel.
    #[error("'{key}' is not a channel name, URL or multichannel")]
    InvalidKey {
        /// The key.
        key: String,
    },

    /// A key could not be resolved, e.g. a multichannel refers to an
    /// unknown channel.
    #[error("failed to resolve channel '{key}'")]
    Resolve {
        /// The key.
        key: String,
        /// The underlying error.
        #[source]
        source: MultiChannelError,
    },

    /// Two keys resolve to the same channel at the same precedence.
    #[error("'{first}' and '{second}' both configure the channel {channel}")]
    Ambiguous {
        /// The key defined first.
        first: String,
        /// The key defined second.
        second: String,
        /// The channel URL.
        channel: String,
    },
}

#[derive(Debug, Clone)]
struct ResolvedEntry {
    key: String,
    url: Url,
    via_multichannel: bool,
    missing: MissingAttestationPolicy,
    mismatch: AttestationMismatchPolicy,
    publishers: Vec<TrustedPublisher>,
    packages: Vec<PackageAttestationRule>,
}

/// The resolved attestation policy of every configured channel.
#[derive(Debug, Clone, Default)]
pub struct AttestationRules {
    entries: Vec<ResolvedEntry>,
}

/// The policy that applies to one package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttestationRule<'a> {
    /// The channel key of the entry that applies.
    pub channel: &'a str,
    /// What happens if the package has no attestation.
    pub missing: MissingAttestationPolicy,
    /// What happens if its attestation does not match.
    pub mismatch: AttestationMismatchPolicy,
    /// The publishers trusted to sign it.
    pub publishers: &'a [TrustedPublisher],
}

impl AttestationRules {
    /// Whether no channel is configured, so that nothing is checked.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The policy for `package`, retrieved from the channel at `channel`, or
    /// `None` if no entry covers the channel.
    pub fn rule_for(&self, channel: &Url, package: &PackageRecord) -> Option<AttestationRule<'_>> {
        let channel = normalize(channel.clone());
        let entry = self
            .entries
            .iter()
            .find(|entry| is_prefix(&entry.url, &channel))?;
        let publishers = entry
            .packages
            .iter()
            .find(|rule| rule.include.iter().any(|spec| spec.matches(package)))
            .map_or(entry.publishers.as_slice(), |rule| {
                rule.publishers.as_slice()
            });
        Some(AttestationRule {
            channel: &entry.key,
            missing: entry.missing,
            mismatch: entry.mismatch,
            publishers,
        })
    }
}

fn normalize(mut url: Url) -> Url {
    let trimmed = url.path().trim_end_matches('/').to_owned();
    url.set_path(&trimmed);
    url.set_query(None);
    url.set_fragment(None);
    url
}

fn segments(url: &Url) -> impl Iterator<Item = &str> {
    url.path_segments()
        .into_iter()
        .flatten()
        .filter(|segment| !segment.is_empty())
}

/// Whether `prefix` is `url` or one of its parent directories.
fn is_prefix(prefix: &Url, url: &Url) -> bool {
    if prefix.scheme() != url.scheme()
        || prefix.host_str() != url.host_str()
        || prefix.port_or_known_default() != url.port_or_known_default()
    {
        return false;
    }
    let mut url_segments = segments(url);
    segments(prefix).all(|segment| url_segments.next() == Some(segment))
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use rattler_conda_types::{PackageName, Version};

    use super::*;

    fn parse(toml: &str) -> AttestationVerificationConfig {
        toml::from_str(toml).unwrap()
    }

    fn package(name: &str) -> PackageRecord {
        PackageRecord::new(
            PackageName::from_str(name).unwrap(),
            Version::from_str("1.0").unwrap(),
            "0".parse().unwrap(),
        )
    }

    fn channel_config() -> ChannelConfig {
        ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap())
    }

    fn multichannels() -> MultiChannels {
        let mut multichannels = MultiChannels::new();
        multichannels.insert(
            "defaults".to_string(),
            vec![
                "https://repo.anaconda.com/pkgs/main".parse().unwrap(),
                "https://repo.anaconda.com/pkgs/r".parse().unwrap(),
            ],
        );
        multichannels
    }

    fn url(url: &str) -> Url {
        Url::parse(url).unwrap()
    }

    const CONFIG: &str = r#"
        missing = "ignore"

        [channels."https://prefix.dev"]
        mismatch = "warn"
        publishers = ["github:prefix-dev/channels"]

        [channels."https://prefix.dev/my-channel"]
        missing = "error"
        publishers = ["github:my-org/infra#.github/workflows/publish.yml"]

        [[channels."https://prefix.dev/my-channel".packages]]
        include = ["my-tool"]
        publishers = ["github:my-org/my-tool"]

        [channels.defaults]
        publishers = [{ identity = "https://github.com/anaconda/*", issuer = "github" }]

        [channels."https://repo.anaconda.com/pkgs/r"]
        publishers = ["github:anaconda/r"]
    "#;

    #[test]
    fn picks_the_most_specific_entry() {
        let rules = parse(CONFIG)
            .resolve(&multichannels(), &channel_config())
            .unwrap();
        let rule = |channel: &str, name: &str| {
            rules.rule_for(&url(channel), &package(name)).map(|rule| {
                (
                    rule.channel.to_string(),
                    rule.missing,
                    rule.mismatch,
                    rule.publishers
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>(),
                )
            })
        };

        // The longest URL prefix wins, and the trailing slash doesn't matter.
        assert_eq!(
            rule("https://prefix.dev/my-channel/", "numpy"),
            Some((
                "https://prefix.dev/my-channel".to_string(),
                MissingAttestationPolicy::Error,
                AttestationMismatchPolicy::Error,
                vec!["github:my-org/infra#.github/workflows/publish.yml".to_string()]
            ))
        );
        // A package rule replaces the publishers but keeps the channel policy.
        assert_eq!(
            rule("https://prefix.dev/my-channel", "my-tool").unwrap().3,
            vec!["github:my-org/my-tool".to_string()]
        );
        // A channel name that only starts with the same characters is not
        // covered by the more specific entry.
        assert_eq!(
            rule("https://prefix.dev/my-channel-2", "numpy").map(|r| (r.0, r.1, r.2)),
            Some((
                "https://prefix.dev".to_string(),
                MissingAttestationPolicy::Ignore,
                AttestationMismatchPolicy::Warn
            ))
        );
        // A multichannel covers its members, but an entry for a member wins.
        assert_eq!(
            rule("https://repo.anaconda.com/pkgs/main", "numpy")
                .unwrap()
                .0,
            "defaults"
        );
        assert_eq!(
            rule("https://repo.anaconda.com/pkgs/r", "numpy").unwrap().0,
            "https://repo.anaconda.com/pkgs/r"
        );
        // Unconfigured channels and other hosts are not checked.
        assert_eq!(rule("https://repo.anaconda.com/pkgs/free", "numpy"), None);
        assert_eq!(
            rule("https://prefix.dev.evil.com/my-channel", "numpy"),
            None
        );
        assert_eq!(rule("http://prefix.dev/my-channel", "numpy"), None);
    }

    #[test]
    fn rejects_keys_that_configure_the_same_channel_twice() {
        let config = parse(
            r#"
            [channels.conda-forge]
            publishers = ["github:conda-forge/a"]
            [channels."https://conda.anaconda.org/conda-forge/"]
            publishers = ["github:conda-forge/b"]
            "#,
        );
        assert!(matches!(
            config.resolve(&multichannels(), &channel_config()),
            Err(AttestationRulesError::Ambiguous { .. })
        ));
    }

    #[test]
    fn merging_keeps_the_strictest_policy() {
        let system = parse(
            r#"
            missing = "error"
            [channels.conda-forge]
            mismatch = "error"
            publishers = ["github:conda-forge/a"]
            "#,
        );
        let project = parse(
            r#"
            missing = "ignore"
            mismatch = "warn"
            [channels.conda-forge]
            mismatch = "warn"
            publishers = ["github:conda-forge/b"]
            "#,
        );
        let merged = system.merge_config(&project).unwrap();
        assert_eq!(merged.missing, Some(MissingAttestationPolicy::Error));
        assert_eq!(merged.mismatch, Some(AttestationMismatchPolicy::Warn));
        let channel = &merged.channels["conda-forge"];
        assert_eq!(channel.mismatch, Some(AttestationMismatchPolicy::Error));
        assert_eq!(channel.publishers[0].to_string(), "github:conda-forge/b");
    }

    #[test]
    fn validation_requires_publishers() {
        for toml in [
            "[channels.conda-forge]\npublishers = []",
            "[channels.conda-forge]\npublishers = [\"github:a/b\"]\n[[channels.conda-forge.packages]]\ninclude = []\npublishers = [\"github:a/c\"]",
            "[channels.conda-forge]\npublishers = [\"github:a/b\"]\n[[channels.conda-forge.packages]]\ninclude = [\"x\"]\npublishers = []",
        ] {
            assert!(parse(toml).validate().is_err(), "{toml}");
        }
        assert!(toml::from_str::<AttestationVerificationConfig>("missing = \"maybe\"").is_err());
        assert!(toml::from_str::<AttestationVerificationConfig>("mismatch = \"ignore\"").is_err());
    }
}
